"""Turn a path string found in a Maschine file into a file on this disk.

Order: absolute -> relative to the group file -> NI library search by file name.
"""
from __future__ import annotations

import os
from pathlib import Path, PureWindowsPath, PurePosixPath

from .strings import AUDIO_EXTS


def _parts(raw: str) -> list[str]:
    raw = raw.strip().strip('"')
    if "\\" in raw or (len(raw) > 1 and raw[1] == ":"):
        p = PureWindowsPath(raw)
    else:
        p = PurePosixPath(raw)
    parts = [x for x in p.parts if x not in ("\\", "/")]
    if parts and (parts[0].endswith(":\\") or parts[0].endswith(":")):
        parts = parts[1:]          # drop drive for relative matching
    return parts


def _as_local(raw: str) -> Path:
    raw = raw.strip().strip('"')
    if os.name != "nt":
        raw = raw.replace("\\", "/")
    return Path(raw)


class LibraryIndex:
    """Lazy index: lower-case file name -> all audio files with that name."""

    def __init__(self, roots: list[str | Path]):
        self.roots = [Path(r) for r in roots if r]
        self._index: dict[str, list[Path]] | None = None

    def _build(self) -> dict[str, list[Path]]:
        idx: dict[str, list[Path]] = {}
        for root in self.roots:
            if not root.is_dir():
                continue
            for dirpath, _dirs, files in os.walk(root):
                for f in files:
                    if f.lower().endswith(AUDIO_EXTS):
                        idx.setdefault(f.lower(), []).append(Path(dirpath) / f)
        return idx

    def lookup(self, name: str) -> list[Path]:
        if self._index is None:
            self._index = self._build()
        return self._index.get(name.lower(), [])


def _score(candidate: Path, wanted: list[str]) -> int:
    """How many trailing path components match (case-insensitive)."""
    cp = [x.lower() for x in candidate.parts]
    wp = [x.lower() for x in wanted]
    n = 0
    while n < min(len(cp), len(wp)) and cp[-1 - n] == wp[-1 - n]:
        n += 1
    return n


class Resolver:
    def __init__(self, library_paths: list[str | Path], extra_roots: list[Path] | None = None):
        self.library = LibraryIndex(list(library_paths) + list(extra_roots or []))

    def resolve(self, raw: str, base_dir: Path | None = None) -> Path | None:
        if not raw:
            return None
        # 1. absolute
        p = _as_local(raw)
        if p.is_absolute() and p.is_file():
            return p
        parts = _parts(raw)
        if not parts:
            return None
        # 2. relative to the group file (try every suffix of the stored path)
        if base_dir is not None:
            direct = base_dir / Path(*parts)
            if direct.is_file():
                return direct
            for d in (base_dir, *base_dir.parents[:3]):
                for i in range(len(parts)):
                    cand = d.joinpath(*parts[i:])
                    if cand.is_file():
                        return cand
                for sub in ("Samples", "samples"):
                    cand = d / sub / parts[-1]
                    if cand.is_file():
                        return cand
        # 3. NI library search by file name, best tail match wins
        hits = self.library.lookup(parts[-1])
        if hits:
            return max(hits, key=lambda h: _score(h, parts))
        return None
