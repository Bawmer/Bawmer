"""Minimal OSC 1.0 codec (Max's udpsend/udpreceive speak OSC)."""
from __future__ import annotations

import struct


def _pad(b: bytes) -> bytes:
    return b + b"\x00" * (4 - len(b) % 4)


def _str(s: str) -> bytes:
    return _pad(s.encode("utf-8"))


def encode(address: str, *args) -> bytes:
    tags, payload = ",", b""
    for a in args:
        if isinstance(a, bool):
            tags += "i"
            payload += struct.pack(">i", int(a))
        elif isinstance(a, int):
            tags += "i"
            payload += struct.pack(">i", a)
        elif isinstance(a, float):
            tags += "f"
            payload += struct.pack(">f", a)
        else:
            tags += "s"
            payload += _str(str(a))
    return _str(address) + _str(tags) + payload


def _read_str(data: bytes, i: int) -> tuple[str, int]:
    end = data.index(b"\x00", i)
    s = data[i:end].decode("utf-8", "replace")
    i = end + 1
    i += (-i) % 4
    return s, i


def decode(data: bytes) -> tuple[str, list]:
    """Decode one OSC message. Bundles return their first message."""
    if data.startswith(b"#bundle"):
        size = struct.unpack(">i", data[16:20])[0]
        return decode(data[20:20 + size])
    address, i = _read_str(data, 0)
    if i >= len(data):
        return address, []
    tags, i = _read_str(data, i)
    args: list = []
    for t in tags[1:]:
        if t == "i":
            args.append(struct.unpack(">i", data[i:i + 4])[0])
            i += 4
        elif t == "f":
            args.append(struct.unpack(">f", data[i:i + 4])[0])
            i += 4
        elif t == "d":
            args.append(struct.unpack(">d", data[i:i + 8])[0])
            i += 8
        elif t == "s":
            s, i = _read_str(data, i)
            args.append(s)
        elif t == "T":
            args.append(True)
        elif t == "F":
            args.append(False)
    return address, args
