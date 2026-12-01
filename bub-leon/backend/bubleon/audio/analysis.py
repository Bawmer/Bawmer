"""Mix analysis: loudness, peaks, dynamics, spectrum, stereo image, and a recommendation report.

Measured values (loudness, true peak, correlation, band energy) are objective. Genre comparisons use
configurable reference profiles that are explicitly labelled as orientation, not standards.
"""
from __future__ import annotations

import math
from dataclasses import asdict, dataclass, field

import numpy as np
from scipy import signal

from . import loudness as L

BANDS: list[tuple[str, float, float]] = [
    ("sub", 20, 60), ("bass", 60, 250), ("low_mid", 250, 500), ("mid", 500, 2000),
    ("upper_mid", 2000, 5000), ("presence", 5000, 8000), ("high", 8000, 20000),
]
BAND_LABELS = {"sub": "Sub-bass 20–60 Hz", "bass": "Bass 60–250 Hz", "low_mid": "Low mids 250–500 Hz",
               "mid": "Mids 500 Hz–2 kHz", "upper_mid": "Upper mids 2–5 kHz", "presence": "Presence 5–8 kHz",
               "high": "Highs 8–20 kHz"}


@dataclass
class Recommendation:
    id: str
    severity: str                  # info | warning | problem
    issue: str
    action: str                    # human-readable
    rationale: str
    operations: list[dict] = field(default_factory=list)   # tool calls the user can approve


@dataclass
class MixReport:
    file: str
    sample_rate: int
    channels: int
    duration_s: float
    integrated_lufs: float
    short_term_max_lufs: float
    momentary_max_lufs: float
    loudness_range_lu: float
    true_peak_dbtp: float
    sample_peak_dbfs: float
    rms_dbfs: float
    crest_factor_db: float
    plr_db: float                  # peak-to-loudness ratio: true peak - integrated
    dynamic_range_db: float        # 95th - 10th percentile of short-term loudness (gated)
    clipped_samples: int
    clip_events: int
    band_energy_pct: dict[str, float]
    band_energy_db: dict[str, float]
    spectrum: list[tuple[float, float]]   # (Hz, dB) log-spaced, for the UI plot
    correlation: float
    correlation_min: float
    negative_correlation_pct: float
    low_end_correlation: float
    stereo_width: float            # side/mid RMS ratio (0 = mono)
    mono_loudness_drop_lu: float
    transient_strength: float      # mean onset peak / envelope ratio, dB
    short_term_curve: list[float]
    assessment: str = ""
    findings: list[str] = field(default_factory=list)
    recommendations: list[Recommendation] = field(default_factory=list)
    reference_name: str | None = None
    reference_note: str | None = None
    standards: str = "Loudness per ITU-R BS.1770-4, LRA per EBU Tech 3342, true peak 4x oversampled."

    def to_dict(self) -> dict:
        d = asdict(self)
        for k, v in d.items():
            if isinstance(v, float) and (math.isinf(v) or math.isnan(v)):
                d[k] = None
        return d


def _db(x: float) -> float:
    return 20 * math.log10(x) if x > 0 else float("-inf")


