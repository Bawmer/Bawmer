import mido
import numpy as np
import pytest
import torch

from stemstudio import chords
from stemstudio.chords import Chord, Key
from stemstudio.midi.notes import Note

SR = 44100
CPU = torch.device("cpu")
Q = {name: i for i, (name, _) in enumerate(chords.QUALITIES)}


def play(progression, seconds, start=0.0):
    """Struck chords with a bass note and a click on every beat (4 per chord)."""
    y = np.zeros(int((start + seconds * len(progression)) * SR) + 1)
    rng = np.random.default_rng(0)
    for i, pitches in enumerate(progression):
        t = np.arange(int(seconds * SR)) / SR
        at = int((start + i * seconds) * SR)
        for p in pitches:
            f = 440 * 2 ** ((p - 69) / 12)
            y[at: at + len(t)] += sum(np.sin(2 * np.pi * f * k * t) / k**2 for k in range(1, 5)) * np.exp(-t) * 0.05
        for k in range(4):
            j = at + int(k * seconds / 4 * SR)
            y[j: j + 900] += 0.3 * rng.standard_normal(900) * np.exp(-np.arange(900) / 150)
    return np.stack([y, y]).astype(np.float32)


C, AM, F, G7 = [36, 60, 64, 67], [33, 57, 60, 64], [41, 60, 65, 69], [43, 59, 62, 65, 67]


def test_progression_with_beat_accurate_changes():
    found = chords.detect(play([C, AM, F, G7] * 2, 2.0, start=0.3), CPU, bpm=120)
    key = chords.find_key(found)
    assert [chords.label(c, key) for c in found] == ["C", "Am", "F", "G7"] * 2
    assert str(key) == "C major"
    assert np.abs(np.array([c.start for c in found[1:]]) - (0.3 + 2 * np.arange(1, 8))).max() < 0.012
    assert found[-1].end == pytest.approx(16.3, abs=0.01)
    assert all(a.end == b.start for a, b in zip(found, found[1:]))


def test_silence_and_very_short_audio():
    assert chords.detect(np.zeros((2, SR * 5), np.float32), CPU, 120) == []
    assert isinstance(chords.detect(play([C], 1.0), CPU, 120), list)


@pytest.mark.parametrize("bpm,offset", [(90, 0.1), (128, 0.237), (174, 0.0)])
def test_beat_grid_phase(bpm, offset):
    y = np.zeros(20 * SR)
    t = np.arange(4000) / SR
    for at in np.arange(offset, 19.5, 60 / bpm):
        y[round(at * SR): round(at * SR) + 4000] += np.sin(2 * np.pi * 60 * t) * np.exp(-t * 30)
    first = chords.beat_grid(np.stack([y, y]), bpm)
    error = (first - offset + 30 / bpm) % (60 / bpm) - 30 / bpm
    assert abs(error) < 0.01
    noise = np.random.default_rng(0).standard_normal((2, 20 * SR)) * 0.1
    assert chords.beat_grid(noise, bpm) is None


def test_names_follow_the_key():
    eb = Chord(0, 1, 3, Q["maj7"])
    assert chords.label(eb, Key(3, False)) == "Ebmaj7" and chords.label(eb, Key(4, False)) == "D#maj7"
    assert str(Key(10, True)) == "Bb minor" and str(Key(6, True)) == "F# minor"


def test_bass_names_inversions_only_when_clear():
    c = [Chord(0, 2, 0, Q[""])]
    assert chords.label(chords.add_bass(c, [Note(0, 2, 40, 90)])[0], None) == "C/E"
    assert chords.add_bass(c, [Note(0, 2, 36, 90)]) == c  # root
    assert chords.add_bass(c, [Note(0, 2, 38, 90)]) == c  # not a chord tone
    assert chords.add_bass(c, [Note(0, 1, 36, 90), Note(1, 2, 40, 90)]) == c  # walking
    assert chords.add_bass(c, []) == c


def test_chord_midi(tmp_path):
    from stemstudio.midi.writer import write_chords

    found = [Chord(0, 2, 0, Q[""], bass=4), Chord(2, 4, 9, Q["m7"])]
    perf = chords.performance(found)
    assert [n.pitch for n in perf.notes[:4]] == [40, 55, 60, 64]
    write_chords(tmp_path / "c.mid", perf, 120, 4.0, [(0, "C/E"), (2, "Am7")])
    song = mido.MidiFile(tmp_path / "c.mid")
    now, marks = 0, []
    for m in song.tracks[0]:
        now += m.time
        if m.type == "marker":
            marks.append((now / song.ticks_per_beat, m.text))
    assert marks == [(0, "C/E"), (4, "Am7")]
    assert sum(m.type == "note_on" for m in song.tracks[1]) == 9


@pytest.mark.parametrize("cents", [-45, 45])
def test_recordings_away_from_a440(cents):
    import soxr

    y = play([C, AM, F, G7], 2.0)
    speed = 2 ** (cents / 1200)
    y = soxr.resample(y.T, SR * speed, SR).T
    assert chords.tuning(soxr.resample(y.mean(axis=0), SR, chords.SR)) == pytest.approx(cents, abs=8)
    assert [chords.label(c, None) for c in chords.detect(y, CPU)] == ["C", "Am", "F", "G7"]
