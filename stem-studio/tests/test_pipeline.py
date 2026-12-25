import threading
from pathlib import Path

import numpy as np
import pytest
import soundfile as sf

from stemstudio import audio, pipeline

IDS = ["kick", "snare", "hh", "toms", "cymbals", "bass"]


def render(tmp_path, y, sr=44100, name="song.wav", **settings):
    src = tmp_path / name
    sf.write(src, y.T, sr, subtype="FLOAT")
    return pipeline.run(src, "My: Song?", tmp_path / "out", pipeline.Settings(**{"stems": IDS, "device": "cpu"} | settings))


@pytest.mark.parametrize("fmt,sr", [("wav32f", 44100), ("wav24", 48000), ("flac24", 96000)])
def test_stems_sum_to_the_mix(tmp_path, fake_models, song, fmt, sr):
    y = audio.resample(song, 44100, sr)
    s = render(tmp_path, y, sr, format=fmt, midi=False)
    folder = Path(s["folder"])
    total = np.zeros((y.shape[1], 2))
    for t in s["tracks"]:
        info = sf.info(folder / t["file"])
        assert (info.samplerate, info.frames, info.channels) == (sr, y.shape[1], 2)
        total += sf.read(folder / t["file"])[0]
    assert np.abs(total - y.T).max() < (1e-6 if fmt == "wav32f" else 2e-6)
    assert len(s["tracks"]) == len(IDS) + 1


def test_cymbals_are_the_rest_of_the_kit(tmp_path, fake_models, song):
    s = render(tmp_path, song, format="wav32f", midi=False)
    files = {t["id"]: sf.read(Path(s["folder"]) / t["file"])[0] for t in s["tracks"]}
    # drums 0.5 - four pieces of 0.1 = 0.1, the same as the kick
    assert np.allclose(files["cymbals"], files["kick"], atol=1e-4)


def test_hot_mix_is_trimmed_by_one_common_gain(tmp_path, fake_models, song):
    hot = song * 3
    s = render(tmp_path, hot, format="wav24", midi=False)
    assert s["gain_db"] < 0
    total = sum(sf.read(Path(s["folder"]) / t["file"])[0] for t in s["tracks"])
    assert np.abs(total - hot.T * 10 ** (s["gain_db"] / 20)).max() < 2e-3
    assert np.abs(total).max() < 1


def test_session_contents(tmp_path, fake_models, song):
    s = render(tmp_path, song)
    folder = Path(s["folder"])
    assert folder.name == "My_ Song_"
    assert s["bpm"] == pytest.approx(120, abs=0.1)
    assert (folder / "MIDI" / "00 All parts.mid").exists()
    kick = next(t for t in s["tracks"] if t["id"] == "kick")
    assert len(kick["notes"]) == 16 and (folder / kick["midi"]).exists()
    project = (folder / "My_ Song_.rpp").read_text()
    assert project.count("<TRACK") == len(s["tracks"]) + sum(bool(t["midi"]) for t in s["tracks"]) + bool(s["chords_midi"])
    assert not [p for p in folder.iterdir() if p.name.startswith(".work")]
    again = render(tmp_path, song, midi=False)
    assert Path(again["folder"]).name == "My_ Song_ (2)"


def test_mono_input(tmp_path, fake_models, song):
    assert render(tmp_path, song[:1], midi=False)["samples"] == song.shape[1]


def test_cancel_leaves_nothing_behind(tmp_path, fake_models, song):
    sf.write(tmp_path / "a.wav", song.T, 44100)
    stop = threading.Event()

    def progress(f, message):
        if message.startswith("Separating"):
            stop.set()

    with pytest.raises(pipeline.Cancelled):
        pipeline.run(tmp_path / "a.wav", "a", tmp_path / "out", pipeline.Settings(stems=IDS, device="cpu"), progress, stop)
    assert list((tmp_path / "out").iterdir()) == []


def test_unreadable_files(tmp_path, fake_models):
    bad = tmp_path / "bad.wav"
    bad.write_bytes(b"this is not audio" * 100)
    with pytest.raises(ValueError):
        pipeline.run(bad, "bad", tmp_path / "out", pipeline.Settings(device="cpu"))
    short = tmp_path / "short.wav"
    sf.write(short, np.zeros((100, 2)), 44100)
    with pytest.raises(ValueError, match="shorter"):
        pipeline.run(short, "short", tmp_path / "out", pipeline.Settings(device="cpu"))


