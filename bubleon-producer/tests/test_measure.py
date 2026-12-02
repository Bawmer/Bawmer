import numpy as np
import pyloudnorm as pyln
import pytest
import soundfile as sf

from blp_core.measure import measure_array, measure_file, MeasurementStore
from blp_core.measure import loudness
from blp_core.measure.compare import compare, guard_check
from blp_core.measure.profiles import resolve_profile

FS = 48000


def sine(freq, amp, secs=10.0, fs=FS, phase=0.0):
    t = np.arange(int(secs * fs)) / fs
    return amp * np.sin(2 * np.pi * freq * t + phase)


def test_integrated_matches_pyloudnorm():
    rng = np.random.default_rng(1)
    x = np.column_stack([sine(440, 0.3) + 0.05 * rng.standard_normal(10 * FS),
                         sine(660, 0.2) + 0.05 * rng.standard_normal(10 * FS)])
    ours = loudness.integrated(x, FS)
    ref = pyln.Meter(FS).integrated_loudness(x)
    assert abs(ours - ref) < 0.1


def test_1khz_sine_reference_level():
    # EBU: 1 kHz sine at -18 dBFS on one... both channels → -18 + 3.01 - 3.01 ≈ -18.0 LUFS ±0.1 (K-weight ~0 dB @1k)
    x = np.column_stack([sine(1000, 10 ** (-18 / 20)), sine(1000, 10 ** (-18 / 20))])
    assert abs(loudness.integrated(x, FS) - (-18.0)) < 0.2


def test_true_peak_catches_intersample():
    # fs/4 sine phased so samples miss the crest by 45°: sample peak 0.707·A, true peak A
    x = sine(FS / 4, 0.9, secs=1.0, phase=np.pi / 4)
    sp = loudness.sample_peak_db(x)
    tp = loudness.true_peak_db(x)
    assert tp - sp > 2.5
    assert abs(tp - 20 * np.log10(0.9)) < 0.3


def test_stereo_metrics():
    rng = np.random.default_rng(0)
    mono = rng.standard_normal(5 * FS) * 0.1
    m = measure_array(np.column_stack([mono, mono]), FS)
    assert m["stereo"]["correlation"] == 1.0 and m["stereo"]["mono_fold_loss_db"] == 0.0
    wide = measure_array(np.column_stack([rng.standard_normal(5 * FS) * 0.1,
                                          rng.standard_normal(5 * FS) * 0.1]), FS)
    assert abs(wide["stereo"]["correlation"]) < 0.05
    assert 2.5 < wide["stereo"]["mono_fold_loss_db"] < 3.5
    assert wide["stereo"]["low_end_mono"]["ok"] is False


def test_band_shares_sum_and_place():
    m = measure_array(np.column_stack([sine(100, 0.5, 4), sine(100, 0.5, 4)]), FS)
    b = m["bands_pct"]
    assert b["low"] > 95 and abs(sum(b.values()) - 100) < 1


def test_preroll_is_discarded():
    x = np.concatenate([np.zeros(FS), sine(1000, 0.1, 4)])
    m = measure_array(np.column_stack([x, x]), FS, preroll_s=1.0)
    assert m["duration_s"] == 4.0


def test_file_store_and_compare(tmp_path):
    rng = np.random.default_rng(3)
    base = rng.standard_normal((6 * FS, 2)) * 0.05
    sf.write(tmp_path / "before.wav", base, FS, subtype="FLOAT")
    sf.write(tmp_path / "after.wav", base * 4.0, FS, subtype="FLOAT")
    store = MeasurementStore(tmp_path / "m")
    b = store.save(measure_file(tmp_path / "before.wav"))
    a = store.save(measure_file(tmp_path / "after.wav"))
    c = compare(store.get(b)["metrics"], store.get(a)["metrics"], "streaming")
    lufs_row = next(r for r in c["rows"] if r["key"] == "integrated_lufs")
    assert abs(lufs_row["delta"] - 12.04) < 0.1
    assert "Integrated LUFS" in c["table"] and "-14 ±1" in c["table"]


def test_guard_flags_regressions():
    prof = resolve_profile("streaming")
    before = {"true_peak_dbtp": -1.5, "lra_lu": 8.0, "clip_count": 0,
              "stereo": {"correlation": 0.4, "mono_fold_loss_db": 1.0}}
    after = {"true_peak_dbtp": 0.3, "lra_lu": 3.0, "clip_count": 12,
             "stereo": {"correlation": -0.1, "mono_fold_loss_db": 4.0}}
    v = guard_check(before, after, prof, {"max_mono_fold_loss_db": 3.0, "min_correlation": 0.0,
                                          "max_lra_collapse": 0.4, "true_peak_ceiling_db": -1.0})
    assert not v["ok"] and len(v["violations"]) == 5
    assert guard_check(before, before, prof, {})["ok"]


def test_unknown_profile():
    with pytest.raises(KeyError):
        resolve_profile("radio")
