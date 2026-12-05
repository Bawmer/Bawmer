"""Pull sample paths (and nearby text) out of proprietary binary files.

Maschine group/sound files are undocumented binary containers. We do not try
to understand them; we scan the raw bytes (and any zlib streams embedded in
them) for UTF-16LE and UTF-8 strings that end in an audio extension.
"""
from __future__ import annotations

import re
import struct
import zlib
from dataclasses import dataclass
from pathlib import PureWindowsPath

AUDIO_EXTS = (".wav", ".aif", ".aiff", ".flac")

# Characters that may never appear in a path (besides control chars).
_BAD = set('"<>|?*�')
_DRIVE = re.compile(r"[A-Za-z]:[\\/]")
_EXT_RE = re.compile(r"\.(?:wav|aiff?|flac)(?![A-Za-z0-9])", re.IGNORECASE)
_MAX_PATH = 400


@dataclass(frozen=True)
class FoundString:
    offset: int        # byte offset in the scanned buffer (stream-relative for zlib)
    text: str
    encoding: str      # "utf-16le" or "utf-8"
    stream: int = 0    # 0 = raw file, n = n-th embedded zlib stream

    @property
    def basename(self) -> str:
        return PureWindowsPath(self.text.replace("/", "\\")).name


def _valid_char(c: str) -> bool:
    return c >= " " and c not in _BAD


def _valid_char16(c: str) -> bool:
    # Binary noise decoded as UTF-16 lands mostly in CJK/Hangul/private ranges;
    # real paths (Latin, accents, Greek, Cyrillic...) stay below U+3000.
    return " " <= c < "\u3000" and c not in _BAD


def _length_prefix_trim(buf: bytes, start: int, end: int, unit: int, text: str) -> str:
    """If a u32/u16 length prefix sits right before some suffix of `text`, cut there.

    NI containers store strings as <length><chars>. When the length's low byte is
    printable it gets swallowed into the candidate; the prefix tells us where the
    real string begins.
    """
    n = len(text)
    for k in range(n):
        sub_chars = n - k
        pos = start + k * unit
        for fmt, size in (("<I", 4), ("<H", 2)):
            if pos - size < 0:
                continue
            (val,) = struct.unpack_from(fmt, buf, pos - size)
            if val in (sub_chars, sub_chars * unit) and val > 0:
                return text[k:]
        # stop once we are well inside a plausible path
        if k > 64:
            break
    return text


def _trim_leading_junk(text: str) -> str:
    m = list(_DRIVE.finditer(text))
    if m:
        return text[m[0].start():]
    if "\\\\" in text:                      # UNC path
        return text[text.index("\\\\"):]
    if text.lower().startswith("file:"):
        return text
    i = text.find("file:")
    if i > 0:
        return text[i:]
    return text.lstrip(" .-_")


def _clean(text: str) -> str:
    text = text.strip()
    if text.lower().startswith("file:///"):
        text = text[8:]
    elif text.lower().startswith("file://"):
        text = text[7:]
    elif text.lower().startswith("file:"):
        text = text[5:]
    return text


def _scan_utf16(buf: bytes, stream: int) -> list[FoundString]:
    out: list[FoundString] = []
    for align in (0, 1):
        data = buf[align:]
        usable = len(data) - (len(data) % 2)
        text = data[:usable].decode("utf-16-le", errors="replace")
        for m in _EXT_RE.finditer(text):
            end = m.end()
            i = m.start()
            while i > 0 and end - i < _MAX_PATH and _valid_char16(text[i - 1]):
                i -= 1
            cand = text[i:end]
            byte_start = align + i * 2
            cand = _length_prefix_trim(buf, byte_start, align + end * 2, 2, cand)
            byte_start = align + (end - len(cand)) * 2
            cand = _clean(_trim_leading_junk(cand))
            if _plausible(cand):
                out.append(FoundString(byte_start, cand, "utf-16le", stream))
    return out


_UTF8_RE = re.compile(rb"[\x20-\x7e\x80-\xff]{1,400}?\.(?:wav|aiff?|flac)(?![A-Za-z0-9])",
                      re.IGNORECASE)


