"""Build Kit objects from Maschine files or plain sample folders."""
from __future__ import annotations

import re
from pathlib import Path, PureWindowsPath

from .model import PAD_COUNT, Kit, Pad
from .resolver import Resolver
from .strings import AUDIO_EXTS, extract_strings, sniff_params, text_runs

MASCHINE_EXTS = {".mxgrp": "mxgrp", ".mgrp": "mgrp", ".mxsnd": "mxsnd"}

# Pad slot order for plain sample folders (first matching keyword wins).
KEYWORD_MAP: list[tuple[str, tuple[str, ...]]] = [
    ("kick", ("kick", "kik", "kck", "bd", "bassdrum", "bass drum", "808")),
    ("snare", ("snare", "snr", "sd", "rim")),
    ("clap", ("clap", "clp", "cp", "snap")),
    ("closed hat", ("closed", "chh", "ch", "hat", "hh", "hihat", "hi-hat", "hi hat")),
    ("open hat", ("open", "ohh", "oh")),
    ("tom", ("tom", "conga", "bongo")),
    ("perc", ("perc", "shaker", "shk", "tamb", "cowbell", "bell", "block", "click")),
    ("cymbal", ("crash", "ride", "cym", "splash", "china")),
    ("fx", ("fx", "sfx", "noise", "riser", "impact", "vox", "vocal")),
]


def keyword_category(name: str) -> int:
    """Index into KEYWORD_MAP, or len(KEYWORD_MAP) if nothing matches."""
    low = name.lower()
    tokens = set(re.split(r"[^a-z0-9]+", low))
    # "open hat" must beat the generic "hat" of closed hats
    if ("open" in tokens or "ohh" in tokens or "oh" in tokens) and ("hat" in low or "hh" in tokens or "oh" in tokens or "ohh" in tokens):
        return 4
    for i, (_cat, words) in enumerate(KEYWORD_MAP):
        for w in words:
            if " " in w or "-" in w:
                if w in low:
                    return i
            elif len(w) <= 3:
                if w in tokens:          # short codes must be whole tokens
                    return i
            elif w in low:
                return i
    return len(KEYWORD_MAP)


def natural_key(s: str):
    return [int(t) if t.isdigit() else t.lower() for t in re.split(r"(\d+)", s)]


def pad_name_from_path(raw: str) -> str:
    stem = PureWindowsPath(raw.replace("/", "\\")).stem
    return stem.strip() or "Pad"


# ------------------------------------------------------------------ Maschine

def parse_maschine_file(path: Path, resolver: Resolver) -> Kit:
    path = Path(path)
    stype = MASCHINE_EXTS.get(path.suffix.lower(), "maschine")
    kit = Kit(name=path.stem, source=path, source_type=stype)
    data = path.read_bytes()
    found = extract_strings(data)
    if not found:
        kit.warnings.append("No sample paths found in file (unsupported or empty group).")
        return kit
    if len(found) > PAD_COUNT:
        kit.warnings.append(
            f"{len(found)} sample references found; using the first {PAD_COUNT} "
            "(multi-sample sounds or extra layers are skipped).")
        found = found[:PAD_COUNT]

    runs = text_runs(data) if any(f.stream == 0 for f in found) else []
    for i, f in enumerate(found):
        pad = Pad(index=i, name=pad_name_from_path(f.text), raw_path=f.text)
        # parameters written as text between this sample and the next one
        if runs and f.stream == 0:
            nxt = found[i + 1].offset if i + 1 < len(found) and found[i + 1].stream == 0 else len(data)
            chunk = " ".join(t for off, t in runs if f.offset <= off < nxt)
            _apply_params(pad, sniff_params(chunk))
        pad.resolved = resolver.resolve(f.text, path.parent)
        kit.pads.append(pad)
    return kit


def _apply_params(pad: Pad, params: dict[str, float]) -> None:
    if "choke" in params and 1 <= params["choke"] <= 16:
        pad.choke = int(params["choke"])
    if "tune" in params and -48 <= params["tune"] <= 48:
        pad.tune = params["tune"]
    if "volume" in params and -70 <= params["volume"] <= 12:
        pad.volume_db = params["volume"]
    if "pan" in params:
        v = params["pan"]
        if abs(v) > 1:          # NI shows pan as -100..100
            v = v / 100.0
        if -1 <= v <= 1:
            pad.pan = v


# ------------------------------------------------------------- plain folders

def audio_files_in(folder: Path) -> list[Path]:
    return [p for p in folder.iterdir() if p.is_file() and p.suffix.lower() in AUDIO_EXTS]


def parse_sample_folder(folder: Path, sort: str = "keyword", name: str | None = None) -> list[Kit]:
    """One kit per 16 samples. sort = 'keyword' (kick, snare, ...) or 'name'."""
    folder = Path(folder)
    files = audio_files_in(folder)
    if sort == "keyword":
        files.sort(key=lambda p: (keyword_category(p.stem), natural_key(p.name)))
    else:
        files.sort(key=lambda p: natural_key(p.name))
    base = name or folder.name
    chunks = [files[i:i + PAD_COUNT] for i in range(0, len(files), PAD_COUNT)] or [[]]
    kits = []
    for n, chunk in enumerate(chunks):
        kname = base if len(chunks) == 1 else f"{base} {n + 1}"
        kit = Kit(name=kname, source=folder, source_type="folder")
        for i, f in enumerate(chunk):
            kit.pads.append(Pad(index=i, name=f.stem, raw_path=str(f), resolved=f))
        if not chunk:
            kit.warnings.append("Folder contains no audio files.")
        kits.append(kit)
    return kits


def apply_pad_order(kit: Kit, order: str) -> None:
    if order == "alphabetical":
        kit.pads.sort(key=lambda p: natural_key(p.name))
        kit.reindex()


# ------------------------------------------------------------------ discovery

def discover(inputs: list[Path]) -> list[tuple[str, Path]]:
    """Expand dropped files/folders into ('maschine'|'folder', path) jobs.

    A folder tree that contains Maschine files yields only those files (their
    Samples sub-folders are not turned into extra kits). A tree without Maschine
    files yields one job per directory that directly holds audio files.
    """
    jobs: list[tuple[str, Path]] = []
    seen: set[Path] = set()

    def add(kind: str, p: Path):
        rp = p.resolve()
        if rp not in seen:
            seen.add(rp)
            jobs.append((kind, p))

    for inp in inputs:
        inp = Path(inp)
        if inp.is_file():
            if inp.suffix.lower() in MASCHINE_EXTS:
                add("maschine", inp)
            elif inp.suffix.lower() in AUDIO_EXTS:
                add("folder", inp.parent)
            continue
        if not inp.is_dir():
            continue
        mfiles = sorted((p for p in inp.rglob("*") if p.is_file() and p.suffix.lower() in MASCHINE_EXTS),
                        key=lambda p: natural_key(str(p)))
        if mfiles:
            for p in mfiles:
                add("maschine", p)
        else:
            dirs = [inp] + sorted((d for d in inp.rglob("*") if d.is_dir()), key=lambda d: natural_key(str(d)))
            for d in dirs:
                if audio_files_in(d):
                    add("folder", d)
    return jobs


def load_job(kind: str, path: Path, resolver: Resolver, folder_sort: str = "keyword",
             pad_order: str = "maschine") -> list[Kit]:
    if kind == "maschine":
        kits = [parse_maschine_file(path, resolver)]
    else:
        kits = parse_sample_folder(path, sort=folder_sort)
    for k in kits:
        apply_pad_order(k, pad_order)
    return kits
