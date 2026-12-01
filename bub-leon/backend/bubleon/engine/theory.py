"""Music theory primitives: keys, scales, chords, voice leading.

Everything here is deterministic and dependency-free so it can be unit tested exhaustively.
"""
from __future__ import annotations

import re
from dataclasses import dataclass

NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
_FLAT_TO_SHARP = {"Db": "C#", "Eb": "D#", "Gb": "F#", "Ab": "G#", "Bb": "A#", "Cb": "B", "Fb": "E",
                  "E#": "F", "B#": "C"}

# Interval sets (semitones from tonic).
SCALES: dict[str, tuple[int, ...]] = {
    "major": (0, 2, 4, 5, 7, 9, 11),
    "minor": (0, 2, 3, 5, 7, 8, 10),            # natural minor / aeolian
    "harmonic_minor": (0, 2, 3, 5, 7, 8, 11),
    "melodic_minor": (0, 2, 3, 5, 7, 9, 11),
    "dorian": (0, 2, 3, 5, 7, 9, 10),
    "phrygian": (0, 1, 3, 5, 7, 8, 10),
    "lydian": (0, 2, 4, 6, 7, 9, 11),
    "mixolydian": (0, 2, 4, 5, 7, 9, 10),
    "locrian": (0, 1, 3, 5, 6, 8, 10),
    "phrygian_dominant": (0, 1, 4, 5, 7, 8, 10),
}
SCALE_ALIASES = {
    "maj": "major", "ionian": "major", "m": "minor", "min": "minor", "aeolian": "minor",
    "natural_minor": "minor", "harmonic": "harmonic_minor", "melodic": "melodic_minor",
}
# Scales whose 3rd degree is minor (used for key-signature export and chord quality defaults).
MINOR_LIKE = {"minor", "harmonic_minor", "melodic_minor", "dorian", "phrygian", "locrian", "phrygian_dominant"}


def note_to_pc(name: str) -> int:
    name = name.strip()
    if not name:
        raise ValueError("empty note name")
    n = name[0].upper() + name[1:].replace("♯", "#").replace("♭", "b")
    n = _FLAT_TO_SHARP.get(n, n)
    if n not in NOTE_NAMES:
        raise ValueError(f"unknown note name: {name!r}")
    return NOTE_NAMES.index(n)


def midi_to_name(note: int) -> str:
    return f"{NOTE_NAMES[note % 12]}{note // 12 - 1}"


@dataclass(frozen=True)
class Key:
    tonic: int          # pitch class 0..11
    mode: str           # key into SCALES

    @property
    def intervals(self) -> tuple[int, ...]:
        return SCALES[self.mode]

    @property
    def pitch_classes(self) -> set[int]:
        return {(self.tonic + i) % 12 for i in self.intervals}

    @property
    def is_minor(self) -> bool:
        return self.mode in MINOR_LIKE

    def name(self) -> str:
        mode = self.mode.replace("_", " ")
        return f"{NOTE_NAMES[self.tonic]} {mode}"

    def contains(self, midi_note: int) -> bool:
        return midi_note % 12 in self.pitch_classes

    def degree_to_midi(self, degree: int, octave: int = 4) -> int:
        """Scale degree (0-based, may be negative or >6) to MIDI note. Octave 4 => C4 = 60."""
        steps = len(self.intervals)
        o, d = divmod(degree, steps)
        return 12 * (octave + 1 + o) + self.tonic + self.intervals[d]

    def snap(self, midi_note: int) -> int:
        """Nearest in-scale note (ties resolve downward)."""
        for delta in (0, -1, 1, -2, 2):
            if self.contains(midi_note + delta):
                return midi_note + delta
        return midi_note

    def degree_of(self, midi_note: int) -> int | None:
        pc = (midi_note - self.tonic) % 12
        return self.intervals.index(pc) if pc in self.intervals else None

    def key_signature(self) -> tuple[int, int]:
        """(sharps/flats count -7..7, 0=major/1=minor) for the MIDI key-signature meta event."""
        # Relative major tonic for minor-like modes.
        if self.is_minor:
            major_tonic = (self.tonic + 3) % 12
            mi = 1
        else:
            major_tonic = self.tonic
            mi = 0
        circle = {0: 0, 7: 1, 2: 2, 9: 3, 4: 4, 11: 5, 6: 6, 5: -1, 10: -2, 3: -3, 8: -4, 1: -5}
        return circle[major_tonic], mi




