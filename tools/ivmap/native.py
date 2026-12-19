"""Read bounded, unencrypted PC RSC5 render and collision resources."""
from __future__ import annotations

from collections import Counter
import math
import struct
import zlib

from .formats import Refused, name_of
from .texture import dxt, png

MAX_BYTES = 64 << 20
ROOT = 0x50000000
CPU = 5
GPU = 6
MAX_DICTIONARY = 4096
MAX_VERTICES = 65535
MAX_TRIANGLES = 65535
MAX_PARTS = 256  # geometries per drawable; they are merged by picture when packed
DIFFUSE = {0x2B5170FD}  # TextureSampler


class Resource:
    def __init__(self, data: bytes):
        if len(data) < 12 or data[:4] != b"RSC\x05":
            raise Refused("expected a plain PC RSC5 resource")
        if len(data) > MAX_BYTES:
            raise Refused("RSC5 input size limit")
        self.version, flags = struct.unpack_from("<II", data, 4)
        v = (flags & 2047) << (8 + ((flags >> 11) & 15))
        p = ((flags >> 15) & 2047) << (8 + ((flags >> 26) & 15))
        if not v or v + p > MAX_BYTES:
            raise Refused("RSC5 expanded size limit")
        d = zlib.decompressobj()
        try:
            raw = d.decompress(memoryview(data)[12:], v + p + 1)
        except zlib.error as e:
            raise Refused("invalid RSC5 zlib stream") from e
        # Sector padding may follow a packed member; only a single stream and
        # less than one sector of zero padding are supported.
        if (len(raw) != v + p or not d.eof or d.unconsumed_tail
                or len(d.unused_data) >= 2048 or any(d.unused_data)):
            raise Refused("RSC5 stream does not match its declared blocks")
        self.blocks = {CPU: memoryview(raw)[:v], GPU: memoryview(raw)[v:]}

    def span(self, pointer, size, block=None):
        tag, offset = pointer >> 28, pointer & 0x0FFFFFFF
        if tag not in self.blocks or block not in (None, tag):
            raise Refused("invalid RSC5 pointer block")
        data = self.blocks[tag]
        if size < 0 or offset >= len(data) or size > len(data) - offset:
            raise Refused("RSC5 pointer exceeds its block")
        return data[offset:offset + size]

    def fields(self, pointer, spec, block=CPU):
        return struct.unpack("<" + spec, self.span(pointer, struct.calcsize("<" + spec), block))

    def u32(self, pointer):
        return self.fields(pointer, "I")[0]

    def name(self, pointer):
        tag, offset = pointer >> 28, pointer & 0x0FFFFFFF
        self.span(pointer, 1, CPU)
        raw = bytes(self.blocks[tag][offset:offset + 129])
        raw, sep, _ = raw.partition(b"\0")
        if not sep:
            raise Refused("unterminated RSC5 texture name")
        try:
            text = raw.decode("ascii")
            # Names may carry a pack prefix and a folder ("<pack>:/<name>.dds"): the
            # dictionary key and the shader's reference agree on the base name.
            text = text.rsplit("/", 1)[-1].rsplit(":", 1)[-1]
            if text.casefold().endswith(".dds"):
                text = text[:-4]
            return name_of(text).casefold()
        except UnicodeError as e:
            raise Refused("invalid RSC5 texture name") from e

    def array(self, pointer, item, limit=MAX_DICTIONARY):
        address, count, capacity = self.fields(pointer, "IHH")
        if count > limit or count > capacity:
            raise Refused("invalid RSC5 collection count")
        if not count:
            return ()
        return self.fields(address, f"{count}{item}")

    def dictionary(self, pointer):
        hashes = self.array(pointer + 0x10, "I")
        entries = self.array(pointer + 0x18, "I")
        if len(hashes) != len(entries) or len(set(hashes)) != len(hashes):
            raise Refused("inconsistent RSC5 dictionary keys")
        return zip(hashes, entries)


