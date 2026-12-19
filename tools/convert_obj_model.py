"""Turn a Wavefront OBJ file into a FasterMP named model (and, if asked, a map entry placing it).

    python tools/convert_obj_model.py chair.obj resources/myres [--name chair] [--scale 0.01]
        [--up y|z] [--keep-origin] [--flip] [--place X,Y,Z [--heading DEG] [--not-solid]]

Writes `models/<name>.model.json` (and `maps/<name>.map.json` with `--place`) into the resource
folder, and `resource.toml` when the folder has none. The server puts the model on a donor prop
and sends it to every player; see docs/modding/own-models.md.

Only the shape comes over: positions, normals and faces. Textures, materials and UVs are
dropped (the prop shows its donor's colours). Polygons become triangles; normals the file
lacks are worked out from the faces (edges sharper than 60 degrees stay sharp). A shape over
what one part can hold is simplified until it fits, and the report says so.
"""
import argparse
import json
import math
import os
import re
import sys
from pathlib import Path

MOST_CORNERS = 65_535
MOST_FACES = 65_535
MOST_REACH = 1000.0
MOST_POS = 100_000.0
MOST_BYTES = 16 * 1024 * 1024
CREASE = math.cos(math.radians(60))
NAME = re.compile(r"^[a-z0-9_]{1,48}$")


class Refused(Exception):
    pass


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def unit(v):
    n = math.sqrt(dot(v, v))
    return (v[0] / n, v[1] / n, v[2] / n) if n > 1e-12 and math.isfinite(n) else None


def triangles_of(poly, pos):
    """A polygon's triangles: a fan when it is convex, else ear clipping on its own plane. None for
    one that can't be cut into triangles inside it (crossing itself, or no area)."""
    if len(poly) == 3:
        return [tuple(poly)]
    pts = [pos[c[0]] for c in poly]
    # Its plane's normal (Newell), then the two axes it shows most on.
    n = [0.0, 0.0, 0.0]
    for i, a in enumerate(pts):
        b = pts[(i + 1) % len(pts)]
        n[0] += (a[1] - b[1]) * (a[2] + b[2])
        n[1] += (a[2] - b[2]) * (a[0] + b[0])
        n[2] += (a[0] - b[0]) * (a[1] + b[1])
    drop = max(range(3), key=lambda a: abs(n[a]))
    if abs(n[drop]) < 1e-12:
        return None
    u, v = (drop + 1) % 3, (drop + 2) % 3  # a right-handed pair around the dropped axis
    flat = [(p[u], p[v]) for p in pts]
    sign = 1.0 if n[drop] > 0 else -1.0
    # Edges that cross or touch (other than neighbours at their shared corner): not one polygon.
    k = len(flat)

    def side(a, b, c):
        t = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        return (t > 1e-12) - (t < -1e-12)

    def on(a, b, c):
        return min(a[0], b[0]) - 1e-12 <= c[0] <= max(a[0], b[0]) + 1e-12 and min(a[1], b[1]) - 1e-12 <= c[1] <= max(a[1], b[1]) + 1e-12

    def meet(a, b, c, d):
        s1, s2, s3, s4 = side(a, b, c), side(a, b, d), side(c, d, a), side(c, d, b)
        if s1 != s2 and s3 != s4 and 0 not in (s1, s2, s3, s4):
            return True
        return any(sd == 0 and on(p, q, r) for sd, p, q, r in ((s1, a, b, c), (s2, a, b, d), (s3, c, d, a), (s4, c, d, b)))

    for i in range(k):
        for j in range(i + 1, k):
            if j == i + 1 or (i == 0 and j == k - 1):
                continue
            if meet(flat[i], flat[(i + 1) % k], flat[j], flat[(j + 1) % k]):
                return None
    turn = lambda a, b, c: sign * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]))
    if all(turn(flat[i], flat[(i + 1) % k], flat[(i + 2) % k]) >= 0 for i in range(k)):
        return [(poly[0], poly[i], poly[i + 1]) for i in range(1, k - 1)]
    def inside(p, a, b, c):
        return turn(a, b, p) >= 0 and turn(b, c, p) >= 0 and turn(c, a, p) >= 0
    left, out = list(range(k)), []
    while len(left) > 3:
        for i in range(len(left)):
            ia, ib, ic = left[i - 1], left[i], left[(i + 1) % len(left)]
            a, b, c = flat[ia], flat[ib], flat[ic]
            if turn(a, b, c) <= 0:
                continue
            if any(inside(flat[j], a, b, c) for j in left if j not in (ia, ib, ic) and flat[j] not in (a, b, c)):
                continue
            out.append((poly[ia], poly[ib], poly[ic]))
            del left[i]
            break
        else:
            # A corner on a straight line between its neighbours makes no ear: it goes, with no area.
            flat_one = [i for i in range(len(left)) if abs(turn(flat[left[i - 1]], flat[left[i]], flat[left[(i + 1) % len(left)]])) <= 1e-12]
            if not flat_one:
                return None
            del left[flat_one[0]]
    out.append(tuple(poly[j] for j in left))
    return out


