"""Bake a resource's own-model placements into a few big models, so a map with many own models
needs only a few donors.

    python tools/bake-map.py resources/mymap out/ [--cell 200] [--drop-unused] [--most-donors 39]

Every named model takes one donor prop, and a server has only so many (39 today). A map rarely
moves its props, so the placements of named models are merged by area: each cell of the grid
becomes one named model holding every copy in it, where and how it stands, and the map places that
model once. A map of 500 own props over a few hundred metres then needs a handful of donors, not
500.

What is baked: frozen placements of this resource's named models, turned any way. The rest stays
as it is: stock models and movable copies. Solid and walk-through copies bake apart. A group over
what one part holds (65,535 corners or faces, every corner within 1000 m of the part's origin) is
split along its longest side until each piece fits. Only the finest detail level is baked.

The named models themselves are kept, since a script may still create them by name. With
--drop-unused, a named model that no unbaked placement uses and that no file of the resource
mentions by name is left out, so it takes no donor: use it when the map is all there is.

<out> is a new folder: the baked resource is in <out>/<resource>, and when it needs more than one
resource can hold (16 model files, 16 MiB of models), the rest are <out>/<resource>_2, _3, ...
each with its own map. <out> appears whole or not at all. A resource with links in it is refused. Copy them into the server's
resources folder in place of the original.
"""
import argparse
import json
import math
import re
import os
import shutil
import stat
import sys
import tempfile
import tomllib
from pathlib import Path, PurePosixPath

MOST_CORNERS = 65_535
MOST_FACES = 65_535
MOST_FILES = 16
MOST_BYTES = 16 * 1024 * 1024
MOST_REACH = 1000.0  # a corner's distance from its part's origin, per axis (client and server)
REACH_SLACK = 0.5    # kept clear of MOST_REACH for rounding
NAME = re.compile(r"^[a-z0-9_]{1,48}$")
ROOTS = {"maps": ("maps/", ".map.json"), "models": ("models/", ".model.json")}


class Refused(Exception):
    pass


def turning(rotation):
    """The matrix the game turns an object of map `rotation` (degrees about x, y, z) by. Map
    entries are set with rotation order 2, which is Rz . Rx . Ry: measured live 2026-12-18 (an
    object at 30, 20, 45: its axes matched this order exactly and no other within 0.12)."""
    x, y, z = (math.radians(a) for a in rotation)
    cx, sx, cy, sy, cz, sz = math.cos(x), math.sin(x), math.cos(y), math.sin(y), math.cos(z), math.sin(z)
    return (
        (cz * cy - sz * sx * sy, -sz * cx, cz * sy + sz * sx * cy),
        (sz * cy + cz * sx * sy, cz * cx, sz * sy - cz * sx * cy),
        (-cx * sy, sx, cx * cy),
    )


def turn(v, m):
    return tuple(m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] for i in range(3))


def safe_path(folder, p, key):
    """`p` from the manifest's `key`, checked to stay inside `folder` where that list belongs."""
    root, ext = ROOTS[key]
    pp = PurePosixPath(p.replace("\\", "/"))
    if (pp.is_absolute() or ".." in pp.parts or not str(pp).startswith(root) or not str(pp).endswith(ext)
            or ":" in str(pp)):
        raise Refused(f"{key}: {p!r} is not a {root}<name>{ext} path inside the resource")
    full = (folder / pp).resolve()
    if not full.is_relative_to(folder.resolve()) or not full.is_file():
        raise Refused(f"{key}: {p!r} is not a file inside the resource")
    return str(pp)


def finest(model):
    return min(model["parts"], key=lambda p: p.get("lod", 0))


def placed(o, shapes):
    """Every corner of copy `o` where it stands in the world: [(position, normal)]."""
    m = turning(o["rotation"])
    out = []
    for c in finest(shapes[o["model"]])["corners"]:
        p, n = turn(c[:3], m), turn(c[3:], m)
        out.append(([p[k] + o["pos"][k] for k in range(3)], n))
    return out


def box(copies, world):
    lo = [min(c[0][k] for o in copies for c in world[id(o)]) for k in range(3)]
    hi = [max(c[0][k] for o in copies for c in world[id(o)]) for k in range(3)]
    return lo, hi


