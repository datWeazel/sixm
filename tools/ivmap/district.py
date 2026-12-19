"""Pack a converted district as FasterMP resources the server loads today.

A named model holds 1-4 parts (one per detail level) and one picture, and a part at most
65,535 corners and faces (apps/sixm-server/src/resources/models.rs). A source model's
geometries are therefore merged by picture: each picture becomes its own named model (and an
untextured remainder one more), all placed where the source model stands.

Faces go clockwise seen from outside (docs/modding/own-models.md). Each merged part is checked
by its own normals: a face whose corners turn counter-clockwise about its stored normal is a
vote to reverse, and the part is reversed when most of its area votes so. A closed part is
also checked the way the server checks it (signed volume), and one still inside out after that
is counted, never hidden.

Resources fill in order until one of the caps would be passed (see Caps); each has its own map.
"""

from __future__ import annotations

import hashlib
import json
import math
import struct
import zlib
from collections import Counter
from dataclasses import dataclass

from .formats import Refused

MAX_CORNERS = 65_535
MAX_FACES = 65_535
MOST_REACH = 1000.0


@dataclass
class Caps:
    """Per resource. Today's server: 4096 model files and parts (sixm-script content.rs), 20 MiB
    of model text, maps of at most 32,768 entries and 4 MiB, 16 map files. Picture sidecars
    (base64 PNG + UV, one per pictured model) are client files other than maps and models, which
    every game must take: at most 6 MiB (larp-net proto.rs LEGACY_BUNDLE); a whole resource at
    most 24 MiB (MAX_BUNDLE). Defaults leave headroom under each."""
    models: int = 4096
    parts: int = 4096
    model_bytes: int = 16 << 20
    picture_bytes: int = 5 << 20
    bundle_bytes: int = 22 << 20
    map_entries: int = 32_768
    map_bytes: int = 3 << 20
    maps: int = 16
    running: int = 64  # resources with models that run at once


def dump(value) -> bytes:
    return (json.dumps(value, allow_nan=False, sort_keys=True, separators=(",", ":")) + "\n").encode()


# ------------------------------------------------------------------ geometry

def rotation(q) -> list[float]:
    """Map rotation (degrees about x, y, z) for a placement quaternion. The stored quaternion is
    the inverse of the active rotation; map entries turn by Rz . Rx . Ry (tools/bake-map.py,
    measured live)."""
    n = math.sqrt(sum(v * v for v in q))
    if not n or not math.isfinite(n):
        raise Refused("invalid placement quaternion")
    x, y, z, w = -q[0] / n, -q[1] / n, -q[2] / n, q[3] / n
    r01 = 2 * (x * y - z * w)
    r11 = 1 - 2 * (x * x + z * z)
    r20 = 2 * (x * z - y * w)
    r21 = 2 * (y * z + x * w)
    r22 = 1 - 2 * (x * x + y * y)
    r00 = 1 - 2 * (y * y + z * z)
    r10 = 2 * (x * y + z * w)
    a = math.asin(max(-1.0, min(1.0, r21)))
    if abs(r21) < 0.999999:
        b = math.atan2(-r20, r22)
        c = math.atan2(-r01, r11)
    else:  # x at +-90: only z +- y is defined; put it all in z
        b = 0.0
        c = math.atan2(r10, r00)
    out = [math.degrees(v) for v in (a, b, c)]
    return [0.0 if abs(v) < 5e-7 else round(v, 4) for v in out]


def _cross(u, v):
    return (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])


def counter_clockwise_share(corners, faces) -> float:
    """Share of face area whose corners turn counter-clockwise about the corners' own normals
    (seen from where the normals point). 0 is all clockwise."""
    ccw = total = 0.0
    for a, b, c in faces:
        pa, pb, pc = corners[a], corners[b], corners[c]
        n = _cross([pb[i] - pa[i] for i in range(3)], [pc[i] - pa[i] for i in range(3)])
        area = math.sqrt(sum(v * v for v in n))
        if area == 0:
            continue
        normal = [pa[3 + i] + pb[3 + i] + pc[3 + i] for i in range(3)]
        d = sum(n[i] * normal[i] for i in range(3))
        if d == 0:
            continue
        total += area
        if d > 0:
            ccw += area
    return ccw / total if total else 0.0


