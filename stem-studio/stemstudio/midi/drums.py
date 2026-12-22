"""Drum stems to MIDI: transient detection with velocity from the measured hit level."""
from __future__ import annotations

import numpy as np
from scipy.ndimage import maximum_filter1d, median_filter, uniform_filter1d
from scipy.signal import butter, sosfilt, sosfiltfilt

from .notes import Note

HOP = 64

# band used for detection (Hz), shortest time between two hits (s)
VOICES = {
    "kick": ((35, 180), 0.070),
    "snare": ((150, 9000), 0.055),
    "hh": ((5000, 16000), 0.045),
    "toms": ((60, 500), 0.070),
    "cymbals": ((3000, 16000), 0.120),
}
DEFAULT = ((120, 14000), 0.050)


def transcribe_drums(mono: np.ndarray, sr: int, stem: str, note: int, sensitivity: float = 0.5) -> list[Note]:
    (lo, hi), gap = VOICES.get(stem, DEFAULT)
    if len(mono) < sr // 10 or np.abs(mono).max() < 1e-4:
        return []
    x = sosfiltfilt(butter(4, (lo, min(hi, sr * 0.45)), "bandpass", fs=sr, output="sos"), mono)

    frames = len(x) // HOP
    fps = sr / HOP
    power = (x[: frames * HOP].reshape(frames, HOP) ** 2).mean(axis=1)
    smooth = max(3, round(0.006 * fps))
    level = 10 * np.log10(uniform_filter1d(power, smooth) + 1e-10)
    loud = np.percentile(level[level > level.max() - 40], 98)
    floor = loud - 24 - 20 * sensitivity
    clipped = np.maximum(level, floor)

    # Rise above the loudest moment of the recent past, so ripple on a ringing tail
    # (a long 808 or an undamped tom) does not count as a new hit.
    lag = max(1, round(0.012 * fps))
    past = max(lag + 1, round(0.035 * fps))
    recent = maximum_filter1d(clipped, past)
    recent = np.concatenate([np.full(past // 2 + lag, floor), recent])[:frames]
    rise = np.maximum(clipped - recent, 0)
    base = median_filter(rise, size=round(0.15 * fps) | 1)
    threshold = np.maximum(9 - 7 * sensitivity, 2.5 * base)
    distance = max(1, round(gap * fps))
    peaks = np.flatnonzero((rise == maximum_filter1d(rise, 2 * distance + 1)) & (rise > threshold))

    # Timing comes from the full-band envelope: the zero-phase band-pass smears backwards.
    wide = sosfilt(butter(2, 30, "highpass", fs=sr, output="sos"), mono)[: frames * HOP]
    attack = np.sqrt((wide.reshape(frames, HOP) ** 2).mean(axis=1))

    hits: list[Note] = []
    last = -distance
    for p in peaks:
        if p - last < distance:
            continue
        last = p
        peak = level[p: p + round(0.03 * fps) + 1].max()
        # Attack start: last frame before the climb passes 15 % of the way to the hit's peak.
        a0, a1 = max(0, p - round(0.025 * fps)), p + round(0.012 * fps) + 1
        segment = attack[a0:a1]
        low = segment[: round(0.012 * fps)].min()
        above = np.flatnonzero(segment > low + 0.15 * (segment.max() - low))
        start = a0 + (int(above[0]) if len(above) else 0)
        velocity = int(np.clip(round(112 * 10 ** ((peak - loud) / 45)), 1, 127))
        t = start * HOP / sr
        hits.append(Note(t, t + 0.06, _articulation(stem, note, level, p, peak, fps), velocity))
    hits = _drop_rebounds(hits, stem)
    for a, b in zip(hits, hits[1:]):
        a.end = min(a.end, b.start)
    return hits


def _drop_rebounds(hits: list[Note], stem: str) -> list[Note]:
    """Heads bounce and rooms answer: a much softer hit right after a loud one is its tail."""
    if stem not in ("kick", "snare", "toms"):
        return hits
    kept: list[Note] = []
    for h in hits:
        if kept and h.start - kept[-1].start < 0.14 and h.velocity < 0.7 * kept[-1].velocity:
            continue
        kept.append(h)
    return kept


def _articulation(stem: str, note: int, level: np.ndarray, p: int, peak: float, fps: float) -> int:
    """Open hi-hats still ring 120 ms after the hit."""
    if stem != "hh":
        return note
    tail = level[p + round(0.11 * fps): p + round(0.14 * fps)]
    return 46 if len(tail) and tail.mean() > peak - 9 else note
