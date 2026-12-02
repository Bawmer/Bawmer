"""Pure planners: metrics in, measured moves out.

A *move* is one logical change = one Remote Script ``batch`` = one undo step:
``{"label", "why", "ops": [{"method", "params"}], "kind"}``.
Parameter names follow Live 12's stock devices; anything uncertain is ``optional``
so a renamed parameter is skipped and reported instead of failing the move.
"""
from __future__ import annotations

import math
import re

from .measure.profiles import BAND_TARGETS, resolve_profile

KICK_RE = re.compile(r"\b(kick|kik|bd|bassdrum)\b", re.I)
BASS_RE = re.compile(r"\b(bass|sub|808|reese)\b", re.I)
PAD_RE = re.compile(r"(pad|chord|keys|piano|gtr|guitar|synth|string|organ)", re.I)
BRIGHT_RE = re.compile(r"(hat|hh|cymbal|ride|shaker|top|perc|vox|vocal|lead)", re.I)


def _clamp(v, lo, hi):
    return max(lo, min(hi, v))


def _db_ratio(target_pct: float, actual_pct: float) -> float:
    if actual_pct <= 0:
        return 0.0
    return 10.0 * math.log10(target_pct / actual_pct)


def parse_db(text) -> float | None:
    if text is None:
        return None
    t = str(text).lower()
    if "inf" in t:
        return -math.inf
    m = re.search(r"[-+]?\d+(?:\.\d+)?", t)
    return float(m.group(0)) if m else None


# ================================================================== master