def read_obj(text, dropped=None):
    """Positions, normals and triangles: each triangle three (position, normal or None) index pairs.
    Polygons that can't be cut into triangles are left out and counted in `dropped`."""
    pos, nrm, tris = [], [], []

    def index(raw, count, what, line):
        i = int(raw)
        i = i - 1 if i > 0 else count + i
        if not 0 <= i < count:
            raise Refused(f"line {line}: face names a missing {what}")
        return i

    for line, raw in enumerate(text.splitlines(), 1):
        parts = raw.split("#", 1)[0].split()
        if not parts:
            continue
        kind, rest = parts[0], parts[1:]
        try:
            if kind == "v":
                pos.append(tuple(float(x) for x in rest[:3]))
                if len(pos[-1]) != 3:
                    raise ValueError
            elif kind == "vn":
                nrm.append(tuple(float(x) for x in rest[:3]))
                if len(nrm[-1]) != 3:
                    raise ValueError
            elif kind == "f":
                corners = []
                for c in rest:
                    f = c.split("/")
                    p = index(f[0], len(pos), "position", line)
                    n = index(f[2], len(nrm), "normal", line) if len(f) > 2 and f[2] else None
                    corners.append((p, n))
                if len(corners) < 3:
                    raise Refused(f"line {line}: a face needs 3 corners")
                cut = triangles_of(corners, pos)
                if cut is None:
                    if dropped is not None:
                        dropped.append(line)
                    continue
                tris.extend(cut)
        except ValueError:
            raise Refused(f"line {line}: can't read {kind!r}") from None
    if any(not all(map(math.isfinite, v)) for v in pos):
        raise Refused("a position isn't a finite number")
    if not tris:
        raise Refused("no faces in the file")
    return pos, nrm, tris


def to_game(v, up, scale):
    x, y, z = (c * scale for c in v)
    return (x, -z, y) if up == "y" else (x, y, z)


