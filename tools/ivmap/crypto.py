"""The older engine's archive tables are AES-256 encrypted with a key that lives in
the player's own game executable. Nothing here carries that key, a hash of it or
any constant derived from it: `find_key` looks through the player's executable
for 32-byte windows that decrypt the player's own archive header to the IMG3
magic. The key stays in memory for the run. Only where it was found (the file
offset, with the executable's size and time) may be cached, and that is checked
again before use.

The key must never reach a log, report, output file, exception text or fixture:
`Key` hides it from repr/str, and every message here names only offsets.

AES: Windows' own (bcrypt.dll) when present, else a plain Python fallback that is
fine for headers and tables but too slow to search a whole executable.
"""

from __future__ import annotations

import json
import os
import sys
import time
from pathlib import Path

BLOCK = 16
ROUNDS = 16  # the engine decrypts each block sixteen times over
IMG3_MAGIC = bytes.fromhex("522a4ea9")  # 0xA94E2A52, little-endian
MIN_DISTINCT = 27  # bytes a 32-byte window must have to be worth trying
STEP = 4
# The Python fallback searches at most this many candidates; past that, refuse.
PY_SCAN_LIMIT = 20_000


class KeyError_(ValueError):
    """A refusal about the key. Its text never contains key bytes."""


class Key:
    """The archive key. Hidden from repr/str; only its offset is ever shown."""

    __slots__ = ("_k", "offset")

    def __init__(self, raw: bytes, offset: int):
        if len(raw) != 32:
            raise KeyError_("a key is 32 bytes")
        self._k = bytes(raw)
        self.offset = offset

    def __repr__(self) -> str:
        return f"Key(found at {self.offset:#x})"

    __str__ = __repr__

    def __reduce__(self):  # never pickled into anything
        raise TypeError("the key is not serialisable")


# ---------------------------------------------------------------- AES backends

def _bcrypt():
    if sys.platform != "win32":
        return None
    try:
        import ctypes
        from ctypes import wintypes
        bc = ctypes.WinDLL("bcrypt")
        alg = ctypes.c_void_p()
        if bc.BCryptOpenAlgorithmProvider(ctypes.byref(alg), "AES", None, 0) != 0:
            return None
        mode = "ChainingModeECB".encode("utf-16-le") + b"\0\0"
        if bc.BCryptSetProperty(alg, "ChainingMode", mode, len(mode), 0) != 0:
            return None
        return ctypes, wintypes, bc, alg
    except OSError:
        return None


_BC = _bcrypt()


def backend() -> str:
    return "bcrypt" if _BC else "python"


class _BcryptCipher:
    def __init__(self, key: bytes):
        ctypes, _, bc, alg = _BC
        self._h = ctypes.c_void_p()
        kb = ctypes.create_string_buffer(key, 32)
        if bc.BCryptGenerateSymmetricKey(alg, ctypes.byref(self._h), None, 0, kb, 32, 0) != 0:
            raise KeyError_("AES key setup failed")

    def ecb(self, data: bytes) -> bytes:
        ctypes, wintypes, bc, _ = _BC
        n = len(data)
        buf = ctypes.create_string_buffer(data, n)
        out = ctypes.create_string_buffer(n)
        got = wintypes.ULONG()
        for _ in range(ROUNDS):
            if bc.BCryptDecrypt(self._h, buf, n, None, None, 0, out, n, ctypes.byref(got), 0) != 0:
                raise KeyError_("AES decrypt failed")
            ctypes.memmove(buf, out, n)
        return buf.raw[:n]

    def close(self):
        _, _, bc, _ = _BC
        if self._h:
            bc.BCryptDestroyKey(self._h)
            self._h = None

    def __del__(self):
        try:
            self.close()
        except Exception:
            pass


# Plain AES-256 decryption (FIPS-197), for platforms without bcrypt and for tests.
_SBOX = bytearray(256)
_INV = bytearray(256)