def fits(copies, shapes, world):
    corners = sum(len(finest(shapes[o["model"]])["corners"]) for o in copies)
    faces = sum(len(finest(shapes[o["model"]])["faces"]) for o in copies)
    lo, hi = box(copies, world)
    half = max((hi[k] - lo[k]) / 2 for k in range(3))
    return corners <= MOST_CORNERS and faces <= MOST_FACES and half <= MOST_REACH - REACH_SLACK


def split(copies, shapes, world):
    """`copies` in groups that each fit one part: halved along their longest side until they do."""
    if fits(copies, shapes, world) or len(copies) == 1:
        return [copies]
    lo, hi = box(copies, world)
    axis = max(range(3), key=lambda k: hi[k] - lo[k])
    ordered = sorted(copies, key=lambda o: o["pos"][axis])
    half = len(ordered) // 2
    return split(ordered[:half], shapes, world) + split(ordered[half:], shapes, world)


def anchor_of(copies, world):
    """The middle of the copies' box: every corner within reach of it."""
    lo, hi = box(copies, world)
    return [round((lo[0] + hi[0]) / 2, 3), round((lo[1] + hi[1]) / 2, 3), round((lo[2] + hi[2]) / 2, 3)]


def merge(copies, shapes, world, anchor):
    corners, faces = [], []
    for o in copies:
        base = len(corners)
        for p, n in world[id(o)]:
            corners.append([round(p[k] - anchor[k], 4) for k in range(3)] + [round(x, 5) for x in n])
        faces.extend([a + base, b + base, c + base] for a, b, c in finest(shapes[o["model"]])["faces"])
    return corners, faces


def check_part(name, corners, faces):
    """What the server and the game refuse, refused here first."""
    if not 3 <= len(corners) <= MOST_CORNERS or not 1 <= len(faces) <= MOST_FACES:
        raise Refused(f"{name}: {len(corners)} corners, {len(faces)} faces is over one part")
    for c in corners:
        if any(not math.isfinite(v) or abs(v) > MOST_REACH for v in c[:3]):
            raise Refused(f"{name}: a corner is more than {MOST_REACH:.0f} m from the part's origin")
        if not 0.98 <= sum(v * v for v in c[3:]) <= 1.02:
            raise Refused(f"{name}: a normal is not of unit length")
    if any(not 0 <= i < len(corners) for f in faces for i in f):
        raise Refused(f"{name}: a face names a corner it doesn't have")


def reach(copies, anchor):
    far = max(o["distance"] + math.dist(o["pos"], anchor) for o in copies)
    return min(MOST_REACH, max(1.0, round(far, 1)))


def write_manifest(text, maps, models):
    """`text` with only its top-level `maps` and `models` set; every other setting as it was."""
    head_end = re.search(r"^\s*\[", text, re.M)
    head, tail = (text[:head_end.start()], text[head_end.start():]) if head_end else (text, "")
    for key, values in (("maps", maps), ("models", models)):
        pattern = re.compile(rf"^{key}\s*=\s*\[[^\]]*\]\s*\n?", re.M)
        line = f"{key} = [{', '.join(json.dumps(v) for v in values)}]\n" if values else ""
        if pattern.search(head):
            head = pattern.sub(lambda _: line, head, count=1)
        else:
            head = head.rstrip("\n") + ("\n" if head.strip() else "") + line
    out = head + ("\n" if tail and not head.endswith("\n") else "") + tail
    # Read back: the two lists as meant, and nothing else changed.
    before, after = tomllib.loads(text) if text.strip() else {}, tomllib.loads(out)
    for key, values in (("maps", maps), ("models", models)):
        if after.get(key, []) != values:
            raise Refused(f"resource.toml: could not set {key}")
    if {k: v for k, v in before.items() if k not in ROOTS} != {k: v for k, v in after.items() if k not in ROOTS}:
        raise Refused("resource.toml: other settings would change")
    return out


def linked(p):
    """Whether `p` is a link of any kind (symlink, junction or other reparse point)."""
    st = os.lstat(p)
    return stat.S_ISLNK(st.st_mode) or bool(getattr(st, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0))


