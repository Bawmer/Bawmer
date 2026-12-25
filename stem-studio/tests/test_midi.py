import mido
import numpy as np
import pytest
import torch

from stemstudio.midi import bleed, transcribe
from stemstudio.midi.drums import transcribe_drums
from stemstudio.midi.notes import Note, Performance, drop_harmonics, monophonic
from stemstudio.midi.writer import write_midi
from stemstudio.tempo import estimate_bpm

SR = 44100


def tone(pitch, seconds):
    t = np.arange(int(seconds * SR)) / SR
    f = 440 * 2 ** ((pitch - 69) / 12)
    y = sum(np.sin(2 * np.pi * f * k * t) / k**3 for k in range(1, 5))
    return y * np.minimum(1, t / 0.005) * np.minimum(1, (seconds - t) / 0.02) * 0.3


def clicks(times, levels, seconds, freq=60, decay=20):
    y = np.zeros(int(seconds * SR))
    t = np.arange(int(0.6 * SR)) / SR
    hit = np.sin(2 * np.pi * freq * t) * np.exp(-decay * t)
    for at, level in zip(times, levels):
        i = int(at * SR)
        y[i: i + len(hit)] += level * hit[: len(y) - i]
    return y.astype(np.float32)


def test_pitched_notes():
    played = [48, 52, 55, 60]
    y = np.zeros(int(4.5 * SR))
    for i, p in enumerate(played):
        s = tone(p, 0.8)
        y[int((0.25 + i) * SR):][: len(s)] += s
    perf = transcribe("synth", np.stack([y, y]).astype(np.float32), torch.device("cpu"))
    assert [n.pitch for n in perf.notes] == played
    for i, n in enumerate(perf.notes):
        assert n.start == pytest.approx(0.25 + i, abs=0.05)


@pytest.mark.parametrize("decay", [20, 4])  # 4: a long 808 must not retrigger
def test_kick_hits(decay):
    times, levels = np.arange(8) * 0.5 + 0.1, [0.9, 0.45] * 4
    hits = transcribe_drums(clicks(times, levels, 4.5, 55, decay), SR, "kick", 36)
    assert len(hits) == 8
    assert np.allclose([h.start for h in hits], times, atol=0.012)
    assert all(a.velocity > b.velocity for a, b in zip(hits[::2], hits[1::2]))
    assert {h.pitch for h in hits} == {36}


def test_silent_and_constant_input():
    assert transcribe_drums(np.zeros(SR), SR, "snare", 38) == []
    assert transcribe("synth", np.zeros((2, SR), np.float32), torch.device("cpu")).notes == []
    assert transcribe("vocal", np.zeros((2, 10), np.float32), torch.device("cpu")).notes == []


def test_monophonic_never_overlaps():
    notes = [Note(0, 1, 60, 90), Note(0.1, 0.9, 72, 40), Note(0.8, 2, 62, 90)]
    out = monophonic(notes)
    assert [n.pitch for n in out] == [60, 62]
    assert out[0].end <= out[1].start


def test_harmonics():
    out = drop_harmonics([Note(0, 1, 40, 100), Note(0, 1, 52, 30), Note(0, 1, 59, 95)], 0.7)
    assert [n.pitch for n in out] == [40, 59]


def test_midi_file_lines_up_with_seconds(tmp_path):
    parts = {
        "piano": Performance([Note(1.5, 2.0, 60, 80), Note(2.0, 2.5, 60, 81)], [(1.0, 3.0)]),
        "bass": Performance([Note(0.25, 1.0, 40, 99, [(0.25, 0.0), (0.5, 1.0)])]),
        "kick": Performance([Note(3.0, 3.05, 36, 120)]),
    }
    write_midi(tmp_path / "a.mid", parts, 133.7, 10)
    song = mido.MidiFile(tmp_path / "a.mid")
    assert [t.name for t in song.tracks] == ["Tempo", "Piano", "Bass", "Kick"]
    assert song.length == pytest.approx(10, abs=0.01)
    now, on = 0.0, []
    for m in song:
        now += m.time
        if m.type == "note_on" and m.velocity:
            on.append((round(now, 3), m.note, m.channel == 9))
    assert on == [(0.25, 40, False), (1.5, 60, False), (2.0, 60, False), (3.0, 36, True)]


@pytest.mark.parametrize("bpm", [87.0, 120.0, 128.0, 143.5])
def test_tempo(bpm):
    times = np.arange(0, 40, 60 / bpm)
    y = clicks(times, np.ones(len(times)) * 0.8, 41, 100, 30)
    assert estimate_bpm(np.stack([y, y])) == pytest.approx(bpm, abs=0.05)


def test_no_tempo_in_silence():
    assert estimate_bpm(np.zeros((2, SR * 10), np.float32)) is None


def test_bleed_is_told_apart_from_playing():
    kick = clicks([0.5, 1.5, 2.5], [0.9] * 3, 4, 60)
    tom = clicks([1.0], [0.6], 4, 110) + 0.05 * kick
    audio = {"kick": np.stack([kick, kick]), "toms": np.stack([tom, tom])}
    hits = {
        "kick": Performance([Note(t, t + 0.05, 36, 100) for t in (0.5, 1.5, 2.5)]),
        "toms": Performance([Note(t, t + 0.05, 47, 100) for t in (0.5, 1.0, 1.5, 2.5)]),
    }
    out = bleed.clean(hits, {k: bleed.profile(v) for k, v in audio.items()})
    assert len(out["kick"].notes) == 3
    assert [n.start for n in out["toms"].notes] == [1.0]


def test_same_note_in_two_stems():
    loud = np.pad(tone(60, 1.0), (0, SR)).astype(np.float32)
    note = lambda: Performance([Note(0, 1, 60, 90)])
    for level, survivors in ((0.05, 0), (0.7, 1)):  # leak, then a genuine unison
        audio = {"piano": loud, "synth": loud * level}
        out = bleed.clean({"piano": note(), "synth": note()},
                          {k: bleed.profile(np.stack([v, v])) for k, v in audio.items()})
        assert len(out["piano"].notes) == 1 and len(out["synth"].notes) == survivors


def test_rebound_is_not_a_second_hit():
    y = clicks([0.5, 0.6, 1.5, 1.62], [0.9, 0.35, 0.9, 0.9], 2.5, 60, 60)
    hits = transcribe_drums(y, SR, "kick", 36)
    assert np.allclose([h.start for h in hits], [0.5, 1.5, 1.62], atol=0.012)


def test_processes_starting_together_do_not_break_each_other(tmp_path):
    """They used to corrupt a shared cache of compiled code, and every later run crashed."""
    import os
    import subprocess
    import sys

    code = ("import numpy as np; from stemstudio.tempo import estimate_bpm; t = np.arange(44100 * 10) / 44100 % 0.5;"
            "y = (np.sin(345 * t) * np.exp(-t * 18)).astype('f'); assert abs(estimate_bpm(np.stack([y, y])) - 120) < 1")
    env = {k: v for k, v in os.environ.items() if k != "NUMBA_CACHE_DIR"}
    together = [subprocess.Popen([sys.executable, "-c", code], env=env) for _ in range(3)]
    assert [p.wait(180) for p in together] == [0, 0, 0]
    assert subprocess.run([sys.executable, "-c", code], env=env).returncode == 0
