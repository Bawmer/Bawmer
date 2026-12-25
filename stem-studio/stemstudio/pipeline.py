"""One job: mix in, up to 18 aligned stems + MIDI + DAW session out."""
from __future__ import annotations

import gc
import json
import logging
import re
import shutil
import tempfile
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable

import numpy as np
import torch

from . import audio, chords, models, reaper, separate, stems
from .midi import bleed, piano, transcribe
from .midi.notes import Performance
from .midi.writer import write_chords, write_midi
from .stems import KIT, RESIDUAL, STEMS
from .tempo import estimate_bpm

log = logging.getLogger(__name__)
COLORS = {
    "Vocals": "#e8618c", "Drums": "#e5a03b", "Percussion": "#c9b458", "Bass": "#8b7be8", "Guitar": "#5fae6b",
    "Keys": "#4aa3df", "Synth": "#3fbfb0", "Strings": "#c77dd1", "Winds": "#dd7a4f", "Rest": "#8a909c",
}
CHORD_COLOR = "#eceded"
SILENT_DB = -45.0  # loudest moment of a stem relative to the loudest moment of the mix


class Cancelled(Exception):
    pass


@dataclass
class Settings:
    stems: list[str] = field(default_factory=lambda: list(stems.PRESETS["Full session (18)"]))
    quality: str = "studio"
    format: str = "wav24"
    midi: bool = True
    bends: bool = False
    sensitivity: float = 0.5
    bpm: float | None = None
    device: str = "auto"

    def __post_init__(self):
        self.stems = stems.validate(self.stems)
        if self.quality not in separate.QUALITY:
            raise ValueError("Unknown quality.")
        if self.format not in audio.FORMATS:
            raise ValueError("Unknown file format.")
        if self.bpm is not None and not 20 <= self.bpm <= 400:
            raise ValueError("Tempo must be between 20 and 400 BPM.")
        if not 0 <= self.sensitivity <= 1:
            raise ValueError("MIDI sensitivity must be between 0 and 1.")


def safe_name(text: str) -> str:
    text = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "_", text).strip(" .")[:80].rstrip(" .")  # Windows drops them from folder names
    if re.fullmatch(r"(?i)con|prn|aux|nul|com\d|lpt\d", text):
        text += "_"
    return text or "Untitled"


def _fresh_dir(root: Path, name: str) -> Path:
    root.mkdir(parents=True, exist_ok=True)
    for i in range(1, 10000):
        d = root / (name if i == 1 else f"{name} ({i})")
        try:
            d.mkdir()
            return d
        except FileExistsError:
            continue
    raise RuntimeError("Could not create an output folder.")


# The published lead-vocal checkpoint answers 6 dB too loud: fitted against the vocal
# checkpoint on real songs its gain is 0.5, the backing one is 1.0.
LEAD_GAIN = 0.5


