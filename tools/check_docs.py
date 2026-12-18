"""Check working-tree guide links and source-owned reference inventories."""
import argparse
from collections import Counter
from functools import lru_cache
from pathlib import Path
import re
import sys
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
BACKTICK = chr(96)
IDENT = r"[A-Za-z_]\w*(?:[.:][A-Za-z_]\w*)*"


def read(path):
    return (ROOT / path).read_text(encoding="utf-8-sig")


def block(text, signature):
    start = re.search(signature, text, re.M)
    if not start:
        raise ValueError(f"source item not found: {signature}")
    indent = re.match(r" *", start[0])[0]
    rest = text[start.end():]
    end = re.search("^" + indent + "}", rest, re.M)
    if not end:
        raise ValueError(f"source item not closed: {signature}")
    return rest[:end.start()]


def strings(text):
    return re.findall(r'"([-\w.:]+)"', text)


def arms(text, indent):
    heads = re.findall(r'^' + " " * indent + r'("[^"]*"(?: *\| *"[^"]*")*)(?: if [^\n]+?)? =>', text, re.M)
    return {name for head in heads for name in strings(head)}


def server_keys():
    src = read("apps/sixm-server/src/config.rs")
    def fields(pattern):
        return re.findall(r'^\s*(\w+):\s*([^,\n]+)', block(src, pattern), re.M)
    for name, ty in fields(r"^pub struct Config \{"):
        # A table of its own ([list], [fluxer], [admin_tag], [discord]): its keys, as name.key.
        if ty in ("ListConfig", "FluxerConfig", "AdminTagConfig", "DiscordConfig"):
            yield from (name + "." + key for key, _ in fields(rf"^struct {ty} \{{"))
        elif ty.strip() == "Option<crate::network::Settings>":
            # [network]: its keys, as network.key.
            net = block(read("apps/sixm-server/src/network/mod.rs"), r"^pub struct Settings \{")
            yield from (name + "." + key for key in re.findall(r'^\s*pub (\w+):', net, re.M))
        elif ty.strip().endswith("proto::ConsoleAccess"):
            # [console] is the protocol's own type: the game is told it too.
            proto = block(read("crates/larp-net/src/proto.rs"), r"^pub struct ConsoleAccess \{")
            yield from (name + "." + key for key in re.findall(r'^\s*pub (\w+):', proto, re.M))
        else:
            yield name


def registered_chat():
    bundled = read("apps/sixm-server/src/config.rs")
    names = set()
    for relative in re.findall(r'include_str!\("\.\./(resources/[^"]+\.luau)"\)', bundled):
        names.update(re.findall(r'\b(?:register_command|RegisterCommand)\(\s*"([\w-]+)"', read("apps/sixm-server/" + relative)))
    client = read("mods/sixm/src/resources.rs")
    # Native chat shortcuts are intercepted ahead of the resource VM.
    names.update(re.findall(r'\bname\.eq_ignore_ascii_case\("([\w-]+)"\)', client))
    return {"/" + name for name in names}


def server_console():
    src = read("apps/sixm-server/src/main.rs")
    res = read("apps/sixm-server/src/resources.rs")
    out = arms(block(src, r"^fn admin\("), 8) | arms(block(res, r"^    fn console\("), 12)
    for branch in re.findall(r'matches!\(line\.split_whitespace\(\)\.next\(\), Some\(([^)]*)\)\)', src):
        out.update(strings(branch))
    return out


