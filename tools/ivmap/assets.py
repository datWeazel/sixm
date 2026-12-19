"""Find native assets in explicitly supplied plain sources."""
from __future__ import annotations

from collections import Counter
from pathlib import Path
import struct

from .formats import Refused, archive_entries, engine_hash, name_of, read_bounded
from .native import MAX_BYTES, ROOT, Resource, collision, drawable, texture_dictionary

EXTS = {".wdr", ".wdd", ".wft", ".wtd", ".wbn", ".wbd"}
MAX_FILES = 8192  # loose exports
MAX_ARCHIVE_FILES = 65_536  # a whole install's map archives
MAX_CACHED_VERTICES = 4_000_000
MAX_CACHED_TRIANGLES = 4_000_000
MAX_DECODED_TEXTURES = 1 << 30


class Assets:
    def __init__(self, archive=None, loose=None, key=None, extra=()):
        """`archive` (with its `key` when encrypted) is read first; each of `extra`, a list of
        (archive, key), only adds entries the earlier ones lack (shared texture dictionaries)."""
        self.entries = {}
        self.skipped = Counter()
        self.textures = {}
        self.decoded_bytes = 0
        self.bounds = {}
        self.models = {}
        self.world_bounds = {}
        self.vertices = self.triangles = 0
        self.parents = {}  # texture dictionary -> its parent (txdp rows)
        self.shared = set()  # entries from `extra` archives: never read as this sector's world collision
        self.limit = MAX_FILES if loose is not None else MAX_ARCHIVE_FILES
        if loose is not None:
            root = loose.resolve(strict=True)
            from itertools import islice
            files = sorted(islice(root.iterdir(), MAX_FILES+1))
            if len(files) > MAX_FILES:
                raise Refused("too many loose files")
            for item in files:
                if item.suffix.casefold() not in EXTS:
                    continue
                path = item.resolve(strict=True)
                if not path.is_relative_to(root) or item.is_symlink() or not path.is_file():
                    raise Refused("loose resource is not a file inside its export folder")
                self._entry(item.name, lambda p=path: read_bounded(p, MAX_BYTES))
        elif archive is not None:
            self._archive(archive, key, first=True)
            for other, other_key in extra:
                self._archive(other, other_key, first=False)

    def _archive(self, archive, key, first):
        with archive.open("rb") as f:
            for entry in archive_entries(f, key):
                if Path(entry.name).suffix.casefold() not in EXTS:
                    continue
                if not first and name_of(entry.name).casefold() in self.entries:
                    self.skipped["shared: name already in an earlier archive"] += 1
                    continue
                if not first and Path(entry.name).suffix.casefold() in (".wbn", ".wdd"):
                    continue
                def reader(e=entry):
                    with archive.open("rb") as s:
                        raw = e.read(s)
                    # Bare plain zlib resources use the metadata in IMG3.
                    if (not raw.startswith(b"RSC\x05")
                            and e.resource_type is not None and e.resource_flags is not None
                            and raw[:1] in (b"x", b"h", b"X", b"H", b"8", b"(", b"\x18", b"\x08")):
                        raw = b"RSC\x05" + struct.pack("<II", e.resource_type, e.resource_flags) + raw
                    return raw
                self._entry(entry.name, reader)
                if not first:
                    self.shared.add(name_of(entry.name).casefold())

    def _entry(self, name, read):
        key = name_of(name).casefold()
        if key in self.entries or len(self.entries) >= self.limit:
            raise Refused("duplicate or excess native files")
        self.entries[key] = read

    def _keep_texture(self, group, name, blob, info):
        table = self.textures.setdefault(group, {})
        old = table.get(name)
        if old and old[0] == blob:
            return
        if old:
            raise Refused("conflicting diffuse texture")
        # Also charge decoded size: a highly compressible image is not free.
        charge = len(blob) + info["width"] * info["height"] * 4
        if self.decoded_bytes + charge > MAX_DECODED_TEXTURES:
            raise Refused("district native texture budget")
        self.decoded_bytes += charge
        table[name] = blob, info

    def _charge_mesh(self, vertices, triangles):
        if self.vertices + vertices > MAX_CACHED_VERTICES or self.triangles + triangles > MAX_CACHED_TRIANGLES:
            raise Refused("district native geometry budget")
        self.vertices += vertices
        self.triangles += triangles

    def _read(self, name, read):
        ext = name.rsplit(".", 1)[1]
        try:
            r = Resource(read())
        except (Refused, OSError) as e:
            self.skipped[ext + ": " + (str(e) if isinstance(e, Refused) else "cannot read resource")] += 1
            return None
        return r

    def scan(self, definitions):
        """Only decode drawables named by placements, but count malformed inputs."""
        picked = {engine_hash(d.name): d for d in definitions}
        wanted_dict = set()
        for d in definitions:
            wanted_dict.update(self.chain(d.texture))
        model_names = {d.name.casefold() for d in definitions}
        for name, read in sorted(self.entries.items()):
            stem, ext = name.rsplit(".", 1)
            if ext in ("wdr", "wft") and stem not in model_names:
                continue
            if ext == "wtd" and stem not in wanted_dict and stem not in model_names:
                continue
            r = self._read(name, read)
            if r is None:
                continue
            try:
                if ext == "wtd":
                    for _, (tx, blob, info) in texture_dictionary(r, ROOT, self.skipped):
                        self._keep_texture(stem, tx, blob, info)
                elif ext in ("wdr", "wft", "wdd"):
                    if ext == "wdd":
                        pairs = r.dictionary(ROOT)
                    else:
                        pairs = ((engine_hash(stem), ROOT if ext == "wdr" else r.u32(ROOT + 0xB4)),)
                    for key, ptr in pairs:
                        if key not in picked:
                            continue
                        try:
                            if key in self.models:
                                raise Refused("duplicate model key")
                            parts, embedded = drawable(r, ptr, self.skipped)
                            for tx, (blob, info) in embedded.items():
                                self._keep_texture(f"model:{key:08x}", tx, blob, info)
                            self._charge_mesh(sum(len(p["corners"]) for p in parts),
                                              sum(len(p["faces"]) for p in parts))
                            self.models[key] = parts
                        except Refused as e:
                            self.skipped["model: " + str(e)] += 1
                elif ext == "wbd":
                    for key, ptr in r.dictionary(ROOT):
                        if key not in picked:
                            continue
                        try:
                            if key in self.bounds:
                                raise Refused("duplicate bound key")
                            b = collision(r, ptr, self.skipped)
                            self._charge_mesh(len(b["vertices"]), len(b["triangles"]))
                            self.bounds[key] = b
                        except Refused as e:
                            self.skipped["bound: " + str(e)] += 1
                elif ext == "wbn":
                    # WBN root wraps one bound, commonly in sector/world space.
                    b = collision(r, r.u32(ROOT + 8), self.skipped)
                    self._charge_mesh(len(b["vertices"]), len(b["triangles"]))
                    self.world_bounds[stem] = b
            except Refused as e:
                self.skipped[ext + ": " + str(e)] += 1

    def chain(self, dictionary):
        """A texture dictionary and its parents, nearest first."""
        out, name = [], dictionary.casefold()
        while name and name not in out and len(out) < 16:
            out.append(name)
            name = self.parents.get(name)
        return out

    def mesh(self, definition):
        key = engine_hash(definition.name)
        if key not in self.models:
            return None
        parts, used = [], {}
        local = self.textures.get(f"model:{key:08x}", {})
        external = {}
        for name in reversed(self.chain(definition.texture)):  # nearer dictionaries win
            external.update(self.textures.get(name, {}))
        same_name = self.textures.get(definition.name.casefold(), {})
        for raw in self.models[key]:
            part = dict(raw)
            texture_name = part.pop("texture", None)
            if texture_name:
                image = local.get(texture_name) or external.get(texture_name) or same_name.get(texture_name)
                if image:
                    name = texture_name + ".png"
                    part["picture"] = name
                    used[name] = image
                else:
                    self.skipped["texture: diffuse image missing"] += 1
            parts.append(part)
        return {"parts": parts}, used, sum(len(p["faces"]) for p in parts), self.bounds.get(key)