def _init_sbox():
    p = q = 1
    while True:
        p = p ^ ((p << 1) & 0xFF) ^ (0x1B if p & 0x80 else 0)
        q ^= q << 1
        q ^= q << 2
        q ^= q << 4
        q &= 0xFF
        if q & 0x80:
            q ^= 0x09
        x = q ^ ((q << 1) | (q >> 7)) ^ ((q << 2) | (q >> 6)) ^ ((q << 3) | (q >> 5)) ^ ((q << 4) | (q >> 4))
        x = (x ^ 0x63) & 0xFF
        _SBOX[p] = x
        if p == 1:
            break
    _SBOX[0] = 0x63
    for i, v in enumerate(_SBOX):
        _INV[v] = i


_init_sbox()


def _xt(a: int) -> int:
    return ((a << 1) ^ 0x1B) & 0xFF if a & 0x80 else a << 1


def _mul(a: int, b: int) -> int:
    r = 0
    while b:
        if b & 1:
            r ^= a
        a = _xt(a)
        b >>= 1
    return r


_M9 = bytes(_mul(i, 9) for i in range(256))
_M11 = bytes(_mul(i, 11) for i in range(256))
_M13 = bytes(_mul(i, 13) for i in range(256))
_M14 = bytes(_mul(i, 14) for i in range(256))


def _expand(key: bytes) -> list[bytes]:
    w = [list(key[i:i + 4]) for i in range(0, 32, 4)]
    rcon = 1
    for i in range(8, 60):
        t = list(w[i - 1])
        if i % 8 == 0:
            t = t[1:] + t[:1]
            t = [_SBOX[b] for b in t]
            t[0] ^= rcon
            rcon = _xt(rcon)
        elif i % 8 == 4:
            t = [_SBOX[b] for b in t]
        w.append([a ^ b for a, b in zip(w[i - 8], t)])
    return [bytes(sum(w[r * 4:r * 4 + 4], [])) for r in range(15)]


class _PyCipher:
    def __init__(self, key: bytes):
        self._rk = _expand(key)

    def _block(self, s: bytes) -> bytes:
        rk = self._rk
        st = bytearray(a ^ b for a, b in zip(s, rk[14]))
        for rnd in range(13, -1, -1):
            # inverse shift rows (column-major state)
            st = bytearray(st[(i - 4 * (i % 4)) % 16] for i in range(16))
            st = bytearray(_INV[b] for b in st)
            st = bytearray(a ^ b for a, b in zip(st, rk[rnd]))
            if rnd:
                out = bytearray(16)
                for c in range(4):
                    a0, a1, a2, a3 = st[4 * c:4 * c + 4]
                    out[4 * c] = _M14[a0] ^ _M11[a1] ^ _M13[a2] ^ _M9[a3]
                    out[4 * c + 1] = _M9[a0] ^ _M14[a1] ^ _M11[a2] ^ _M13[a3]
                    out[4 * c + 2] = _M13[a0] ^ _M9[a1] ^ _M14[a2] ^ _M11[a3]
                    out[4 * c + 3] = _M11[a0] ^ _M13[a1] ^ _M9[a2] ^ _M14[a3]
                st = out
        return bytes(st)

    def ecb(self, data: bytes) -> bytes:
        out = bytearray()
        for i in range(0, len(data), BLOCK):
            b = data[i:i + BLOCK]
            for _ in range(ROUNDS):
                b = self._block(b)
            out += b
        return bytes(out)

    def _forward(self, s: bytes) -> bytes:
        rk = self._rk
        st = bytearray(a ^ b for a, b in zip(s, rk[0]))
        for rnd in range(1, 15):
            st = bytearray(_SBOX[b] for b in st)
            st = bytearray(st[(i + 4 * (i % 4)) % 16] for i in range(16))
            if rnd < 14:
                out = bytearray(16)
                for c in range(4):
                    a0, a1, a2, a3 = st[4 * c:4 * c + 4]
                    out[4 * c] = _xt(a0) ^ (_xt(a1) ^ a1) ^ a2 ^ a3
                    out[4 * c + 1] = a0 ^ _xt(a1) ^ (_xt(a2) ^ a2) ^ a3
                    out[4 * c + 2] = a0 ^ a1 ^ _xt(a2) ^ (_xt(a3) ^ a3)
                    out[4 * c + 3] = (_xt(a0) ^ a0) ^ a1 ^ a2 ^ _xt(a3)
                st = out
            st = bytearray(a ^ b for a, b in zip(st, rk[rnd]))
        return bytes(st)

    def encrypt(self, data: bytes) -> bytes:
        """The inverse of ecb(), for building test archives."""
        out = bytearray()
        for i in range(0, len(data), BLOCK):
            b = data[i:i + BLOCK]
            for _ in range(ROUNDS):
                b = self._forward(b)
            out += b
        return bytes(out)

    def close(self):
        pass


