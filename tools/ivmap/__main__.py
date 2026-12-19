"""Inspect and convert data exported locally from the older engine's city."""
from __future__ import annotations

import argparse
import csv
import json
import math
import sys
import tempfile
from collections import Counter
from pathlib import Path

from .crypto import KeyError_
from .district import Caps
from .formats import (Refused, archive_entries, definitions, euler, name_of, placements, read_bounded,
                      texture_parents)
from .install import key_for, sector_files


def archive_key(args, archive: Path):
    """The key for `archive` from the player's executable (None for a plain archive). Prints
    where it was found and how long it took to stderr: never the key."""
    key, report = key_for(args.install, archive, args.exe, use_cache=not args.no_key_cache)
    if report.get("encrypted") and report.get("cached") != "this run":
        print("key: " + ", ".join(f"{k} {v}" for k, v in sorted(report.items()) if k != "encrypted"),
              file=sys.stderr)
    return key


def sector_paths(root: Path, sector: str, loose=False):
    root = root.resolve(strict=True)
    sector = name_of(sector)
    if "." in sector:
        raise Refused("the sector must be a basename")
    for ext in (("ide", "wpl") if loose else ("ide", "wpl", "img")):
        p = (root / (sector + "." + ext)).resolve()
        if not p.is_relative_to(root) or not p.is_file():
            raise Refused("expected a loose IDE/WPL pair and an IMG in the sector directory")
        yield p


def output_root(path: Path, forbidden: list[Path]) -> Path:
    path = path.absolute()
    if path.exists() or path.is_symlink():
        raise Refused("name a new output directory")
    full = path.resolve()
    if any(full.is_relative_to(p) or p.is_relative_to(full) for p in forbidden):
        raise Refused("output must not overlap the inputs")
    if any((p / ".git").exists() for p in [full, *full.parents]):
        raise Refused("output belongs outside a source checkout")
    return full


def dump(value) -> str:
    return json.dumps(value, allow_nan=False, sort_keys=True, separators=(",", ":")) + chr(10)


def publish(output: Path, files: dict[str, bytes]) -> None:
    # Producer keys are either fixed filenames or validated simple names.
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".ivmap-", dir=output.parent) as raw:
        stage = Path(raw) / "stage"
        stage.mkdir()
        for path, blob in files.items():
            dest = stage / path
            if not dest.resolve().is_relative_to(stage.resolve()) or dest == stage:
                raise Refused("output escaped its staging directory")
            dest.parent.mkdir(parents=True, exist_ok=True)
            with dest.open("xb") as stream:
                stream.write(blob)
        if output.exists() or output.is_symlink():
            raise Refused("output already exists")
        stage.rename(output)


def verified_mesh(root: Path, model: str) -> tuple[dict, dict, int, None] | None:
    path = (root / f"{name_of(model)}.json").resolve()
    if not path.is_relative_to(root) or not path.is_file():
        return None
    value = json.loads(read_bounded(path))
    parts = value.get("parts") if isinstance(value, dict) else None
    if not isinstance(parts, list) or not parts or len(parts) > 16:
        raise Refused("mesh export needs 1â€“16 parts")
    if any(not isinstance(p, dict) or type(p.get("lod", 0)) is not int
           or not 0 <= p.get("lod", 0) <= 4 for p in parts):
        raise Refused("bad mesh part or LOD")
    highest = min(p.get("lod", 0) for p in parts)
    out = []
    faces_total = 0
    for p in parts:
        if p.get("lod", 0) != highest:
            continue
        corners, faces = p.get("corners"), p.get("faces")
        if (not isinstance(corners, list) or not 3 <= len(corners) <= 65535
                or not isinstance(faces, list) or not 1 <= len(faces) <= 65535):
            raise Refused("mesh exceeds part limits")
        for c in corners:
            if not isinstance(c, list) or len(c) != 8 or not all(
                 type(v) in (int, float) and abs(v) <= 10000 for v in c):
                raise Refused("expected eight finite components per corner")
            n = math.sqrt(sum(v*v for v in c[3:6]))
            if n <= 1e-8:
                raise Refused("mesh normal cannot be zero")
        for f in faces:
            if (not isinstance(f, list) or len(f) != 3
                    or any(type(i) is not int or not 0 <= i < len(corners) for i in f)
                    or len(set(f)) != 3):
                raise Refused("mesh needs valid triangle indices")
        clean = [
            c[:3] + [v / math.sqrt(sum(a*a for a in c[3:6])) for v in c[3:6]] + c[6:]
            for c in corners
        ]
        out.append({"lod": 0, "corners": clean, "faces": faces})
        faces_total += len(faces)
    return {"parts": out}, {}, faces_total, None


