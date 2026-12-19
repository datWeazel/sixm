"""Construct minimal native resources by hand; never read game data."""
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

from tools.ivmap.__main__ import main, pack
from tools.ivmap.assets import Assets
from tools.ivmap.formats import IMG_ENTRY, IMG_HEADER, SECTOR, Refused, engine_hash
from tools.ivmap.native import ROOT, Resource, collision, drawable, texture_dictionary
from tools.ivmap.test_ivmap import IDE, WPL
from collections import Counter


class Blocks:
    def __init__(self):
        self.v = bytearray(4096)
        self.p = bytearray(256)

    def cpu(self, at, layout, *fields):
        struct.pack_into("<" + layout, self.v, at, *fields)

    def name(self, at, value):
        self.v[at:at+len(value)+1] = value + b"\0"

    def pointer(self, at, off):
        self.cpu(at, "I", ROOT + off)

    def array(self, at, off, values):
        self.cpu(at, "IHH", ROOT + off, len(values), len(values))
        self.cpu(off, f"{len(values)}I", *values)

    def dictionary(self, at, target, key, obj):
        self.array(at + 0x10, target, [key])
        self.array(at + 0x18, target+8, [ROOT+obj])

    def make(self, version=110):
        flags = (len(self.v)//256) | ((len(self.p)//256) << 15)
        return b"RSC\x05" + struct.pack("<II", version, flags) + zlib.compress(self.v+self.p)


def write_texture(b, ptr, data_at=0):
    b.pointer(ptr+0x14, 0x740)
    b.name(0x740, b"tiny")
    b.cpu(ptr+0x1C, "HH4sHBB", 4, 4, b"DXT1", 2, 0, 1)
    b.cpu(ptr+0x48, "I", 0x60000000 + data_at)
    struct.pack_into("<HHI", b.p, data_at, 0xF800, 0, 0)


def model_blocks(packed=False, base=0):
    b = Blocks()
    b.pointer(base+0x08, 0x100)
    b.pointer(base+0x40, 0x200)
    b.pointer(0x104, 0x700)
    b.dictionary(0x700, 0x730, engine_hash("tiny"), 0x780)
    write_texture(b, 0x780, 112)
    b.array(0x108, 0x140, [ROOT+0x150])
    b.pointer(0x164, 0x190)
    b.cpu(0x16C, "I", 1)
    b.pointer(0x174, 0x194)
    b.pointer(0x184, 0x198)
    b.pointer(0x190, 0x780)
    b.cpu(0x194, "B", 0)
    b.cpu(0x198, "I", 0x2B5170FD)
    b.array(0x200, 0x220, [ROOT+0x240])
    b.array(0x244, 0x260, [ROOT+0x280])
    b.pointer(0x250, 0x270)
    b.cpu(0x270, "H", 0)
    b.cpu(0x25A, "H", 1)
    b.pointer(0x28C, 0x300)
    b.pointer(0x29C, 0x360)
    b.cpu(0x2AC, "IIHH", 3, 1, 3, 3)
    stride = 20 if packed else 32
    b.cpu(0x2BC, "H", stride)
    b.cpu(0x304, "H", 3)
    b.cpu(0x30C, "I", stride)
    b.pointer(0x310, 0x380)
    b.cpu(0x318, "I", 0x60000000)
    b.cpu(0x364, "II", 3, 0x60000060)
    b.cpu(0x380, "IBBBBQ", 0x49, stride, 0, 0, 3,
          6 | ((10 if packed else 6) << 12) | ((1 if packed else 5) << 24))
    for i, (x,y,u,v) in enumerate(((0,0,0,0),(1,0,1,0),(0,1,0,1))):
        if packed:
            struct.pack_into("<3fI2e", b.p, i*stride, x,y,0,511<<20,u,v)
        else:
            struct.pack_into("<8f", b.p, i*stride, x,y,0,0,0,1,u,v)
    struct.pack_into("<3H", b.p, 96, 0, 1, 2)
    return b


def bound_blocks(base=0, shift=0):
    """shift 0x10: the newer PC build, whose base bound is 0x10 longer."""
    b = Blocks()
    b.cpu(base+4, "B", 10)
    b.pointer(base+0x7C+shift, 0x400)
    b.cpu(base+0x80+shift, "3f", 0.5, 0.5, 1)
    b.cpu(base+0x90+shift, "3f", 1, 2, 3)
    b.pointer(base+0xA0+shift, 0x440)
    b.cpu(base+0xB8+shift, "II", 4, 1)
    b.cpu(0x40C, "B", 7)
    b.cpu(0x410, "4H", 0, 1, 2, 3)
    b.cpu(0x440, "12h", 0,0,0, 2,0,0, 2,2,0, 0,2,0)
    return b


def png_pixels(raw):
    at = raw.index(b"IDAT")
    size, = struct.unpack_from(">I", raw, at-4)
    return zlib.decompress(raw[at+4:at+4+size])


class Native(unittest.TestCase):
    def test_container_bounds_and_no_extra_stream(self):
        blob = Blocks().make()
        r = Resource(blob)
        self.assertEqual(len(r.blocks[5]), 4096)
        for pointer in (0, 0x70000000, ROOT+4096, 0x600000FF):
            with self.assertRaises(Refused):
                r.span(pointer, 8)
        for bad in (blob[:-1], blob+b"not padding", blob+b"\0"*2048, b"RSC\x05"+struct.pack("<II", 1, 0xFFFFFFFF)+blob[12:]):
            with self.assertRaises(Refused):
                Resource(bad)

    def test_wtd_first_mip_and_invalid_record(self):
        b = Blocks()
        b.dictionary(0, 0x80, engine_hash("tiny"), 0x180)
        write_texture(b, 0x180)
        [(key, (name, data, info))] = texture_dictionary(Resource(b.make()), ROOT, Counter())
        self.assertEqual((key,name,info), (engine_hash("tiny"), "tiny", {"width":4,"height":4,"format":"DXT1","mips":1}))
        self.assertEqual(png_pixels(data)[1:5], b"\xff\0\0\xff")
        b.cpu(0x19C, "H", 3)
        errors = Counter()
        self.assertEqual(list(texture_dictionary(Resource(b.make()), ROOT, errors)), [])
        self.assertEqual(errors["texture: non-power-of-two texture"], 1)
        b.cpu(0x14, "H", 65535)
        with self.assertRaises(Refused):
            list(Resource(b.make()).dictionary(ROOT))

    def test_drawable_float_half_packed_and_bad_indices(self):
        for packed in (False, True):
            b = model_blocks(packed)
            [part], pics = drawable(Resource(b.make()), ROOT, Counter())
            self.assertEqual(part["corners"][2], [0,1,0,0,0,1,0,1])
            self.assertEqual(part["faces"], [(0,1,2)])
            self.assertEqual(part["texture"], "tiny")
            self.assertEqual(png_pixels(pics["tiny"][0])[1:5], b"\xff\0\0\xff")
            struct.pack_into("<H", b.p, 100, 3)
            with self.assertRaises(Refused):
                drawable(Resource(b.make()), ROOT, Counter())

    def test_quantized_quad_and_composite(self):
        for shift in (0, 0x10):
            with self.subTest(shift=shift):
                b = bound_blocks(0x100, shift)
                b.cpu(4, "B", 12)
                b.pointer(0x70+shift, 0x200)
                b.pointer(0x200, 0x100)
                b.pointer(0x74+shift, 0x300)
                b.cpu(0x80+shift, "HH", 1, 1)
                b.cpu(0x300, "16f", 1,0,0,0, 0,1,0,0, 0,0,1,0, 4,0,0,0)
                mesh = collision(Resource(b.make()), ROOT, Counter())
                self.assertEqual(mesh["vertices"], [[5,2,3],[6,2,3],[6,3,3],[5,3,3]])
                self.assertEqual(mesh["triangles"], [(0,1,2),(0,2,3)])
                self.assertEqual(mesh["materials"], [7,7])
                b.pointer(0x200, 0)
                with self.assertRaises(Refused):
                    collision(Resource(b.make()), ROOT, Counter())

    def test_loose_round_trip_with_wdd_wft_wbd_and_wbn(self):
        for ext in ("wdr", "wdd", "wft"):
            with self.subTest(ext=ext), tempfile.TemporaryDirectory() as raw:
                root = Path(raw)
                data = root/"source"
                data.mkdir()
                base = 0 if ext=="wdr" else 0x500
                b = model_blocks(base=base)
                if ext=="wdd":
                    b.dictionary(0, 0x40, engine_hash("shape"), base)
                if ext=="wft":
                    b.pointer(0xB4, base)
                (data/f"shape.{ext}").write_bytes(b.make())
                c = bound_blocks(0x100)
                c.dictionary(0, 0x40, engine_hash("shape"), 0x100)
                (data/"shape.wbd").write_bytes(c.make())
                w = bound_blocks(0x100)
                w.pointer(8, 0x100)
                (data/"sector.wbn").write_bytes(w.make())
                (data/"sector.ide").write_bytes(IDE)
                (data/"sector.wpl").write_bytes(WPL)
                dest = root/"converted"
                self.assertEqual(main(["inspect", str(data), "sector", "--loose", str(data)]), 0)
                self.assertEqual(main(["convert", str(data), "sector", "--loose", str(data), "--out", str(dest)]), 0)
                [model] = list(dest.glob("*/models/*.model.json"))
                value = json.loads(model.read_bytes())
                picture = value["parts"][0]["picture"]
                self.assertTrue(picture.startswith("models/p/") and picture.endswith(".png"))
                self.assertTrue((model.parent.parent/picture).is_file())
                self.assertEqual(value["parts"][0]["corners"][1], [1,0,0,0,0,1,1,0])
                self.assertEqual(value["parts"][0]["faces"], [[0,2,1]])  # turned clockwise
                bounds = json.loads((model.parent.parent/"collision"/f"{value['name']}.collision.json").read_bytes())
                self.assertEqual(bounds["materials"], [7,7])
                self.assertTrue((dest/"collision/sector.collision.json").exists())
                self.assertTrue((dest/"missing.md").exists())

    def test_plain_img3_reads_native_resource_entry(self):
        for bare in (False, True):
            with self.subTest(bare=bare), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                source = root/"source"
                source.mkdir()
                blob = model_blocks().make()
                flags, = struct.unpack_from("<I", blob, 8)
                raw = blob[12:] if bare else blob
                table = IMG_ENTRY.pack(flags | 0x80000000, 110, 1, 1, 0x2000 | (SECTOR-len(raw))) + b"shape.wdr\0"
                header = IMG_HEADER.pack(0xA94E2A52, 3, 1, len(table), IMG_ENTRY.size, 0)
                (source/"sector.img").write_bytes((header+table).ljust(SECTOR,b"\0") + raw.ljust(SECTOR,b"\0"))
                (source/"sector.ide").write_bytes(IDE)
                (source/"sector.wpl").write_bytes(WPL)
                dest = root/"converted"
                self.assertEqual(main(["convert", str(source), "sector", "--out", str(dest)]), 0)
                [model] = list(dest.glob("*/models/*.model.json"))
                self.assertTrue(json.loads(model.read_bytes())["parts"][0]["picture"].startswith("models/p/"))

    def test_raw_formats(self):
        from tools.ivmap.native import texture
        b = Blocks()
        write_texture(b, 0x180)
        for fmt, raw, want in [(21, b"\x01\x02\x03\x04", b"\x03\x02\x01\x04"),
                                (50, b"\x17", b"\x17\x17\x17\xff")]:
            b.cpu(0x19C, "HHIHBB", 1, 1, fmt, len(raw), 0, 1)
            b.p[:len(raw)] = raw
            _, blob, _ = texture(Resource(b.make()), ROOT+0x180)
            self.assertEqual(png_pixels(blob), b"\0"+want)
