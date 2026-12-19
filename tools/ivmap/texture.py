"""Decode the first mip of a locally exported classic DXT DDS to PNG."""
import struct
import zlib

from .formats import Refused


def expand565(v):
    return ((v >> 11) * 255 // 31, ((v >> 5) & 63) * 255 // 63, (v & 31) * 255 // 31)


def color_palette(block, force_four):
    a, b, selectors = struct.unpack("<HHI", block)
    x, y = expand565(a), expand565(b)
    if a > b or force_four:
        palette = [(*x, 255), (*y, 255),
                   (*( (2*p+q)//3 for p,q in zip(x,y)), 255),
                   (*( (p+2*q)//3 for p,q in zip(x,y)), 255)]
    else:
        palette = [(*x, 255), (*y, 255), (*( (p+q)//2 for p,q in zip(x,y)), 255),
                   (0,0,0,0)]
    return [palette[(selectors >> (2*i)) & 3] for i in range(16)]


def alpha_palette(block, kind):
    if kind == b"DXT3":
        alpha = int.from_bytes(block, "little")
        return [17 * ((alpha >> (4*i)) & 15) for i in range(16)]
    x, y = block[:2]
    if x > y:
        table = [x,y] + [((7-i)*x+i*y)//7 for i in range(1,7)]
    else:
        table = [x,y] + [((5-i)*x+i*y)//5 for i in range(1,5)] + [0,255]
    ids = int.from_bytes(block[2:], "little")
    return [table[(ids >> (3*i)) & 7] for i in range(16)]


def decode(data):
    if len(data) < 128 or data[:4] != b"DDS " or struct.unpack_from("<I", data, 4)[0] != 124:
        raise Refused("invalid DDS header")
    height, width = struct.unpack_from("<II", data, 12)
    pf_size, pf_flags = struct.unpack_from("<II", data, 76)
    kind = bytes(data[84:88])
    caps2 = struct.unpack_from("<I", data, 112)[0]
    if not (1 <= width <= 4096 and 1 <= height <= 4096) or pf_size != 32 or not pf_flags & 4:
        raise Refused("unsupported DDS dimensions or pixel format")
    if caps2 != 0 or kind not in {b"DXT1", b"DXT3", b"DXT5"}:
        raise Refused("expected a 2D DXT1/3/5 DDS")
    rgba = dxt(width, height, kind, data[128:])
    return width, height, kind.decode("ascii"), rgba


def dxt(width, height, kind, data):
    bx, by = (width+3)//4, (height+3)//4
    stride = 8 if kind == b"DXT1" else 16
    if bx * by * stride > len(data):
        raise Refused("truncated DDS top mip")
    rgba = bytearray(width*height*4)
    for y in range(by):
        for x in range(bx):
            start = (x + y*bx)*stride
            raw = data[start:start+stride]
            colors = color_palette(raw[-8:], stride == 16)
            alpha = None if stride == 8 else alpha_palette(raw[:8], kind)
            for row in range(min(4,height-4*y)):
                for col in range(min(4,width-4*x)):
                    i = 4*row+col
                    off = ((y*4+row)*width+x*4+col)*4
                    r,g,b,a = colors[i]
                    rgba[off:off+4] = bytes((r,g,b,alpha[i] if alpha is not None else a))
    return rgba


def png(width, height, rgba):
    def chunk(kind, data):
        return struct.pack(">I",len(data)) + kind + data + struct.pack(">I",zlib.crc32(kind+data))
    scanlines = b"".join(bytes([0]) + rgba[i:i+width*4] for i in range(0,len(rgba),width*4))
    return (bytes.fromhex("89504e470d0a1a0a") + chunk(b"IHDR",struct.pack(">IIBBBBB",width,height,8,6,0,0,0))
            + chunk(b"IDAT",zlib.compress(scanlines)) + chunk(b"IEND",b""))