def api_functions():
    names = set()
    for path in ("apps/sixm-server/src/resources.rs", "apps/sixm-server/src/resources/doors.rs",
                 "mods/sixm/src/resources.rs", "mods/sixm/src/ipl_test.rs", "crates/sixm-script/src/lib.rs",
                 "apps/sixm-server/src/resources/maps.rs", "apps/sixm-server/src/network/script.rs"):
        src = read(path).split("#[cfg(test)]", 1)[0]
        for table, fn in re.findall(r'\b(?:vm|self)\.function\(\s*"([\w]*)"\s*,\s*"(\w+)"', src):
            if not table.startswith("__"):
                names.add(f"{table}.{fn}" if table else fn)
        for variants, table in re.findall(r'for key in (\[[^\]]+\]) \{.{0,400}?vm\.function\("(\w+)", key,', src, re.S):
            names.update(f"{table}.{name}" for name in strings(variants))

    vm = read("crates/sixm-script/src/lib.rs")
    for table, prefix in (("self.env", ""), ("net", "net."), ("json", "json.")):
        for name in re.findall(re.escape(table) + r'\.raw_set\(\s*"(\w+)"\s*,\s*lua\.create_function', vm):
            if not name.startswith("__"):  # internal helpers, e.g. __chat_suggestion_name
                names.add(prefix + name)
    for pair in re.findall(r'for \(name, repeat\) in (\[[^\]]+\])', vm):
        names.update(strings(pair))

    compatible = read("mods/sixm/src/fivem.rs")
    names.update(re.findall(r'\bgive!\("([A-Za-z]\w*)"', compatible))
    names.update(re.findall(r'\bt\.raw_set\("([A-Za-z]\w*)", lua\.create_function', compatible))
    for array in re.findall(r'for (?:name|\(name, native\)) in (\[[^\]]+\]) \{', compatible):
        names.update(name for name in strings(array) if name[0].isupper())

    prelude = read("crates/sixm-script/src/fivem/prelude.luau")
    names.update(re.findall(r'^\s*function\s+(' + IDENT + r')\(', prelude, re.M))
    for lhs, rhs in re.findall(r'^ {0,4}([\w]+(?:,\s*[\w]+)*)\s*=[ \t]*([^\n]*)', prelude, re.M):
        if rhs.startswith(("nil", "{", "setmetatable", "if ", '"')):
            continue
        names.update(n for n in re.split(r',\s*', lhs)
                     if n[0].isupper() or re.fullmatch(r'vec(?:tor)?[234]?', n))
    for table, body in re.findall(r'^(\w+)\s*=\s*\{\n(.*?)^}', prelude, re.M | re.S):
        names.update(f"{table}.{key}" for key in re.findall(r'^\s+(\w+)\s*=\s*function\(', body, re.M))
    for stub_list in re.findall(r'for _, name in (\{[^}]+\}) do\s*host\.env\[name\] = nothing', prelude):
        names.update(strings(stub_list))
    for table in re.findall(r'^(\w+) = setmetatable\(\{\}, \{\s*__call = function', prelude, re.M):
        names.add(table)
    return names


def prose(text):
    fence = None
    for line in text.splitlines():
        marker = re.match(r'^\s{0,3}(' + BACKTICK + r'{3,}|~{3,})', line)
        if marker:
            if fence is None:
                fence = marker[1]
            elif marker[1][0] == fence[0] and len(marker[1]) >= len(fence):
                fence = None
        elif fence is None:
            yield line


def rows(path, header):
    inside = False
    out = set()
    for line in prose(read(path)):
        if line.startswith("|"):
            cell = line.split("|", 2)[1].strip()
            if cell == header:
                inside = True
            elif inside and cell.startswith(BACKTICK) and cell.endswith(BACKTICK):
                out.add(cell[1:-1])
        else:
            inside = False
    if not out:
        raise ValueError(f"{path}: no {header} rows")
    return out


@lru_cache(None)
def anchors(path):
    out = Counter()
    used = set()
    previous = ""
    for line in prose(path.read_text(encoding="utf-8-sig")):
        used.update(re.findall(r'<(?:a|h[1-6])\s+[^>]*(?:id|name)="([^"]+)"', line, re.I))
        atx = re.match(r'^\s{0,3}#{1,6}\s+(.+?)\s*#*\s*$', line)
        heading = atx[1] if atx else previous if re.fullmatch(r'\s{0,3}(?:=+|-+)\s*', line) else None
        if heading:
            heading = re.sub(r'\[([^\]]+)\]\([^)]+\)', r'\1', heading)
            heading = re.sub(r'<[^>]+>', "", heading.lower().strip())
            slug = re.sub(r'[^\w -]', "", heading).replace(" ", "-")
            unique = slug
            while unique in used:
                out[slug] += 1
                unique = f"{slug}-{out[slug]}"
            used.add(unique)
        previous = line if line.strip() and not line.lstrip().startswith(("|", ">", "#")) else ""
    return used


