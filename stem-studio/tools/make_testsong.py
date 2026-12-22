"""Render a MIDI file into a mix plus exact ground-truth stems (needs fluidsynth and a GM soundfont).

    python tools/make_testsong.py song.mid outdir --start 60 --length 40
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

import mido
import numpy as np
import soundfile as sf

LANES = [("piano", {0, 1, 2, 3}), ("digital-piano", {4, 5}), ("organ", range(16, 21)), ("acoustic-guitar", {24, 25}),
         ("electric-guitar", range(26, 32)), ("bass", range(32, 40)), ("strings", range(40, 52)),
         ("brass", range(56, 64)), ("woodwind", range(64, 80)), ("synth", range(80, 104))]
DRUMS = [("kick", {35, 36}), ("snare", {38, 40}), ("hh", {42, 44, 46}), ("toms", {41, 43, 45, 47, 48, 50}),
         ("cymbals", {49, 51, 52, 53, 55, 57, 59})]


def lane(program, channel, note):
    if channel == 9:
        return next((n for n, notes in DRUMS if note in notes), "percussion")
    return next((n for n, programs in LANES if program in programs), "other")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("midi"), ap.add_argument("out", type=Path)
    ap.add_argument("--start", type=float, default=0), ap.add_argument("--length", type=float, default=40)
    ap.add_argument("--sf2", default="/usr/share/sounds/sf2/FluidR3_GM.sf2")
    a = ap.parse_args()
    song = mido.MidiFile(a.midi)
    program, now, events, opened, truth = {}, 0.0, [], {}, []
    for m in song:
        now += m.time
        if m.type == "program_change":
            program[m.channel] = m.program
        elif m.type in ("note_on", "note_off"):
            key = (m.channel, m.note)
            if m.type == "note_on" and m.velocity:
                opened[key] = (now, m.velocity)
            elif key in opened:
                t0, vel = opened.pop(key)
                p = program.get(m.channel, 0)
                if a.start <= t0 < a.start + a.length - 1:
                    end = min(now, a.start + a.length)
                    truth.append((lane(p, m.channel, m.note), m.channel, p, t0 - a.start, end - a.start, m.note, vel))
    a.out.mkdir(parents=True, exist_ok=True)
    stems = {}
    for name in sorted({t[0] for t in truth}):
        mid = mido.MidiFile(ticks_per_beat=960)
        track = mido.MidiTrack()
        mid.tracks.append(track)
        msgs = []
        for _, ch, p, t0, t1, note, vel in (t for t in truth if t[0] == name):
            msgs += [(t0, 1, mido.Message("program_change", channel=ch, program=p)),
                     (t0, 2, mido.Message("note_on", channel=ch, note=note, velocity=vel)),
                     (t1, 0, mido.Message("note_off", channel=ch, note=note))]
        last = 0
        for t, _, msg in sorted(msgs, key=lambda e: e[:2]):
            tick = round(t * 1920)  # 120 bpm, 960 ppq
            track.append(msg.copy(time=tick - last))
            last = tick
        with tempfile.TemporaryDirectory() as d:
            mid.save(f"{d}/a.mid")
            subprocess.run(["fluidsynth", "-ni", "-g", "0.4", "-r", "44100", "-O", "float", "-T", "wav", "-F",
                            f"{d}/a.wav", a.sf2, f"{d}/a.mid"], check=True, capture_output=True)
            y, _ = sf.read(f"{d}/a.wav", dtype="float32")
        y = y[: int(a.length * 44100)]
        stems[name] = np.pad(y, ((0, int(a.length * 44100) - len(y)), (0, 0)))
    mix = sum(stems.values())
    gain = 0.89 / np.abs(mix).max()
    sf.write(a.out / "mix.wav", mix * gain, 44100, subtype="FLOAT")
    for name, y in stems.items():
        sf.write(a.out / f"{name}.wav", y * gain, 44100, subtype="FLOAT")
    np.savez(a.out / "notes.npz", lane=[t[0] for t in truth], start=[t[3] for t in truth],
             end=[t[4] for t in truth], pitch=[t[5] for t in truth], velocity=[t[6] for t in truth])
    print({k: float(np.sqrt((v**2).mean())) for k, v in stems.items()})


if __name__ == "__main__":
    main()
