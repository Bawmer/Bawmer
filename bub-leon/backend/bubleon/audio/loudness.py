"""Loudness and peak measurement per ITU-R BS.1770-4 / EBU R128 (Tech 3341, Tech 3342).

* K-weighting: the two-stage pre-filter of BS.1770, designed for any sample rate from its analog
  prototype parameters (identical to the published 48 kHz coefficients at 48 kHz).
* Momentary (400 ms), short-term (3 s), integrated (gated: -70 LUFS absolute, -10 LU relative).
* Loudness range (LRA) per EBU Tech 3342: short-term values, -70 absolute / -20 LU relative gate,
  10th to 95th percentile.
* True peak: 4x oversampling (BS.1770-4 Annex 2 recommends >= 4x at 48 kHz).
"""
from __future__ import annotations

import math

import numpy as np
from scipy import signal

ABS_GATE = -70.0


def k_weighting_sos(sr: int) -> np.ndarray:
    # Stage 1: high shelf (head acoustics). Parameters from the BS.1770 reference design.
    f0, gain_db, q = 1681.974450955533, 3.999843853973347, 0.7071752369554196
    k = math.tan(math.pi * f0 / sr)
    vh = 10 ** (gain_db / 20)
    vb = vh ** 0.4996667741545416
    a0 = 1 + k / q + k * k
    b = [(vh + vb * k / q + k * k) / a0, 2 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0]
    a = [1.0, 2 * (k * k - 1) / a0, (1 - k / q + k * k) / a0]
    # Stage 2: RLB high-pass.
    f0, q = 38.13547087602444, 0.5003270373238773
    k = math.tan(math.pi * f0 / sr)
    a0 = 1 + k / q + k * k
    b2 = [1.0, -2.0, 1.0]
    a2 = [1.0, 2 * (k * k - 1) / a0, (1 - k / q + k * k) / a0]
    return np.array([b + a, b2 + a2])


def _channel_weights(n: int) -> np.ndarray:
    # L, R, C = 1.0; Ls, Rs = 1.41 (5.1 order L R C LFE Ls Rs; LFE excluded).
    if n == 6:
        return np.array([1.0, 1.0, 1.0, 0.0, 1.41, 1.41])
    return np.ones(n)


def _block_powers(x: np.ndarray, sr: int, block_s: float, hop_s: float) -> np.ndarray:
    """Weighted channel-summed mean-square per block (x already K-weighted)."""
    w = _channel_weights(x.shape[1])
    block, hop = int(round(block_s * sr)), int(round(hop_s * sr))
    if len(x) < block:
        return np.array([])
    sq = x ** 2
    csum = np.vstack([np.zeros((1, x.shape[1])), np.cumsum(sq, axis=0)])
    starts = np.arange(0, len(x) - block + 1, hop)
    ms = (csum[starts + block] - csum[starts]) / block
    return ms @ w


def _lufs(power: np.ndarray | float) -> np.ndarray | float:
    with np.errstate(divide="ignore"):
        return -0.691 + 10 * np.log10(np.maximum(power, 1e-20))


def k_weight(x: np.ndarray, sr: int) -> np.ndarray:
    return signal.sosfilt(k_weighting_sos(sr), x, axis=0)


def integrated_loudness(x: np.ndarray, sr: int, kw: np.ndarray | None = None) -> float:
    kw = k_weight(x, sr) if kw is None else kw
    p = _block_powers(kw, sr, 0.4, 0.1)
    if p.size == 0:
        return float("-inf")
    l = _lufs(p)
    p = p[l > ABS_GATE]
    if p.size == 0:
        return float("-inf")
    rel = _lufs(p.mean()) - 10.0
    p2 = p[_lufs(p) > rel]
    return float(_lufs(p2.mean())) if p2.size else float("-inf")


def momentary(x: np.ndarray, sr: int, kw: np.ndarray | None = None) -> np.ndarray:
    kw = k_weight(x, sr) if kw is None else kw
    return np.asarray(_lufs(_block_powers(kw, sr, 0.4, 0.1)))


def short_term(x: np.ndarray, sr: int, kw: np.ndarray | None = None) -> np.ndarray:
    kw = k_weight(x, sr) if kw is None else kw
    return np.asarray(_lufs(_block_powers(kw, sr, 3.0, 0.1)))


def loudness_range(st: np.ndarray) -> float:
    st = st[st > ABS_GATE]
    if st.size == 0:
        return 0.0
    power = 10 ** ((st + 0.691) / 10)
    rel = _lufs(power.mean()) - 20.0
    st = st[st > rel]
    if st.size < 2:
        return 0.0
    return float(np.percentile(st, 95) - np.percentile(st, 10))


def true_peak_dbtp(x: np.ndarray, sr: int, oversample: int | None = None) -> float:
    """True peak via polyphase oversampling (4x below 96 kHz, 2x at 96 kHz, none at >= 192 kHz)."""
    if oversample is None:
        oversample = 4 if sr < 96000 else 2 if sr < 192000 else 1
    peak = 0.0
    chunk = sr * 10
    for c in range(x.shape[1]):
        ch = x[:, c]
        for i in range(0, len(ch), chunk):
            seg = ch[max(0, i - 64): i + chunk + 64]
            up = signal.resample_poly(seg, oversample, 1, window=("kaiser", 8.0)) if oversample > 1 else seg
            peak = max(peak, float(np.max(np.abs(up))) if up.size else 0.0)
    return 20 * math.log10(peak) if peak > 0 else float("-inf")


def sample_peak_dbfs(x: np.ndarray) -> float:
    p = float(np.max(np.abs(x))) if x.size else 0.0
    return 20 * math.log10(p) if p > 0 else float("-inf")