def _scan_utf8(buf: bytes, stream: int) -> list[FoundString]:
    out: list[FoundString] = []
    for m in _UTF8_RE.finditer(buf):
        raw = m.group(0)
        # A UTF-16 string contains NULs, so it never matches here; but a single
        # UTF-16 char may precede; the regex excludes \x00 so we are fine.
        text = raw.decode("utf-8", errors="replace")
        # keep only the trailing run of valid chars
        j = len(text)
        while j > 0 and _valid_char(text[j - 1]):
            j -= 1
        text = text[j:]
        start = m.end() - len(text.encode("utf-8", errors="replace"))
        text = _length_prefix_trim(buf, start, m.end(), 1, text)
        start = m.end() - len(text.encode("utf-8", errors="replace"))
        text = _clean(_trim_leading_junk(text))
        if _plausible(text):
            out.append(FoundString(start, text, "utf-8", stream))
    return out


def _plausible(text: str) -> bool:
    if len(text) < 5:
        return False
    stem = PureWindowsPath(text.replace("/", "\\")).stem
    return bool(stem.strip(" ._-"))


def embedded_zlib_streams(buf: bytes, limit: int = 64) -> list[bytes]:
    """Decompress zlib streams hidden inside the container (best effort)."""
    out: list[bytes] = []
    for m in re.finditer(rb"\x78[\x01\x5e\x9c\xda]", buf):
        if len(out) >= limit:
            break
        try:
            d = zlib.decompressobj()
            data = d.decompress(buf[m.start():m.start() + 64 * 1024 * 1024])
        except zlib.error:
            continue
        if len(data) >= 16:
            out.append(data)
    return out


def extract_strings(buf: bytes) -> list[FoundString]:
    """All audio-path strings, in file order, de-duplicated."""
    found: list[FoundString] = []
    streams = [buf] + embedded_zlib_streams(buf)
    for si, data in enumerate(streams):
        hits = _scan_utf16(data, si) + _scan_utf8(data, si)
        hits.sort(key=lambda f: f.offset)
        found.extend(hits)
    return dedupe(found)


def dedupe(found: list[FoundString]) -> list[FoundString]:
    """Collapse the same sample stored several times (full path + name, UTF-8 + UTF-16).

    Consecutive hits with the same basename are merged, keeping the longest
    (most complete) path. Order of first appearance is preserved.
    """
    out: list[FoundString] = []
    for f in found:
        if out and out[-1].basename.lower() == f.basename.lower():
            prev = out[-1]
            a, b = prev.text.replace("/", "\\").lower(), f.text.replace("/", "\\").lower()
            if a.endswith(b) or b.endswith(a):
                if len(f.text) > len(prev.text):
                    out[-1] = FoundString(prev.offset, f.text, f.encoding, f.stream)
                continue
        out.append(f)
    return out


def extract_sample_paths(buf: bytes) -> list[str]:
    return [f.text for f in extract_strings(buf)]


# ---------------------------------------------------------------- parameters

_PARAM_RE = re.compile(
    r"(choke(?:\s*group)?|tune|pitch|volume|gain|pan(?:orama)?)\s*[=:]\s*\"?(-?\d+(?:\.\d+)?)",
    re.IGNORECASE)


def text_runs(buf: bytes, min_len: int = 4) -> list[tuple[int, str]]:
    """Readable ASCII/UTF-16 runs with offsets (for parameter sniffing)."""
    runs: list[tuple[int, str]] = []
    for m in re.finditer(rb"[\x20-\x7e]{%d,}" % min_len, buf):
        runs.append((m.start(), m.group(0).decode("ascii")))
    for m in re.finditer(rb"(?:[\x20-\x7e]\x00){%d,}" % min_len, buf):
        runs.append((m.start(), m.group(0).decode("utf-16-le")))
    runs.sort()
    return runs


def sniff_params(text: str) -> dict[str, float]:
    """Find choke/tune/volume/pan values written as text (e.g. in embedded XML)."""
    out: dict[str, float] = {}
    for key, val in _PARAM_RE.findall(text):
        k = key.lower().replace(" ", "")
        k = {"chokegroup": "choke", "pitch": "tune", "gain": "volume", "panorama": "pan"}.get(k, k)
        out.setdefault(k, float(val))
    return out
