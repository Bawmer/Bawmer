from __future__ import annotations

from dataclasses import dataclass, field


@dataclass
class Note:
    start: float  # seconds
    end: float
    pitch: int
    velocity: int
    bends: list[tuple[float, float]] = field(default_factory=list)  # (seconds, semitones)


@dataclass
class Performance:
    notes: list[Note] = field(default_factory=list)
    pedal: list[tuple[float, float]] = field(default_factory=list)  # sustain on/off times


def monophonic(notes: list[Note]) -> list[Note]:
    """Reduce to one voice: the strongest note wins, a new note ends the previous one."""
    kept: list[Note] = []
    for n in sorted(notes, key=lambda n: -n.velocity * (n.end - n.start) ** 0.5):
        length = n.end - n.start
        clash = sum(max(0.0, min(n.end, k.end) - max(n.start, k.start)) for k in kept)
        if clash <= 0.5 * length:
            kept.append(n)
    kept.sort(key=lambda n: n.start)
    for a, b in zip(kept, kept[1:]):
        a.end = min(a.end, b.start)
    kept = [n for n in kept if n.end - n.start > 0.03]
    for n in kept:
        n.bends = [b for b in n.bends if b[0] <= n.end]
    return kept


HARMONICS = (12, 19, 24, 28, 31)


def drop_harmonics(notes: list[Note], ratio: float) -> list[Note]:
    """Remove overtones that were transcribed as extra notes.

    A note goes when it starts together with (or during) a note one of its harmonics below
    and is weaker than `ratio` times that note.
    """
    out = []
    for n in notes:
        ghost = any(
            n.pitch - m.pitch in HARMONICS
            and m.start - 0.05 <= n.start < m.end - 0.02
            and n.velocity < ratio * m.velocity
            for m in notes
        )
        if not ghost:
            out.append(n)
    return out
