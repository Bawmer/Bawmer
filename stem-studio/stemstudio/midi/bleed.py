"""Cross-stem check: decide whether a transcribed note belongs to a stem or leaked into it.

Separation leaves faint copies of loud instruments in the other stems. A transcriber looking
at one stem cannot know that; comparing all stems at the same moment and frequency can.
"""
from __future__ import annotations

import numpy as np

from ..stems import KIT, STEMS
from .notes import Note, Performance

HOP = 512
SIZE = 2048
SR = 44100
EDGES = np.geomspace(30, 16000, 41)
DRUM_LANES = {*KIT, "percussion", "congas", "tambourine", "triangle"}

# dB a hit may be below the rest of the kit in its own frequency range and still count.
# Snare and hi-hat share the top end with everything, so quiet ghost notes must survive there.
DRUM_MARGIN = {"kick": (30, 180, 15), "snare": (150, 9000, 15), "hh": (5000, 16000, 20), "toms": (60, 500, 9),
               "cymbals": (3000, 16000, 3), "percussion": (300, 14000, 9)}
NOTE_MARGIN = 10.0


def profile(audio44: np.ndarray) -> np.ndarray:
    """Power per frame in 40 logarithmic bands: small enough to keep for every stem."""
    mono = np.pad(audio44.mean(axis=0), SIZE // 2)
    count = 1 + (len(mono) - SIZE) // HOP
    bins = np.clip(np.round(EDGES / SR * SIZE).astype(int), 1, SIZE // 2)
    bins[1:] = np.maximum(bins[1:], bins[:-1] + 1)  # the lowest bands are narrower than one FFT bin
    window = np.hanning(SIZE).astype(np.float32)
    out = np.empty((count, len(EDGES) - 1), np.float32)
    frames = np.lib.stride_tricks.sliding_window_view(mono, SIZE)[::HOP]
    for i in range(0, count, 2048):
        power = np.abs(np.fft.rfft(frames[i: i + 2048] * window, axis=1)) ** 2
        out[i: i + 2048] = np.add.reduceat(power, bins, axis=1)[:, :-1]
    return out


def _level(p: np.ndarray, start: float, end: float, lo: float, hi: float) -> float:
    a = min(len(p) - 1, int(start * SR / HOP))
    b = max(a + 1, min(len(p), int(end * SR / HOP) + 1))
    bands = (EDGES[1:] > lo) & (EDGES[:-1] < hi)
    return 10 * np.log10(float(p[a:b][:, bands].sum(axis=1).max()) + 1e-12)


def _is_drum(stem: str) -> bool:
    return STEMS[stem].midi == "drum"


def clean(parts: dict[str, Performance], profiles: dict[str, np.ndarray]) -> dict[str, Performance]:
    out = {}
    index: dict[int, list[tuple[float, str, Note]]] = {}
    for stem, perf in parts.items():
        if not _is_drum(stem):
            for n in perf.notes:
                index.setdefault(n.pitch, []).append((n.start, stem, n))

    for stem, perf in parts.items():
        kept = []
        for n in perf.notes:
            if _is_drum(stem):
                lo, hi, margin = DRUM_MARGIN.get(stem, (300, 14000, 9))
                own = _level(profiles[stem], n.start, n.start + 0.04, lo, hi)
                rest = [_level(profiles[s], n.start, n.start + 0.04, lo, hi)
                        for s in profiles if s != stem and s in DRUM_LANES]
                leaked = bool(rest) and own < max(rest) - margin
            else:
                f0 = 440 * 2 ** ((n.pitch - 69) / 12)
                span = n.start, min(n.end, n.start + 0.4), f0 * 0.9, f0 * 4.5
                own = _level(profiles[stem], *span)
                twins = {s for t, s, _ in index[n.pitch] if s != stem and abs(t - n.start) < 0.07}
                leaked = any(own < _level(profiles[s], *span) - NOTE_MARGIN for s in twins)
            if not leaked:
                kept.append(n)
        out[stem] = Performance(kept, perf.pedal if kept else [])
    return out