def pack(root: Path | None, catalog, instances, native=None) -> tuple[dict[str, bytes], dict[str, int]]:
    """Build disjoint resource files from explicit, predecoded local mesh exports."""
    if root is not None:
        root = root.resolve(strict=True)
    parents = {i.lod for i in instances if 0 <= i.lod < len(instances)}
    groups = {}
    counts = Counter()
    for idx, inst in enumerate(instances):
        if idx in parents:
            counts["lod_parents_skipped"] += 1
            continue
        definition = catalog.get(inst.model)
        if definition is None:
            counts["unmapped"] += 1
            continue
        groups.setdefault(inst.model, []).append((definition, inst))
    if len(groups) > 1024:
        raise Refused("too many models for one district")
    files = {}
    manifest = {}
    if native is not None:
        native.scan([g[0][0] for g in groups.values()])
    for model_key, group in groups.items():
        definition = group[0][0]
        mesh = native.mesh(definition) if native is not None else verified_mesh(root, definition.name)
        if mesh is None:
            counts["missing_mesh"] += len(group)
            continue
        model, pictures, faces, bound = mesh
        name = f"iv_{model_key:08x}"
        place = []
        for _, inst in group:
            place.append({"model": name, "pos": inst.pos, "rotation": euler(inst.quaternion),
                          "distance": max(1.0, min(definition.distance or 150, 1000)),
                          "solid": True, "frozen": True})
        model.update({"version": 1, "name": name})
        prefix = name + "/"
        mp, jp = "models/shape.model.json", "maps/objects.map.json"
        resource = dump(model).encode()
        contents = dump({"version": 1, "objects": place}).encode()
        if len(resource) > 16 * 1024 * 1024 or len(contents) > 4 * 1024 * 1024 or len(place) > 32768:
            raise Refused("model or placement group exceeds resource limits")
        files[prefix+mp] = resource
        files[prefix+jp] = contents
        files[prefix+"resource.toml"] = f'models = ["{mp}"]{chr(10)}maps = ["{jp}"]{chr(10)}'.encode()
        for file, (blob, info) in pictures.items():
            path = prefix + "models/" + file
            files[path] = blob
            manifest[path] = info
        if bound:
            files[prefix + "models/shape.collision.json"] = dump(bound).encode()
            counts["bounds"] += 1
        counts.update({"models": 1, "parts": len(model["parts"]), "triangles": faces, "placements": len(place)})
        if counts["models"] > 64 or sum(map(len, files.values())) > 128 * 1024 * 1024:
            raise Refused("district exceeds the phase-one output budget")
    if native is not None:
        for name, bound in native.world_bounds.items():
            files[f"collision/{name}.collision.json"] = dump(bound).encode()
            counts["bounds"] += 1
        counts.update(native.skipped)
    if manifest:
        files["textures.json"] = dump(manifest).encode()
        counts["pictures"] = len(manifest)
    if sum(map(len, files.values())) > 128 * 1024 * 1024:
        raise Refused("district exceeds the output budget")
    return files, dict(counts)


def district(stem, catalog, instances, native, caps, offset=(0.0, 0.0, 0.0)):
    """Every placed model of the sector as named models (one per picture), packed into
    resources within `caps` (district.resources)."""
    from .district import models_for, resources
    parents = {i.lod for i in instances if 0 <= i.lod < len(instances)}
    groups, counts = {}, Counter()
    for idx, inst in enumerate(instances):
        if idx in parents:
            counts["lod parents skipped"] += 1
            continue
        definition = catalog.get(inst.model)
        if definition is None:
            counts["placements without a definition"] += 1
            continue
        groups.setdefault(inst.model, (definition, []))[1].append(inst)
    native.scan([d for d, _ in groups.values()])
    models, pictures = [], {}
    for key in sorted(groups):
        definition, placed = groups[key]
        mesh = native.mesh(definition)
        if mesh is None:
            counts["placements of a model not found or refused"] += len(placed)
            counts["source models not found or refused"] += 1
            continue
        counts["source models"] += 1
        made = models_for(key, definition, mesh, placed, counts, pictures, offset)
        counts["named models"] += len(made)
        models.extend(made)
    files = resources(stem, models, pictures, caps, counts)
    for name, bound in native.world_bounds.items():
        if any(offset):
            bound = dict(bound, vertices=[[v[i] + offset[i] for i in range(3)] for v in bound["vertices"]])
        files[f"collision/{name}.collision.json"] = dump(bound).encode()
        counts["world collision"] += 1
    counts["pictures"] = len(pictures)
    counts.update(native.skipped)
    return files, dict(counts)


