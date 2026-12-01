"""Per-sample audio features: level, spectrum, transients, tempo, key, similarity vector."""
from __future__ import annotations

import math
from dataclasses import asdict, dataclass

import numpy as np
from scipy import signal

# Krumhansl-Schmuckler key profiles.
_MAJOR = np.array([6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88])
_MINOR = np.array([6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17])
_NOTE = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
N_FEAT_BANDS = 24


@dataclass
class SampleFeatures:
    duration_s: float
    sample_rate: int
    channels: int
    peak_db: float
    rms_db: float
    centroid_hz: float
    low_ratio: float          # energy share below 150 Hz
    high_ratio: float         # energy share above 5 kHz
    transient: float          # attack sharpness 0..1
    decay_s: float            # time to fall 30 dB below peak envelope
    bpm: float | None
    bpm_confidence: float
    key: str | None
    key_confidence: float
    tonalness: float          # 0 noise .. 1 pitched
    vector: list[float]       # log band energies for similarity

    def to_dict(self) -> dict:
        return asdict(self)


def _db(v: float) -> float:
    return 20 * math.log10(v) if v > 1e-12 else -120.0


def estimate_bpm(mono: np.ndarray, sr: int) -> tuple[float | None, float]:
    duration = len(mono) / sr
    if duration < 1.5:
        return None, 0.0
    hop = 512
    frames = len(mono) // hop
    env = np.sqrt(np.mean(mono[: frames * hop].reshape(frames, hop) ** 2, axis=1))
    onset = np.maximum(0, np.diff(np.log1p(1000 * env)))
    if onset.sum() <= 0:
        return None, 0.0
    onset = onset - onset.mean()
    ac = np.correlate(onset, onset, mode="full")[len(onset) - 1:]
    fps = sr / hop
    lo, hi = int(fps * 60 / 200), int(fps * 60 / 60)
    if hi >= len(ac) or lo >= hi:
        return None, 0.0
    seg = ac[lo:hi]
    # weight towards 90-150 BPM region (octave-error resistance)
    lags = np.arange(lo, hi)
    bpms = 60 * fps / lags
    weight = np.exp(-0.5 * (np.log2(bpms / 120)) ** 2 / 0.5 ** 2)
    idx = int(np.argmax(seg * weight))
    lag = lags[idx]
    # parabolic interpolation for sub-frame accuracy
    if 0 < idx < len(seg) - 1:
        a, b, c = seg[idx - 1], seg[idx], seg[idx + 1]
        denom = a - 2 * b + c
        if denom != 0:
            lag = lag + 0.5 * (a - c) / denom
    bpm = 60 * fps / lag
    conf = float(max(0.0, min(1.0, seg[idx] / (ac[0] + 1e-9))))
    # Loops are usually an integer number of bars: snap if the length implies a clean tempo.
    for bars in (1, 2, 4, 8, 16):
        cand = 60 * 4 * bars / duration
        if 60 <= cand <= 200 and abs(cand - bpm) / bpm < 0.03:
            bpm, conf = cand, max(conf, 0.6)
            break
    return round(float(bpm), 2), round(conf, 3)


def estimate_key(mono: np.ndarray, sr: int) -> tuple[str | None, float, float]:
    if len(mono) < sr * 0.5:
        return None, 0.0, 0.0
    nfft = 8192
    f, _, z = signal.stft(mono[: sr * 30], fs=sr, nperseg=nfft, noverlap=nfft // 2)
    mag = np.abs(z).mean(axis=1)
    sel = (f > 55) & (f < 2000)
    if mag[sel].sum() <= 0:
        return None, 0.0, 0.0
    midi = 69 + 12 * np.log2(f[sel] / 440.0)
    chroma = np.zeros(12)
    np.add.at(chroma, np.round(midi).astype(int) % 12, mag[sel])
    chroma /= chroma.sum()
    flat = float(np.exp(np.mean(np.log(mag[sel] + 1e-12))) / (np.mean(mag[sel]) + 1e-12))
    tonal = float(max(0.0, min(1.0, 1 - flat * 2)))
    best, best_r, second = None, -2.0, -2.0
    for tonic in range(12):
        for profile, mode in ((_MAJOR, "major"), (_MINOR, "minor")):
            r = float(np.corrcoef(np.roll(profile, tonic), chroma)[0, 1])
            if r > best_r:
                second, best_r, best = best_r, r, f"{_NOTE[tonic]} {mode}"
            elif r > second:
                second = r
    conf = max(0.0, min(1.0, (best_r - second) * 5)) * tonal
    if conf < 0.2:      # unpitched or ambiguous material: report no key rather than a guess
        return None, round(conf, 3), round(tonal, 3)
    return best, round(conf, 3), round(tonal, 3)


def compute_features(x: np.ndarray, sr: int) -> SampleFeatures:
    mono = x.mean(axis=1) if x.ndim == 2 else x
    n = len(mono)
    dur = n / sr
    peak = float(np.max(np.abs(mono))) if n else 0.0
    rms = math.sqrt(float(np.mean(mono ** 2))) if n else 0.0
    spec = np.abs(np.fft.rfft(mono[: min(n, sr * 20)] * np.hanning(min(n, sr * 20)))) ** 2 if n > 32 else np.zeros(2)
    freqs = np.fft.rfftfreq(min(n, sr * 20), 1 / sr) if n > 32 else np.zeros(2)
    total = float(spec.sum()) + 1e-20
    centroid = float((freqs * spec).sum() / total)
    low = float(spec[freqs < 150].sum() / total)
    high = float(spec[freqs > 5000].sum() / total)
    edges = np.geomspace(30, min(18000, sr / 2 - 1), N_FEAT_BANDS + 1)
    vec = []
    for a, b in zip(edges[:-1], edges[1:]):
        e = float(spec[(freqs >= a) & (freqs < b)].sum() / total)
        vec.append(round(10 * math.log10(e + 1e-9), 3))
    # envelope-based attack and decay
    hop = max(1, int(sr * 0.002))
    frames = max(1, n // hop)
    env = np.sqrt(np.mean(mono[: frames * hop].reshape(frames, hop) ** 2, axis=1)) if n >= hop else np.array([peak])
    pk_i = int(np.argmax(env))
    attack_s = pk_i * hop / sr
    transient = float(max(0.0, min(1.0, 1 - attack_s / 0.05)))
    thresh = env[pk_i] * 10 ** (-30 / 20)
    after = np.where(env[pk_i:] < thresh)[0]
    decay = (after[0] * hop / sr) if after.size else dur - attack_s
    bpm, bconf = estimate_bpm(mono, sr)
    key, kconf, tonal = estimate_key(mono, sr)
    return SampleFeatures(round(dur, 4), sr, x.shape[1] if x.ndim == 2 else 1, round(_db(peak), 2), round(_db(rms), 2),
                          round(centroid, 1), round(low, 4), round(high, 4), round(transient, 3), round(decay, 4),
                          bpm, bconf, key, kconf, tonal, vec)
