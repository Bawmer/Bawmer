"""Data model shared by parser, writer, batch runner and GUI."""
from __future__ import annotations

from dataclasses import dataclass, field
from enum import Enum
from pathlib import Path

PAD_COUNT = 16
BASE_NOTE = 36  # Maschine pad 1 (bottom-left) = C1 = MIDI 36, same as Ableton


def pad_to_note(pad_index: int) -> int:
    """Pad index 0..15 (A1..A16) -> MIDI note 36..51."""
    if not 0 <= pad_index < PAD_COUNT:
        raise ValueError(f"pad index out of range: {pad_index}")
    return BASE_NOTE + pad_index


def pad_label(pad_index: int, group: str = "A") -> str:
    return f"{group}{pad_index + 1}"


NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]


def note_name(note: int) -> str:
    """MIDI note -> Ableton-style name (36 = C1)."""
    return f"{NOTE_NAMES[note % 12]}{note // 12 - 2}"


class KitStatus(str, Enum):
    PENDING = "pending"
    OK = "OK"
    MISSING = "missing samples"
    FAILED = "failed"


@dataclass
class Pad:
    index: int                      # 0..15
    name: str
    raw_path: str                   # path as found in the source file
    resolved: Path | None = None    # path on disk, None if missing
    choke: int | None = None        # 1..16, None = no choke group
    tune: float | None = None       # semitones
    volume_db: float | None = None  # dB, 0 = unity
    pan: float | None = None        # -1 (L) .. +1 (R)

    @property
    def note(self) -> int:
        return pad_to_note(self.index)

    @property
    def missing(self) -> bool:
        return self.resolved is None


@dataclass
class Kit:
    name: str
    source: Path
    source_type: str                # mxgrp / mgrp / mxsnd / folder
    pads: list[Pad] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    status: KitStatus = KitStatus.PENDING
    output: Path | None = None
    error: str | None = None

    @property
    def missing_pads(self) -> list[Pad]:
        return [p for p in self.pads if p.missing]

    def reindex(self) -> None:
        """Re-number pads 0..n-1 in their current list order."""
        for i, p in enumerate(self.pads):
            p.index = i

    def missing_report(self) -> str:
        lines = [f"KitBridge missing-samples report", f"Kit:    {self.name}",
                 f"Source: {self.source}", ""]
        miss = self.missing_pads
        if not miss:
            lines.append("All samples found.")
        for p in miss:
            lines.append(f"{pad_label(p.index)} ({note_name(p.note)}) {p.name}: NOT FOUND  {p.raw_path}")
        if self.warnings:
            lines += ["", "Warnings:"] + [f"  - {w}" for w in self.warnings]
        return "\n".join(lines) + "\n"
