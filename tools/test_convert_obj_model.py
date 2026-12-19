import json
import os
import runpy
import tempfile
import unittest
from pathlib import Path

tool = runpy.run_path(str(Path(__file__).with_name("convert_obj_model.py")))
convert, main, Refused = tool["convert"], tool["main"], tool["Refused"]

# A 2 x 1 x 0.5 box, y up, quads, no normals, origin off to one side.
BOX = """o box
v 1 0 0
v 3 0 0
v 3 0.5 0
v 1 0.5 0
v 1 0 -1
v 3 0 -1
v 3 0.5 -1
v 1 0.5 -1
f 1 2 3 4
f 6 5 8 7
f 5 1 4 8
f 2 6 7 3
f 4 3 7 8
f 5 6 2 1
"""


def load(text):
    return json.loads(text)["parts"][0]


class Convert(unittest.TestCase):
    def test_box_axes_origin_and_sharp_normals(self):
        text, report = convert(BOX, "box")
        part = load(text)
        # Six sides of 4 corners each (sharp edges keep their own normals), 2 triangles each.
        self.assertEqual((report["corners"], report["faces"]), (24, 12))
        self.assertEqual(report["size_m"], [2.0, 1.0, 0.5])
        xs, ys, zs = ([c[a] for c in part["corners"]] for a in range(3))
        # Bottom centre at the origin; y up became z up.
        self.assertEqual((min(xs), max(xs), min(ys), max(ys), min(zs), max(zs)), (-1, 1, -0.5, 0.5, 0, 0.5))
        for c in part["corners"]:
            self.assertAlmostEqual(sum(v * v for v in c[3:]), 1, places=4)
            self.assertEqual(sorted(abs(v) for v in c[3:]), [0, 0, 1])
        # Generated normals still point out after emitting clockwise faces.
        for f in part["faces"]:
            a = part["corners"][f[0]]
            centre = [0, 0, 0.25]
            self.assertGreater(sum((a[k] - centre[k]) * a[3 + k] for k in range(3)), 0)

    def test_given_normals_negative_indices_and_flip(self):
        tri = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 2\nvt 0 0\nf -3/1/1 -2/1/1 -1/1/1\n"
        part = load(convert(tri, "t", up="z", keep_origin=True)[0])
        self.assertEqual(part["corners"][0], [0, 0, 0, 0, 0, 1])
        flipped = load(convert(tri, "t", up="z", keep_origin=True, flip=True)[0])
        self.assertEqual(flipped["faces"], [[0, 1, 2]])
        self.assertEqual(part["corners"][1][:3], [1, 0, 0])
        self.assertEqual(part["faces"], [[0, 2, 1]])
        self.assertEqual(flipped["corners"][1][:3], [1, 0, 0])

    def test_obj_unit_cube_exports_clockwise_by_default(self):
        vertices = [(0,0,0), (1,0,0), (1,1,0), (0,1,0),
                    (0,0,-1), (1,0,-1), (1,1,-1), (0,1,-1)]
        obj = "\n".join(f"v {x} {y} {z}" for x, y, z in vertices) + "\n"
        obj += "\n".join(line for line in BOX.splitlines() if line.startswith("f "))

        def volume(part):
            total = 0
            for face in part["faces"]:
                a, b, c = (part["corners"][i][:3] for i in face)
                total += tool["dot"](a, tool["cross"](b, c))
            return total / 6

        for up in ("y", "z"):
            self.assertAlmostEqual(volume(load(convert(obj, "cube", up=up)[0])), -1)
            self.assertAlmostEqual(volume(load(convert(obj, "cube", up=up, flip=True)[0])), 1)

    def test_smooth_normals_on_a_shallow_fold(self):
        fold = "v 0 0 0\nv 1 0 0.1\nv 0 1 0\nv -1 0 0.1\nf 1 2 3\nf 1 3 4\n"
        part = load(convert(fold, "f", up="z", keep_origin=True)[0])
        # The shared corners take one averaged normal: 4 corners, not 6.
        self.assertEqual(len(part["corners"]), 4)

    def test_scale_and_reach(self):
        self.assertEqual(convert(BOX, "box", scale=0.01)[1]["size_m"], [0.02, 0.01, 0.005])
        with self.assertRaisesRegex(Refused, "1000 m"):
            convert(BOX, "box", scale=2000)

    def test_dense_shape_is_simplified_to_fit(self):
        rows = 260
        lines = [f"v {i} {j * 0.01} {((i * 7 + j * 3) % 5) * 0.001}" for j in range(rows) for i in range(rows)]
        lines += [f"f {j * rows + i + 1} {j * rows + i + 2} {(j + 1) * rows + i + 2} {(j + 1) * rows + i + 1}"
                  for j in range(rows - 1) for i in range(rows - 1)]
        text, report = convert("\n".join(lines), "grid", up="z")
        self.assertGreater(report["simplified_to_cell_m"], 0)
        part = load(text)
        self.assertLessEqual(len(part["faces"]), 65_535)
        self.assertLessEqual(len(part["corners"]), 65_535)

    def test_concave_and_crossing_polygons(self):
        def area(part):
            c = part["corners"]
            total = 0
            for f in part["faces"]:
                a, b, d = (c[i][:3] for i in f)
                u, v = [b[k] - a[k] for k in range(3)], [d[k] - a[k] for k in range(3)]
                x = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
                total += sum(t * t for t in x) ** 0.5 / 2
            return total
        # A U (area 5): a fan from its first corner would cover the notch.
        u = "\n".join(f"v {x} {y} 0" for x, y in ((0, 0), (3, 0), (3, 2), (2, 2), (2, 1), (1, 1), (1, 2), (0, 2)))
        text, report = convert(u + "\nf 1 2 3 4 5 6 7 8\n", "u", up="z", keep_origin=True)
        self.assertAlmostEqual(area(load(text)), 5, places=4)
        self.assertEqual((report["faces"], report["dropped_polygons"]), (6, 0))
        # Corners on a straight edge: still cut, the area kept.
        line = "v 0 0 0\nv 1 0 0\nv 2 0 0\nv 2 1 0\nv 1 1 0\nv 1 2 0\nv 0 2 0\nf 1 2 3 4 5 6 7\n"
        self.assertAlmostEqual(area(load(convert(line, "l", up="z", keep_origin=True)[0])), 3, places=4)
        # A star drawn in one stroke turns the same way at every corner, yet crosses itself.
        import math
        star = [(math.cos(math.pi / 2 + k * 4 * math.pi / 5), math.sin(math.pi / 2 + k * 4 * math.pi / 5)) for k in range(5)]
        text, report = convert("\n".join(f"v {x} {y} 0" for x, y in star) + "\nf 1 2 3 4 5\nv 5 0 0\nv 6 0 0\nv 5 1 0\nf 6 7 8\n",
                               "s", up="z", keep_origin=True)
        self.assertEqual((report["faces"], report["dropped_polygons"]), (1, 1))
        # A corner visited twice (edges touching) is not one polygon either.
        twice = "v 0 0 0\nv 2 0 0\nv 1 1 0\nv 2 2 0\nv 0 2 0\nv 1 1 0\nf 1 2 3 4 5 6\nv 5 0 0\nv 6 0 0\nv 5 1 0\nf 7 8 9\n"
        self.assertEqual(convert(twice, "t", up="z", keep_origin=True)[1]["dropped_polygons"], 1)
        # A bow tie crosses itself: left out and counted, the rest kept.
        bow = "v 0 0 0\nv 1 1 0\nv 1 0 0\nv 0 1 0\nv 5 0 0\nv 6 0 0\nv 5 1 0\nf 1 2 3 4\nf 5 6 7\n"
        text, report = convert(bow, "b", up="z", keep_origin=True)
        self.assertEqual((report["faces"], report["dropped_polygons"], report["first_dropped_lines"]), (1, 1, [8]))

    def test_refusals(self):
        for bad, why in (("v 0 0 0\nf 1 2 3\n", "missing position"), ("v 0 0 0\n", "no faces"),
                         ("v 0 0 0\nv 1 1 1\nv 2 2 2\nf 1 2 3\n", "no area"), ("v a b c\n", "can't read")):
            with self.assertRaisesRegex(Refused, why):
                convert(bad, "x")
        for name in ("", "Box", "0xabc", "a" * 49, "a-b"):
            with self.assertRaises(Refused):
                convert(BOX, name)

    def test_writes_a_resource(self):
        with tempfile.TemporaryDirectory() as d:
            src, res = Path(d) / "My Chair.obj", Path(d) / "res"
            src.write_text(BOX)
            self.assertEqual(main([str(src), str(res), "--place", "10,20,30", "--heading", "90"]), 0)
            self.assertEqual((res / "resource.toml").read_text(),
                             'models = ["models/my_chair.model.json"]\nmaps = ["maps/my_chair.map.json"]\n')
            entry = json.loads((res / "maps" / "my_chair.map.json").read_text())["objects"][0]
            self.assertEqual(entry, {"model": "my_chair", "pos": [10, 20, 30], "rotation": [0, 0, 90],
                                     "solid": True, "frozen": True, "distance": 150})
            self.assertEqual(json.loads((res / "models" / "my_chair.model.json").read_text())["name"], "my_chair")
            self.assertEqual(main([str(src), str(res), "--place", "1,2"]), 1)
            self.assertEqual(main([str(src), str(res), "--place", "-10,-20.5,3", "--heading", "-90", "--replace"]), 0)
            entry = json.loads((res / "maps" / "my_chair.map.json").read_text())["objects"][0]
            self.assertEqual((entry["pos"], entry["rotation"]), ([-10, -20.5, 3], [0, 0, -90]))

    def test_place_rules_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as d:
            src, res = Path(d) / "box.obj", Path(d) / "res"
            src.write_text(BOX)
            # What the server refuses is refused before anything is written.
            for bad in (["--place", "200000,0,0"], ["--place", "1,2,nan"], ["--place", "1,2,3", "--heading", "400"],
                        ["--place", "1,2,3", "--heading", "nan"], ["--place", "1,2,3", "--distance", "0"]):
                self.assertEqual(main([str(src), str(res), *bad]), 1, bad)
                self.assertFalse(res.exists(), bad)
            self.assertEqual(main([str(src), str(res), "--place", "1,2,3"]), 0)
            model = res / "models" / "box.model.json"
            model.write_text("hand edited")
            # A second run never writes over the model or the map unless asked.
            self.assertEqual(main([str(src), str(res), "--place", "4,5,6"]), 1)
            self.assertEqual(model.read_text(), "hand edited")
            self.assertEqual(main([str(src), str(res), "--place", "4,5,6", "--replace"]), 0)
            self.assertEqual(json.loads(model.read_text())["name"], "box")
            self.assertEqual(json.loads((res / "maps" / "box.map.json").read_text())["objects"][0]["pos"], [4, 5, 6])
            self.assertEqual(sorted(p.name for p in res.rglob("*.part")), [])

    def test_a_late_failure_puts_everything_back(self):
        from unittest import mock
        publish = tool["publish"]
        with tempfile.TemporaryDirectory() as d:
            res = Path(d)
            model, map_, toml = res / "models" / "a.model.json", res / "maps" / "a.map.json", res / "resource.toml"
            for p, t in ((model, "old model"), (map_, "old map")):
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(t)
            real = os.replace

            def locked(src, dst):
                if str(src).endswith("a.map.json.part"):
                    raise PermissionError("locked")
                return real(src, dst)

            # The map's move fails after the model was replaced: both are as they were, nothing else left.
            with mock.patch("os.replace", side_effect=locked), self.assertRaises(PermissionError):
                publish({model: "new model", map_: "new map", toml: "t"}, replaceable={model, map_})
            self.assertEqual((model.read_text(), map_.read_text(), toml.exists()), ("old model", "old map", False))
            self.assertEqual(sorted(p.name for p in res.rglob("*") if p.is_file()), ["a.map.json", "a.model.json"])
            # A file made after the caller looked is never written over, and the rest go back.
            toml.write_text("someone's")
            with self.assertRaises(Refused):
                publish({model: "new model", toml: "t"}, replaceable={model})
            self.assertEqual((model.read_text(), toml.read_text()), ("old model", "someone's"))
            # All well: replaced, made, nothing set aside left.
            toml.unlink()
            publish({model: "new model", map_: "new map", toml: "t"}, replaceable={model, map_})
            self.assertEqual((model.read_text(), map_.read_text(), toml.read_text()), ("new model", "new map", "t"))
            self.assertEqual(sorted(p.name for p in res.rglob("*") if p.is_file()), ["a.map.json", "a.model.json", "resource.toml"])

    def test_backups_from_before_are_kept_and_a_failed_restore_is_named(self):
        from unittest import mock
        publish, Unrestored = tool["publish"], tool["Unrestored"]
        with tempfile.TemporaryDirectory() as d:
            res = Path(d)
            model, map_ = res / "a.model.json", res / "a.map.json"
            model.write_text("old model")
            map_.write_text("old map")
            # Left by an earlier run: never written over nor deleted.
            for leftover in ("a.model.json.old", "a.model.json.part"):
                (res / leftover).write_text("recovery")
            publish({model: "new model"}, replaceable={model})
            self.assertEqual(model.read_text(), "new model")
            self.assertEqual(sorted(p.name for p in res.iterdir()),
                             ["a.map.json", "a.model.json", "a.model.json.old", "a.model.json.part"])
            self.assertEqual((res / "a.model.json.old").read_text(), "recovery")
            # The map's move fails, then the model can't be put back: the error names its backup,
            # and that backup holds the earlier model.
            real = os.replace

            def broken(src, dst):
                if str(src).endswith(".part") and str(dst).endswith("a.map.json"):
                    raise PermissionError("locked")
                if "a.model.json.old-" in str(src):
                    raise PermissionError("in use")
                return real(src, dst)

            with mock.patch("os.replace", side_effect=broken), self.assertRaises(Unrestored) as e:
                publish({model: "newer model", map_: "new map"}, replaceable={model, map_})
            backup = next(p for p in res.iterdir() if p.name.startswith("a.model.json.old-"))
            self.assertIn(str(backup), str(e.exception))
            self.assertEqual(backup.read_text(), "new model")
            self.assertEqual(map_.read_text(), "old map")


if __name__ == "__main__":
    unittest.main()