def parse_key(text: str) -> Key:
    """Parse 'F minor', 'F#m', 'Bb major', 'D dorian', 'A' (=> A minor? no: A major)."""
    t = text.strip()
    m = re.fullmatch(
        r"\s*([A-Ga-g])\s*([#b♯♭]|sharp|flat)?\s*(.*)\s*", t, flags=re.IGNORECASE)
    if not m:
        raise ValueError(f"cannot parse key: {text!r}")
    letter, acc, rest = m.group(1).upper(), (m.group(2) or ""), m.group(3).strip().lower()
    acc = {"sharp": "#", "flat": "b", "♯": "#", "♭": "b"}.get(acc.lower(), acc)
    tonic = note_to_pc(letter + acc)
    rest = rest.replace(" ", "_")
    if rest in ("", "major", "maj", "ionian"):
        mode = "major"
    elif rest in ("m", "min", "minor", "aeolian"):
        mode = "minor"
    else:
        mode = SCALE_ALIASES.get(rest, rest)
        if mode not in SCALES:
            raise ValueError(f"unknown mode {rest!r} in key {text!r}")
    return Key(tonic, mode)


# ---------------------------------------------------------------------------------- chords
@dataclass(frozen=True)
class Chord:
    root_degree: int            # 0-based scale degree
    size: int = 3               # 3 triad, 4 seventh, 5 ninth
    inversion: int = 0
    sus: int = 0                # 2 or 4 replaces the third
    label: str = ""

    def pitch_classes(self, key: Key) -> list[int]:
        degs = [self.root_degree + 2 * i for i in range(self.size)]
        if self.sus == 2:
            degs[1] = self.root_degree + 1
        elif self.sus == 4:
            degs[1] = self.root_degree + 3
        return [key.degree_to_midi(d, 0) % 12 for d in degs]

    def root_pc(self, key: Key) -> int:
        return key.degree_to_midi(self.root_degree, 0) % 12


_ROMAN = {"i": 0, "ii": 1, "iii": 2, "iv": 3, "v": 4, "vi": 5, "vii": 6}


def parse_progression(text: str) -> list[Chord]:
    """Parse 'i-VI-III-VII' or 'vi IV I V' or '1 6 4 5' into diatonic chords.

    Case is accepted but quality is diatonic to the key (the scale decides major/minor).
    Suffixes: 7 (seventh), 9 (ninth), sus2, sus4.
    """
    chords: list[Chord] = []
    for tok in re.split(r"[\s\-,|]+", text.strip()):
        if not tok:
            continue
        m = re.fullmatch(r"([ivIV]+|[1-7])(7|9|sus2|sus4)?", tok)
        if not m:
            raise ValueError(f"bad chord token {tok!r}")
        base, ext = m.group(1), m.group(2) or ""
        deg = int(base) - 1 if base.isdigit() else _ROMAN[base.lower()]
        size = 4 if ext == "7" else 5 if ext == "9" else 3
        sus = 2 if ext == "sus2" else 4 if ext == "sus4" else 0
        chords.append(Chord(deg, size=size, sus=sus, label=tok))
    if not chords:
        raise ValueError("empty progression")
    return chords


def voice_chord(key: Key, chord: Chord, low: int, high: int, previous: list[int] | None = None) -> list[int]:
    """Choose a voicing of `chord` within [low, high] that minimises motion from `previous`.

    Voice leading: every candidate voicing (all inversions, in every octave that fits) is scored
    by total semitone movement against the previous voicing plus a small penalty for leaving the
    centre of the range. Without a previous chord, the inversion closest to the range centre wins.
    """
    pcs = chord.pitch_classes(key)
    n = len(pcs)
    candidates: list[list[int]] = []
    for inv in range(n):
        order = pcs[inv:] + pcs[:inv]
        for base_oct in range(low // 12 - 1, high // 12 + 2):
            notes = []
            cur = base_oct * 12 + order[0]
            notes.append(cur)
            for pc in order[1:]:
                nxt = cur + ((pc - cur) % 12 or 12)
                notes.append(nxt)
                cur = nxt
            if notes[0] >= low and notes[-1] <= high:
                candidates.append(notes)
    if not candidates:  # range too narrow: fall back to closed root position near low
        base = low + ((pcs[0] - low) % 12)
        out, cur = [base], base
        for pc in pcs[1:]:
            cur = cur + ((pc - cur) % 12 or 12)
            out.append(cur)
        return out
    centre = (low + high) / 2

    def score(v: list[int]) -> float:
        s = abs(sum(v) / len(v) - centre) * 0.25
        if previous:
            pv = sorted(previous)
            # pair voices by sorted position; extra voices compare with nearest previous note
            for i, note in enumerate(sorted(v)):
                ref = pv[min(i, len(pv) - 1)]
                s += abs(note - ref)
        return s

    return min(candidates, key=score)


def chord_tones_midi(key: Key, chord: Chord, low: int, high: int) -> list[int]:
    """All MIDI notes in [low, high] whose pitch class belongs to the chord."""
    pcs = set(chord.pitch_classes(key))
    return [n for n in range(low, high + 1) if n % 12 in pcs]