def texture(resource, ptr):
    resource.span(ptr, 0x4C, CPU)
    name = resource.name(resource.u32(ptr + 0x14))
    width, height, number, pitch, _, levels = resource.fields(ptr + 0x1C, "HHIHBB")
    if not (1 <= width <= 4096 and 1 <= height <= 4096 and 1 <= levels <= 13):
        raise Refused("invalid texture size or mip count")
    if width & (width - 1) or height & (height - 1):
        raise Refused("non-power-of-two texture")
    pixel = resource.u32(ptr + 0x48)
    kind = number.to_bytes(4, "little")
    if kind in (b"DXT1", b"DXT3", b"DXT5"):
        bytes_per_block = 8 if kind == b"DXT1" else 16
        length = ((width+3)//4) * ((height+3)//4) * bytes_per_block
        rgba = dxt(width, height, kind, bytes(resource.span(pixel, length, GPU)))
        fmt = kind.decode("ascii")
    elif number in (21, 50):
        bpp = 4 if number == 21 else 1
        stride = pitch or width * bpp
        if not width*bpp <= stride <= 4*width*bpp:
            raise Refused("invalid raw texture pitch")
        pixels = resource.span(pixel, stride * height, GPU)
        rgba = bytearray(width * height * 4)
        for y in range(height):
            row = pixels[y*stride:y*stride+width*bpp]
            dst = memoryview(rgba)[y*width*4:(y+1)*width*4]
            if number == 21:
                dst[0::4], dst[1::4], dst[2::4], dst[3::4] = row[2::4], row[1::4], row[0::4], row[3::4]
            else:
                dst[0::4] = dst[1::4] = dst[2::4] = row
                dst[3::4] = b"\xff" * width
        fmt = "A8R8G8B8" if number == 21 else "L8"
    else:
        raise Refused("unsupported native texture pixel format")
    return name, png(width, height, rgba), {"width": width, "height": height, "format": fmt, "mips": levels}


def texture_dictionary(resource, pointer, skipped: Counter):
    decoded_pixels = 0
    for key, ptr in resource.dictionary(pointer):
        try:
            w, h = resource.fields(ptr + 0x1C, "HH")
            n = w * h
            if n > (16 << 20) - decoded_pixels:
                raise Refused("texture dictionary pixel budget")
            decoded_pixels += n
            yield key, texture(resource, ptr)
        except Refused as e:
            skipped["texture: " + str(e)] += 1


# Byte widths for the known element codes. Reject unknown sizes rather than
# guessing the offset of later attributes.
WIDTH = {1: 4, 2: 4, 3: 8, 4: 4, 5: 8, 6: 12, 7: 16, 8: 4, 9: 4, 10: 4}


def vertex_layout(resource, pointer, stride):
    mask, size, _, _, n, fmt = resource.fields(pointer, "IBBBBQ")
    if mask >> 16 or mask.bit_count() != n or size != stride:
        raise Refused("invalid native vertex declaration")
    offset, fields = 0, {}
    for semantic in range(16):
        if not mask & (1 << semantic):
            continue
        typ = (fmt >> (4 * semantic)) & 15
        if typ not in WIDTH:
            raise Refused("unsupported vertex element width")
        fields[semantic] = (typ, offset)
        offset += WIDTH[typ]
    if offset > stride or not all(i in fields for i in (0, 3, 6)):
        raise Refused("missing position, normal or UV0")
    return tuple(fields[i] for i in (0, 3, 6))


def vector(row, field, count):
    code, offset = field
    layouts = {1: "2e", 2: "f", 3: "4e", 5: "2f", 6: "3f", 7: "4f"}
    if code == 10 and count == 3:
        word, = struct.unpack_from("<I", row, offset)
        signed = [(((word >> i) & 1023) ^ 512) - 512 for i in (0, 10, 20)]
        value = [max(-1.0, x / 511) for x in signed]
    elif code in layouts:
        value = struct.unpack_from("<" + layouts[code], row, offset)
    else:
        raise Refused("unsupported position, normal or UV type")
    if len(value) < count or any(not math.isfinite(x) or abs(x) > 10000 for x in value[:count]):
        raise Refused("invalid position, normal or UV value")
    return list(value[:count])


def geometry(resource, ptr):
    resource.span(ptr, 0x4C, CPU)
    vb, ib = resource.u32(ptr + 0xC), resource.u32(ptr + 0x1C)
    if any(resource.fields(ptr + start, "3I") != (0, 0, 0) for start in (0x10, 0x20)):
        raise Refused("multiple vertex/index streams")
    ni, nt, nv, per = resource.fields(ptr + 0x2C, "IIHH")
    if not (3 <= nv <= MAX_VERTICES and 1 <= nt <= MAX_TRIANGLES and ni == 3*nt and per == 3):
        raise Refused("invalid native triangle list counts")
    if resource.fields(vb + 4, "H")[0] != nv or resource.u32(ib + 4) != ni:
        raise Refused("native buffer count mismatch")
    stride = resource.u32(vb + 0xC)
    if not 1 <= stride <= 255 or stride != resource.fields(ptr + 0x3C, "H")[0]:
        raise Refused("native vertex stride mismatch")
    layout = vertex_layout(resource, resource.u32(vb + 0x10), stride)
    vertices = resource.span(resource.u32(vb + 0x18), nv*stride, GPU)
    idata = resource.span(resource.u32(ib + 8), ni*2)
    corners, faces, zero = [], [], []
    for i in range(nv):
        row = vertices[i*stride:(i+1)*stride]
        pos, norm, uv = (vector(row, f, n) for f, n in zip(layout, (3, 3, 2)))
        mag = math.sqrt(sum(x*x for x in norm))
        if mag < 1e-8:
            zero.append(i)
            norm, mag = [0.0, 0.0, 0.0], 1.0
        corners.append(pos + [x/mag for x in norm] + uv)
    for face in struct.iter_unpack("<3H", idata):
        if max(face) >= nv or len(set(face)) != 3:
            raise Refused("invalid native triangle index")
        faces.append(face)
    if zero:
        # A corner stored without a normal takes the normal of a face it's on (the source's
        # faces turn counter-clockwise about their normals, so the cross product agrees).
        for a, b, c in faces:
            pa, pb, pc = (corners[v][:3] for v in (a, b, c))
            u = [pb[k] - pa[k] for k in range(3)]
            w = [pc[k] - pa[k] for k in range(3)]
            n = [u[1]*w[2]-u[2]*w[1], u[2]*w[0]-u[0]*w[2], u[0]*w[1]-u[1]*w[0]]
            mag = math.sqrt(sum(x*x for x in n))
            if mag < 1e-12:
                continue
            for v in (a, b, c):
                if corners[v][3:6] == [0.0, 0.0, 0.0]:
                    corners[v][3:6] = [x/mag for x in n]
        for v in zero:
            if corners[v][3:6] == [0.0, 0.0, 0.0]:
                corners[v][3:6] = [0.0, 0.0, 1.0]
    return {"lod": 0, "corners": corners, "faces": faces, "zero_normals": len(zero)}


def shader_picture(resource, shader):
    if not shader:
        return None
    n = resource.u32(shader + 0x1C)
    if n > 128:
        raise Refused("shader parameter count limit")
    if not n:
        return None
    values = resource.fields(resource.u32(shader + 0x14), f"{n}I")
    kinds = resource.span(resource.u32(shader + 0x24), n, CPU)
    names = resource.fields(resource.u32(shader + 0x34), f"{n}I")
    matches = [p for p, typ, key in zip(values, kinds, names) if typ == 0 and key in DIFFUSE and p]
    if len(matches) > 1:
        raise Refused("ambiguous diffuse sampler")
    return resource.name(resource.u32(matches[0] + 0x14)) if matches else None


def drawable(resource, ptr, skipped):
    resource.span(ptr, 0x50, CPU)
    group = resource.u32(ptr + 8)
    shaders = resource.array(group + 8, "I", 256) if group else ()
    dictionary = resource.u32(group + 4) if group else 0
    embedded = list(texture_dictionary(resource, dictionary, skipped)) if dictionary else []
    parts = []
    vertices = triangles = 0
    for lod in resource.fields(ptr + 0x40, "4I"):
        models = resource.array(lod, "I", MAX_PARTS) if lod else ()
        if models:
            break
    else:
        raise Refused("drawable has no static models")
    for model in models:
        if resource.fields(model + 0x15, "B")[0]:
            raise Refused("skinned drawable")
        chunks = resource.array(model + 4, "I", MAX_PARTS)
        mapping = resource.fields(model + 0x1A, "H")[0]
        if len(parts) + len(chunks) > MAX_PARTS:
            raise Refused("drawable part count limit")
        if mapping != len(chunks):
            raise Refused("geometry shader mapping mismatch")
        indices = resource.fields(resource.u32(model + 0x10), f"{mapping}H") if mapping and shaders else ()
        for i, g in enumerate(chunks):
            part = geometry(resource, g)
            if part.pop("zero_normals"):
                skipped["corners without a normal given one from their face"] += 1
            vertices += len(part["corners"])
            triangles += len(part["faces"])
            if vertices > MAX_VERTICES or triangles > MAX_TRIANGLES:
                raise Refused("drawable aggregate geometry limit")
            if shaders:
                if indices[i] >= len(shaders):
                    raise Refused("bad geometry shader index")
                part["texture"] = shader_picture(resource, shaders[indices[i]])
            if not part.get("texture"):
                skipped["texture: diffuse sampler absent"] += 1
            parts.append(part)
    if not parts:
        raise Refused("empty native drawable")
    pictures = {}
    for _, (name, blob, info) in embedded:
        if name in pictures:
            raise Refused("duplicate embedded texture name")
        pictures[name] = blob, info
    return parts, pictures


def collision(resource, pointer, skipped):
    vertices, triangles, materials = [], [], []
    calls = 0

    def walk(ptr, transforms, chain):
        nonlocal calls
        calls += 1
        if calls > 512 or len(chain) >= 16 or ptr in chain:
            raise Refused("collision composite limit or cycle")
        kind = resource.fields(ptr + 4, "B")[0]
        if kind == 12:
            resource.span(ptr, 0x90, CPU)
            # Two layouts: children at +0x70 (count +0x80), or the newer PC build's base
            # bound 0x10 longer (children +0x80, count +0x90). Where a pointer sits tells.
            shift = 0 if resource.u32(ptr + 0x70) >> 28 == CPU else 0x10
            resource.span(ptr, 0x90 + shift, CPU)
            a, b = resource.fields(ptr + 0x80 + shift, "HH")
            if not 1 <= a <= b <= 512:
                raise Refused("invalid collision child count")
            children = resource.fields(resource.u32(ptr + 0x70 + shift), f"{a}I")
            mats = resource.span(resource.u32(ptr + 0x74 + shift), a*64, CPU)
            for idx, child in enumerate(children):
                m = struct.unpack_from("<16f", mats, idx*64)
                matrix = tuple(m[i+j] for i in (0, 4, 8, 12) for j in (0, 1, 2))
                if any(not math.isfinite(x) for x in matrix):
                    raise Refused("invalid collision child matrix")
                walk(child, (matrix, *transforms), (*chain, ptr))
            return
        if kind not in (4, 10):
            skipped[f"bound: unsupported type {kind}"] += 1
            return
        resource.span(ptr, 0xC0, CPU)
        shift = 0 if resource.u32(ptr + 0x7C) >> 28 == CPU else 0x10  # as for composites
        resource.span(ptr, 0xC0 + shift, CPU)
        n, p = resource.fields(ptr + 0xB8 + shift, "II")
        if not (3 <= n <= MAX_VERTICES - len(vertices) and 1 <= p <= MAX_TRIANGLES):
            raise Refused("invalid collision counts")
        scale = resource.fields(ptr + 0x80 + shift, "3f")
        offset = resource.fields(ptr + 0x90 + shift, "3f")
        data = resource.span(resource.u32(ptr + 0xA0 + shift), n*6)
        q, v0 = resource.span(resource.u32(ptr + 0x7C + shift), p*32), len(vertices)
        for packed in struct.iter_unpack("<3h", data):
            point = [packed[i]*scale[i]+offset[i] for i in range(3)]
            for m in transforms:
                point = [sum(point[k]*m[3*k+i] for k in range(3)) + m[9+i] for i in range(3)]
            if any(not math.isfinite(v) or abs(v) > 100000 for v in point):
                raise Refused("invalid collision coordinates")
            vertices.append(point)
        for k in range(p):
            material = q[k*32+0xC]
            a, b, c, d = struct.unpack_from("<4H", q, k*32+0x10)
            for face in ((a, b, c), (a, c, d)) if d else ((a, b, c),):
                if max(face) >= n or len(set(face)) != 3 or len(triangles) >= MAX_TRIANGLES:
                    raise Refused("invalid collision polygon")
                triangles.append(tuple(v0+i for i in face))
                materials.append(material)

    walk(pointer, (), ())
    if not triangles:
        raise Refused("no supported collision polygons")
    return {"version": 1, "vertices": vertices, "triangles": triangles, "materials": materials}