def closed_signed_volume(corners, faces):
    """The server's check (models.rs closed_signed_volume): the signed volume when every edge
    has one face each way, matched by position; None when the part isn't closed."""
    if not (3 <= len(corners) <= MAX_CORNERS and 4 <= len(faces) <= MAX_FACES):
        return None
    ids, points = [], {}
    for i, p in enumerate(corners):
        ids.append(points.setdefault((p[0], p[1], p[2]), i))
    origin = corners[faces[0][0]]
    edges = {}
    total = absolute = 0.0
    for a, b, c in faces:
        i, j, k = ids[a], ids[b], ids[c]
        for u, v in ((i, j), (j, k), (k, i)):
            if u == v:
                return None
            key, sign = ((u, v), 1) if u < v else ((v, u), -1)
            old = edges.get(key)
            if old is None:
                edges[key] = sign
            elif old != -sign:
                return None
            else:
                edges[key] = 0
        la, lb, lc = ([corners[n][m] - origin[m] for m in range(3)] for n in (a, b, c))
        v = la[0] * (lb[1] * lc[2] - lb[2] * lc[1]) + la[1] * (lb[2] * lc[0] - lb[0] * lc[2]) \
            + la[2] * (lb[0] * lc[1] - lb[1] * lc[0])
        total += v
        absolute += abs(v)
    if any(d != 0 for d in edges.values()):
        return None
    return 0.0 if abs(total) <= absolute * 1e-10 else total / 6


def chunks(corners, faces):
    """Split a merged part so each piece has at most MAX_CORNERS corners and MAX_FACES faces."""
    if len(corners) <= MAX_CORNERS and len(faces) <= MAX_FACES:
        yield corners, faces
        return
    remap, out_c, out_f = {}, [], []
    for face in faces:
        new = [v for v in face if v not in remap]
        if len(out_c) + len(new) > MAX_CORNERS or len(out_f) + 1 > MAX_FACES:
            yield out_c, out_f
            remap, out_c, out_f = {}, [], []
        for v in face:
            if v not in remap:
                remap[v] = len(out_c)
                out_c.append(corners[v])
        out_f.append([remap[v] for v in face])
    if out_f:
        yield out_c, out_f


MAX_UV = 64.0  # sixm-script model_picture.rs


def fit_uv(corners, faces, counts):
    """UVs within +-MAX_UV, as the server requires. A repeating picture looks the same moved by
    whole repeats: the part is moved as one, else each face on its own corners."""
    def span(cs):
        us = [c[k] for c in cs for k in (6, 7)]
        return min(us), max(us)
    lo, hi = span(corners)
    if lo >= -MAX_UV and hi <= MAX_UV:
        return corners, faces
    for axis in (6, 7):
        vals = [c[axis] for c in corners]
        shift = math.floor((min(vals) + max(vals)) / 2)
        corners = [c[:axis] + [c[axis] - shift] + c[axis + 1:] for c in corners]
    lo, hi = span(corners)
    if lo >= -MAX_UV and hi <= MAX_UV:
        counts["parts with pictures moved by whole repeats"] += 1
        return corners, faces
    out_c, out_f = [], []
    for face in faces:
        cs = [list(corners[v]) for v in face]
        for axis in (6, 7):
            shift = math.floor(min(c[axis] for c in cs))
            for c in cs:
                c[axis] -= shift
        if any(abs(c[k]) > MAX_UV for c in cs for k in (6, 7)):
            counts["faces whose picture spans more than the server takes"] += 1
            for c in cs:
                c[6], c[7] = (max(-MAX_UV, min(MAX_UV, c[6])), max(-MAX_UV, min(MAX_UV, c[7])))
        out_f.append([len(out_c), len(out_c) + 1, len(out_c) + 2])
        out_c.extend(cs)
    counts["parts with pictures moved face by face"] += 1
    return out_c, out_f


def tidy(corner, pictured):
    p = [round(v, 4) for v in corner[:3]]
    n = [round(v, 4) for v in corner[3:6]]
    if not pictured:
        return p + n
    return p + n + [round(v, 5) for v in corner[6:8]]


# ------------------------------------------------------------------ pictures

