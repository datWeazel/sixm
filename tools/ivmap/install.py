"""Read the player's own install of the older game: find its executable and a sector's
files under it. Nothing is named here but the file kinds: the executable is the one whose
bytes hold a key that opens the sector's archive (crypto.find_key), the sector is the
shallowest folder under the install holding <sector>.ide, .wpl and .img.

Nothing is written to the install, and nothing read from it is kept beyond the run except
the key's offset in the local cache (see crypto.find_key)."""

from __future__ import annotations

from pathlib import Path

from .crypto import Key, KeyError_, _try, find_key
from .formats import Refused, name_of

MAX_DEPTH = 8
_KNOWN: dict[Path, Key] = {}  # in memory, for this run only
MIN_EXE = 4 << 20  # launchers and tools are smaller than the game


def sector_files(install: Path, sector: str) -> tuple[Path, Path, Path]:
    """<sector>.ide, .wpl and .img from the shallowest folder under `install` holding all three.
    The base game wins over add-ons in deeper folders."""
    root = install.resolve(strict=True)
    sector = name_of(sector)
    if "." in sector or "/" in sector or "\\" in sector:
        raise Refused("the sector must be a basename")
    found = []
    for img in root.rglob("*.img"):
        if img.stem.casefold() != sector.casefold():
            continue
        rel = img.relative_to(root)
        if len(rel.parts) > MAX_DEPTH or img.is_symlink():
            continue
        folder = img.parent
        ide = next((p for p in folder.iterdir() if p.name.casefold() == f"{sector.casefold()}.ide"), None)
        wpl = next((p for p in folder.iterdir() if p.name.casefold() == f"{sector.casefold()}.wpl"), None)
        if ide and wpl:
            found.append((len(rel.parts), str(rel).casefold(), (ide.resolve(strict=True), wpl.resolve(strict=True),
                                                                img.resolve(strict=True))))
    if not found:
        raise Refused("no folder in the install holds that sector's IDE, WPL and IMG")
    return min(found)[2]


def executables(install: Path, exe: Path | None = None) -> list[Path]:
    """Candidates for the game's executable, largest first (or just the one given)."""
    if exe is not None:
        return [exe.resolve(strict=True)]
    root = install.resolve(strict=True)
    exes = []
    for depth in range(3):
        for p in root.glob("/".join(["*"] * depth + ["*.exe"])):
            if p.is_file() and not p.is_symlink() and p.stat().st_size >= MIN_EXE:
                exes.append(p.resolve())
    exes = sorted(set(exes), key=lambda p: -p.stat().st_size)
    if not exes:
        raise Refused("no executable large enough to be the game's in the install")
    return exes


def key_for(install: Path, archive: Path, exe: Path | None = None, *, use_cache: bool = True,
            cache_dir: Path | None = None) -> tuple[Key | None, dict]:
    """The key that opens `archive`, from the player's executable. None when the archive is
    plain. The report names the candidates tried and where the key sat, never the key."""
    with archive.open("rb") as f:
        head = f.read(16)
    if len(head) < 16:
        raise Refused("truncated IMG header")
    if head[:4] == bytes.fromhex("522a4ea9"):
        return None, {"encrypted": False}
    for candidate, known in _KNOWN.items():  # this run already found it
        if _try(known._k, head, False):
            return known, {"encrypted": True, "offset": known.offset, "cached": "this run"}
    tried = 0
    for candidate in executables(install, exe):
        try:
            key, report = find_key(candidate, head, use_cache=use_cache, cache_dir=cache_dir)
        except KeyError_ as e:
            if "Windows' AES" in str(e):
                raise Refused(str(e)) from None
            tried += 1
            continue
        _KNOWN[candidate] = key
        report.update(encrypted=True, executables_tried=tried + 1)
        return key, report
    raise Refused(f"no executable in the install opens this archive ({tried} tried)")
