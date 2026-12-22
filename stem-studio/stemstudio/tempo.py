from __future__ import annotations

import numpy as np
import soxr


def estimate_bpm(audio44: np.ndarray) -> float | None:
    """Steady tempo of the song in 70-180 BPM, or None when there is no clear pulse."""
    import librosa

    sr = 22050
    mono = soxr.resample(audio44.mean(axis=0), 44100, sr)
    if len(mono) < sr * 4 or np.abs(mono).max() < 1e-4:
        return None
    hop = 256
    envelope = librosa.onset.onset_strength(y=mono, sr=sr, hop_length=hop)
    _, beats = librosa.beat.beat_track(onset_envelope=envelope, sr=sr, hop_length=hop, trim=False)
    if len(beats) < 8:
        return None
    # The tracker's own tempo is quantised to its lag grid. Refine: find the period whose
    # comb collects the most onset energy across the whole song.
    guess = 60 * sr / hop / np.median(np.diff(beats))
    envelope = np.maximum(envelope - np.median(envelope), 0)
    t = np.arange(len(envelope)) * hop / sr
    coarse = _best(envelope, t, np.arange(guess * 0.96, guess * 1.04, 0.02))
    bpm = _best(envelope, t, np.arange(coarse - 0.03, coarse + 0.03, 0.001))
    while bpm < 70:
        bpm *= 2
    while bpm >= 180:
        bpm /= 2
    nearest = round(bpm)
    return float(nearest) if abs(bpm - nearest) < 0.04 else round(float(bpm), 3)


def _best(envelope: np.ndarray, t: np.ndarray, candidates: np.ndarray) -> float:
    active = envelope > 0
    e, times = envelope[active], t[active]
    scores = [abs(np.dot(e, np.exp(-2j * np.pi * b / 60 * times))) +
              0.5 * abs(np.dot(e, np.exp(-4j * np.pi * b / 60 * times))) for b in candidates]
    return float(candidates[int(np.argmax(scores))])
