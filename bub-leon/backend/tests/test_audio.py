import numpy as np
import pytest
from conftest import sine

from bubleon.audio import analysis as A
from bubleon.audio import loudness as L


def test_k_weighting_matches_published_48k_coefficients():
    sos = L.k_weighting_sos(48000)
    # ITU-R BS.1770-4 Table 1 / Table 2
    assert sos[0, :3] == pytest.approx([1.53512485958697, -2.69169618940638, 1.19839281085285], abs=1e-9)
    assert sos[0, 4:] == pytest.approx([-1.69065929318241, 0.73248077421585], abs=1e-9)
    assert sos[1, 4:] == pytest.approx([-1.99004745483398, 0.99007225036621], abs=1e-9)


@pytest.mark.parametrize("sr", [44100, 48000, 96000])
def test_ebu_tech3341_stereo_sine_minus23(sr):
    """EBU Tech 3341 case: 1 kHz stereo sine at -23 dBFS => -23.0 LUFS (±0.1)."""
    x = sine(1000, 20, sr, amp=10 ** (-23 / 20))
    assert L.integrated_loudness(x, sr) == pytest.approx(-23.0, abs=0.1)
    st = L.short_term(x, sr)
    assert st[5:].mean() == pytest.approx(-23.0, abs=0.1)


def test_ebu_tech3341_gating_case():
    """Case 3/4 style: -36 / -23 / -36 LUFS segments; relative gate removes the quiet parts."""
    sr = 48000
    seg = lambda db, s: sine(1000, s, sr, amp=10 ** (db / 20))  # noqa: E731
    x = np.concatenate([seg(-36, 10), seg(-23, 60), seg(-36, 10)])
    assert L.integrated_loudness(x, sr) == pytest.approx(-23.0, abs=0.1)


def test_ebu_tech3342_lra():
    """Tech 3342 case 1: 20 s at -20 LUFS followed by 20 s at -30 LUFS => LRA 10 LU (±1)."""
    sr = 48000
    x = np.concatenate([sine(1000, 20, sr, amp=10 ** (-20 / 20)), sine(1000, 20, sr, amp=10 ** (-30 / 20))])
    assert L.loudness_range(L.short_term(x, sr)) == pytest.approx(10.0, abs=1.0)


def test_true_peak_detects_intersample_peak():
    """fs/4 sine with 45° phase: samples hit 0.707 FS, the waveform peaks at 1.0 (0 dBTP)."""
    sr = 48000
    x = sine(sr / 4, 1, sr, amp=1.0, phase=np.pi / 4)
    assert L.sample_peak_dbfs(x) == pytest.approx(-3.01, abs=0.05)
    assert L.true_peak_dbtp(x, sr) == pytest.approx(0.0, abs=0.3)


def test_band_energy_and_stereo_metrics():
    sr = 48000
    sub = sine(40, 5, sr, amp=0.5)
    rep = A.analyze(sub, sr)
    assert max(rep.band_energy_pct, key=rep.band_energy_pct.get) == "sub"
    assert rep.correlation == pytest.approx(1.0, abs=1e-3)
    anti = sub.copy()
    anti[:, 1] *= -1
    rep2 = A.analyze(anti, sr)
    assert rep2.correlation == pytest.approx(-1.0, abs=1e-3)
    assert rep2.low_end_correlation < 0
    assert rep2.mono_loudness_drop_lu > 20
    A.evaluate(rep2, None)
    ids = {r.id for r in rep2.recommendations}
    assert {"low_mono", "phase"} <= ids


def test_clipping_and_true_peak_findings():
    sr = 48000
    x = np.clip(sine(100, 3, sr, amp=1.5), -1, 1)
    rep = A.analyze(x, sr)
    assert rep.clip_events > 0
    A.evaluate(rep, None, {"Kick": "drums", "Bass": "bass"})
    clip = next(r for r in rep.recommendations if r.id == "clipping")
    assert {o["args"]["track"] for o in clip.operations} == {"Kick", "Bass"}
    assert any(r.id == "tp_ceiling" for r in rep.recommendations)


def test_genre_reference_comparison_is_labelled_orientation():
    sr = 48000
    rng = np.random.default_rng(0)
    noise = rng.standard_normal((sr * 5, 2)) * 0.1
    rep = A.analyze(noise, sr)
    ref = {"name": "techno profile", "band_balance_pct": {"sub": 18, "bass": 34, "low_mid": 13, "mid": 18,
                                                          "upper_mid": 9, "presence": 5, "high": 3},
           "lufs_integrated": (-9, -6), "note": "orientation", "is_track": False}
    A.evaluate(rep, ref, {"Hats": "percussion"})
    assert rep.reference_name == "techno profile"
    band_recs = [r for r in rep.recommendations if r.id.startswith("band_")]
    assert band_recs and all("orientation profile" in r.rationale for r in band_recs)
    # white noise is far too bright compared with the profile
    assert any(r.id == "band_high" for r in band_recs)
