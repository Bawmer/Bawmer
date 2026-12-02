"""Before/after delta tables and the auto-guard."""
from __future__ import annotations

from .profiles import BAND_TARGETS, resolve_profile

LABELS = [
    ("integrated_lufs", "Integrated LUFS"),
    ("short_term_max_lufs", "Short-term max"),
    ("lra_lu", "LRA (LU)"),
    ("true_peak_dbtp", "True peak dBTP"),
    ("clip_count", "Clipped samples"),
    ("plr_db", "PLR (dB)"),
    ("stereo.correlation", "Correlation"),
    ("stereo.mono_fold_loss_db", "Mono-fold loss dB"),
    ("stereo.low_end_mono.correlation", "Low-end corr <120Hz"),
] + [(f"bands_pct.{b}", f"{b.replace('_', '-').title()} share %") for b in BAND_TARGETS]


def _get(m: dict, path: str):
    cur = m
    for k in path.split("."):
        if not isinstance(cur, dict) or k not in cur:
            return None
        cur = cur[k]
    return cur


def targets_for(profile: dict, guard: dict) -> dict:
    t = {
        "integrated_lufs": f"{profile['lufs']:g} ±{profile['lufs_tol']:g}",
        "true_peak_dbtp": f"≤ {profile['true_peak']:g}",
        "clip_count": "0",
        "stereo.correlation": f"> {max(0.3, guard.get('min_correlation', 0.0)):g}",
        "stereo.mono_fold_loss_db": f"≤ {guard.get('max_mono_fold_loss_db', 3.0):g}",
        "stereo.low_end_mono.correlation": "> 0.9",
    }
    for b, (lo, hi) in BAND_TARGETS.items():
        t[f"bands_pct.{b}"] = f"{lo:g}–{hi:g}"
    return t


def compare(before: dict, after: dict, profile_name: str = "streaming", guard: dict | None = None) -> dict:
    guard = guard or {}
    profile = resolve_profile(profile_name)
    targets = targets_for(profile, guard)
    rows = []
    for key, label in LABELS:
        b, a = _get(before, key), _get(after, key)
        if b is None and a is None:
            continue
        d = round(a - b, 3) if isinstance(a, (int, float)) and isinstance(b, (int, float)) else None
        rows.append({"metric": label, "key": key, "before": b, "after": a, "delta": d,
                     "target": targets.get(key, "")})
    verdict = guard_check(before, after, profile, guard)
    return {"rows": rows, "table": format_table(rows), "guard": verdict}


def _fmt(v):
    if v is None:
        return "–"
    if isinstance(v, float):
        return f"{v:.2f}"
    return str(v)


def format_table(rows: list[dict]) -> str:
    head = f"{'Metric':<22}{'Before':>9}{'After':>9}{'Δ':>9}   Target"
    lines = [head]
    for r in rows:
        d = r["delta"]
        ds = "–" if d is None else f"{d:+.2f}"
        lines.append(f"{r['metric']:<22}{_fmt(r['before']):>9}{_fmt(r['after']):>9}{ds:>9}   {r['target']}")
    return "\n".join(lines)


def guard_check(before: dict, after: dict, profile: dict, guard: dict) -> dict:
    """Return {'ok': bool, 'violations': [...]} — guarded metrics that got worse beyond tolerance."""
    v = []
    ceiling = min(profile.get("true_peak", -1.0), guard.get("true_peak_ceiling_db", 0.0))
    tp_b, tp_a = _get(before, "true_peak_dbtp"), _get(after, "true_peak_dbtp")
    if tp_a is not None and tp_a > ceiling and (tp_b is None or tp_a > tp_b + 0.05):
        v.append(f"true peak {tp_a:.2f} dBTP exceeds ceiling {ceiling:.2f}")
    fl_a = _get(after, "stereo.mono_fold_loss_db")
    fl_b = _get(before, "stereo.mono_fold_loss_db") or 0.0
    lim = guard.get("max_mono_fold_loss_db", 3.0)
    if fl_a is not None and fl_a > lim and fl_a > fl_b + 0.1:
        v.append(f"mono-fold loss {fl_a:.2f} dB > {lim:g} dB")
    c_a, c_b = _get(after, "stereo.correlation"), _get(before, "stereo.correlation")
    cmin = guard.get("min_correlation", 0.0)
    if c_a is not None and c_a < cmin and (c_b is None or c_a < c_b - 0.02):
        v.append(f"correlation {c_a:.2f} < {cmin:g}")
    l_b, l_a = _get(before, "lra_lu"), _get(after, "lra_lu")
    coll = guard.get("max_lra_collapse", 0.40)
    if l_b and l_a is not None and l_b > 1.0 and (l_b - l_a) / l_b > coll:
        v.append(f"LRA collapsed {100 * (l_b - l_a) / l_b:.0f}% ({l_b:.1f}→{l_a:.1f} LU)")
    k_b, k_a = _get(before, "clip_count") or 0, _get(after, "clip_count") or 0
    if k_a > k_b and k_a > 0:
        v.append(f"clipped samples increased {k_b}→{k_a}")
    return {"ok": not v, "violations": v}
