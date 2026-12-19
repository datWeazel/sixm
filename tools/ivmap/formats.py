"""Bounded readers for the older engine's loose placement data and plain IMG3."""
from __future__ import annotations

import csv
import math
import re
import struct
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

SECTOR = 2048
IMG_HEADER = struct.Struct("<IIIIHH")
IMG_ENTRY = struct.Struct("<IIIHH")
IMG_MAGIC = bytes.fromhex("522a4ea9")
WPL_HEADER = struct.Struct("<17I")
INSTANCE = struct.Struct("<7fIIiIf")
MAX_TABLE = 16 * 1024 * 1024
MAX_RECORDS = 200_000
SAFE_NAME = re.compile(r"[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}\Z")


class Refused(ValueError):
    """Input that this reader cannot safely interpret."""


def read_bounded(path: Path, limit: int = MAX_TABLE) -> bytes:
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if len(data) > limit:
        raise Refused("input exceeds the size limit")
    return data


def name_of(text: str) -> str:
    text = text.strip()
    stem = text.split(".")[0].casefold()
    device = stem in {"con", "prn", "aux", "nul"} or (len(stem) == 4
        and stem[:3] in {"com", "lpt"} and stem[-1] in "0123456789")
    if not SAFE_NAME.fullmatch(text) or text.endswith(".") or device:
        raise Refused("invalid entry or model name")
    return text


@dataclass(frozen=True)
class ArchiveEntry:
    name: str
    offset: int
    size: int
    resource_flags: int | None
    resource_type: int | None

    def read(self, stream) -> bytes:
        if self.size > 64 * 1024 * 1024:
            raise Refused("entry exceeds the extraction size limit")
        stream.seek(self.offset)
        data = stream.read(self.size)
        if len(data) != self.size:
            raise Refused("truncated entry")
        return data


def archive_entries(stream, key=None) -> list[ArchiveEntry]:
    """The entries of a plain IMG3, or of an encrypted one when `key` (a crypto.Key found
    in the player's own executable) is given. Only the header's first 16 bytes and the
    directory are encrypted; the header's last 4 bytes and every entry's data are plain."""
    stream.seek(0, 2)
    length = stream.tell()
    stream.seek(0)
    raw = stream.read(IMG_HEADER.size)
    if len(raw) < IMG_HEADER.size:
        raise Refused("truncated IMG header")
    encrypted = False
    if raw[:4] != IMG_MAGIC and key is not None:
        from .crypto import decrypt
        raw = decrypt(key, raw[:16]) + raw[16:]
        encrypted = True
    magic, version, count, table_size, stride, _ = IMG_HEADER.unpack(raw)
    if magic != 0xA94E2A52:
        raise Refused("IMG3 table is encrypted or unrecognized; give --install, or use a plain local export")
    if version != 3 or stride != IMG_ENTRY.size:
        raise Refused("unsupported IMG3 layout")
    descriptors = count * stride
    if (count > MAX_RECORDS or not descriptors + count <= table_size <= MAX_TABLE
            or IMG_HEADER.size + table_size > length):
        raise Refused("invalid IMG3 directory size")
    table = stream.read(table_size)
    if len(table) != table_size:
        raise Refused("truncated IMG3 directory")
    if encrypted:
        # Whole 16-byte blocks from byte 20 on; a last partial block is stored plain.
        table = decrypt(key, table)
    names_at = descriptors
    entries = []
    seen = set()
    for i in range(count):
        end = table.find(b"\x00", names_at, min(len(table), names_at + 129))
        if end < 0:
            raise Refused("missing or oversized IMG3 entry name")
        name = name_of(table[names_at:end].decode("ascii"))
        names_at = end + 1
        folded = name.casefold()
        if folded in seen:
            raise Refused("duplicate IMG3 entry name")
        seen.add(folded)
        flags, kind, sector, sectors, pad = IMG_ENTRY.unpack_from(table, i * stride)
        resource = bool(flags & 0x8000_0000)
        if resource != bool(pad & 0x2000):
            raise Refused("inconsistent IMG3 resource flags")
        pad &= ~0x2000
        offset, span = sector * SECTOR, sectors * SECTOR
        size = span - pad
        if (pad >= SECTOR or size < 0 or offset < IMG_HEADER.size + table_size
                or offset + span > length or (not resource and size != flags)):
            raise Refused("IMG3 entry lies outside its stored span")
        entries.append(ArchiveEntry(name, offset, size, flags if resource else None, kind if resource else None))
    ranges = sorted((e.offset, e.offset + e.size) for e in entries if e.size)
    if any(x[1] > y[0] for x, y in zip(ranges, ranges[1:])):
        raise Refused("overlapping IMG3 entries")
    return entries


def engine_hash(name: str) -> int:
    h = 0
    for byte in name.lower().encode("ascii"):
        h = (h + byte) & 0xffff_ffff
        h = (h + (h << 10)) & 0xffff_ffff
        h ^= h >> 6
    h = (h + (h << 3)) & 0xffff_ffff
    h ^= h >> 11
    return (h + (h << 15)) & 0xffff_ffff


