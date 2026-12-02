"""ITU-R BS.1770-4 loudness, EBU R128 LRA (Tech 3342) and 4x-oversampled true peak."""
from __future__ import annotations

import math

import numpy as np
from scipy import signal

ABS_GATE = -70.0


def k_weighting_sos(fs: float) -> np.ndarray:
    """Two-stage K-weighting (shelf + RLB high-pass) for any sample rate, as SOS."""
    # Stage 1: high shelf
    f0, G, Q = 1681.974450955533, 3.999843853973347, 0.7071752369554196
    K = math.tan(math.pi * f0 / fs)
    Vh = 10 ** (G / 20.0)
    Vb = Vh ** 0.4996667741545416
    a0 = 1.0 + K / Q + K * K
    b1 = [(Vh + Vb * K / Q + K * K) / a0, 2.0 * (K * K - Vh) / a0, (Vh - Vb * K / Q + K * K) / a0]
    a1 = [1.0, 2.0 * (K * K - 1.0) / a0, (1.0 - K / Q + K * K) / a0]
    # Stage 2: high-pass
    f0, Q = 38.13547087602444, 0.5003270373238773
    K = math.tan(math.pi * f0 / fs)
    d = 1.0 + K / Q + K * K
    b2 = [1.0, -2.0, 1.0]
    a2 = [1.0, 2.0 * (K * K - 1.0) / d, (1.0 - K / Q + K * K) / d]
    return np.array([b1 + a1, b2 + a2])


def _as_2d(x: np.ndarray) -> np.ndarray:
    x = np.asarray(x, dtype=np.float64)
    return x[:, None] if x.ndim == 1 else x


def _block_powers(x: np.ndarray, fs: float, win_s: float, hop_s: float) -> np.ndarray:
    """Mean-square per block of the K-weighted signal, summed over channels (weight 1.0)."""
    y = signal.sosfilt(k_weighting_sos(fs), _as_2d(x), axis=0)
    win, hop = int(round(win_s * fs)), int(round(hop_s * fs))
    n = y.shape[0]
    if n < win:
        return np.array([np.mean(y ** 2, axis=0).sum()]) if n else np.array([])
    sq = np.concatenate([np.zeros((1, y.shape[1])), np.cumsum(y ** 2, axis=0)])
    starts = np.arange(0, n - win + 1, hop)
    ms = (sq[starts + win] - sq[starts]) / win
    return ms.sum(axis=1)


def _lufs(power):
    with np.errstate(divide="ignore"):
        return -0.691 + 10.0 * np.log10(power)


def integrated(x: np.ndarray, fs: float) -> float:
    p = _block_powers(x, fs, 0.4, 0.1)
    if p.size == 0:
        return -math.inf
    l = _lufs(p)
    p = p[l > ABS_GATE]
    if p.size == 0:
        return -math.inf
    rel = _lufs(p.mean()) - 10.0
    p = p[_lufs(p) > rel]
    return float(_lufs(p.mean())) if p.size else -math.inf


def momentary_series(x, fs):
    return _lufs(_block_powers(x, fs, 0.4, 0.1))


def short_term_series(x, fs):
    return _lufs(_block_powers(x, fs, 3.0, 0.1))


def loudness_range(x, fs) -> float:
    st = short_term_series(x, fs)
    st = st[np.isfinite(st) & (st > ABS_GATE)]
    if st.size < 2:
        return 0.0
    rel = _lufs(np.mean(10 ** ((st + 0.691) / 10.0))) - 20.0
    st = st[st > rel]
    if st.size < 2:
        return 0.0
    return float(np.percentile(st, 95) - np.percentile(st, 10))


def true_peak_db(x: np.ndarray, oversample: int = 4) -> float:
    x = _as_2d(x)
    peak = 0.0
    for ch in range(x.shape[1]):
        up = signal.resample_poly(x[:, ch], oversample, 1)
        peak = max(peak, float(np.max(np.abs(up))) if up.size else 0.0)
    return 20.0 * math.log10(peak) if peak > 0 else -math.inf


def sample_peak_db(x) -> float:
    p = float(np.max(np.abs(x))) if np.size(x) else 0.0
    return 20.0 * math.log10(p) if p > 0 else -math.inf


def clip_count(x, threshold: float = 0.999) -> int:
    return int(np.count_nonzero(np.abs(x) >= threshold))


def rms_db(x) -> float:
    r = float(np.sqrt(np.mean(np.asarray(x, dtype=np.float64) ** 2))) if np.size(x) else 0.0
    return 20.0 * math.log10(r) if r > 0 else -math.inf
