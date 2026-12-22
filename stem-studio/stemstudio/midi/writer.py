"""Standard MIDI files that line up with the audio stems from bar 1, beat 1."""
from __future__ import annotations

from pathlib import Path

import mido

from ..stems import STEMS
from .notes import Performance

PPQ = 960
BEND_RANGE = 2  # semitones, the General MIDI default


def _track(stem_id: str, perf: Performance, bpm: float, channel: int, length: float) -> mido.MidiTrack:
    stem = STEMS[stem_id]

    def tick(seconds: float) -> int:
        return max(0, round(seconds * bpm / 60 * PPQ))

    events: list[tuple[int, int, mido.Message]] = []

    def add(t: int, rank: int, kind: str, **kw) -> None:
        events.append((t, rank, mido.Message(kind, channel=channel, **kw)))

    if stem.midi != "drum":
        add(0, 0, "program_change", program=stem.program)
    for n in perf.notes:
        a = tick(n.start)
        b = max(a + 1, tick(n.end))
        if n.bends:
            for t, semitones in n.bends:
                value = max(-8192, min(8191, round(semitones / BEND_RANGE * 8192)))
                add(min(max(tick(t), a), b), 2, "pitchwheel", pitch=value)
            add(b, 1, "pitchwheel", pitch=0)
        add(a, 3, "note_on", note=n.pitch, velocity=n.velocity)
        add(b, 0, "note_off", note=n.pitch, velocity=0)
    for on, off in perf.pedal:
        add(tick(on), 1, "control_change", control=64, value=127)
        add(max(tick(on) + 1, tick(off)), 0, "control_change", control=64, value=0)

    track = mido.MidiTrack([mido.MetaMessage("track_name", name=stem.label)])
    now = 0
    for t, _, message in sorted(events, key=lambda e: (e[0], e[1])):
        track.append(message.copy(time=t - now))
        now = t
    track.append(mido.MetaMessage("end_of_track", time=max(0, tick(length) - now)))
    return track


def write_midi(path: Path, parts: dict[str, Performance], bpm: float, length: float) -> None:
    song = mido.MidiFile(type=1, ticks_per_beat=PPQ, charset="utf-8")
    song.tracks.append(mido.MidiTrack([
        mido.MetaMessage("track_name", name="Tempo"),
        mido.MetaMessage("set_tempo", tempo=mido.bpm2tempo(bpm)),
        mido.MetaMessage("time_signature", numerator=4, denominator=4),
        mido.MetaMessage("end_of_track"),
    ]))
    channels = [c for c in range(16) if c != 9]
    melodic = 0
    for stem_id, perf in parts.items():
        if STEMS[stem_id].midi == "drum":
            channel = 9
        else:
            channel = channels[melodic % len(channels)]
            melodic += 1
        song.tracks.append(_track(stem_id, perf, bpm, channel, length))
    song.save(path)
