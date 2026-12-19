"""Tests construct every input; they never open an installation."""
import io
import json
import math
import struct
import unittest

from tools.ivmap import formats as f
from tools.ivmap.__main__ import pack, verified_mesh

IDE = b"objs\nshape, paint, 150, 0\nend\n2dfx\nignored\nend\n"
WPL = b"inst\nshape, 0, 1, 2, 3, 0, 0, 0, 1, -1\nend\n"


def img(name=b"shape.wpl", data=WPL):
    table = f.IMG_ENTRY.pack(len(data), 0, 1, 1, f.SECTOR-len(data)) + name + bytes([0])
    header = f.IMG_HEADER.pack(0xA94E2A52, 3, 1, len(table), f.IMG_ENTRY.size, 0)
    return (header + table).ljust(f.SECTOR, bytes([0])) + data.ljust(f.SECTOR, bytes([0]))


class Formats(unittest.TestCase):
    def test_plain_archive_reads_exact_payload(self):
        stream = io.BytesIO(img())
        [e] = f.archive_entries(stream)
        self.assertEqual(e.name, "shape.wpl")
        self.assertEqual(e.read(stream), WPL)
        self.assertIsNone(e.resource_type)

    def test_archive_bounds_and_safe_names(self):
        with self.assertRaises(f.Refused):
            f.archive_entries(io.BytesIO(img(b"../escape.wpl")))
        with self.assertRaises(f.Refused):
            f.archive_entries(io.BytesIO(img(b"CON.txt")))
        with self.assertRaises(f.Refused):
            f.archive_entries(io.BytesIO(img()[:-1]))
        with self.assertRaisesRegex(f.Refused, "encrypted or unrecognized"):
            f.archive_entries(io.BytesIO(bytes(20)))

    def test_text_placement_and_definition_resolve(self):
        catalog, other = f.definitions(IDE)
        [i], _ = f.placements(WPL)
        self.assertEqual(catalog[i.model].name, "shape")
        self.assertEqual(i.pos, (1.0, 2.0, 3.0))
        self.assertEqual(other["2dfx"], 1)

    def test_binary_instances_preserve_flags_lod_and_position(self):
        data = f.WPL_HEADER.pack(3,1,*([0]*15))
        row = f.INSTANCE.pack(1,2,3,0,0,0,1,f.engine_hash("shape"),7,-1,0,0.0)
        [i], _ = f.placements(data+row)
        self.assertEqual((i.pos,i.lod,i.flags),((1.0,2.0,3.0),-1,7))
        with self.assertRaises(f.Refused):
            f.placements(data+row[:-1])

    def test_angles_and_invalid_quaternion(self):
        a = math.sqrt(0.5)
        self.assertAlmostEqual(f.euler((0,0,-a,a))[2],90)
        with self.assertRaises(f.Refused):
            f.placements(WPL.replace(b"0, 0, 0, 1", b"0, 0, 0, 0"))


class Pipeline(unittest.TestCase):
    def test_named_model_and_map_use_only_highest_lod(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            part = {"corners":[[0,0,0,0,0,2,0,0],[1,0,0,0,0,2,1,0],[0,1,0,0,0,2,0,1]],
                    "faces":[[0,1,2]],"texture":"sample","lod":0}
            (root/"shape.json").write_text(json.dumps({"parts":[part,dict(part,lod=1)]}),encoding="utf-8")
            catalog,_ = f.definitions(IDE)
            instances,_ = f.placements(WPL)
            files, counts = pack(root, catalog, instances)
            self.assertEqual(counts,{"models":1,"parts":1,"triangles":1,"placements":1})
            model = json.loads(next(v for p,v in files.items() if p.endswith(".model.json")))
            placed = json.loads(next(v for p,v in files.items() if p.endswith(".map.json")))["objects"][0]
            self.assertFalse(any(p.startswith("metadata/") for p in files))
            self.assertEqual(model["name"], placed["model"])
            self.assertTrue(placed["solid"])
            self.assertEqual(model["parts"][0]["corners"][0],[0,0,0,0,0,1,0,0])
            self.assertEqual(model["parts"][0]["corners"][2][6:], [0,1])

    def test_texture_parents_and_their_chain(self):
        from tools.ivmap.assets import Assets
        parents = f.texture_parents(b"txdp\nchild, middle\nmiddle, top\nend\nobjs\nshape, child, 150, 0\nend\n")
        self.assertEqual(parents, {"child": "middle", "middle": "top"})
        a = Assets()
        a.parents = dict(parents, top="child")  # a loop ends, it doesn't spin
        self.assertEqual(a.chain("Child"), ["child", "middle", "top"])
        with self.assertRaises(f.Refused):
            f.texture_parents(b"txdp\nlonely\nend\n")

    def test_ambiguous_definition_is_refused(self):
        conflicting = IDE.replace(b"end", b"shape, other, 150, 0\nend", 1)
        with self.assertRaises(f.Refused):
            f.definitions(conflicting)

class Textures(unittest.TestCase):
    def test_synthetic_dxt1_dxt3_and_dxt5(self):
        from tools.ivmap.texture import decode, png
        color = struct.pack("<HHI",0xf800,0,0)
        samples = [(b"DXT1",b"",255),
                   (b"DXT3",bytes([0x88])*8,136),
                   (b"DXT5",bytes([200,0])+bytes(6),200)]
        for kind, alpha, expected in samples:
            header = bytearray(128)
            header[:4] = b"DDS "
            struct.pack_into("<I",header,4,124)
            struct.pack_into("<II",header,12,1,1)
            struct.pack_into("<II",header,76,32,4)
            header[84:88] = kind
            dds = header + alpha + color
            w,h,_,pixel = decode(dds)
            self.assertEqual((w,h,bytes(pixel)),(1,1,bytes([255,0,0,expected])))
            self.assertEqual(png(w,h,pixel)[:8],bytes.fromhex("89504e470d0a1a0a"))
            with self.assertRaises(f.Refused):
                decode(dds[:-1])