def build(pos, nrm, tris, up="y", scale=1.0, keep_origin=False, flip=False):
    """Corners [x, y, z, nx, ny, nz] and faces, in the game's axes and metres."""
    pos = [to_game(p, up, scale) for p in pos]
    nrm = [to_game(n, up, 1.0) for n in nrm]
    if not keep_origin:
        used = sorted({c[0] for t in tris for c in t})
        lo = [min(pos[i][a] for i in used) for a in range(3)]
        hi = [max(pos[i][a] for i in used) for a in range(3)]
        shift = ((lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, lo[2])
        pos = [sub(p, shift) for p in pos]
    # Face normals (area-weighted, as the cross product's length) for normals the file lacks.
    faces, at = [], {}
    for t in tris:
        a, b, c = (pos[k[0]] for k in t)
        n = cross(sub(b, a), sub(c, a))
        # Compute outward normals from the OBJ order, not the game's front face.
        if flip:
            n = tuple(-v for v in n)
        if unit(n) is None:
            continue  # no area
        faces.append((t, n))
        for k in t:
            at.setdefault(k[0], []).append(n)
    if not faces:
        raise Refused("every face has no area")
    corners, seen, out = [], {}, []
    for t, n in faces:
        own = unit(n)
        tri = []
        for p, ni in t:
            given = unit(nrm[ni]) if ni is not None else None
            if given is None:
                s = (0.0, 0.0, 0.0)
                for m in at[p]:
                    if dot(unit(m), own) >= CREASE:
                        s = (s[0] + m[0], s[1] + m[1], s[2] + m[2])
                given = unit(s) or own
            c = tuple(round(v, 5) for v in pos[p]) + tuple(round(v, 5) for v in given)
            if c not in seen:
                seen[c] = len(corners)
                corners.append(c)
            tri.append(seen[c])
        out.append(tri if flip else [tri[0], tri[2], tri[1]])
    return corners, out


def simplify(corners, faces, cell):
    """Snaps corners to a grid of `cell` metres and drops what that flattens."""
    seen, merged, at = {}, [], {}
    for i, c in enumerate(corners):
        key = tuple(round(v / cell) for v in c[:3])
        if key not in seen:
            seen[key] = len(merged)
            merged.append(list(c))
        at[i] = seen[key]
    out = []
    for f in faces:
        g = [at[i] for i in f]
        if len(set(g)) == 3:
            out.append(g)
    return [tuple(c) for c in merged], out


def fit(corners, faces):
    """The shape, simplified until one part holds it: the finest grid that fits, each try from the
    original shape. Also the grid size used (0 if none)."""
    fits = lambda c, f: len(c) <= MOST_CORNERS and len(f) <= MOST_FACES
    if fits(corners, faces):
        return corners, faces, 0.0
    lo = [min(c[a] for c in corners) for a in range(3)]
    hi = [max(c[a] for c in corners) for a in range(3)]
    cell = max(max(hi[a] - lo[a] for a in range(3)) / 2000, 1e-4)
    while True:
        best = simplify(corners, faces, cell)
        if not best[1]:
            raise Refused("too dense to simplify into one part")
        if fits(*best):
            break
        cell *= 1.5
    # Between the last grid too fine and the first that fits: the finest that fits.
    fine = cell / 1.5
    for _ in range(5):
        mid = math.sqrt(fine * cell)
        c, f = simplify(corners, faces, mid)
        if f and fits(c, f):
            best, cell = (c, f), mid
        else:
            fine = mid
    return best[0], best[1], cell


def convert(obj_text, name, up="y", scale=1.0, keep_origin=False, flip=False):
    if not NAME.match(name) or name.startswith("0x"):
        raise Refused("name must be 1-48 of a-z, 0-9 and _, not starting with 0x")
    dropped = []
    pos, nrm, tris = read_obj(obj_text, dropped)
    corners, faces = build(pos, nrm, tris, up, scale, keep_origin, flip)
    corners, faces, cell = fit(corners, faces)
    reach = max(abs(v) for c in corners for v in c[:3])
    if reach > MOST_REACH:
        raise Refused(f"a corner is {reach:.0f} m from the origin (at most 1000 m): check --scale")
    model = {"version": 1, "name": name, "parts": [{"lod": 0, "corners": [list(c) for c in corners], "faces": faces}]}
    text = json.dumps(model, separators=(",", ":"))
    if len(text.encode()) > MOST_BYTES:
        raise Refused("the model file would be over 16 MiB")
    lo = [min(c[a] for c in corners) for a in range(3)]
    hi = [max(c[a] for c in corners) for a in range(3)]
    report = {"name": name, "corners": len(corners), "faces": len(faces), "simplified_to_cell_m": cell,
              "size_m": [round(hi[a] - lo[a], 3) for a in range(3)], "bytes": len(text.encode()),
              "dropped_polygons": len(dropped), "first_dropped_lines": dropped[:5]}
    return text, report


class Unrestored(OSError):
    """A rollback could not put a file back: its copy is kept, named in the message."""


def publish(outputs, replaceable):
    """Writes every file of `outputs` ({path: text}), or undoes what it wrote. Each is staged
    beside its place first (a new `.part` name). A path in `replaceable` that is there is moved
    to a new backup name (`.old-<n>`, never one that is there: a backup from an earlier run is
    left alone) and moved back if any later step fails; every other path is created only if it is
    still not there, so nothing appearing since the caller looked is written over.

    This is a rollback, not one atomic step: a crash part way leaves the backups beside their
    files. A file that can't be put back raises Unrestored naming its backup."""
    def fresh(path, tag):
        for n in range(1000):
            p = path.with_name(f"{path.name}.{tag}" + (f"-{n}" if n else ""))
            try:
                return p, open(p, "x", encoding="utf-8")
            except FileExistsError:
                continue
        raise Refused(f"no free {tag} name beside {path}")

    staged, done = [], []
    try:
        for path, body in outputs.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            tmp, f = fresh(path, "part")
            staged.append((tmp, path))
            with f:
                f.write(body)
        for tmp, path in staged:
            if path in replaceable:
                old = None
                if path.exists():
                    old, f = fresh(path, "old")
                    f.close()
                    try:
                        os.replace(path, old)
                    except OSError:
                        old.unlink(missing_ok=True)
                        raise
                done.append((path, old))
                os.replace(tmp, path)
            else:
                try:
                    f = open(path, "x", encoding="utf-8")
                except FileExistsError:
                    raise Refused(f"{path} appeared while converting: left as it is") from None
                done.append((path, None))
                with f:
                    f.write(outputs[path])
                tmp.unlink()
    except BaseException as e:
        # Back as it was: ours taken out, backups moved back, staging gone.
        lost = []
        for path, old in reversed(done):
            try:
                if old is not None:
                    os.replace(old, path)
                else:
                    path.unlink(missing_ok=True)
            except OSError as why:
                lost.append(f"{path} (its earlier copy is {old})" if old else f"{path} ({why})")
        for tmp, _ in staged:
            tmp.unlink(missing_ok=True)
        if lost:
            raise Unrestored(f"{e}; and these could not be put back: " + "; ".join(lost)) from e
        raise
    for _, old in done:
        if old is not None:
            old.unlink(missing_ok=True)


def name_from(path):
    n = re.sub(r"[^a-z0-9_]+", "_", path.stem.lower()).strip("_")[:48] or "model"
    return "m_" + n[:46] if n.startswith("0x") else n


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("obj", type=Path)
    ap.add_argument("resource", type=Path, help="resource folder to write into")
    ap.add_argument("--name", help="model name (default: from the file name)")
    ap.add_argument("--scale", type=float, default=1.0, help="multiply positions (e.g. 0.01 for centimetres)")
    ap.add_argument("--up", choices=("y", "z"), default="y", help="the file's up axis (OBJ is usually y)")
    ap.add_argument("--keep-origin", action="store_true", help="keep the file's origin (default: bottom centre)")
    ap.add_argument("--flip", action="store_true", help="keep the OBJ face order instead of reversing it (for already-clockwise files)")
    ap.add_argument("--place", help="X,Y,Z: also write a map file placing it there")
    ap.add_argument("--heading", type=float, default=0.0, help="degrees, with --place")
    ap.add_argument("--distance", type=float, default=150.0, help="with --place: metres it shows from (1-1000)")
    ap.add_argument("--replace", action="store_true", help="write over this model's files if they are there")
    ap.add_argument("--not-solid", action="store_true", help="with --place: people walk through it")
    # "--place -10,5,0": a value starting with "-" would read as an option.
    argv = list(sys.argv[1:] if argv is None else argv)
    for i, a in enumerate(argv[:-1]):
        if a in ("--place", "--heading") and argv[i + 1].startswith("-"):
            argv[i:i + 2] = [f"{a}={argv[i + 1]}", ""]
    o = ap.parse_args([a for a in argv if a != ""])
    if not (math.isfinite(o.scale) and o.scale > 0):
        ap.error("--scale must be above 0")
    name = o.name or name_from(o.obj)
    res = o.resource
    outputs = {res / "models" / f"{name}.model.json": None}
    try:
        place = None
        if o.place:
            try:
                place = [float(v) for v in o.place.split(",")]
            except ValueError:
                place = []
            if len(place) != 3 or not all(math.isfinite(v) and abs(v) <= MOST_POS for v in place):
                raise Refused(f"--place needs X,Y,Z, each within +/-{MOST_POS:.0f} m")
            if not (math.isfinite(o.heading) and abs(o.heading) <= 360):
                raise Refused("--heading must be within +/-360 degrees")
            if not 1 <= o.distance <= 1000:
                raise Refused("--distance must be 1-1000")
            outputs[res / "maps" / f"{name}.map.json"] = None
        # Nothing is written over unless asked: a name taken from the file may match others.
        taken = [str(p) for p in outputs if p.exists()]
        if taken and not o.replace:
            raise Refused(f"{', '.join(taken)} is there already: --replace to write over it, or --name")
        text, report = convert(o.obj.read_text(encoding="utf-8", errors="replace"), name, o.up, o.scale,
                               o.keep_origin, o.flip)
    except (Refused, OSError) as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1
    model = res / "models" / f"{name}.model.json"
    outputs[model] = text
    lines = [f'models = ["models/{name}.model.json"]']
    if place:
        entry = {"model": name, "pos": place, "rotation": [0, 0, o.heading], "solid": not o.not_solid, "frozen": True,
                 "distance": o.distance}
        outputs[res / "maps" / f"{name}.map.json"] = json.dumps({"version": 1, "objects": [entry]}, indent=1,
                                                                 allow_nan=False) + "\n"
        lines.append(f'maps = ["maps/{name}.map.json"]')
    toml = res / "resource.toml"
    if not toml.exists():
        outputs[toml] = "\n".join(lines) + "\n"
    try:
        publish(outputs, replaceable=set(outputs) - {toml} if o.replace else set())
    except (Refused, OSError) as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1
    if toml not in outputs:
        print(f"{toml} is there already: add these to its lists:\n  " + "\n  ".join(lines))
    if report["dropped_polygons"]:
        print(f"left out {report['dropped_polygons']} polygon(s) that cross themselves or have no area "
              f"(lines {report['first_dropped_lines']})")
    if report["simplified_to_cell_m"]:
        print(f"simplified on a {report['simplified_to_cell_m']:.4f} m grid to fit one part")
    print(json.dumps(report))
    return 0


if __name__ == "__main__":
    sys.exit(main())
