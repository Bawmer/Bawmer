"""Measurement protocol: identical metrics for every capture so results compare."""
from __future__ import annotations

import json
import math
import time
import uuid
from pathlib import Path

import numpy as np

from . import loudness, spectral
from .profiles import PROFILES, BAND_TARGETS

__all__ = ["measure_array", "measure_file", "MeasurementStore", "PROFILES", "BAND_TARGETS"]


def _r(v, nd=2):
    if v is None or (isinstance(v, float) and not math.isfinite(v)):
        return None if v is None else (-999.0 if v < 0 else 999.0)
    return round(float(v), nd)


def measure_array(x: np.ndarray, fs: float, preroll_s: float = 0.0) -> dict:
    x = np.asarray(x, dtype=np.float64)
    if x.ndim == 1:
        x = x[:, None]
    skip = int(round(preroll_s * fs))
    if 0 < skip < x.shape[0]:
        x = x[skip:]
    mom = loudness.momentary_series(x, fs)
    st = loudness.short_term_series(x, fs)
    integ = loudness.integrated(x, fs)
    tp = loudness.true_peak_db(x)
    sp = loudness.sample_peak_db(x)
    rms = loudness.rms_db(x)
    finite = lambda a: a[np.isfinite(a)]  # noqa: E731
    return {
        "duration_s": _r(x.shape[0] / fs, 3),
        "sample_rate": int(fs),
        "channels": int(x.shape[1]),
        "integrated_lufs": _r(integ),
        "short_term_max_lufs": _r(finite(st).max() if finite(st).size else -math.inf),
        "momentary_max_lufs": _r(finite(mom).max() if finite(mom).size else -math.inf),
        "lra_lu": _r(loudness.loudness_range(x, fs)),
        "true_peak_dbtp": _r(tp),
        "sample_peak_dbfs": _r(sp),
        "clip_count": loudness.clip_count(x),
        "plr_db": _r(tp - integ) if math.isfinite(tp) and math.isfinite(integ) else None,
        "crest_db": _r(sp - rms) if math.isfinite(sp) and math.isfinite(rms) else None,
        "bands_pct": spectral.band_shares(x, fs),
        "stereo": spectral.stereo(x, fs),
    }


def measure_file(path: str | Path, preroll_s: float = 0.0) -> dict:
    import soundfile as sf
    data, fs = sf.read(str(path), dtype="float64", always_2d=True)
    m = measure_array(data, fs, preroll_s)
    m["source"] = str(path)
    return m


class MeasurementStore:
    """Measurements persisted as ~/.bubleon/measurements/<id>.json"""

    def __init__(self, root: Path):
        self.root = root
        self.root.mkdir(parents=True, exist_ok=True)

    def save(self, metrics: dict, meta: dict | None = None) -> str:
        mid = "m_" + time.strftime("%Y%m%d_%H%M%S") + "_" + uuid.uuid4().hex[:6]
        doc = {"id": mid, "created": time.time(), "meta": meta or {}, "metrics": metrics}
        (self.root / f"{mid}.json").write_text(json.dumps(doc, indent=1), encoding="utf-8")
        return mid

    def get(self, mid: str) -> dict:
        p = self.root / f"{mid}.json"
        if not p.exists():
            raise KeyError(f"unknown measurement id {mid}")
        return json.loads(p.read_text(encoding="utf-8"))
