"""MIDI generation engine.

Every generator is a pure function of (GenContext, role parameters). Randomness comes from
`random.Random` seeded with strings derived from the master seed, so a given seed reproduces the
same song on any machine, and regenerating one role leaves the others untouched.
"""
from __future__ import annotations

import random
from dataclasses import dataclass, field

from .arrangement import Arrangement, Section
from .midifile import CC, Note, PitchBend, Track
from .theory import Chord, Key, chord_tones_midi, voice_chord

# General MIDI drum map (Groove Agent SE GM kits follow it).
KICK, RIM, SNARE, CLAP, CHH, PHH, OHH = 36, 37, 38, 39, 42, 44, 46
TOM_L, TOM_M, TOM_H, CRASH, RIDE, COWBELL, SHAKER, CONGA_H, CONGA_L, CLAVE = 41, 45, 48, 49, 51, 56, 70, 62, 64, 75

ROLE_RANGES = {
    "sub": (24, 43), "bass": (33, 55), "chords": (53, 76), "pad": (48, 79), "stab": (55, 79),
    "pluck": (60, 84), "arp": (57, 88), "lead": (62, 88), "counter": (52, 74), "atmos": (40, 76),
    "fx": (36, 96),
}

DEFAULT_PARAMS = {"aggressiveness": 0.4, "density": 0.5, "octave": 0, "humanize": 0.35, "variation": 0.5}