def _cipher(raw: bytes, force_python: bool = False):
    return _PyCipher(raw) if force_python or not _BC else _BcryptCipher(raw)


def decrypt(key: Key, data: bytes, *, force_python: bool = False) -> bytes:
    """Decrypts the whole 16-byte blocks of `data` (16 passes each, as the engine
    does); a trailing partial block is left as it is."""
    whole = len(data) - len(data) % BLOCK
    if not whole:
        return bytes(data)
    c = _cipher(key._k, force_python)
    try:
        return c.ecb(bytes(data[:whole])) + bytes(data[whole:])
    finally:
        c.close()


# ---------------------------------------------------------------- the search

def candidates(blob: bytes):
    """Offsets of 32-byte windows, at 4-byte steps, with enough distinct bytes."""
    for off in range(0, len(blob) - 31, STEP):
        if len(set(blob[off:off + 32])) >= MIN_DISTINCT:
            yield off


def _try(raw: bytes, probe: bytes, force_python: bool) -> bool:
    c = _cipher(raw, force_python)
    try:
        return c.ecb(probe)[:4] == IMG3_MAGIC
    finally:
        c.close()


def search(blob: bytes, probe: bytes, *, force_python: bool = False) -> tuple[Key | None, int]:
    """The key among `blob`'s windows that turns `probe` (an archive's first 16
    bytes) into the IMG3 magic, and how many windows were tried."""
    if len(probe) != BLOCK:
        raise KeyError_("the probe is one 16-byte block")
    slow = force_python or not _BC
    tried = 0
    for off in candidates(blob):
        tried += 1
        if slow and tried > PY_SCAN_LIMIT:
            raise KeyError_(
                "searching a whole executable needs Windows' AES (bcrypt.dll); "
                "run this once on Windows, then the found offset is cached")
        if _try(blob[off:off + 32], probe, force_python):
            return Key(blob[off:off + 32], off), tried
    return None, tried


def _cache_file(cache_dir: Path | None) -> Path | None:
    if cache_dir is None:
        base = os.environ.get("LOCALAPPDATA") or os.environ.get("XDG_CACHE_HOME")
        if not base:
            return None
        cache_dir = Path(base) / "FasterMP" / "ivmap"
    return cache_dir / "key-offset.json"


def find_key(exe: Path, probe: bytes, *, cache_dir: Path | None = None,
             use_cache: bool = True, force_python: bool = False) -> tuple[Key, dict]:
    """Finds the key in the player's executable. Returns it with a report of how
    (offset, candidates, seconds, cached or not): never the key itself."""
    st = exe.stat()
    blob = exe.read_bytes()
    report = {"backend": "python" if force_python or not _BC else "bcrypt"}
    cache = _cache_file(cache_dir) if use_cache else None
    if cache and cache.is_file():
        try:
            c = json.loads(cache.read_text(encoding="utf-8"))
            if c.get("size") == st.st_size and c.get("mtime") == int(st.st_mtime):
                off = int(c["offset"])
                raw = blob[off:off + 32]
                if len(raw) == 32 and _try(raw, probe, force_python):
                    report.update(offset=off, cached=True, candidates=0, seconds=0.0)
                    return Key(raw, off), report
        except (ValueError, KeyError, TypeError, OSError):
            pass
    t = time.monotonic()
    key, tried = search(blob, probe, force_python=force_python)
    report.update(candidates=tried, seconds=round(time.monotonic() - t, 1), cached=False)
    if key is None:
        raise KeyError_(f"no key in this executable opens this archive ({tried} candidates tried)")
    report["offset"] = key.offset
    if cache:
        try:
            cache.parent.mkdir(parents=True, exist_ok=True)
            cache.write_text(json.dumps({"offset": key.offset, "size": st.st_size,
                                         "mtime": int(st.st_mtime)}), encoding="utf-8")
        except OSError:
            pass
    return key, report
