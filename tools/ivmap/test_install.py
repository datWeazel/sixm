"""Reading an install: every input is built here (a random key buried in a synthetic
executable, an archive encrypted with it); nothing comes from an installation."""
import base64
import contextlib
import io
import json
import math
import os
import pickle
import random
import struct
import tempfile
import unittest
from pathlib import Path

from tools.ivmap import crypto, district
from tools.ivmap import formats as f
from tools.ivmap import install
from tools.ivmap.__main__ import main
from tools.ivmap.test_ivmap import WPL, img


def encrypted_img(key: bytes, name=b"sector.wpl", data=WPL) -> bytes:
    """A plain IMG3 whose first 16 header bytes and whole directory blocks are encrypted,
    the way the engine stores them."""
    plain = bytearray(img(name, data))
    table = struct.unpack_from("<I", plain, 12)[0]
    cipher = crypto._PyCipher(key)
    plain[:16] = cipher.encrypt(bytes(plain[:16]))
    whole = table - table % 16
    plain[20:20 + whole] = cipher.encrypt(bytes(plain[20:20 + whole]))
    return bytes(plain)


def executable(key: bytes, seed=7, size=6000) -> tuple[bytes, int]:
    """Filler of low and high entropy, with the key at a 4-byte step somewhere inside."""
    rng = random.Random(seed)
    blob = bytearray()
    while len(blob) < size:
        blob += bytes(rng.randrange(256) for _ in range(64)) if rng.random() < 0.5 else bytes(64)
    at = 4 * rng.randrange(len(blob) // 8, len(blob) // 4 - 8)
    blob[at:at + 32] = key
    return bytes(blob), at


def secret_forms(key: bytes) -> list[bytes]:
    return [key, key.hex().encode(), key.hex().upper().encode(), base64.b64encode(key),
            repr(key).encode(), ",".join(map(str, key)).encode()]


class Crypto(unittest.TestCase):
    def test_python_aes_matches_the_standard_and_windows(self):
        k = bytes(range(32))
        self.assertEqual(crypto._PyCipher(k)._block(bytes.fromhex("8ea2b7ca516745bfeafc49904b496089")).hex(),
                         "00112233445566778899aabbccddeeff")
        key = crypto.Key(os.urandom(32), 0)
        data = os.urandom(70)
        slow = crypto.decrypt(key, data, force_python=True)
        self.assertEqual(slow[64:], data[64:])  # a last partial block stays as stored
        if crypto.backend() == "bcrypt":
            self.assertEqual(crypto.decrypt(key, data), slow)

    def test_the_key_never_shows(self):
        raw = os.urandom(32)
        key = crypto.Key(raw, 0x40)
        for text in (repr(key), str(key), f"{key}", f"{key!r}"):
            self.assertNotIn(raw.hex(), text)
            self.assertIn("0x40", text)
        with self.assertRaises(TypeError):
            pickle.dumps(key)

    def test_the_scan_finds_a_buried_key_and_reads_the_table(self):
        key = os.urandom(32)
        blob, at = executable(key)
        archive = encrypted_img(key)
        for force in (True, False):
            found, tried = crypto.search(blob, archive[:16], force_python=force)
            self.assertIsNotNone(found)
            self.assertEqual(found.offset, at)
            self.assertGreater(tried, 1)
            stream = io.BytesIO(archive)
            [entry] = f.archive_entries(stream, found)
            self.assertEqual(entry.name, "sector.wpl")
            self.assertEqual(entry.read(stream), WPL)  # entry data is stored plain
        with self.assertRaisesRegex(f.Refused, "encrypted"):
            f.archive_entries(io.BytesIO(archive))
        wrong, _ = crypto.search(executable(os.urandom(32), seed=9)[0], archive[:16], force_python=True)
        self.assertIsNone(wrong)

    def test_the_cache_holds_only_the_offset_and_is_checked_again(self):
        key = os.urandom(32)
        blob, at = executable(key)
        with tempfile.TemporaryDirectory() as d:
            exe = Path(d) / "game.exe"
            exe.write_bytes(blob)
            head = encrypted_img(key)[:16]
            cache = Path(d) / "cache"
            k1, r1 = crypto.find_key(exe, head, cache_dir=cache, force_python=True)
            self.assertFalse(r1["cached"])
            stored = (cache / "key-offset.json").read_bytes()
            self.assertEqual(json.loads(stored)["offset"], at)
            for form in secret_forms(key):
                self.assertNotIn(form, stored)
            k2, r2 = crypto.find_key(exe, head, cache_dir=cache, force_python=True)
            self.assertTrue(r2["cached"])
            self.assertEqual(k2.offset, k1.offset)
            # A cached offset that no longer opens the archive is searched again, not trusted.
            other = os.urandom(32)
            blob2, at2 = executable(other, seed=3)
            exe.write_bytes(blob2)
            os.utime(exe, (1, 1))
            k3, r3 = crypto.find_key(exe, encrypted_img(other)[:16], cache_dir=cache, force_python=True)
            self.assertEqual((k3.offset, r3["cached"]), (at2, False))


class Install(unittest.TestCase):
    def test_list_and_convert_from_an_install_never_print_the_key(self):
        key = os.urandom(32)
        blob, _ = executable(key)
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "install"
            maps = root / "pc" / "data" / "maps" / "town"
            maps.mkdir(parents=True)
            (root / "game.exe").write_bytes(blob)
            (maps / "sector.img").write_bytes(encrypted_img(key))
            (maps / "sector.ide").write_bytes(b"objs\nshape, paint, 150, 0\nend\n")
            (maps / "sector.wpl").write_bytes(WPL)
            deeper = root / "addon" / "pc" / "data" / "maps" / "town"
            deeper.mkdir(parents=True)
            for p in maps.iterdir():
                (deeper / p.name).write_bytes(b"not used")
            self.assertEqual(install.sector_files(root, "SECTOR")[2], (maps / "sector.img").resolve())
            out, err = io.StringIO(), io.StringIO()
            install._KNOWN.clear()
            old = os.environ.get("LOCALAPPDATA")
            os.environ["LOCALAPPDATA"] = str(Path(d) / "cache")
            try:
                with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    self.assertEqual(main(["list", "--install", str(root), "--exe", str(root / "game.exe"),
                                           "sector"]), 0)
                    self.assertEqual(main(["inspect", "--install", str(root), "--exe", str(root / "game.exe"),
                                           "sector"]), 0)
                    dest = Path(d) / "out"
                    self.assertEqual(main(["convert", "--install", str(root), "--exe", str(root / "game.exe"),
                                           "sector", "--out", str(dest)]), 0)
            finally:
                install._KNOWN.clear()
                if old is None:
                    del os.environ["LOCALAPPDATA"]
                else:
                    os.environ["LOCALAPPDATA"] = old
            self.assertEqual(json.loads(out.getvalue().splitlines()[0])[0]["name"], "sector.wpl")
            written = b"".join(p.read_bytes() for p in Path(d).rglob("*") if p.is_file()
                               and root not in p.parents)
            text = (out.getvalue() + err.getvalue()).encode() + written
            for form in secret_forms(key):
                self.assertNotIn(form, text)
            self.assertIn(b"missing.md", b"".join(p.name.encode() for p in dest.iterdir()))


def cube(outward_ccw=True):
    """A closed unit cube with outward normals; faces counter-clockwise seen from outside
    (the wrong way for the game) unless asked otherwise."""
    corners, faces = [], []
    for axis in range(3):
        for side in (0, 1):
            n = [0.0, 0.0, 0.0]
            n[axis] = 1.0 if side else -1.0
            u, v = (axis + 1) % 3, (axis + 2) % 3
            quad = []
            for a, b in ((0, 0), (1, 0), (1, 1), (0, 1)):
                p = [0.0, 0.0, 0.0]
                p[axis], p[u], p[v] = side, a, b
                quad.append(len(corners))
                corners.append(p + n + [a, b])
            ccw = [[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]]
            if not side:
                ccw = [[x, z, y] for x, y, z in ccw]
            faces += ccw if outward_ccw else [[x, z, y] for x, y, z in ccw]
    return corners, faces


class Packing(unittest.TestCase):
    def test_rotation_matches_the_maps_order(self):
        rng = random.Random(1)
        for _ in range(50):
            q = [rng.uniform(-1, 1) for _ in range(4)]
            n = math.sqrt(sum(v * v for v in q))
            x, y, z, w = (-q[0] / n, -q[1] / n, -q[2] / n, q[3] / n)
            want = [[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                    [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                    [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]]
            rx, ry, rz = (math.radians(a) for a in district.rotation(q))
            cx, sx, cy, sy, cz, sz = math.cos(rx), math.sin(rx), math.cos(ry), math.sin(ry), math.cos(rz), math.sin(rz)
            got = [[cz * cy - sz * sx * sy, -sz * cx, cz * sy + sz * sx * cy],
                   [sz * cy + cz * sx * sy, cz * cx, sz * sy - cz * sx * cy],
                   [-cx * sy, sx, cx * cy]]
            for i in range(3):
                for j in range(3):
                    self.assertAlmostEqual(got[i][j], want[i][j], places=3)

    def test_faces_come_out_clockwise_from_outside(self):
        corners, faces = cube(outward_ccw=True)
        self.assertGreater(district.closed_signed_volume(corners, faces), 0)  # the server would warn
        self.assertEqual(district.counter_clockwise_share(corners, faces), 1.0)
        d = type("D", (), {"distance": 100.0})()
        inst = type("I", (), {"pos": (1, 2, 3), "quaternion": (0, 0, 0, 1)})()
        counts, pictures = district.Counter(), {}
        [m] = district.models_for(7, d, ({"parts": [{"corners": corners, "faces": faces}]}, {}, 12, None),
                                  [inst], counts, pictures)
        part = json.loads(m.text)["parts"][0]
        self.assertLess(district.closed_signed_volume(part["corners"], part["faces"]), 0)
        self.assertEqual(len(part["corners"][0]), 6)  # no picture: no UV
        self.assertEqual(counts["parts reversed to clockwise"], 1)
        [moved] = district.models_for(7, d, ({"parts": [{"corners": corners, "faces": faces}]}, {}, 12, None),
                                      [inst], district.Counter(), {}, (100, -50, 2))
        self.assertEqual(moved.placements[0]["pos"], [101, -48, 5])
        # Already clockwise: left alone.
        corners, faces = cube(outward_ccw=False)
        counts = district.Counter()
        [m] = district.models_for(7, d, ({"parts": [{"corners": corners, "faces": faces}]}, {}, 12, None),
                                  [inst], counts, pictures)
        self.assertEqual(json.loads(m.text)["parts"][0]["faces"], faces)
        self.assertEqual(counts["parts already clockwise"], 1)

    def test_one_named_model_per_picture_and_small_pictures_grow(self):
        from tools.ivmap.texture import png
        corners, faces = cube()
        tiny = png(4, 4, bytes([255, 0, 0, 255]) * 16)
        mesh = ({"parts": [{"corners": corners, "faces": faces[:6], "picture": "a.png"},
                           {"corners": corners, "faces": faces[6:], "picture": "b.png"},
                           {"corners": corners, "faces": faces[:2]}]},
                {"a.png": (tiny, {}), "b.png": (png(16, 16, bytes(1024)), {})}, 12, {"version": 1})
        d = type("D", (), {"distance": 0.0})()
        inst = type("I", (), {"pos": (0, 0, 0), "quaternion": (0, 0, 0, 1)})()
        counts, pictures = district.Counter(), {}
        made = district.models_for(0x1234, d, mesh, [inst, inst], counts, pictures)
        self.assertEqual([m.name for m in made], ["iv_00001234_0", "iv_00001234_1", "iv_00001234_2"])
        self.assertEqual(len(pictures), 2)
        self.assertEqual(district.png_rgba(pictures[made[0].picture])[:2], (16, 16))
        self.assertEqual(counts["pictures grown to 16"], 1)
        self.assertIsNotNone(made[0].bound)
        self.assertEqual(made[0].placements[0]["distance"], 150.0)  # 0 means the default
        self.assertEqual(len(made[0].placements), 2)
        for m in made:
            model = json.loads(m.text)
            self.assertEqual(len(model["parts"]), 1)
            self.assertEqual(len(model["parts"][0]["corners"][0]), 8 if m.picture else 6)

    def test_pictures_beyond_the_uv_range_move_by_whole_repeats(self):
        counts = district.Counter()
        corners = [[0, 0, 0, 0, 0, 1, 100.25, 0], [1, 0, 0, 0, 0, 1, 101.5, 0], [0, 1, 0, 0, 0, 1, 100.0, 1]]
        moved, faces = district.fit_uv(corners, [[0, 1, 2]], counts)
        self.assertEqual([c[6] - corners[i][6] for i, c in enumerate(moved)], [-100] * 3)
        self.assertEqual(counts["parts with pictures moved by whole repeats"], 1)
        far = corners + [[0, 0, 1, 0, 0, 1, -90.5, 0], [1, 0, 1, 0, 0, 1, -90.0, 0], [0, 1, 1, 0, 0, 1, -89.0, 1]]
        moved, faces = district.fit_uv(far, [[0, 1, 2], [3, 4, 5]], counts)
        self.assertTrue(all(abs(c[k]) <= 64 for c in moved for k in (6, 7)))
        self.assertEqual([moved[i][6] % 1 for i in range(6)], [c[6] % 1 for c in far])
        self.assertEqual(counts["parts with pictures moved face by face"], 1)

    def test_big_parts_split_under_the_corner_limit(self):
        corners = [[i, 0, 0, 0, 0, 1, 0, 0] for i in range(70_000)]
        faces = [[i, i + 1, i + 2] for i in range(0, 69_997, 3)]
        pieces = list(district.chunks(corners, faces))
        self.assertGreater(len(pieces), 1)
        self.assertTrue(all(len(c) <= district.MAX_CORNERS and len(fs) <= district.MAX_FACES for c, fs in pieces))
        self.assertEqual(sum(len(fs) for _, fs in pieces), len(faces))

    def test_resources_split_by_the_caps(self):
        models = [district.Model(f"iv_{i}", b"{}" * 10, None, 0, None,
                                 [{"model": f"iv_{i}", "pos": [0, 0, 0], "rotation": [0, 0, 0], "distance": 5,
                                   "solid": True, "frozen": True}]) for i in range(5)]
        counts = district.Counter()
        files = district.resources("town", models, {}, district.Caps(models=2, running=2), counts)
        self.assertEqual(counts["resources"], 3)
        self.assertEqual(counts["resources past what runs at once"], 1)
        self.assertEqual(counts["placements"], 5)
        import tomllib
        manifest = tomllib.loads(files["town_3/resource.toml"].decode())
        self.assertEqual(manifest["models"], ["models/iv_4.model.json"])
        self.assertEqual(manifest["maps"], ["maps/objects_1.map.json"])


if __name__ == "__main__":
    unittest.main()