def split_vocals(vocal: np.ndarray, lead: np.ndarray, back: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Share the complete vocal between lead and backing.

    The vocal checkpoint is far more accurate than lead + backing added together, so it
    sets the total and the other two only decide who gets what (a Wiener mask). The two
    results sum exactly to `vocal`.
    """
    size, hop, n = 4096, 1024, vocal.shape[1]
    window = torch.hann_window(size)
    block = hop * 2048  # work in ~48 s blocks with a guard, to bound memory
    guard = hop * 8
    result = np.empty_like(vocal)

    def spec(x: np.ndarray) -> torch.Tensor:
        return torch.stft(torch.from_numpy(np.ascontiguousarray(x)), size, hop, window=window, return_complex=True)

    for start in range(0, n, block):
        a, b = max(0, start - guard), min(n, start + block + guard)
        pad = max(0, size - (b - a))  # very short tail
        v, l, k = (np.pad(x[:, a:b], ((0, 0), (0, pad))) for x in (vocal, lead, back))
        lead_power = (spec(l).abs() * LEAD_GAIN) ** 2
        back_power = spec(k).abs() ** 2
        mask = lead_power / (lead_power + back_power + 1e-12)
        y = torch.istft(spec(v) * mask, size, hop, window=window, length=v.shape[1]).numpy()
        end = min(n, start + block)
        result[:, start:end] = y[:, start - a: end - a]
    return result, vocal - result


class _Scratch:
    """Raw float32 stems on disk, so an hour-long set does not need 18x its size in RAM."""

    def __init__(self, folder: Path, names, length: int):
        self.folder, self.names, self.length = folder, list(names), length
        self.files: dict = {}

    def open(self) -> Callable[[str, np.ndarray], None]:
        self.close()
        self.files = {n: open(self.folder / f"{n}.raw", "wb") for n in self.names}
        return lambda name, block: self.files[name].write(block.T.astype(np.float32).tobytes())

    def close(self) -> None:
        for f in self.files.values():
            f.close()
        self.files = {}

    def replace(self, name: str, data: np.ndarray) -> None:
        data.T.astype(np.float32).tofile(self.folder / f"{name}.raw")

    def load(self, name: str) -> np.ndarray:
        return np.fromfile(self.folder / f"{name}.raw", np.float32).reshape(-1, 2).T


def run(source: Path, title: str, out_root: Path, settings: Settings,
        progress: Callable[[float, str], None] = lambda f, m: None,
        stop: threading.Event | None = None) -> dict:
    """Process one song. Returns the session description that is also saved as session.json."""

    def cancelled() -> None:
        if stop is not None and stop.is_set():
            raise Cancelled()

    def stage(a: float, b: float, message: str) -> Callable[[float], None]:
        progress(a, message)
        return lambda f: progress(a + (b - a) * f, message)

    started = time.monotonic()
    device = separate.pick_device(settings.device)
    stage(0, 0, "Reading audio")
    mix, sr = audio.read(source)
    n = mix.shape[1]
    if n < sr:
        raise ValueError("The file is shorter than one second.")
    mix44 = audio.resample(mix, sr, audio.MODEL_SR)
    heads_needed = stems.required_heads(settings.stems)
    models.ensure(heads_needed, lambda f, m: progress(0.01 + 0.14 * f, m), cancelled)

    folder = _fresh_dir(out_root, safe_name(title))
    try:
        # Next to the output, not in the system temp folder: a studio drive has the room.
        with tempfile.TemporaryDirectory(dir=folder, prefix=".work-") as tmp:
            scratch = _Scratch(Path(tmp), heads_needed, mix44.shape[1])
            try:
                tick = stage(0.15, 0.70, f"Separating {len(settings.stems)} stems")
                heads = {h: models.load_head(h) for h in heads_needed}
                trunk = models.load_trunk()
                chunk = separate.run(mix44, trunk, heads, scratch.open, device, separate.QUALITY[settings.quality],
                                     tick, cancelled)
            finally:
                scratch.close()
            del heads, trunk
            _free(device)
            return _export(folder, title, mix, mix44, sr, scratch, settings, device, stage, cancelled,
                           {"chunk_seconds": chunk / audio.MODEL_SR, "started": started})
    except BaseException:
        shutil.rmtree(folder, ignore_errors=True)  # only ever the folder created above
        raise


def _free(device: torch.device) -> None:
    gc.collect()
    if device.type == "cuda":
        torch.cuda.empty_cache()


def _export(folder: Path, title, mix, mix44, sr, scratch, settings: Settings, device, stage, cancelled, info) -> dict:
    n = mix.shape[1]
    ext = audio.FORMATS[settings.format][0]
    (folder / "Audio").mkdir()

    if {"lead-vocal", "back-vocal"} & set(settings.stems):
        lead, back = split_vocals(*(scratch.load(v) for v in ("vocal", "lead-vocal", "back-vocal")))
        scratch.replace("lead-vocal", lead)
        scratch.replace("back-vocal", back)
        del lead, back

    def stem44(stem: str) -> np.ndarray:
        if stem == "cymbals":  # what the kit still contains without its close mics
            kit = scratch.load("drums")
            for part in KIT:
                if part != "cymbals":
                    kit -= scratch.load(part)
            return kit
        return scratch.load(stem)

    # First pass: residual at the project rate and the level needed to fit integer formats.
    tick = stage(0.70, 0.78, "Checking levels")
    residual = mix.astype(np.float64)
    peak = float(np.abs(mix).max())
    reference = audio.loudest_db(mix, sr)
    level = {}
    for i, stem in enumerate(settings.stems):
        cancelled()
        y = audio.resample(stem44(stem), audio.MODEL_SR, sr, n)
        residual -= y
        peak = max(peak, float(np.abs(y).max()))
        level[stem] = audio.loudest_db(y, sr) - reference
        tick((i + 1) / len(settings.stems))
    residual = residual.astype(np.float32)
    peak = max(peak, float(np.abs(residual).max()))
    level[RESIDUAL] = audio.loudest_db(residual, sr) - reference
    # One gain for every file: the stems still sum to the (equally trimmed) mix.
    gain = 1.0
    if settings.format != "wav32f" and peak > 0.999:
        gain = 0.999 / peak

    tick = stage(0.78, 0.86, "Writing audio")
    tracks = []
    for i, stem in enumerate([*settings.stems, RESIDUAL]):
        cancelled()
        if stem == RESIDUAL:
            y, label, group = residual, "Residual", "Rest"
        else:
            y = audio.resample(stem44(stem), audio.MODEL_SR, sr, n)
            label, group = STEMS[stem].label, STEMS[stem].group
        y = y * np.float32(gain)
        file = f"Audio/{i + 1:02d} {safe_name(label.replace(' / ', ' '))}.{ext}"
        audio.write(folder / file, y, sr, settings.format)
        tracks.append({
            "id": stem, "label": label, "group": group, "color": COLORS[group], "file": file, "midi": None,
            "notes": [], "peaks": audio.peaks(y), "level_db": round(level[stem], 1),
            "silent": level[stem] < SILENT_DB,
        })
        tick((i + 1) / (len(settings.stems) + 1))

    warnings: list[str] = []

    def attempt(what: str, work: Callable, fallback):
        """The stems are finished by now: a failing extra must not cost the user the whole job."""
        try:
            return work()
        except Cancelled:
            raise
        except Exception:
            log.exception("%s failed", what)
            warnings.append(f"{what} failed")
            return fallback

    stage(0.86, 0.88, "Finding the tempo")
    seconds = n / sr
    bpm, bpm_source = settings.bpm, "manual"
    if bpm is None:
        bpm, bpm_source = attempt("Tempo detection", lambda: estimate_bpm(mix44), None), "detected"
    if bpm is None:
        bpm, bpm_source = 120.0, "default"

    cancelled()
    stage(0.88, 0.90, "Finding the chords")
    harmony = attempt("Chord detection",
                      lambda: chords.detect(mix44, device, None if bpm_source == "default" else bpm), [])
    chord_file = None
    parts = {}

    if settings.midi:
        tick = stage(0.90, 0.99, "Transcribing MIDI")
        profiles = {}
        for i, track in enumerate(tracks):
            cancelled()
            stem = track["id"]
            if stem != RESIDUAL and STEMS[stem].midi and not track["silent"]:
                y = stem44(stem)
                profiles[stem] = bleed.profile(y)
                parts[stem] = attempt(
                    f"{track['label']} MIDI",
                    lambda stem=stem, y=y: transcribe(stem, y, device, settings.sensitivity, settings.bends, cancelled),
                    Performance())
            tick((i + 1) / len(tracks))
        piano.unload()
        _free(device)
        parts = {stem: perf for stem, perf in bleed.clean(parts, profiles).items() if perf.notes}
        for track in tracks:
            if track["id"] in parts:
                track["midi"] = f"MIDI/{Path(track['file']).stem}.mid"
                track["notes"] = [[round(x.start, 3), round(x.end, 3), x.pitch, x.velocity]
                                  for x in parts[track["id"]].notes]
        if parts or harmony:
            (folder / "MIDI").mkdir()
            for track in tracks:
                if track["midi"]:
                    write_midi(folder / track["midi"], {track["id"]: parts[track["id"]]}, bpm, seconds)
    for low in ("bass", "double-bass"):
        if low in parts:
            harmony = chords.add_bass(harmony, parts[low].notes)
            break
    key = chords.find_key(harmony)
    names = [(c.start, chords.label(c, key)) for c in harmony]
    if parts:
        write_midi(folder / "MIDI" / "00 All parts.mid", parts, bpm, seconds, names)
    if settings.midi and harmony:
        chord_file = "MIDI/00 Chords.mid"
        write_chords(folder / chord_file, chords.performance(harmony), bpm, seconds, names)

    name = safe_name(title)
    lanes = [{"name": t["label"], "file": t["file"], "color": t["color"], "midi": False, "muted": False}
             for t in tracks]
    lanes += [{"name": f"{t['label']} MIDI", "file": t["midi"], "color": t["color"], "midi": True, "muted": True}
              for t in tracks if t["midi"]]
    if chord_file:
        lanes.append({"name": "Chords MIDI", "file": chord_file, "color": CHORD_COLOR, "midi": True, "muted": True})
    reaper.write_project(folder / f"{name}.rpp", lanes, bpm, sr, seconds, names)

    session = {
        "title": title, "folder": str(folder), "sample_rate": sr, "samples": n, "duration": seconds,
        "bpm": bpm, "bpm_source": bpm_source, "gain_db": round(20 * float(np.log10(gain)), 2),
        "format": settings.format, "quality": settings.quality, "device": device.type,
        "chunk_seconds": info["chunk_seconds"], "elapsed": round(time.monotonic() - info["started"], 1),
        "key": str(key) if key else None, "chords_midi": chord_file,
        "chords": [{"start": round(c.start, 3), "end": round(c.end, 3), "name": text}
                   for c, (_, text) in zip(harmony, names)],
        "warnings": warnings, "tracks": tracks,
    }
    (folder / "session.json").write_text(json.dumps(session), encoding="utf-8")
    return session