def band_energies(mono: np.ndarray, sr: int) -> tuple[dict[str, float], dict[str, float], list[tuple[float, float]]]:
    nper = min(8192, max(256, 2 ** int(math.log2(max(256, len(mono) // 8)))))
    f, pxx = signal.welch(mono, fs=sr, nperseg=nper, scaling="spectrum")
    total = 0.0
    raw = {}
    for name, lo, hi in BANDS:
        sel = (f >= lo) & (f < min(hi, sr / 2))
        e = float(pxx[sel].sum()) if sel.any() else 0.0
        raw[name] = e
        total += e
    pct = {k: (100 * v / total if total > 0 else 0.0) for k, v in raw.items()}
    dbs = {k: (10 * math.log10(v) if v > 0 else -120.0) for k, v in raw.items()}
    # Log-spaced spectrum for display (1/6-octave smoothing).
    centres = np.geomspace(25, min(20000, sr / 2 * 0.95), 60)
    spec = []
    for c in centres:
        lo, hi = c / 2 ** (1 / 12), c * 2 ** (1 / 12)
        sel = (f >= lo) & (f < hi)
        v = float(pxx[sel].mean()) if sel.any() else float(np.interp(c, f, pxx))
        spec.append((round(float(c), 1), round(10 * math.log10(max(v, 1e-14)), 2)))
    return pct, dbs, spec


def stereo_metrics(x: np.ndarray, sr: int) -> dict:
    if x.shape[1] < 2:
        return {"correlation": 1.0, "correlation_min": 1.0, "negative_pct": 0.0, "low_corr": 1.0, "width": 0.0}
    l, r = x[:, 0], x[:, 1]

    def corr(a: np.ndarray, b: np.ndarray) -> float:
        den = math.sqrt(float(np.dot(a, a)) * float(np.dot(b, b)))
        return float(np.dot(a, b) / den) if den > 1e-12 else 1.0

    win = int(0.4 * sr)
    vals = [corr(l[i:i + win], r[i:i + win]) for i in range(0, max(1, len(l) - win), win)
            if np.abs(l[i:i + win]).max(initial=0) + np.abs(r[i:i + win]).max(initial=0) > 1e-4]
    sos = signal.butter(4, 150, "lowpass", fs=sr, output="sos")
    lo_l, lo_r = signal.sosfilt(sos, l), signal.sosfilt(sos, r)
    mid, side = (l + r) / 2, (l - r) / 2
    rms_m, rms_s = math.sqrt(float(np.mean(mid ** 2))), math.sqrt(float(np.mean(side ** 2)))
    return {
        "correlation": corr(l, r), "correlation_min": min(vals) if vals else 1.0,
        "negative_pct": 100.0 * sum(v < 0 for v in vals) / len(vals) if vals else 0.0,
        "low_corr": corr(lo_l, lo_r), "width": rms_s / rms_m if rms_m > 1e-9 else 0.0,
    }


def transient_strength(mono: np.ndarray, sr: int) -> float:
    hop = int(sr * 0.005)
    frames = len(mono) // hop
    if frames < 10:
        return 0.0
    env = np.sqrt(np.mean(mono[: frames * hop].reshape(frames, hop) ** 2, axis=1)) + 1e-9
    smooth = signal.lfilter([0.05], [1, -0.95], env)
    ratio = env / (smooth + 1e-9)
    peaks, _ = signal.find_peaks(ratio, height=1.5, distance=int(0.05 / 0.005))
    return float(20 * np.log10(np.mean(ratio[peaks]))) if len(peaks) else 0.0


def clipping(x: np.ndarray, threshold: float = 0.9995, run: int = 3) -> tuple[int, int]:
    clipped = np.abs(x) >= threshold
    total = int(clipped.sum())
    events = 0
    for c in range(x.shape[1]):
        col = clipped[:, c].astype(np.int8)
        if not col.any():
            continue
        d = np.diff(np.concatenate([[0], col, [0]]))
        starts, ends = np.where(d == 1)[0], np.where(d == -1)[0]
        events += int(np.sum((ends - starts) >= run))
    return total, events


def analyze(x: np.ndarray, sr: int, name: str = "mix") -> MixReport:
    if x.ndim == 1:
        x = x[:, None]
    kw = L.k_weight(x, sr)
    integ = L.integrated_loudness(x, sr, kw)
    mom = L.momentary(x, sr, kw)
    st = L.short_term(x, sr, kw)
    tp = L.true_peak_dbtp(x, sr)
    sp = L.sample_peak_dbfs(x)
    rms = _db(math.sqrt(float(np.mean(x ** 2)))) if x.size else float("-inf")
    mono = x.mean(axis=1)
    pct, dbs, spec = band_energies(mono, sr)
    stereo = stereo_metrics(x, sr)
    mono_loud = L.integrated_loudness(np.repeat(mono[:, None], 2, axis=1), sr) if x.shape[1] >= 2 else integ
    gated_st = st[st > L.ABS_GATE] if st.size else st
    total, events = clipping(x)
    rep = MixReport(
        file=name, sample_rate=sr, channels=x.shape[1], duration_s=round(len(x) / sr, 3),
        integrated_lufs=round(integ, 2), short_term_max_lufs=round(float(st.max()), 2) if st.size else integ,
        momentary_max_lufs=round(float(mom.max()), 2) if mom.size else integ,
        loudness_range_lu=round(L.loudness_range(st), 2), true_peak_dbtp=round(tp, 2), sample_peak_dbfs=round(sp, 2),
        rms_dbfs=round(rms, 2), crest_factor_db=round(sp - rms, 2), plr_db=round(tp - integ, 2),
        dynamic_range_db=round(float(np.percentile(gated_st, 95) - np.percentile(gated_st, 10)), 2)
        if gated_st.size > 1 else 0.0,
        clipped_samples=total, clip_events=events,
        band_energy_pct={k: round(v, 2) for k, v in pct.items()}, band_energy_db={k: round(v, 2) for k, v in dbs.items()},
        spectrum=spec, correlation=round(stereo["correlation"], 3), correlation_min=round(stereo["correlation_min"], 3),
        negative_correlation_pct=round(stereo["negative_pct"], 2), low_end_correlation=round(stereo["low_corr"], 3),
        stereo_width=round(stereo["width"], 3), mono_loudness_drop_lu=round(integ - mono_loud, 2),
        transient_strength=round(transient_strength(mono, sr), 2),
        short_term_curve=[round(float(v), 2) for v in st[::10]] if st.size else [],
    )
    return rep


# ------------------------------------------------------------------------- recommendations
def evaluate(rep: MixReport, reference: dict | None, track_roles: dict[str, str] | None = None) -> MixReport:
    """Fill findings / recommendations. `reference` is a genre profile dict or a reference-track report.

    `track_roles` maps project track names to roles so corrective actions can target real tracks.
    """
    roles = track_roles or {}

    def tracks_for(*want: str) -> list[str]:
        return [name for name, role in roles.items() if role in want]

    f, recs = [], []
    if rep.integrated_lufs is None or math.isinf(rep.integrated_lufs):
        rep.assessment = "Silence or too short to measure."
        return rep
    if rep.true_peak_dbtp > -1.0:
        sev = "problem" if rep.true_peak_dbtp > 0 else "warning"
        f.append(f"True peak {rep.true_peak_dbtp:+.1f} dBTP exceeds the common -1 dBTP delivery ceiling.")
        recs.append(Recommendation("tp_ceiling", sev, "True peak above -1 dBTP",
                                   "Lower the master or limiter output so true peak stays at or below -1 dBTP.",
                                   "Inter-sample peaks can clip during lossy encoding and D/A conversion."))
    if rep.clip_events:
        f.append(f"{rep.clip_events} clipping event(s) (3+ consecutive samples at full scale).")
        ops = [{"tool": "set_track_volume", "args": {"track": t, "delta_db": -2.0}} for t in tracks_for("drums", "bass")]
        recs.append(Recommendation("clipping", "problem", "Digital clipping",
                                   "Reduce the loudest groups by about 2 dB and re-check gain staging.",
                                   "Consecutive full-scale samples indicate clipped waveforms.", ops))
    if rep.plr_db < 6:
        f.append(f"Peak-to-loudness ratio {rep.plr_db:.1f} dB: heavily limited, transients may be flattened.")
    if rep.low_end_correlation < 0.5:
        f.append(f"Low-end correlation {rep.low_end_correlation:.2f}: bass below 150 Hz is not mono-compatible.")
        recs.append(Recommendation("low_mono", "problem", "Stereo low end",
                                   "Narrow everything below ~150 Hz to mono (e.g. Cubase Imager / MultibandEnvelope "
                                   "or a mono-maker on bass tracks).",
                                   "Out-of-phase bass cancels on mono playback systems and clubs."))
    if rep.correlation < 0.0 or rep.negative_correlation_pct > 10:
        f.append(f"Phase correlation {rep.correlation:.2f} with {rep.negative_correlation_pct:.0f}% negative windows.")
        recs.append(Recommendation("phase", "problem", "Phase problems",
                                   "Check wideners, chorus and stereo delays; reduce width on the widest elements.",
                                   "Negative correlation means content cancels in mono."))
    if rep.mono_loudness_drop_lu > 3:
        f.append(f"Mono fold-down loses {rep.mono_loudness_drop_lu:.1f} LU.")
    if reference:
        target = reference.get("band_balance_pct") or {}
        name = reference.get("name", "reference")
        rep.reference_name = name
        rep.reference_note = reference.get("note")
        lo, hi = reference.get("lufs_integrated", (None, None))
        if lo is not None and rep.integrated_lufs < lo - 2:
            f.append(f"Integrated {rep.integrated_lufs:.1f} LUFS is quieter than the {name} orientation range "
                     f"({lo:.0f} to {hi:.0f} LUFS).")
        elif hi is not None and rep.integrated_lufs > hi + 1:
            f.append(f"Integrated {rep.integrated_lufs:.1f} LUFS is louder than the {name} orientation range.")
        for band, tgt in target.items():
            have = rep.band_energy_pct.get(band, 0.0)
            if tgt <= 0:
                continue
            ratio_db = 10 * math.log10(max(have, 0.01) / tgt)
            if abs(ratio_db) < 2.5:
                continue
            more = ratio_db > 0
            label = BAND_LABELS[band]
            f.append(f"{label}: {have:.1f}% of energy vs {tgt:.1f}% in {name} ({ratio_db:+.1f} dB).")
            ops: list[dict] = []
            role_map = {"sub": ("sub", "bass"), "bass": ("bass", "drums"), "low_mid": ("pad", "chords"),
                        "mid": ("chords", "lead", "pluck"), "upper_mid": ("lead", "arp", "pluck"),
                        "presence": ("drums", "percussion", "lead"), "high": ("percussion", "drums", "atmos")}
            targets = tracks_for(*role_map[band])
            delta = max(-3.0, min(3.0, -ratio_db / 2))
            for t in targets[:2]:
                ops.append({"tool": "set_track_volume", "args": {"track": t, "delta_db": round(delta, 1)}})
            kind = {"sub": "Excess sub-bass" if more else "Thin sub-bass",
                    "bass": "Boomy low end" if more else "Weak low end",
                    "low_mid": "Muddy low mids" if more else "Hollow low mids",
                    "mid": "Congested mids" if more else "Scooped mids",
                    "upper_mid": "Harsh upper mids" if more else "Dull upper mids",
                    "presence": "Harsh presence" if more else "Lacking presence",
                    "high": "Bright / sibilant highs" if more else "Dark top end"}[band]
            eq = (f"cut ~{min(4, abs(ratio_db)):.0f} dB around the band with the channel EQ" if more else
                  f"boost ~{min(3, abs(ratio_db)):.0f} dB or raise the contributing tracks")
            recs.append(Recommendation(f"band_{band}", "warning" if abs(ratio_db) < 5 else "problem", kind,
                                       f"{label}: {eq}" + (f"; or adjust {', '.join(targets[:2])} by {delta:+.1f} dB"
                                                           if targets else ""),
                                       f"Measured share differs by {ratio_db:+.1f} dB from {name} "
                                       f"({'reference track' if reference.get('is_track') else 'orientation profile'}).",
                                       ops))
    rep.findings = f
    rep.recommendations = recs
    problems = sum(r.severity == "problem" for r in recs)
    warnings = sum(r.severity == "warning" for r in recs)
    rep.assessment = ("Technically clean; only minor balance notes." if problems == 0 and warnings <= 1 else
                      f"{problems} problem(s) and {warnings} warning(s) found; see recommendations.")
    return rep


def reference_from_report(rep: MixReport, name: str) -> dict:
    """Turn an analysed reference track into a comparison target."""
    return {"name": name, "is_track": True, "band_balance_pct": dict(rep.band_energy_pct),
            "lufs_integrated": (rep.integrated_lufs - 1, rep.integrated_lufs + 1),
            "note": "Measured from the user's reference track."}