def plan_master(metrics: dict, profile_name: str, insert_at: int, *, chain_pref: str = "auto",
                preferred: list[dict] | None = None, options: list[str] | None = None) -> list[dict]:
    """Master chain on Main, inserted at ``insert_at`` (after user devices, before BLP Capture).

    Order: EQ Eight → Glue Compressor → (Multiband) → (Saturator) → Limiter|preferred → Utility.
    """
    prof = resolve_profile(profile_name)
    options = options or []
    bands = metrics.get("bands_pct", {})
    moves: list[dict] = []
    pos = insert_at

    # ---- EQ Eight: corrective tilt, only bands outside their target range
    eq_params = [{"param": "1 Filter On A", "display_value": "On", "optional": True},
                 {"param": "1 Filter Type A", "display_value": "lowcut48", "optional": True},
                 {"param": "1 Frequency A", "display_value": "25 Hz", "optional": True}]
    eq_why = ["low cut 25 Hz (rumble)"]

    def band_gain(names):
        lo = sum(BAND_TARGETS[n][0] for n in names)
        hi = sum(BAND_TARGETS[n][1] for n in names)
        act = sum(bands.get(n, 0.0) for n in names)
        if act <= 0 or lo <= act <= hi:
            return 0.0, act, (lo, hi)
        if act < lo and act < 0.5 * lo:
            return 0.0, act, (lo, hi)  # barely any content there: boosting would only lift noise
        target = hi if act > hi else lo
        return _clamp(_db_ratio(target, act), -3.0, 3.0), act, (lo, hi)

    for band_no, names, ftype, freq, label in (
            (2, ["sub", "low"], "lowshelf", "100 Hz", "low end"),
            (3, ["low_mid"], "bell", "350 Hz", "low-mids"),
            (5, ["mid"], "bell", "2.5 kHz", "mids"),
            (7, ["presence", "air"], "highshelf", "8.0 kHz", "top end")):
        g, act, (lo, hi) = band_gain(names)
        if abs(g) >= 0.5:
            g = round(g, 1)
            eq_params += [{"param": f"{band_no} Filter On A", "display_value": "On", "optional": True},
                          {"param": f"{band_no} Filter Type A", "display_value": ftype, "optional": True},
                          {"param": f"{band_no} Frequency A", "display_value": freq, "optional": True},
                          {"param": f"{band_no} Gain A", "display_value": f"{g} dB"}]
            if ftype == "bell":
                eq_params.append({"param": f"{band_no} Resonance A", "display_value": "0.71", "optional": True})
            eq_why.append(f"{label} {act:.0f}% (target {lo:g}–{hi:g}%) → {g:+.1f} dB")
    moves.append(_insert("Master EQ (EQ Eight)", "master", "EQ Eight", pos, eq_params, "; ".join(eq_why)))
    pos += 1

    # ---- Glue: only when the material is still dynamic
    plr = metrics.get("plr_db") or 0.0
    st_max = metrics.get("short_term_max_lufs")
    if plr > 10.0 and st_max is not None:
        thr = round(_clamp(st_max + 1.0, -30.0, -2.0), 1)
        moves.append(_insert("Glue Compressor", "master", "Glue Compressor", pos, [
            {"param": "Ratio", "display_value": "2"},
            {"param": "Attack", "display_value": "10", "optional": True},
            {"param": "Release", "display_value": "auto", "optional": True},
            {"param": "Threshold", "display_value": f"{thr} dB"},
            {"param": "Makeup", "display_value": "0 dB", "optional": True},
        ], f"PLR {plr:.1f} dB is dynamic: 2:1 glue, threshold {thr} dB (≈1–2 dB GR on loud passages)"))
        pos += 1

    if "multiband" in options:
        moves.append(_insert("Multiband Dynamics", "master", "Multiband Dynamics", pos, [
            {"param": "Amount", "display_value": "30 %", "optional": True}], "gentle multiband control (opt-in)"))
        pos += 1
    if "saturation" in options:
        moves.append(_insert("Saturator", "master", "Saturator", pos, [
            {"param": "Drive", "display_value": "2 dB", "optional": True},
            {"param": "Soft Clip", "display_value": "On", "optional": True},
            {"param": "Dry/Wet", "display_value": "40 %", "optional": True}], "light saturation (opt-in)"))
        pos += 1

    # ---- Limiter (or the user's preferred finalizer/limiter)
    integ = metrics.get("integrated_lufs")
    gain = _clamp((prof["lufs"] - integ) if integ is not None else 0.0, 0.0, 12.0)
    ceiling = round(prof["true_peak"] - 0.3, 1)
    use_pref = [p for p in (preferred or []) if p.get("found")]
    if use_pref and chain_pref in ("auto", "preferred"):
        pref = use_pref[0]
        moves.append({"label": f"{pref['name']} (your plugin)", "kind": "insert_preferred",
                      "why": f"your preferred plugin; set its output ceiling to {ceiling} dBTP and gain ≈ +{gain:.1f} dB "
                             f"(plugin parameters aren't mapped) — I'll measure the result",
                      "ops": [{"method": "device.insert_configured",
                               "params": {"track": "master", "uri": pref.get("uri"), "name": pref["name"],
                                          "position": pos, "params": []}}]})
    else:
        moves.append(_insert("Limiter", "master", "Limiter", pos, [
            {"param": "Ceiling", "display_value": f"{ceiling} dB"},
            {"param": "Gain", "display_value": f"{gain:.1f} dB"},
            {"param": "Auto Release", "display_value": "On", "optional": True},
            {"param": "Lookahead", "display_value": "3", "optional": True},
            {"param": "True Peak", "display_value": "On", "optional": True},
        ], f"integrated {integ} LUFS → target {prof['lufs']:g}: gain +{gain:.1f} dB, ceiling {ceiling} dB",
            kind="limiter"))
    pos += 1

    # ---- Utility: mono below 120 Hz when the low end is wide
    lem = (metrics.get("stereo") or {}).get("low_end_mono") or {}
    if lem and not lem.get("ok", True):
        moves.append(_insert("Utility bass mono", "master", "Utility", pos, [
            {"param": "Bass Mono", "display_value": "On"},
            {"param": "Bass Freq", "display_value": "120 Hz", "optional": True},
        ], f"low end below 120 Hz is wide (corr {lem.get('correlation')}) → mono"))
    return moves


def limiter_trim(after_metrics: dict, profile_name: str, current_gain_db: float) -> float | None:
    """Return a new limiter gain if the measured loudness misses the target by more than half the tolerance."""
    prof = resolve_profile(profile_name)
    integ = after_metrics.get("integrated_lufs")
    if integ is None:
        return None
    err = prof["lufs"] - integ
    if abs(err) <= prof["lufs_tol"] / 2:
        return None
    return round(_clamp(current_gain_db + err, 0.0, 15.0), 1)


# ================================================================== mix

