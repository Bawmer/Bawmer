import struct
import wave
import zlib
from pathlib import Path

import pytest


def make_wav(path: Path, frames: int = 4410, rate: int = 44100) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(b"\x00\x01" * frames)
    return path


def u16_str(s: str) -> bytes:
    """NI-style string: u32 char count + UTF-16LE chars."""
    return struct.pack("<I", len(s)) + s.encode("utf-16-le")


def u8_str(s: str) -> bytes:
    return struct.pack("<I", len(s.encode())) + s.encode("utf-8")


def fake_group(paths: list[str], utf8_dupes: bool = True, compress: bool = False,
               params: dict[int, str] | None = None) -> bytes:
    """Bytes that look like a Maschine group: header noise, length-prefixed strings."""
    body = b""
    for i, p in enumerate(paths):
        body += b"\x00\x13\x37\x00SND " + struct.pack("<I", i) + b"\xff\xfe\x00"
        body += u16_str(p)
        if utf8_dupes:  # the same path again as UTF-8 (plus just its name)
            body += b"\x01\x02" + u8_str(p.split("\\")[-1])
        if params and i in params:
            body += b"\x00" + params[i].encode() + b"\x00"
        body += bytes(range(0, 40))
    if compress:
        body = b"DSIN" + b"\x00" * 12 + zlib.compress(body)
    return b"hsin\x01\x00\x00\x00" + b"\x00" * 24 + body


@pytest.fixture
def wav():
    return make_wav


FIXTURE_XML = Path(__file__).parent / "fixtures" / "template_drumrack_fixture.xml"


@pytest.fixture
def template_path(tmp_path):
    """The fixture template, gzipped like a real .adg."""
    import gzip
    p = tmp_path / "template_drumrack.adg"
    p.write_bytes(gzip.compress(FIXTURE_XML.read_bytes()))
    return p