def rows(data: bytes):
    section = None
    for number, line in enumerate(data.decode("utf-8-sig").splitlines(), 1):
        line = line.strip()
        if not line or line.startswith(("#", "//", ";")):
            continue
        if line.lower() == "end":
            section = None
        elif section is None:
            if not re.fullmatch("[a-zA-Z0-9_]{1,24}", line):
                raise Refused(f"bad section at line {number}")
            section = line.lower()
        else:
            yield section, next(csv.reader([line], skipinitialspace=True, strict=True)), number
    if section is not None:
        raise Refused("unterminated section")


def integer(text: str) -> int:
    return int(text, 16 if text.lower().startswith(("0x", "-0x")) else 10)


@dataclass(frozen=True)
class Definition:
    name: str
    texture: str
    distance: float
    flags: int
    section: str


def definitions(data: bytes) -> tuple[dict[int, Definition], Counter]:
    found = {}
    skipped = Counter()
    for section, row, line in rows(data):
        if section not in {"objs", "tobj", "anim"}:
            skipped[section] += 1
            continue
        if len(row) < 4:
            raise Refused(f"truncated object definition at line {line}")
        model, texture = name_of(row[0]), name_of(row[1])
        # Animated rows may name the dictionary before the numeric columns.
        i = 2
        if section == "anim":
            try:
                float(row[i])
            except ValueError:
                name_of(row[i])
                i += 1
        if len(row) < i + 2:
            raise Refused(f"truncated object definition at line {line}")
        distance, flags = float(row[i]), integer(row[i + 1].strip())
        if not math.isfinite(distance) or distance < 0 or not 0 <= flags <= 0xffff_ffff:
            raise Refused(f"invalid distance or flags at line {line}")
        h = engine_hash(model)
        item = Definition(model, texture, distance, flags, section)
        if h in found and found[h] != item:
            raise Refused(f"ambiguous model definition at line {line}")
        found[h] = item
        if len(found) > MAX_RECORDS:
            raise Refused("too many object definitions")
    return found, skipped


def texture_parents(data: bytes) -> dict[str, str]:
    """`txdp` rows: a texture dictionary's parent, whose textures it also uses."""
    parents = {}
    for section, row, line in rows(data):
        if section != "txdp":
            continue
        if len(row) < 2:
            raise Refused(f"truncated texture parent at line {line}")
        parents[name_of(row[0]).casefold()] = name_of(row[1]).casefold()
    return parents


@dataclass(frozen=True)
class Instance:
    model: int
    pos: tuple[float, float, float]
    quaternion: tuple[float, float, float, float]
    lod: int
    flags: int


def instance(model, pos, quat, lod, flags) -> Instance:
    if (not all(math.isfinite(x) and abs(x) <= 100_000 for x in pos)
            or not all(math.isfinite(x) and abs(x) <= 2 for x in quat)
            or not 0.01 <= sum(x*x for x in quat) <= 4
            or not -1 <= lod < MAX_RECORDS or not 0 <= flags <= 0xffff_ffff):
        raise Refused("invalid instance transform, flags or LOD index")
    return Instance(model, tuple(pos), tuple(quat), lod, flags)


def placements(data: bytes) -> tuple[list[Instance], Counter]:
    result = []
    skipped = Counter()
    if data.startswith(b"\x03\x00\x00\x00"):
        if len(data) < WPL_HEADER.size:
            raise Refused("truncated WPL header")
        _, count, *remaining = WPL_HEADER.unpack_from(data)
        if count > MAX_RECORDS or WPL_HEADER.size + count * INSTANCE.size > len(data):
            raise Refused("WPL instance array is outside the file")
        for i in range(count):
            x,y,z,qx,qy,qz,qw,model,flags,lod,_,_ = INSTANCE.unpack_from(data, WPL_HEADER.size + i * INSTANCE.size)
            result.append(instance(model, (x,y,z), (qx,qy,qz,qw), lod, flags))
        skipped.update({f"binary section {i}": n for i, n in enumerate(remaining, 1) if n})
    else:
        for section, row, line in rows(data):
            if section != "inst":
                skipped[section] += 1
                continue
            if len(row) < 10:
                raise Refused(f"truncated text placement at line {line}")
            values = tuple(map(float, row[2:9]))
            result.append(instance(engine_hash(name_of(row[0])), values[:3], values[3:],
                                   integer(row[9].strip()), integer(row[1].strip())))
            if len(result) > MAX_RECORDS:
                raise Refused("too many placements")
    return result, skipped


def euler(q) -> list[float]:
    # The stored quaternion is the inverse (conjugate) of the active rotation.
    norm = math.sqrt(sum(v*v for v in q))
    x,y,z,w = [-q[0]/norm, -q[1]/norm, -q[2]/norm, q[3]/norm]
    return [
        math.degrees(math.atan2(2*(w*x+y*z), 1-2*(x*x+y*y))),
        math.degrees(math.asin(max(-1.0, min(1.0, 2*(w*y-z*x))))),
        math.degrees(math.atan2(2*(w*z+x*y), 1-2*(y*y+z*z))),
    ]