def png_rgba(blob: bytes) -> tuple[int, int, bytearray]:
    """Decode the RGBA, filter-0 PNGs this tool writes (texture.png)."""
    if blob[:8] != bytes.fromhex("89504e470d0a1a0a"):
        raise Refused("not a PNG")
    at, idat, w, h = 8, b"", 0, 0
    while at < len(blob):
        n, kind = struct.unpack_from(">I4s", blob, at)
        data = blob[at + 8:at + 8 + n]
        if kind == b"IHDR":
            w, h, depth, colour = struct.unpack_from(">IIBB", data)
            if (depth, colour) != (8, 6):
                raise Refused("unexpected PNG layout")
        elif kind == b"IDAT":
            idat += data
        at += 12 + n
    raw = zlib.decompress(idat)
    stride = w * 4 + 1
    if len(raw) != stride * h or any(raw[r * stride] for r in range(h)):
        raise Refused("unexpected PNG filtering")
    return w, h, bytearray(b"".join(raw[r * stride + 1:(r + 1) * stride] for r in range(h)))


def fit_picture(blob: bytes) -> tuple[bytes, str | None]:
    """A picture whose sides are powers of two from 16 to 2048 (the server's rule): smaller
    sides are repeated up, larger ones halved by averaging. Returns the PNG and what changed."""
    from .texture import png
    w, h, rgba = png_rgba(blob)
    if not (w & (w - 1) == 0 and h & (h - 1) == 0):
        raise Refused("picture sides are not powers of two")
    if 16 <= w <= 2048 and 16 <= h <= 2048:
        return blob, None
    change = []
    while w > 2048 or h > 2048:
        sx, sy = (2 if w > 2048 else 1), (2 if h > 2048 else 1)
        nw, nh = w // sx, h // sy
        out = bytearray(nw * nh * 4)
        for y in range(nh):
            for x in range(nw):
                for ch in range(4):
                    s = sum(rgba[((y * sy + j) * w + x * sx + i) * 4 + ch] for j in range(sy) for i in range(sx))
                    out[(y * nw + x) * 4 + ch] = s // (sx * sy)
        w, h, rgba = nw, nh, out
        change.append("halved")
    if w < 16 or h < 16:
        nw, nh = max(w, 16), max(h, 16)
        out = bytearray(nw * nh * 4)
        for y in range(nh):
            for x in range(nw):
                src = ((y * h // nh) * w + x * w // nw) * 4
                out[(y * nw + x) * 4:(y * nw + x) * 4 + 4] = rgba[src:src + 4]
        w, h, rgba = nw, nh, out
        change.append("grown to 16")
    return png(w, h, bytes(rgba)), "+".join(dict.fromkeys(change))


# ------------------------------------------------------------------ the pack

@dataclass
class Model:
    name: str
    text: bytes
    picture: str | None  # resource path of its PNG
    picture_bytes: int
    bound: bytes | None
    placements: list


def models_for(key: int, definition, mesh, instances, counts: Counter, pictures: dict,
               offset=(0.0, 0.0, 0.0)) -> list[Model]:
    """The named models for one source model: one per picture, each with every placement."""
    shape, used, _, bound = mesh
    groups: dict[str | None, list] = {}
    for part in shape["parts"]:
        groups.setdefault(part.get("picture"), []).append(part)
    reach = max(1.0, min(definition.distance or 150.0, MOST_REACH))
    turned = [([inst.pos[i] + offset[i] for i in range(3)], rotation(inst.quaternion)) for inst in instances]
    out = []
    for picture in sorted(groups, key=lambda p: (p is None, p or "")):
        corners, faces = [], []
        for part in groups[picture]:
            base = len(corners)
            corners.extend(part["corners"])
            faces.extend([a + base, b + base, c + base] for a, b, c in part["faces"])
        path = None
        size = 0
        if picture is not None:
            blob, _info = used[picture]
            try:
                blob, change = fit_picture(blob)
            except Refused as e:
                counts["picture: " + str(e)] += 1
                picture = None
            else:
                if change:
                    counts[f"pictures {change}"] += 1
                digest = hashlib.sha256(blob).hexdigest()[:20]
                path = f"models/p/{digest}.png"
                pictures.setdefault(path, blob)
                size = len(blob)
        if path is not None:
            corners, faces = fit_uv(corners, faces, counts)
        for corners_i, faces_i in chunks(corners, faces):
            share = counter_clockwise_share(corners_i, faces_i)
            if share > 0.5:
                faces_i = [[a, c, b] for a, b, c in faces_i]
                counts["parts reversed to clockwise"] += 1
            else:
                counts["parts already clockwise"] += 1
            if 0.05 < share < 0.95:
                counts["parts with mixed winding"] += 1
            volume = closed_signed_volume(corners_i, faces_i)
            if volume is not None:
                # A closed part has an outside: the server's own test decides, over the normals.
                counts["closed parts"] += 1
                if volume > 0:
                    faces_i = [[a, c, b] for a, b, c in faces_i]
                    counts["closed parts turned by their volume (normals disagreed)"] += 1
            name = f"iv_{key:08x}" + (f"_{len(out)}" if len(groups) > 1 or out else "")
            part = {"lod": 0, "corners": [tidy(c, path is not None) for c in corners_i], "faces": faces_i}
            if path:
                part["picture"] = path
            text = dump({"version": 1, "name": name, "parts": [part]})
            place = [{"model": name, "pos": [round(v, 4) for v in pos], "rotation": rot, "distance": reach,
                      "solid": True, "frozen": True} for pos, rot in turned]
            if any(abs(v) > 100_000 for pos, _ in turned for v in pos):
                raise Refused("a placement lies past the map's +-100000 m")
            out.append(Model(name, text, path, size, None, place))
            counts["corners"] += len(corners_i)
            counts["triangles"] += len(faces_i)
    if out and bound:
        out[0].bound = dump(bound)
        counts["model collision"] += 1
    return out


def resources(stem: str, models: list[Model], pictures: dict, caps: Caps, counts: Counter) -> dict[str, bytes]:
    """Files of the resources <stem>_1, <stem>_2, ... filled in order within the caps."""
    files: dict[str, bytes] = {}
    current: list[Model] = []
    n = 0

    def sidecar(m: Model) -> int:  # what the server charges a pictured model: base64 PNG + UV
        return 0 if m.picture is None else (m.picture_bytes * 4 + 2) // 3 + len(m.text) // 2

    def flush():
        nonlocal current, n
        if not current:
            return
        n += 1
        root = f"{stem}_{n}/"
        model_paths, map_paths = [], []
        maps, entries, size = [], [], 0
        for m in current:
            p = f"models/{m.name}.model.json"
            files[root + p] = m.text
            model_paths.append(p)
            if m.picture and root + m.picture not in files:
                files[root + m.picture] = pictures[m.picture]
            if m.bound:
                files[root + f"collision/{m.name}.collision.json"] = m.bound
            for e in m.placements:
                row = len(dump(e))
                if len(entries) >= caps.map_entries or size + row > caps.map_bytes:
                    maps.append(entries)
                    entries, size = [], 0
                entries.append(e)
                size += row
        if entries:
            maps.append(entries)
        if len(maps) > caps.maps:
            raise Refused("one resource's placements need more map files than a resource takes")
        for i, rows in enumerate(maps):
            p = f"maps/objects_{i + 1}.map.json"
            files[root + p] = dump({"version": 1, "objects": rows})
            map_paths.append(p)
        files[root + "resource.toml"] = ("models = [" + ", ".join(json.dumps(p) for p in model_paths) + "]\n"
                                         + "maps = [" + ", ".join(json.dumps(p) for p in map_paths) + "]\n").encode()
        counts["placements"] += sum(len(r) for r in maps)
        current = []

    used = Counter()
    for m in models:
        need = Counter(models=1, parts=1, model_bytes=len(m.text), picture_bytes=sidecar(m),
                       bundle_bytes=len(m.text) + sidecar(m))
        if any(need[k] > getattr(caps, k) for k in ("model_bytes", "picture_bytes", "bundle_bytes")):
            counts["models over one resource's budget"] += 1
            continue
        if any(used[k] + need[k] > getattr(caps, k) for k in need):
            flush()
            used = Counter()
        current.append(m)
        used.update(need)
    flush()
    counts["resources"] = n
    if n > caps.running:
        counts["resources past what runs at once"] = n - caps.running
    return files