def main(argv=None) -> int:
    cli = argparse.ArgumentParser(prog="map-convert", description=__doc__)
    sub = cli.add_subparsers(dest="verb", required=True)
    def install_options(p):
        p.add_argument("--install", type=Path, help="the player's own install: the sector and its key are found in it")
        p.add_argument("--exe", type=Path, help="the game's executable, when the largest one in the install isn't it")
        p.add_argument("--no-key-cache", action="store_true", help="search the executable again; cache nothing")
    for verb in ["inspect", "convert"]:
        p = sub.add_parser(verb)
        p.add_argument("where", nargs="+", metavar="[SECTOR_DIRECTORY] SECTOR",
                       help="the sector's folder and name, or just its name with --install")
        p.add_argument("--loose", type=Path, help="already exported flat native resource folder")
        install_options(p)
        if verb == "convert":
            p.add_argument("--mesh-dir", type=Path, help="predecoded local mesh JSON instead of native resources")
            p.add_argument("--out", required=True, type=Path)
            caps = Caps()
            p.add_argument("--models-per-resource", type=int, default=caps.models)
            p.add_argument("--parts-per-resource", type=int, default=caps.parts)
            p.add_argument("--model-mib-per-resource", type=float, default=caps.model_bytes / (1 << 20))
            p.add_argument("--picture-mib-per-resource", type=float, default=caps.picture_bytes / (1 << 20))
            p.add_argument("--offset", default="0,0,0", metavar="X,Y,Z",
                           help="metres added to every placement and world collision point (move the sector)")
            p.add_argument("--running-resources", type=int, default=caps.running,
                           help="how many resources with models a server runs at once (report only)")
    a = sub.add_parser("list")
    a.add_argument("img", type=Path, help="an archive, or a sector name with --install")
    install_options(a)
    a = sub.add_parser("extract")
    a.add_argument("img", type=Path, help="an archive, or a sector name with --install")
    a.add_argument("name")
    a.add_argument("--out", required=True, type=Path)
    install_options(a)
    a = sub.add_parser("dds", help="convert one local DXT DDS export to PNG")
    a.add_argument("source", type=Path)
    a.add_argument("--out", required=True, type=Path)
    args = cli.parse_args(argv)
    try:
        if args.verb == "dds":
            from .texture import decode, png
            src = args.source.resolve(strict=True)
            out = output_root(args.out, [src.parent])
            width, height, kind, rgba = decode(read_bounded(src, 32 * 1024 * 1024))
            publish(out, {"texture.png": png(width, height, rgba),
                          "textures.json": dump({name_of(src.stem): {"file":"texture.png",
                                    "width":width,"height":height,"format":kind}}).encode()})
            return 0
        img_key = None
        if args.verb in {"list", "extract"}:
            if args.install:
                src = args.img.resolve() if args.img.is_file() else sector_files(args.install, str(args.img))[2]
                img_key = archive_key(args, src)
            else:
                src = args.img.resolve(strict=True)
            with src.open("rb") as f:
                items = archive_entries(f, img_key)
                if args.verb == "list":
                    print(dump([{"name": e.name, "bytes": e.size, "resource_type": e.resource_type} for e in items]), end="")
                else:
                    name = name_of(args.name).casefold()
                    e = next((e for e in items if e.name.casefold() == name), None)
                    if e is None:
                        raise Refused("entry not found")
                    out = output_root(args.out, [src.parent])
                    data = {e.name: e.read(f)}
                    if e.resource_type is not None:
                        data[".ivmap-entry.json"] = dump({"resource_type": e.resource_type,
                                                         "resource_flags": e.resource_flags}).encode()
                    publish(out, data)
            return 0
        from .assets import Assets
        if args.install:
            if len(args.where) != 1 or args.loose:
                raise Refused("with --install give only the sector's name, and no --loose")
            paths = list(sector_files(args.install, args.where[0]))
        else:
            if len(args.where) != 2:
                raise Refused("give the sector's folder and its name, or --install and the name")
            paths = list(sector_paths(Path(args.where[0]), args.where[1], bool(args.loose)))
        ide, wpl = paths[:2]
        img = None if args.loose else paths[2]
        if img is not None and args.install:
            img_key = archive_key(args, img)
        catalog, skipped_ide = definitions(read_bounded(ide))
        sector_definitions = len(catalog)
        shared, ambiguous = {}, set()
        # With --install, the definitions of the whole maps folder (props and shared models
        # are defined outside the sector's own folder); else the sector's folder.
        maps_root = ide.parent.parent if args.install else ide.parent
        siblings = sorted(maps_root.rglob("*.ide") if args.install else ide.parent.glob("*.ide"))
        if len(siblings) > 512:
            raise Refused("too many definition files in the district")
        for source in siblings:
            source = source.resolve(strict=True)
            if source == ide:
                continue
            if not source.is_relative_to(maps_root):
                raise Refused("definition file leaves the district")
            entries, other = definitions(read_bounded(source))
            skipped_ide.update(other)
            if len(shared) + len(entries) > 300_000:
                raise Refused("district definition catalog exceeds its size limit")
            for key, item in entries.items():
                if key in shared and shared[key] != item:
                    ambiguous.add(key)
                else:
                    shared[key] = item
        for key, item in shared.items():
            if key not in ambiguous:
                catalog.setdefault(key, item)
        parents = {}
        for source in siblings:
            parents.update(texture_parents(read_bounded(source.resolve(strict=True))))
        placed, skipped_wpl = placements(read_bounded(wpl))
        result = {"sector_definitions": sector_definitions, "district_definitions": len(catalog),
                  "ambiguous_shared_definitions": len(ambiguous), "placements": len(placed),
                  "resolved": sum(p.model in catalog for p in placed),
                  "other_ide_rows": skipped_ide, "other_wpl_rows": skipped_wpl}
        if args.loose and getattr(args, "mesh_dir", None):
            raise Refused("--loose and --mesh-dir are mutually exclusive")
        src = args.mesh_dir.resolve(strict=True) if getattr(args, "mesh_dir", None) else None
        if args.verb == "inspect":
            if args.loose:
                native = Assets(loose=args.loose)
                result["native_resources"] = Counter(Path(n).suffix for n in native.entries)
            else:
                with img.open("rb") as stream:
                    result["archive_entries"] = len(archive_entries(stream, img_key))
            print(dump(result), end="")
            return 0
        loose = args.loose.resolve(strict=True) if args.loose else None
        out = output_root(args.out, [p for p in (ide.parent, src, loose) if p is not None])
        if src:
            files, counts = pack(src, catalog, placed)
        else:
            extra = []
            if img is not None and args.install:
                # The sector's folder first, then the rest of the maps folder.
                # Then the shared texture archives beside the maps folder (dictionaries only).
                others = (sorted(img.parent.glob("*.img")) + sorted(maps_root.rglob("*.img"))
                          + sorted(maps_root.parent.rglob("*.img")))
                seen = {img}
                for other in others:
                    other = other.resolve()
                    if other not in seen:
                        seen.add(other)
                        extra.append((other, archive_key(args, other)))
            native = Assets(archive=img, loose=loose, key=img_key, extra=extra)
            native.parents = parents
            caps = Caps(models=args.models_per_resource, parts=args.parts_per_resource,
                        model_bytes=int(args.model_mib_per_resource * (1 << 20)),
                        picture_bytes=int(args.picture_mib_per_resource * (1 << 20)),
                        running=args.running_resources)
            try:
                offset = tuple(float(v) for v in args.offset.split(","))
            except ValueError:
                offset = ()
            if len(offset) != 3 or not all(math.isfinite(v) and abs(v) <= 100_000 for v in offset):
                raise Refused("--offset takes three numbers X,Y,Z in metres")
            files, counts = district(ide.stem.lower(), catalog, placed, native, caps, offset)
        files["missing.md"] = ("# Conversion counts\n\n"
            + "\n".join(f"- {k}: {v}" for k,v in sorted(counts.items())) + "\n").encode()
        publish(out, files)
        print(dump(counts), end="")
        return 0
    except (Refused, KeyError_, UnicodeError, ValueError, csv.Error, OSError) as e:
        message = str(e) if isinstance(e, (Refused, KeyError_)) else type(e).__name__
        print("refused: " + message, file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