@pytest.mark.parametrize("bad", [{"quality": "x"}, {"format": "mp3"}, {"bpm": 5}, {"sensitivity": 2}, {"stems": ["x"]}])
def test_bad_settings(bad):
    with pytest.raises(ValueError):
        pipeline.Settings(**bad)


@pytest.mark.parametrize("name,safe", [("a/b", "a_b"), ("..", "Untitled"), ("CON", "CON_"), ("x" * 200, "x" * 80), ("Käse 1", "Käse 1")])
def test_safe_names(name, safe):
    assert pipeline.safe_name(name) == safe


def test_lead_and_backing_share_the_vocal():
    n = 44100 * 60  # longer than one block
    t = np.arange(n) / 44100
    lead = np.stack([np.sin(2 * np.pi * 440 * t)] * 2).astype(np.float32) * 0.3
    back = np.stack([np.sin(2 * np.pi * 1000 * t)] * 2).astype(np.float32) * 0.1
    a, b = pipeline.split_vocals(lead + back, lead * 2, back)  # the lead model answers 6 dB hot
    assert np.abs(a + b - lead - back).max() < 1e-6
    assert np.abs(a - lead)[:, 5000:-5000].max() < 2e-3
    a, b = pipeline.split_vocals(lead[:, :900], lead[:, :900], back[:, :900])
    assert a.shape == (2, 900)


def test_chords_reach_every_output(tmp_path, fake_models):
    from test_chords import AM, C, F, G7, play

    s = render(tmp_path, play([C, AM, F, G7], 2.0))
    folder = Path(s["folder"])
    assert [c["name"].split("/")[0] for c in s["chords"]] == ["C", "Am", "F", "G7"]
    assert s["key"] == "C major" and (folder / s["chords_midi"]).exists()
    project = next(folder.glob("*.rpp")).read_text()
    assert project.count("  MARKER ") == 4 and '"Chords MIDI"' in project
    quiet = render(tmp_path, play([C, AM], 2.0), midi=False)
    assert len(quiet["chords"]) == 2 and quiet["chords_midi"] is None
    assert not (Path(quiet["folder"]) / "MIDI").exists()


@pytest.mark.parametrize("part,warning", [
    ("chords.detect", "Chord detection failed"), ("transcribe", "Bass MIDI failed"),
    ("estimate_bpm", "Tempo detection failed")])
def test_a_failing_extra_keeps_the_stems(tmp_path, fake_models, song, monkeypatch, part, warning):
    def boom(*a, **k):
        raise RuntimeError("boom")

    monkeypatch.setattr(f"stemstudio.pipeline.{part}", boom)
    s = render(tmp_path, song, stems=["bass"])
    assert s["warnings"] == [warning]
    assert all((Path(s["folder"]) / t["file"]).exists() for t in s["tracks"])


def test_long_title_cut_at_a_space(tmp_path, fake_models, song):
    sf.write(tmp_path / "a.wav", song.T, 44100)
    title = "x" * 79 + " (Remix)"
    s = pipeline.run(tmp_path / "a.wav", title, tmp_path / "out", pipeline.Settings(["bass"], device="cpu", midi=False))
    assert Path(s["folder"]).name == "x" * 79 and (Path(s["folder"]) / s["tracks"][0]["file"]).exists()


def test_decoding_leaves_the_users_folder_alone(tmp_path, song):
    import subprocess

    folder = tmp_path / "music"
    folder.mkdir()
    sf.write(tmp_path / "a.wav", song.T, 44100)
    subprocess.run([audio.ffmpeg(), "-v", "error", "-i", str(tmp_path / "a.wav"), "-c:a", "aac",
                    str(folder / "Song.m4a")], check=True)
    (folder / "Song.decoded.wav").write_bytes(b"mine")
    assert audio.read(folder / "Song.m4a")[1] == 44100
    assert (folder / "Song.decoded.wav").read_bytes() == b"mine"
    assert len(list(folder.iterdir())) == 2