def plan_mix(metrics: dict, track_peaks_db: dict, tracks: list[dict], *, goal: str = "balance",
             target_peak_db: float = -6.0) -> tuple[list[dict], list[str]]:
    """Return (moves, hints). ``tracks`` comes from song.overview depth 1."""
    moves: list[dict] = []
    hints: list[str] = []

    # ---- 1. gain staging: tracks peaking around −6 dBFS pre-master (one move for all faders)
    ops, why = [], []
    for t in tracks:
        name = t["name"]
        if name.endswith("CAPTURE") or name not in track_peaks_db:
            continue
        peak = track_peaks_db[name]
        if peak <= -60:
            continue  # silent in this window
        vol = parse_db(t.get("volume"))
        if vol is None or not math.isfinite(vol):
            continue
        delta = target_peak_db - peak
        if abs(delta) < 2.0:
            continue
        new = round(_clamp(vol + _clamp(delta, -12.0, 6.0), -40.0, 6.0), 1)
        ops.append({"method": "mixer.set", "params": {"track": t["index"], "volume_db": new}})
        why.append(f"{name} peak {peak:+.1f} dBFS → fader {vol:+.1f}→{new:+.1f} dB")
    if ops:
        moves.append({"label": "Gain staging", "kind": "gain_staging", "ops": ops,
                      "why": f"tracks to ≈{target_peak_db:g} dBFS peak: " + "; ".join(why)})

    # ---- 2. low-end ownership: carve the bass under the kick's fundamental
    bands = metrics.get("bands_pct", {})
    low_total = bands.get("sub", 0) + bands.get("low", 0)
    low_hi = BAND_TARGETS["sub"][1] + BAND_TARGETS["low"][1]
    kicks = [t for t in tracks if KICK_RE.search(t["name"])]
    basses = [t for t in tracks if BASS_RE.search(t["name"]) and t not in kicks]
    if kicks and basses and (low_total > low_hi or goal == "low-end"):
        b = basses[0]
        moves.append(_insert(f"Low-end carve on {b['name']}", b["index"], "EQ Eight", None, [
            {"param": "1 Filter On A", "display_value": "On", "optional": True},
            {"param": "1 Filter Type A", "display_value": "lowcut48", "optional": True},
            {"param": "1 Frequency A", "display_value": "30 Hz", "optional": True},
            {"param": "2 Filter On A", "display_value": "On", "optional": True},
            {"param": "2 Filter Type A", "display_value": "bell", "optional": True},
            {"param": "2 Frequency A", "display_value": "55 Hz", "optional": True},
            {"param": "2 Gain A", "display_value": "-3 dB"},
            {"param": "2 Resonance A", "display_value": "1.5", "optional": True},
        ], f"sub+low {low_total:.0f}% > {low_hi:g}%: leave 55 Hz to {kicks[0]['name']}, "
           f"cut {b['name']} below 30 Hz", kind="low_end"))
    elif low_total > low_hi:
        hints.append(f"Low end {low_total:.0f}% > {low_hi:g}%; name kick/bass tracks so I can carve them.")

    # ---- 3. bus processing on BL· groups
    for t in tracks:
        if t.get("group") and t.get("ai"):
            moves.append(_insert(f"Bus glue on {t['name']}", t["index"], "Glue Compressor", None, [
                {"param": "Ratio", "display_value": "2"},
                {"param": "Threshold", "display_value": "-10 dB"},
                {"param": "Attack", "display_value": "30", "optional": True},
                {"param": "Release", "display_value": "auto", "optional": True}],
                "gentle bus compression on an AI group", kind="bus"))

    # ---- 4. masking hints from capture spectra (advice, no change)
    lm_lo, lm_hi = BAND_TARGETS["low_mid"]
    if bands.get("low_mid", 0) > lm_hi:
        cands = [t["name"] for t in tracks if PAD_RE.search(t["name"])] or ["pads/chords"]
        hints.append(f"Low-mid build-up {bands['low_mid']:.0f}% (> {lm_hi:g}%): try −2…−3 dB at 250–500 Hz on "
                     f"{', '.join(cands[:4])}.")
    pr_hi = BAND_TARGETS["presence"][1]
    if bands.get("presence", 0) > pr_hi:
        cands = [t["name"] for t in tracks if BRIGHT_RE.search(t["name"])] or ["bright elements"]
        hints.append(f"Presence {bands['presence']:.0f}% (> {pr_hi:g}%): tame 4–8 kHz on {', '.join(cands[:4])}.")
    st = metrics.get("stereo") or {}
    if st.get("correlation") is not None and st["correlation"] < 0.2:
        hints.append(f"Low stereo correlation {st['correlation']}: check wideners / phase on stereo tracks.")
    if (metrics.get("true_peak_dbtp") or -99) > 0:
        hints.append("Mix bus clips (true peak > 0 dBTP): pull faders down before mastering.")
    return moves, hints


def _insert(label, track, device, position, params, why, kind="insert"):
    p = {"track": track, "name": device, "params": params}
    if position is not None:
        p["position"] = position
    return {"label": label, "kind": kind, "why": why, "ops": [{"method": "device.insert_configured", "params": p}]}