def relative_links(paths):
    inline = re.compile(r'\[[^\]\n]*\]\(\s*(<[^>]+>|[^ \t)\n]+)')
    refs = re.compile(r'^\s{0,3}\[[^\]]+\]:\s*(<[^>]+>|\S+)')
    for path in paths:
        for line in prose(path.read_text(encoding="utf-8-sig")):
            vec = [m[1] for m in inline.finditer(line)]
            ref = refs.match(line)
            if ref:
                vec.append(ref[1])
            for link in vec:
                link = link.strip("<>")
                url = urlsplit(link)
                if url.scheme or url.netloc:
                    continue
                target = (path.parent / unquote(url.path)).resolve() if url.path else path
                label = f"{path.relative_to(ROOT)}: {link}"
                if not target.is_relative_to(ROOT) or not target.exists():
                    yield f"dead relative link: {label}"
                elif url.fragment:
                    if target.is_dir():
                        target /= "README.md"
                    fragment = unquote(url.fragment)
                    line = re.fullmatch(r"L(\d+)(?:-L(\d+))?", fragment)
                    if not target.is_file():
                        yield f"dead anchor: {label}"
                    elif line:
                        first, last = int(line[1]), int(line[2] or line[1])
                        if not 1 <= first <= last <= len(target.read_text(encoding="utf-8-sig").splitlines()):
                            yield f"dead line anchor: {label}"
                    elif fragment not in anchors(target):
                        yield f"dead anchor: {label}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inventory", action="store_true", help="print source-derived names only")
    opts = parser.parse_args()
    player = "docs/players/commands.md"
    checks = [
        ("server setting", set(server_keys()), "docs/hosting/server-toml.md", "Key"),
        ("player console command", arms(block(read("mods/sixm/src/lib.rs"), r"^pub\(crate\) fn command\("), 8), player, "Console command"),
        ("bundled chat command", registered_chat(), player, "Chat command"),
        ("server console command", server_console(), "docs/hosting/admin.md", "Server command"),
        ("script function", api_functions(), "docs/modding/reference.md", "Function"),
    ]
    problems = []
    for kind, expected, path, header in checks:
        if opts.inventory:
            print(f"{kind}: {' '.join(sorted(expected))}")
            continue
        try:
            documented = rows(path, header)
        except OSError:
            problems.append(f"{path}: cannot read {kind} table")
            continue
        except ValueError as error:
            problems.append(str(error))
            continue
        problems.extend(f"{path}: missing {kind} {name}" for name in sorted(expected - documented))
        problems.extend(f"{path}: not found in source ({kind}): {name}" for name in sorted(documented - expected))
        print(f"{kind}: {len(expected)} source, {len(documented)} documented")
    if opts.inventory:
        return 0
    guides = sorted((ROOT / "docs").rglob("*.md"))
    for name in ("README.md", "CONTRIBUTING.md", "NUI.md", "NUI-COMPOSITION.md",
                 "apps/sixm-server/HOSTING.md", "apps/sixm-server/resources/README.md",
                 "apps/sixm-server/egg/README.md",
                 "mods/sixm/README.md", "mods/sixm/VOICE.md", "mods/sixm/REPLICATION.md",
                 "crates/larp-mod-api/README.md"):
        path = ROOT / name
        if path.is_file():
            guides.append(path)
    problems.extend(relative_links(guides))
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        print(f"docs check FAILED: {len(problems)} problem(s)", file=sys.stderr)
        return 1
    print(f"docs check passed: {len(guides)} Markdown files and {len(checks)} inventories")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