def check_tree(folder):
    """Refused if the resource, or anything in it, is a link: nothing is read or copied through one."""
    if linked(folder):
        raise Refused(f"{folder} is a link")
    for root, dirs, files in os.walk(folder, followlinks=False):
        for n in dirs + files:
            if linked(os.path.join(root, n)):
                raise Refused(f"{os.path.relpath(os.path.join(root, n), folder)} is a link: copy the real files in")


def mentioned(folder, name, skip):
    """Whether any file of the resource other than its maps and models names `name`."""
    pattern = re.compile(rf"(?<![a-z0-9_]){re.escape(name)}(?![a-z0-9_])")
    for f in folder.rglob("*"):
        if f.is_file() and f.resolve() not in skip:
            try:
                if pattern.search(f.read_text(encoding="utf-8", errors="ignore")):
                    return True
            except OSError:
                return True
    return False


def bake(folder, cell=200.0, drop_unused=False):
    """The baked resources as [(name suffix, manifest text, {path: text})], and a report."""
    check_tree(folder)
    text = (folder / "resource.toml").read_text(encoding="utf-8")
    manifest = tomllib.loads(text)
    model_paths = [safe_path(folder, p, "models") for p in manifest.get("models", [])]
    map_paths = [safe_path(folder, p, "maps") for p in manifest.get("maps", [])]
    named, other_models = {}, {}
    for p in model_paths:
        body = (folder / p).read_text(encoding="utf-8")
        m = json.loads(body)
        if "name" in m:
            named[m["name"]] = (p, m, body)
        else:
            other_models[p] = body
    shapes = {n: m for n, (_, m, _) in named.items()}
    maps, groups, used = {}, {}, set()
    baked = kept = 0
    for p in map_paths:
        m = json.loads((folder / p).read_text(encoding="utf-8"))
        rest = []
        for o in m.get("objects", []):
            if o["model"] in shapes and o["frozen"]:
                key = (bool(o["solid"]), math.floor(o["pos"][0] / cell), math.floor(o["pos"][1] / cell))
                groups.setdefault(p, {}).setdefault(key, []).append(o)
                baked += 1
            else:
                rest.append(o)
                if o["model"] in shapes:
                    kept += 1
                    used.add(o["model"])
        maps[p] = (m, rest)
    # The named models: all kept, unless asked to drop the ones nothing can use any more.
    skip = {(folder / p).resolve() for p in model_paths + map_paths + ["resource.toml"]}
    keep = set(named)
    if drop_unused:
        keep = {n for n in named if n in used or mentioned(folder, n, skip)}
    stem = re.sub(r"[^a-z0-9_]", "_", folder.name.lower())[:30] or "map"
    pieces = []
    for p, cells in groups.items():
        for key in sorted(cells):
            world = {id(o): placed(o, shapes) for o in cells[key]}
            for copies in split(cells[key], shapes, world):
                name = f"{stem}_baked_{len(pieces) + 1}"
                if not NAME.match(name) or name in named:
                    raise Refused(f"baked name {name!r} is not free")
                anchor = anchor_of(copies, world)
                corners, faces = merge(copies, shapes, world, anchor)
                check_part(name, corners, faces)
                model = json.dumps({"version": 1, "name": name, "parts": [{"lod": 0, "corners": corners, "faces": faces}]},
                                   separators=(",", ":"))
                entry = {"model": name, "pos": anchor, "rotation": [0, 0, 0], "solid": key[0], "frozen": True,
                         "distance": reach(copies, anchor)}
                pieces.append((p, name, model, entry))
    # The first resource keeps everything not baked; baked pieces fill it, then more resources.
    first = dict(other_models)
    for n in sorted(keep):
        first[named[n][0]] = named[n][2]
    out = [{"models": first, "maps": {p: rest for p, (_, rest) in maps.items()},
            "hide": {p: m.get("hide", []) for p, (m, _) in maps.items()}}]
    if len(first) > MOST_FILES or sum(len(t.encode()) for t in first.values()) > MOST_BYTES:
        raise Refused("the models kept are already over one resource (16 files, 16 MiB)")
    for p, name, model, entry in pieces:
        path = f"models/{name}.model.json"
        r = out[-1]
        used_bytes = sum(len(t.encode()) for t in r["models"].values())
        if len(r["models"]) + 1 > MOST_FILES or used_bytes + len(model.encode()) > MOST_BYTES:
            if len(model.encode()) > MOST_BYTES:
                raise Refused(f"{name} alone is over 16 MiB: use a smaller --cell")
            out.append({"models": {}, "maps": {}, "hide": {}})
            r = out[-1]
        r["models"][path] = model
        r["maps"].setdefault(p, []).append(entry)
    results = []
    for i, r in enumerate(out):
        files = dict(r["models"])
        listed = []
        for p, objects in r["maps"].items():
            hide = r["hide"].get(p, [])
            if not objects and not hide:
                continue
            body = {"version": 1}
            if objects:
                body["objects"] = objects
            if hide:
                body["hide"] = hide
            files[p] = json.dumps(body, indent=1)
            listed.append(p)
        suffix = "" if i == 0 else f"_{i + 1}"
        results.append((suffix, write_manifest(text if i == 0 else "", listed, list(r["models"])), files))
    donors = len(pieces) + len(keep)
    report = {"baked copies": baked, "cells": len(pieces), "kept named copies": kept,
              "named models kept": len(keep), "named models dropped": len(named) - len(keep),
              "donors needed": donors, "resources": len(results)}
    return results, report


