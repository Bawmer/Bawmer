"""Spectral balance (6 bands) and stereo image metrics."""
from __future__ import annotations

import math

import numpy as np
from scipy import signal

from . import loudness

BANDS = [
    ("sub", 20.0, 60.0),
    ("low", 60.0, 250.0),
    ("low_mid", 250.0, 1000.0),
    ("mid", 1000.0, 4000.0),
    ("presence", 4000.0, 8000.0),
    ("air", 8000.0, 20000.0),
]


def band_shares(x: np.ndarray, fs: float) -> dict[str, float]:
    """Share of total 20 Hz–20 kHz power per band, in percent (mid signal)."""
    x = loudness._as_2d(x)
    mid = x.mean(axis=1)
    if mid.size < 64:
        return {b[0]: 0.0 for b in BANDS}
    f, pxx = signal.welch(mid, fs=fs, nperseg=min(8192, mid.size), scaling="spectrum")
    total_mask = (f >= 20) & (f < min(20000.0, fs / 2))
    total = float(pxx[total_mask].sum()) or 1e-30
    out = {}
    for name, lo, hi in BANDS:
        m = (f >= lo) & (f < min(hi, fs / 2))
        out[name] = round(100.0 * float(pxx[m].sum()) / total, 2)
    return out


def correlation(l: np.ndarray, r: np.ndarray) -> float:
    den = math.sqrt(float(np.dot(l, l)) * float(np.dot(r, r)))
    return float(np.dot(l, r) / den) if den > 0 else 1.0


def _bandpass(x, fs, lo, hi):
    hi = min(hi, fs / 2 * 0.95)
    if lo <= 20.0:
        sos = signal.butter(4, hi, btype="lowpass", fs=fs, output="sos")
    else:
        sos = signal.butter(4, [lo, hi], btype="bandpass", fs=fs, output="sos")
    return signal.sosfiltfilt(sos, x, axis=0)


def stereo(x: np.ndarray, fs: float) -> dict:
    x = loudness._as_2d(x)
    if x.shape[1] < 2:
        return {"correlation": 1.0, "side_mid_db": -math.inf, "mono_fold_loss_db": 0.0,
                "per_band_correlation": {}, "low_end_mono": {"ok": True, "correlation": 1.0}}
    l, r = x[:, 0], x[:, 1]
    m, s = (l + r) / 2.0, (l - r) / 2.0
    em, es = float(np.dot(m, m)), float(np.dot(s, s))
    side_mid = 10 * math.log10(es / em) if em > 0 and es > 0 else (-math.inf if es == 0 else math.inf)
    st = loudness.integrated(x, fs)
    mono = loudness.integrated(np.column_stack([m, m]), fs)
    fold = (st - mono) if math.isfinite(st) and math.isfinite(mono) else 0.0
    per_band = {}
    for name, lo, hi in BANDS:
        if lo >= fs / 2:
            continue
        b = _bandpass(x, fs, lo, hi)
        per_band[name] = round(correlation(b[:, 0], b[:, 1]), 3)
    lowp = _bandpass(x, fs, 0.0, 120.0)
    lc = correlation(lowp[:, 0], lowp[:, 1])
    lm, ls = (lowp[:, 0] + lowp[:, 1]) / 2, (lowp[:, 0] - lowp[:, 1]) / 2
    lsm = 10 * math.log10(float(np.dot(ls, ls)) / float(np.dot(lm, lm))) \
        if float(np.dot(lm, lm)) > 0 and float(np.dot(ls, ls)) > 0 else -math.inf
    return {
        "correlation": round(correlation(l, r), 3),
        "side_mid_db": round(side_mid, 2) if math.isfinite(side_mid) else side_mid,
        "mono_fold_loss_db": round(max(0.0, fold), 2),
        "per_band_correlation": per_band,
        "low_end_mono": {"ok": bool(lc > 0.9 and lsm < -12.0), "correlation": round(lc, 3),
                         "side_mid_db": round(lsm, 2) if math.isfinite(lsm) else lsm},
    }
