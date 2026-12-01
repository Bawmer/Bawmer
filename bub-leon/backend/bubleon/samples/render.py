"""Render drum MIDI to sample-accurate audio stems using the user's own one-shots.

The stems start at bar 1 (time zero) so they line up when placed at the project start in Cubase.
Sources are read-only; output always goes to a new file in the project folder.
"""
from __future__ import annotations

from math import gcd
from pathlib import Path

import numpy as np
from scipy import signal

from ..audio.io import read_audio, write_wav
from ..engine.midifile import Note

# GM pitch -> sample category
PITCH_CATEGORY = {36: "kick", 39: "clap", 38: "snare", 42: "closed_hat", 44: "closed_hat", 46: "open_hat",
                  70: "shaker", 37: "percussion", 62: "percussion", 64: "percussion", 75: "percussion",
                  56: "percussion", 41: "tom", 45: "tom", 48: "tom", 49: "cymbal", 51: "cymbal"}


def load_oneshot(path: str, sr: int, max_s: float = 4.0) -> np.ndarray:
    data, src_sr = read_audio(path, max_seconds=max_s)
    if data.shape[1] == 1:
        data = np.repeat(data, 2, axis=1)
    data = data[:, :2]
    if src_sr != sr:
        g = gcd(sr, src_sr)
        data = signal.resample_poly(data, sr // g, src_sr // g, axis=0)
    # 2 ms fade-out guard against clicks at truncation
    fade = min(len(data), int(0.002 * sr))
    if fade:
        data[-fade:] *= np.linspace(1, 0, fade)[:, None]
    return data


def render_stem(notes: list[Note], sample: np.ndarray, bpm: float, sr: int, total_beats: float,
                choke: bool = False) -> np.ndarray:
    frames = int(total_beats * 60 / bpm * sr) + len(sample) + 1
    out = np.zeros((frames, 2))
    spb = 60.0 / bpm * sr
    starts = sorted(notes, key=lambda n: n.start)
    for i, n in enumerate(starts):
        pos = int(round(n.start * spb))
        gain = (n.velocity / 127.0) ** 1.6
        seg = sample
        if choke and i + 1 < len(starts):        # e.g. open hats choked by the next hit
            limit = int(round(starts[i + 1].start * spb)) - pos
            seg = sample[: max(0, limit)]
        end = min(frames, pos + len(seg))
        out[pos:end] += seg[: end - pos] * gain
    return out


def render_drum_stems(tracks: dict[str, list[Note]], samples: dict[str, str], bpm: float, total_beats: float,
                      out_dir: Path, prefix: str, sr: int = 48000) -> dict[str, dict]:
    """tracks: name -> notes (GM pitches). samples: category -> file path. Returns category -> stem info."""
    by_cat: dict[str, list[Note]] = {}
    for notes in tracks.values():
        for n in notes:
            cat = PITCH_CATEGORY.get(n.pitch)
            if cat and cat in samples:
                by_cat.setdefault(cat, []).append(n)
    results = {}
    for cat, notes in by_cat.items():
        one = load_oneshot(samples[cat], sr)
        audio = render_stem(notes, one, bpm, sr, total_beats, choke=(cat == "open_hat"))
        peak = float(np.max(np.abs(audio))) or 1.0
        if peak > 0.89:  # keep -1 dBFS headroom on each stem; gain is reported, not hidden
            audio *= 0.89 / peak
        path = out_dir / f"{prefix}_{cat}.wav"
        k = 2
        while path.exists():
            path = out_dir / f"{prefix}_{cat}_{k}.wav"
            k += 1
        write_wav(path, audio, sr)
        results[cat] = {"path": str(path), "source": samples[cat], "hits": len(notes),
                        "normalised_gain_db": round(20 * np.log10(min(1.0, 0.89 / peak)), 2)}
    return results