@dataclass
class GenContext:
    key: Key
    bpm: float
    arrangement: Arrangement
    progression: list[Chord]
    seed: int
    chord_bars: int = 1
    swing: float = 0.0
    drum_style: str = "four_on_floor"
    bass_style: str = "rolling"
    lead_density: float = 0.55
    params: dict[str, dict] = field(default_factory=dict)
    detailed: bool = True

    @property
    def beats_per_bar(self) -> int:
        return self.arrangement.beats_per_bar

    @property
    def steps_per_bar(self) -> int:
        return self.beats_per_bar * 4

    def chord_at(self, bar: int) -> Chord:
        return self.progression[(bar // self.chord_bars) % len(self.progression)]

    def p(self, role: str, name: str) -> float:
        return float(self.params.get(role, {}).get(name, DEFAULT_PARAMS[name]))

    def rng(self, *parts: object) -> random.Random:
        return random.Random(":".join(str(x) for x in (self.seed, *parts)))


# ------------------------------------------------------------------------------- helpers
def step_beat(ctx: GenContext, bar: int, step: int) -> float:
    """Beat position of a 16th step, with swing applied to off-16ths."""
    beat = bar * ctx.beats_per_bar + step / 4
    if step % 2 == 1:
        beat += ctx.swing * 0.25
    return beat


def humanize(ctx: GenContext, role: str, notes: list[Note], rng: random.Random) -> list[Note]:
    amount = ctx.p(role, "humanize")
    if amount <= 0:
        return notes
    sec_per_beat = 60.0 / ctx.bpm
    jitter = 0.006 * amount / sec_per_beat   # up to ~6 ms
    out = []
    for n in notes:
        t = max(0.0, n.start + rng.uniform(-jitter, jitter))
        v = int(round(n.velocity + rng.uniform(-9, 9) * amount))
        out.append(Note(n.pitch, round(t, 5), n.length, max(1, min(127, v))))
    return out


def euclid(pulses: int, steps: int, rotate: int = 0) -> list[int]:
    """Bjorklund/Euclidean rhythm as a list of active step indices."""
    if pulses <= 0:
        return []
    pattern = [(i * pulses) % steps < pulses for i in range(steps)]
    return [(i + rotate) % steps for i, on in enumerate(pattern) if on]


def _clip_notes(notes: list[Note], low: int, high: int) -> list[Note]:
    out = []
    for n in notes:
        p = n.pitch
        while p < low:
            p += 12
        while p > high:
            p -= 12
        out.append(Note(p, n.start, n.length, n.velocity))
    return out


def remove_overlaps(notes: list[Note]) -> list[Note]:
    """Same-pitch notes may not overlap (Cubase would show stacked duplicates)."""
    notes = sorted(notes, key=lambda n: (n.pitch, n.start))
    out: list[Note] = []
    last: dict[int, Note] = {}
    for n in notes:
        prev = last.get(n.pitch)
        if prev and prev.end() > n.start:
            if n.start - prev.start < 1e-3:
                continue  # exact duplicate onset: keep the first
            prev.length = round(n.start - prev.start, 5)
        out.append(n)
        last[n.pitch] = n
    return sorted(out, key=lambda n: (n.start, n.pitch))


def kick_steps(ctx: GenContext, bar: int, energy: float) -> set[int]:
    """Kick positions used by both the drum and bass generators (bass/kick interaction)."""
    s = ctx.drum_style
    spb = ctx.steps_per_bar
    if s in ("four_on_floor", "four_on_floor_house", "hardstyle", "afro"):
        return set(range(0, spb, 4))
    if s == "breakbeat":
        return {0, 10} if bar % 2 == 0 else {0, 6, 10}
    if s == "boom_bap":
        return {0, 7, 10}
    if s == "trap":
        return {0, 11} if bar % 2 == 0 else {0, 6, 14}
    if s == "pop":
        return {0, 8} | ({6} if energy > 0.8 else set())
    if s == "cinematic":
        return {0, 6} if energy > 0.6 else {0}
    if s == "broken":
        return set(euclid(3 + int(energy * 2), spb, (bar * 3) % 5))
    return {0} if energy > 0.3 else set()


# ----------------------------------------------------------------------------------- drums
def gen_drums(ctx: GenContext) -> tuple[Track, Track]:
    arr = ctx.arrangement
    drums, perc = Track("Drums", channel=9), Track("Percussion", channel=9)
    spb = ctx.steps_per_bar
    for sec in arr.sections:
        for bar in range(sec.start_bar, sec.end_bar):
            rel = bar - sec.start_bar
            d_lvl, p_lvl = arr.level("drums", bar), arr.level("percussion", bar)
            rng = ctx.rng("drums", bar)
            phrase_end = (rel % 8 == 7) and bar != sec.end_bar - 1
            section_end = bar == sec.end_bar - 1
            if d_lvl > 0:
                if sec.kind == "build":
                    drums.notes += _snare_roll(ctx, sec, bar, d_lvl)
                    if d_lvl > 0.5 and rel < sec.bars - 1:
                        for st in sorted(kick_steps(ctx, bar, sec.energy)):
                            drums.notes.append(Note(KICK, step_beat(ctx, bar, st), 0.25, int(90 + 20 * d_lvl)))
                else:
                    drums.notes += _drum_bar(ctx, sec, bar, d_lvl, rng, fill=(phrase_end or section_end))
            if rel == 0 and sec.energy >= 0.8 and d_lvl > 0:
                drums.notes.append(Note(CRASH, bar * ctx.beats_per_bar, 1.0, 112))
            if p_lvl > 0:
                perc.notes += _perc_bar(ctx, sec, bar, p_lvl, ctx.rng("perc", bar))
    drums.notes = remove_overlaps(humanize(ctx, "drums", drums.notes, ctx.rng("hum", "drums")))
    perc.notes = remove_overlaps(humanize(ctx, "percussion", perc.notes, ctx.rng("hum", "perc")))
    del spb
    return drums, perc


def _snare_roll(ctx: GenContext, sec: Section, bar: int, lvl: float) -> list[Note]:
    """Accelerating snare roll across a build-up: quarters -> 8ths -> 16ths -> 32nds."""
    rel = bar - sec.start_bar
    frac = rel / max(1, sec.bars)
    div = 1 if frac < 0.25 else 2 if frac < 0.5 else 4 if frac < 0.875 else 8
    notes = []
    n = ctx.beats_per_bar * div
    for i in range(n):
        t = bar * ctx.beats_per_bar + i / div
        prog = (rel + i / n) / sec.bars
        notes.append(Note(SNARE, t, 0.9 / div, int(55 + 65 * prog * max(0.6, lvl))))
    return notes


def _drum_bar(ctx: GenContext, sec: Section, bar: int, lvl: float, rng: random.Random, fill: bool) -> list[Note]:
    s, spb, bpb = ctx.drum_style, ctx.steps_per_bar, ctx.beats_per_bar
    e = sec.energy * lvl
    notes: list[Note] = []

    def hit(pitch: int, step: int, vel: float, length: float = 0.25) -> None:
        if 0 <= step < spb:
            notes.append(Note(pitch, step_beat(ctx, bar, step), length, int(max(1, min(127, vel)))))

    kicks = kick_steps(ctx, bar, sec.energy)
    if not (s == "minimal" and e < 0.4):
        for st in kicks:
            hit(KICK, st, 112 if st % 4 == 0 else 98, 0.5 if s == "hardstyle" else 0.25)

    backbeat = [4, 12] if spb >= 16 else [spb // 2]
    if s in ("four_on_floor", "four_on_floor_house", "afro", "hardstyle", "pop", "breakbeat", "boom_bap"):
        for st in backbeat:
            if e > 0.35:
                hit(CLAP if s != "breakbeat" and s != "boom_bap" else SNARE, st, 100 + 15 * e)
        if s in ("breakbeat", "boom_bap") and e > 0.5:   # ghost snares
            for st in (7, 9, 15) if s == "breakbeat" else (14,):
                if rng.random() < 0.5 + 0.3 * ctx.p("drums", "variation"):
                    hit(SNARE, st, 38 + rng.randint(0, 14))
    elif s == "trap":
        hit(CLAP, 8, 110)
    elif s == "cinematic":
        for st in ((0, 3, 6, 8, 11, 14) if e > 0.6 else (0, 8)):
            hit(TOM_L if st in (0, 8) else TOM_M, st, 80 + 40 * e, 0.5)
    elif s == "broken":
        for st in euclid(2 + int(3 * e), spb, (bar * 5 + 4) % spb):
            hit(SNARE, st, 70 + 40 * e)

    # Hats
    if s == "trap":
        for st in range(0, spb, 2):
            hit(CHH, st, 78 + (14 if st % 4 == 0 else 0))
        if e > 0.5 and rng.random() < 0.6:  # hat roll on the last beat
            base = bar * bpb + bpb - 1
            for k in range(6 if rng.random() < 0.5 else 8):
                notes.append(Note(CHH, base + k / (6 if k < 6 else 8), 0.1, 60 + 6 * k))
    elif s != "cinematic":
        for st in range(spb):
            if st % 4 == 2 and e > 0.25:
                hit(OHH if (s in ("four_on_floor", "hardstyle") and e > 0.75) else CHH, st, 92 + 12 * e,
                    0.2 if e > 0.75 else 0.12)
            elif st % 2 == 1 and e > 0.55 and s not in ("hardstyle",):
                hit(CHH, st, 55 + 25 * e + rng.randint(-6, 6), 0.1)
            elif st % 4 == 0 and s in ("four_on_floor_house", "afro") and e > 0.45:
                hit(PHH, st, 60 + 15 * e, 0.1)
    if s == "four_on_floor" and sec.kind in ("drop", "climax") and e > 0.8:
        for st in range(0, spb, 4):
            hit(RIDE, st + 2, 72, 0.3)

    if fill and e > 0.45:
        notes = [n for n in notes if n.start < bar * bpb + bpb - 1 or n.pitch in (KICK, CHH)]
        last = bar * bpb + bpb - 1
        toms = [TOM_H, TOM_H, TOM_M, TOM_M, TOM_L, TOM_L, SNARE, SNARE]
        pattern = rng.choice([[0, 1, 2, 3], [0, 2, 3], [1, 2, 3], [0, 1, 2, 3, 3.5]])
        for i, sub in enumerate(pattern):
            pitch = toms[min(len(toms) - 1, i * 2)] if rng.random() < 0.6 else SNARE
            notes.append(Note(pitch, last + sub / 4 * (4 / 4), 0.2, 85 + 8 * i))
    return notes


def _perc_bar(ctx: GenContext, sec: Section, bar: int, lvl: float, rng: random.Random) -> list[Note]:
    spb = ctx.steps_per_bar
    e = sec.energy * lvl
    notes: list[Note] = []

    def hit(pitch: int, step: float, vel: float, length: float = 0.2) -> None:
        notes.append(Note(pitch, step_beat(ctx, bar, int(step)) + (step % 1) / 4, length,
                          int(max(1, min(127, vel)))))

    if e > 0.3:  # shaker 16ths with accent on the off-beat
        for st in range(spb):
            hit(SHAKER, st, (70 if st % 4 == 2 else 48) + 15 * e, 0.1)
    if ctx.drum_style == "afro":
        # 3:2 son clave on rim + tresillo congas against the straight 4/4 kick (polyrhythm).
        for st in (0, 3, 6, 10, 12):
            hit(RIM, st, 92)
        for st in (0, 3, 6, 8, 11, 14):
            hit(CONGA_H if st % 2 == 0 else CONGA_L, st, 76 + rng.randint(-8, 10))
        if e > 0.6:  # dotted-8th tom cycle = 3-against-4
            for st in range(0, spb, 3):
                hit(TOM_M, st, 64)
    else:
        rot = rng.randint(0, 5)
        for st in euclid(3 + int(2 * e), spb, rot):
            hit(rng.choice([RIM, CONGA_H, CLAVE, COWBELL if e > 0.8 else CONGA_L]), st, 66 + 25 * e)
    return notes


# ------------------------------------------------------------------------------------ bass
def gen_bass(ctx: GenContext) -> tuple[Track, Track]:
    arr = ctx.arrangement
    bass, sub = Track("Bass"), Track("Sub Bass")
    aggr = ctx.p("bass", "aggressiveness")
    lo, hi = ROLE_RANGES["bass"]
    oct_shift = int(ctx.p("bass", "octave")) * 12
    for sec in arr.sections:
        for bar in range(sec.start_bar, sec.end_bar):
            lvl, slvl = arr.level("bass", bar), arr.level("sub", bar)
            chord = ctx.chord_at(bar)
            root = 36 + chord.root_pc(ctx.key) + oct_shift
            while root < lo:
                root += 12
            while root > lo + 14:
                root -= 12
            rng = ctx.rng("bass", bar)
            kicks = kick_steps(ctx, bar, sec.energy)
            if lvl > 0:
                bass.notes += _bass_bar(ctx, sec, bar, root, chord, kicks, lvl, aggr, rng)
            if slvl > 0:
                sroot = root - 12 if root - 12 >= ROLE_RANGES["sub"][0] else root
                sub.notes += _sub_bar(ctx, bar, sroot, kicks, slvl)
        # Filter-cutoff automation: opens through build-ups, follows energy elsewhere.
        _energy_cc(ctx, bass, sec, 74, base=int(40 + 50 * aggr))
    bass.notes = remove_overlaps(humanize(ctx, "bass", bass.notes, ctx.rng("hum", "bass")))
    sub.notes = remove_overlaps(sub.notes)
    if ctx.bass_style == "sub808":
        bass.bends = _glides(bass.notes)
    return bass, sub


def _bass_bar(ctx: GenContext, sec: Section, bar: int, root: int, chord: Chord, kicks: set[int], lvl: float,
              aggr: float, rng: random.Random) -> list[Note]:
    s, spb = ctx.bass_style, ctx.steps_per_bar
    vel_base = 84 + 36 * aggr
    gate = 0.9 - 0.45 * aggr      # aggressive => shorter, punchier notes
    fifth = root + 7
    octave = root + 12
    notes: list[Note] = []
    pcs = chord.pitch_classes(ctx.key)
    third = root + ((pcs[1] - pcs[0]) % 12)

    def put(step: int, pitch: int, length_steps: float = 1.0, accent: float = 0.0) -> None:
        if 0 <= step < spb:
            v = vel_base * (0.75 + 0.25 * lvl) + accent
            notes.append(Note(pitch, step_beat(ctx, bar, step), round(length_steps * 0.25 * gate, 4), int(v)))

    if s == "rolling":
        for st in range(spb):
            if st in kicks:
                continue
            pitch = root
            if aggr > 0.55 and st % 4 == 3 and rng.random() < aggr:
                pitch = octave
            elif rng.random() < 0.12 * ctx.p("bass", "variation"):
                pitch = fifth
            put(st, pitch, 1, 10 if st % 4 == 2 else 0)
    elif s == "offbeat":
        for st in range(2, spb, 4):
            put(st, root, 2, 8)
            if aggr > 0.6:   # galloping trance roll
                put(st + 1, root, 1)
    elif s == "house":
        pattern = [(2, root, 1.5), (3, root, 1), (6, octave, 1), (10, root, 1.5), (11, fifth, 1), (14, octave, 1)]
        if bar % 4 == 3:
            pattern[-1] = (14, third, 2)
        for st, p, ln in pattern:
            if st not in kicks or aggr > 0.7:
                put(st, p, ln, 6)
    elif s == "afro":
        for st, p in ((0, root), (3, root), (6, fifth), (10, root), (12, third), (14, root - 2 if rng.random() < .4
                                                                                 else root)):
            put(st, ctx.key.snap(p), 2)
    elif s == "hardstyle":
        for st in range(2, spb, 4):
            put(st, root, 2, 12)
    elif s == "reese":
        put(0, root, spb * 0.98 / gate)
    elif s == "sub808":
        for i, st in enumerate(sorted(kicks)):
            nxt = sorted(kicks)[i + 1] if i + 1 < len(kicks) else spb
            pitch = root if rng.random() > 0.25 else ctx.key.snap(root + rng.choice([7, 12, -2, 3]))
            put(st, pitch, (nxt - st) / max(gate, 0.3))
    elif s == "pop":
        for st in range(0, spb, 2):
            p = root if st < spb - 2 else ctx.key.snap(root + rng.choice([2, -1, 4]))
            put(st, p, 2)
    elif s == "drone":
        if bar % ctx.chord_bars == 0:
            put(0, root, spb * ctx.chord_bars / gate)
    else:
        for st in range(0, spb, 4):
            put(st + 2, root, 2)
    return [n for n in notes if n.length > 0]


def _sub_bar(ctx: GenContext, bar: int, root: int, kicks: set[int], lvl: float) -> list[Note]:
    spb = ctx.steps_per_bar
    four = ctx.drum_style in ("four_on_floor", "four_on_floor_house", "hardstyle", "afro")
    notes = []
    if four:
        # Sub between the kicks: starts on the off-beat, ends before the next kick.
        for st in range(2, spb, 4):
            notes.append(Note(root, step_beat(ctx, bar, st), 0.45, int(96 * (0.7 + 0.3 * lvl))))
    else:
        steps = sorted(kicks) or [0]
        for i, st in enumerate(steps):
            nxt = steps[i + 1] if i + 1 < len(steps) else spb
            notes.append(Note(root, step_beat(ctx, bar, st), (nxt - st) * 0.25 * 0.95, int(100 * lvl)))
    return notes


def _glides(notes: list[Note]) -> list[PitchBend]:
    """808-style glides: pitch bend into the next note when it is within +-2 semitones (default bend range)."""
    bends: list[PitchBend] = []
    srt = sorted(notes, key=lambda n: n.start)
    for a, b in zip(srt, srt[1:]):
        diff = b.pitch - a.pitch
        if 0 < abs(diff) <= 2 and abs(a.end() - b.start) < 0.05:
            t0 = max(a.start, a.end() - 0.125)
            for k in range(5):
                bends.append(PitchBend(round(t0 + k * 0.025, 4), int(diff / 2 * 8191 * k / 4)))
            bends.append(PitchBend(b.start, 0))
    return bends


def _energy_cc(ctx: GenContext, track: Track, sec: Section, cc: int, base: int) -> None:
    bpb = ctx.beats_per_bar
    if sec.kind == "build":
        steps = sec.bars * 4
        for i in range(steps + 1):
            t = sec.start_bar * bpb + i * sec.bars * bpb / steps
            track.ccs.append(CC(cc, round(t, 4), int(base * 0.5 + (127 - base * 0.5) * i / steps)))
    else:
        track.ccs.append(CC(cc, sec.start_bar * bpb, int(min(127, base + 40 * (sec.energy - 0.5)))))


# ---------------------------------------------------------------------------------- harmony
def gen_harmony(ctx: GenContext, role: str) -> Track:
    """chords / pad / stab / pluck / atmos."""
    arr = ctx.arrangement
    names = {"chords": "Chords", "pad": "Pad", "stab": "Stabs", "pluck": "Pluck", "atmos": "Atmosphere"}
    track = Track(names[role])
    lo, hi = ROLE_RANGES[role]
    prev: list[int] | None = None
    bpb, spb = ctx.beats_per_bar, ctx.steps_per_bar
    for sec in arr.sections:
        rng = ctx.rng(role, sec.name)
        rhythm = _harmony_rhythm(ctx, role, sec, rng)
        for bar in range(sec.start_bar, sec.end_bar):
            lvl = arr.level(role, bar)
            if lvl <= 0:
                continue
            chord = ctx.chord_at(bar)
            voicing = voice_chord(ctx.key, chord, lo, hi, prev)
            prev = voicing
            vel = int(60 + 45 * lvl * (0.6 + 0.4 * sec.energy))
            chord_start = bar % ctx.chord_bars == 0
            if role in ("pad", "atmos"):
                if chord_start:
                    length = ctx.chord_bars * bpb * 0.98
                    v = voicing if role == "pad" else [voicing[0] - 12, voicing[0] - 5, voicing[-1]]
                    for p in v:
                        track.notes.append(Note(p, bar * bpb, length, vel - 10))
            elif role == "chords" and rhythm == "sustain":
                if chord_start:
                    for p in voicing:
                        track.notes.append(Note(p, bar * bpb, ctx.chord_bars * bpb * 0.95, vel))
            else:
                pattern = rhythm if isinstance(rhythm, list) else [0, 6, 10]
                for i, st in enumerate(pattern):
                    if st >= spb:
                        continue
                    nxt = pattern[i + 1] if i + 1 < len(pattern) else spb
                    ln = 0.2 if role in ("stab", "pluck") else (nxt - st) * 0.25 * 0.85
                    if role == "pluck":
                        tones = chord_tones_midi(ctx.key, chord, lo, hi)
                        pitch = tones[(i * 2 + bar) % len(tones)] if tones else voicing[0]
                        track.notes.append(Note(pitch, step_beat(ctx, bar, st), ln, vel))
                    else:
                        for p in voicing:
                            track.notes.append(Note(p, step_beat(ctx, bar, st), ln, vel))
        if role in ("pad", "atmos"):
            _swell(ctx, track, sec)
        elif role in ("stab", "pluck", "chords"):
            _energy_cc(ctx, track, sec, 74, base=70)
    track.notes = remove_overlaps(humanize(ctx, role, track.notes, ctx.rng("hum", role)))
    return track


def _harmony_rhythm(ctx: GenContext, role: str, sec: Section, rng: random.Random) -> str | list[int]:
    if role == "chords":
        if ctx.drum_style in ("four_on_floor_house", "afro") or (sec.energy > 0.8 and rng.random() < 0.5):
            return rng.choice([[2, 6, 10, 14], [0, 3, 6, 10, 14], [2, 5, 10, 13]])
        return "sustain"
    if role == "stab":
        return rng.choice([[0, 3, 6], [2, 7, 10], [3, 6, 11, 14], [0, 6, 10]])
    if role == "pluck":
        return rng.choice([[0, 2, 3, 6, 8, 10, 11, 14], [0, 3, 6, 8, 11, 14], [0, 2, 4, 6, 8, 10, 12, 14]])
    return "sustain"


def _swell(ctx: GenContext, track: Track, sec: Section) -> None:
    """Expression (CC11) swell across each section and mod wheel (CC1) motion in breakdowns."""
    bpb = ctx.beats_per_bar
    start, length = sec.start_bar * bpb, sec.bars * bpb
    rise = sec.kind in ("intro", "build", "breakdown")
    for i in range(9):
        t = start + length * i / 8
        v = int(70 + 57 * (i / 8)) if rise else int(110 - 10 * abs(4 - i) / 4)
        track.ccs.append(CC(11, round(t, 3), v))
    if sec.kind == "breakdown":
        for i in range(17):
            track.ccs.append(CC(1, round(start + length * i / 16, 3), int(64 + 50 * ((i % 8) / 8))))


# ------------------------------------------------------------------------------------- arp
def gen_arp(ctx: GenContext) -> Track:
    arr = ctx.arrangement
    track = Track("Arp")
    lo, hi = ROLE_RANGES["arp"]
    rng0 = ctx.rng("arp", "shape")
    shape = rng0.choice(["up", "down", "updown", "converge", "random"])
    rate = 4 if ctx.bpm < 140 else 2  # 16ths, or 8ths at high tempos
    bpb = ctx.beats_per_bar
    for bar in range(arr.total_bars):
        lvl = arr.level("arp", bar)
        if lvl <= 0:
            continue
        chord = ctx.chord_at(bar)
        base = voice_chord(ctx.key, chord, lo, lo + 14)
        tones = sorted(set(base + [p + 12 for p in base]))
        tones = [t for t in tones if t <= hi] or base
        seq = _arp_sequence(tones, shape, ctx.rng("arp", bar))
        n = bpb * rate
        for i in range(n):
            t = bar * bpb + i / rate
            if i % 2 == 1 and rate == 4:
                t += ctx.swing * 0.25
            accent = 14 if i % 4 == 0 else 0
            track.notes.append(Note(seq[i % len(seq)], round(t, 5), 0.9 / rate, int(62 + 30 * lvl + accent)))
    for sec in arr.sections:
        _energy_cc(ctx, track, sec, 74, base=60)
    track.notes = remove_overlaps(humanize(ctx, "arp", track.notes, ctx.rng("hum", "arp")))
    return track


def _arp_sequence(tones: list[int], shape: str, rng: random.Random) -> list[int]:
    if shape == "up":
        return tones
    if shape == "down":
        return list(reversed(tones))
    if shape == "updown":
        return tones + list(reversed(tones[1:-1]))
    if shape == "converge":
        out, lo, hi = [], 0, len(tones) - 1
        while lo <= hi:
            out.append(tones[lo])
            if lo != hi:
                out.append(tones[hi])
            lo, hi = lo + 1, hi - 1
        return out
    seq = tones[:]
    rng.shuffle(seq)
    return seq


# ---------------------------------------------------------------------------------- melody
@dataclass
class Motif:
    onsets: list[float]        # beats within a 2-bar cell
    lengths: list[float]
    contour: list[int]         # scale-degree offsets relative to the phrase anchor


def make_motif(ctx: GenContext, role: str = "lead", bars: int = 2) -> Motif:
    rng = ctx.rng("motif", role)
    density = max(0.15, min(0.95, ctx.lead_density * (0.6 + 0.8 * ctx.p(role, "density"))))
    cell = bars * ctx.beats_per_bar
    grid = 0.5 if density < 0.5 else 0.25
    onsets: list[float] = []
    t = 0.0
    while t < cell - 0.01:
        strong = abs(t % 1) < 1e-6
        if rng.random() < density + (0.25 if strong else 0):
            onsets.append(t)
        t += grid
    if not onsets or onsets[0] != 0.0:
        onsets.insert(0, 0.0)
    lengths = []
    for i, o in enumerate(onsets):
        nxt = onsets[i + 1] if i + 1 < len(onsets) else cell
        lengths.append(round(min(nxt - o, 2.0) * rng.uniform(0.7, 0.95), 4))
    contour = [0]
    for _ in onsets[1:]:
        r = rng.random()
        step = rng.choice([-1, 1]) if r < 0.55 else rng.choice([-2, 2]) if r < 0.85 else rng.choice([-4, 3, 4, -3])
        nxt = contour[-1] + step
        if abs(nxt) > 6:   # stay within a singable range around the anchor
            nxt = contour[-1] - step
        contour.append(nxt)
    return Motif(onsets, lengths, contour)


def gen_melody(ctx: GenContext, role: str = "lead", lead_track: Track | None = None) -> Track:
    """Lead (motif development with call & response) or counter-melody (fills the lead's gaps)."""
    arr = ctx.arrangement
    track = Track("Lead" if role == "lead" else "Counter Melody")
    lo, hi = ROLE_RANGES[role]
    octv = int(ctx.p(role, "octave")) * 12
    bpb = ctx.beats_per_bar
    motif = make_motif(ctx, role)
    cell_bars = 2
    lead_onsets = sorted({round(n.start * 4) / 4 for n in lead_track.notes}) if lead_track else []
    lead_set = set(lead_onsets)
    for sec in arr.sections:
        for cell_start in range(sec.start_bar, sec.end_bar, cell_bars):
            lvl = arr.level(role, cell_start)
            if lvl <= 0:
                continue
            idx = (cell_start - sec.start_bar) // cell_bars   # position inside the 8-bar phrase
            rng = ctx.rng(role, "cell", cell_start)
            chord = ctx.chord_at(cell_start)
            anchor_deg = chord.root_degree + (2 if role == "lead" else 0)
            if sec.occurrence > 1 and role == "lead":
                anchor_deg += 2   # later peaks lift the line
            phrase_pos = idx % 4
            if role == "counter":
                track.notes += _counter_cell(ctx, cell_start, cell_bars, lead_set, lo, hi, lvl, rng)
                continue
            contour = list(motif.contour)
            onsets, lengths = list(motif.onsets), list(motif.lengths)
            if phrase_pos == 1:    # answer: transposed restatement
                contour = [c + 1 for c in contour]
            elif phrase_pos == 2 and ctx.p(role, "variation") > 0.3:   # variation: inversion
                contour = [-c for c in contour]
            elif phrase_pos == 3:  # response: resolve to the tonic on the final note
                contour = contour[: max(2, len(contour) - 1)]
                onsets, lengths = onsets[: len(contour)], lengths[: len(contour)]
            for o, ln, c in zip(onsets, lengths, contour):
                beat = cell_start * bpb + o
                bar_here = int(beat // bpb)
                ch_here = ctx.chord_at(bar_here)
                pitch = ctx.key.degree_to_midi(anchor_deg + c, 5) + octv
                if abs(o % 2) < 1e-6:   # strong beats land on chord tones
                    tones = chord_tones_midi(ctx.key, ch_here, pitch - 6, pitch + 6)
                    if tones:
                        pitch = min(tones, key=lambda t: abs(t - pitch))
                track.notes.append(Note(pitch, round(beat, 5), ln, int(80 + 30 * lvl * sec.energy)))
            if phrase_pos == 3:
                end_beat = (cell_start + cell_bars) * bpb - 1.0
                tonic = ctx.key.degree_to_midi(0, 5) + octv
                track.notes = [n for n in track.notes if n.start < end_beat - 1e-6]
                track.notes.append(Note(tonic, end_beat, 0.95, int(84 + 20 * lvl)))
        _energy_cc(ctx, track, sec, 74, base=72)
    track.notes = remove_overlaps(_clip_notes(humanize(ctx, role, track.notes, ctx.rng("hum", role)), lo, hi))
    return track


def _counter_cell(ctx: GenContext, cell_start: int, cell_bars: int, lead_onsets: set[float], lo: int, hi: int,
                  lvl: float, rng: random.Random) -> list[Note]:
    """Counter-melody: answers in the lead's gaps; under a busy lead it becomes a sustained line."""
    bpb = ctx.beats_per_bar
    notes = []
    prev_pitch = None

    def next_pitch(beat: float) -> int | None:
        nonlocal prev_pitch
        tones = chord_tones_midi(ctx.key, ctx.chord_at(int(beat // bpb)), lo, hi)
        if not tones:
            return None
        if prev_pitch is None:
            pitch = tones[len(tones) // 2]
        else:   # stepwise: nearest different chord tone, slight random preference
            cands = [t for t in tones if t != prev_pitch] or tones
            pitch = min(cands, key=lambda t: abs(t - prev_pitch) + rng.random() * 2)
        prev_pitch = pitch
        return pitch

    for bar in range(cell_start, cell_start + cell_bars):
        b0 = bar * bpb
        in_bar = [o for o in lead_onsets if b0 <= o < b0 + bpb]
        free = [i for i in range(bpb)
                if not any(abs(b0 + i + 0.5 - o) < 0.13 or abs(b0 + i - o) < 0.13 for o in in_bar)]
        if lead_onsets and len(free) < 2:    # busy lead: two sustained half-bar notes underneath
            for half in range(2):
                t = b0 + half * bpb / 2
                p = next_pitch(t)
                if p is not None:
                    notes.append(Note(p, t, bpb / 2 * 0.95, int(58 + 24 * lvl)))
            continue
        for beat_i in range(bpb):
            beat = b0 + beat_i
            busy = any(abs(beat + 0.5 - o) < 0.13 or abs(beat - o) < 0.13 for o in in_bar)
            if busy or (not lead_onsets and beat_i % 2 == 1):
                continue
            p = next_pitch(beat)
            if p is not None:
                notes.append(Note(p, beat + (0.5 if lead_onsets else 0), 0.45 if lead_onsets else 1.8,
                                  int(64 + 26 * lvl)))
    return notes


# -------------------------------------------------------------------------------------- fx
def gen_fx(ctx: GenContext) -> Track:
    """Risers, impacts and downlifters as MIDI + CC automation (sample versions come from the library)."""
    arr = ctx.arrangement
    track = Track("FX")
    bpb = ctx.beats_per_bar
    for i, sec in enumerate(arr.sections):
        nxt = arr.sections[i + 1] if i + 1 < len(arr.sections) else None
        if sec.kind == "build" or (nxt and nxt.kind in ("drop", "chorus", "climax") and sec.bars >= 8):
            span = min(sec.bars, 8 if sec.kind != "build" else sec.bars)
            start = (sec.end_bar - span) * bpb
            track.notes.append(Note(72, start, span * bpb - 0.05, 90))       # riser
            for k in range(span * 2 + 1):
                t = start + k * (span * bpb) / (span * 2)
                track.ccs.append(CC(1, round(t, 3), int(127 * k / (span * 2))))
        if sec.kind in ("drop", "climax", "chorus") and sec.start_bar > 0:
            track.notes.append(Note(36, sec.start_bar * bpb, 2.0, 120))      # impact
        if sec.kind == "breakdown" and sec.start_bar > 0:
            track.notes.append(Note(60, sec.start_bar * bpb, 4.0, 96))       # downlifter
    track.notes = remove_overlaps(track.notes)
    return track


# ------------------------------------------------------------------------------- generate
ROLE_ORDER = ["drums", "percussion", "bass", "sub", "chords", "pad", "stab", "pluck", "arp", "lead", "counter",
              "fx", "atmos"]


def generate_tracks(ctx: GenContext, only: set[str] | None = None,
                    existing: dict[str, Track] | None = None) -> dict[str, Track]:
    """Generate all roles in the arrangement (or `only` a subset, keeping `existing` tracks for the rest)."""
    roles = [r for r in ROLE_ORDER if r in ctx.arrangement.roles]
    out: dict[str, Track] = dict(existing or {})

    def want(r: str) -> bool:
        return r in roles and (only is None or r in only)

    if want("drums") or want("percussion"):
        d, p = gen_drums(ctx)
        if want("drums"):
            out["drums"] = d
        if want("percussion"):
            out["percussion"] = p
    if want("bass") or want("sub"):
        b, s = gen_bass(ctx)
        if want("bass"):
            out["bass"] = b
        if want("sub"):
            out["sub"] = s
    for r in ("chords", "pad", "stab", "pluck", "atmos"):
        if want(r):
            out[r] = gen_harmony(ctx, r)
    if want("arp"):
        out["arp"] = gen_arp(ctx)
    if want("lead"):
        out["lead"] = gen_melody(ctx, "lead")
    if want("counter"):
        out["counter"] = gen_melody(ctx, "counter", out.get("lead"))
    if want("fx"):
        out["fx"] = gen_fx(ctx)
    return {r: out[r] for r in ROLE_ORDER if r in out}