def write(folder, out, results):
    """All the resources built in one staging folder beside `out`, then published with one rename:
    `out` appears whole or not at all."""
    folder = folder.resolve(strict=True)
    resource_name = folder.name
    requested = Path(os.path.abspath(out))
    parent = requested.parent.resolve()
    out = requested.resolve()
    if out.is_relative_to(folder) or parent.is_relative_to(folder) or folder.is_relative_to(out):
        raise Refused("output and staging must be separate from the source resource tree")
    if requested.is_symlink() or out.exists():
        raise Refused("output already exists: name a new output folder")
    # Stage only under the canonical parent validated above. mkdtemp creates
    # a new directory, so this sibling cannot be an existing source ancestor.
    parent.mkdir(parents=True, exist_ok=True)
    stage = Path(tempfile.mkdtemp(prefix=f".{out.name}.bake-", dir=parent))
    try:
        for suffix, mtext, files in results:
            s = stage / (resource_name + suffix)
            if suffix == "":
                check_tree(folder)
                shutil.copytree(folder, s, symlinks=False, ignore=shutil.ignore_patterns("*.model.json", "*.map.json"))
                (s / "resource.toml").unlink(missing_ok=True)
            else:
                s.mkdir()
            check_tree(s)
            for p, t in [("resource.toml", mtext)] + list(files.items()):
                target = Path(os.path.abspath(s / p))
                if not target.is_relative_to(s) or target == s:
                    raise Refused(f"{p} would be written outside {s.name}")
                target.parent.mkdir(parents=True, exist_ok=True)
                with open(target, "x", encoding="utf-8") as f:  # always a fresh file, never through a link
                    f.write(t)
            check_tree(s)
        stage.rename(out)
    finally:
        shutil.rmtree(stage, ignore_errors=True)


def main(argv=None):
    a = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    a.add_argument("resource", type=Path)
    a.add_argument("out", type=Path)
    a.add_argument("--cell", type=float, default=200.0, help="grid cell in metres (default 200)")
    a.add_argument("--drop-unused", action="store_true",
                   help="leave out named models nothing uses after baking (not for scripts that create them)")
    a.add_argument("--most-donors", type=int, default=39, help="warn above this many donors (default 39)")
    args = a.parse_args(argv)
    if not 10.0 <= args.cell <= 2000.0:
        print("--cell must be 10..2000 m", file=sys.stderr)
        return 2
    try:
        results, report = bake(args.resource, args.cell, args.drop_unused)
        write(args.resource, args.out, results)
    except (Refused, OSError, KeyError, ValueError, tomllib.TOMLDecodeError) as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1
    for k, v in report.items():
        print(f"{k}: {v}")
    if report["donors needed"] > args.most_donors:
        hint = " or --drop-unused" if report["named models kept"] else ""
        print(f"warning: {report['donors needed']} donors needed, a server has {args.most_donors}: "
              f"use a bigger --cell{hint}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
