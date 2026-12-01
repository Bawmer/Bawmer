"""Arrangement engine: song structure, section timing and the per-bar role activity matrix."""
from __future__ import annotations

import random
from dataclasses import asdict, dataclass, field

from .genres import SECTION_COLORS, GenreProfile

BASE_ENERGY = {
    "intro": 0.3, "groove": 0.5, "verse": 0.45, "prechorus": 0.6, "chorus": 0.85, "build": 0.7,
    "drop": 1.0, "breakdown": 0.35, "bridge": 0.45, "climax": 1.0, "outro": 0.3,
}
DISPLAY = {
    "intro": "Intro", "groove": "Groove", "verse": "Verse", "prechorus": "Pre-Chorus", "chorus": "Chorus",
    "build": "Build-Up", "drop": "Drop", "breakdown": "Breakdown", "bridge": "Bridge", "climax": "Climax",
    "outro": "Outro",
}

# Which roles play (and how hard, 0..1) in each section kind before variation is applied.
_ROLE_BASE: dict[str, dict[str, float]] = {
    "intro":     {"drums": 0.6, "percussion": 0.4, "atmos": 0.8, "pad": 0.4, "fx": 0.3},
    "groove":    {"drums": 0.8, "percussion": 0.7, "bass": 0.7, "sub": 0.7, "stab": 0.5, "atmos": 0.6,
                  "pad": 0.4, "arp": 0.5, "pluck": 0.4},
    "verse":     {"drums": 0.7, "percussion": 0.5, "bass": 0.7, "sub": 0.6, "chords": 0.6, "pad": 0.5,
                  "pluck": 0.4},
    "prechorus": {"drums": 0.75, "percussion": 0.6, "bass": 0.75, "sub": 0.7, "chords": 0.7, "pad": 0.6,
                  "arp": 0.6, "pluck": 0.5, "fx": 0.6},
    "chorus":    {"drums": 0.95, "percussion": 0.8, "bass": 0.9, "sub": 0.9, "chords": 0.85, "lead": 0.9,
                  "pad": 0.7, "pluck": 0.7, "arp": 0.6, "counter": 0.5},
    "build":     {"drums": 0.7, "percussion": 0.6, "bass": 0.5, "chords": 0.6, "pad": 0.6, "lead": 0.5,
                  "arp": 0.8, "fx": 1.0, "pluck": 0.5},
    "drop":      {"drums": 1.0, "percussion": 0.9, "bass": 1.0, "sub": 1.0, "chords": 0.8, "stab": 0.8,
                  "lead": 1.0, "pad": 0.5, "arp": 0.7, "pluck": 0.7, "fx": 0.4},
    "breakdown": {"pad": 0.9, "chords": 0.7, "lead": 0.6, "atmos": 0.9, "arp": 0.5, "counter": 0.4,
                  "fx": 0.4, "pluck": 0.4},
    "bridge":    {"drums": 0.5, "pad": 0.8, "chords": 0.6, "bass": 0.5, "atmos": 0.7, "counter": 0.6},
    "climax":    {"drums": 1.0, "percussion": 1.0, "bass": 1.0, "sub": 1.0, "chords": 0.9, "lead": 1.0,
                  "pad": 0.7, "arp": 0.8, "counter": 0.8, "pluck": 0.7, "stab": 0.8, "fx": 0.5},
    "outro":     {"drums": 0.6, "percussion": 0.4, "bass": 0.4, "atmos": 0.8, "pad": 0.5, "fx": 0.3},
}
# Entry order used to bring elements in gradually during intros/grooves (avoids static loops).
_ENTRY_ORDER = ["atmos", "drums", "percussion", "fx", "pad", "sub", "bass", "stab", "pluck", "arp", "chords"]


@dataclass
class Section:
    kind: str
    name: str
    start_bar: int        # 0-based
    bars: int
    energy: float
    color: str
    occurrence: int = 1   # 1 for the first drop, 2 for the second ...

    @property
    def end_bar(self) -> int:
        return self.start_bar + self.bars


@dataclass
class Arrangement:
    sections: list[Section]
    roles: list[str]
    beats_per_bar: int = 4
    # activity[role][bar] = 0..1 intensity (0 = tacet)
    activity: dict[str, list[float]] = field(default_factory=dict)

    @property
    def total_bars(self) -> int:
        return self.sections[-1].end_bar if self.sections else 0

    def section_at(self, bar: int) -> Section | None:
        for s in self.sections:
            if s.start_bar <= bar < s.end_bar:
                return s
        return None

    def find(self, kind: str, occurrence: int = 1) -> Section | None:
        for s in self.sections:
            if s.kind == kind and s.occurrence == occurrence:
                return s
        return None

    def level(self, role: str, bar: int) -> float:
        row = self.activity.get(role)
        if row is None or bar < 0 or bar >= len(row):
            return 0.0
        return row[bar]

    def to_dict(self) -> dict:
        return {
            "sections": [asdict(s) for s in self.sections],
            "roles": self.roles, "beats_per_bar": self.beats_per_bar,
            "total_bars": self.total_bars, "activity": self.activity,
        }

    @staticmethod
    def from_dict(d: dict) -> "Arrangement":
        return Arrangement([Section(**s) for s in d["sections"]], list(d["roles"]), d.get("beats_per_bar", 4),
                           {k: list(v) for k, v in d.get("activity", {}).items()})


def bars_for_duration(minutes: float, bpm: float, beats_per_bar: int = 4, phrase: int = 8) -> int:
    bars = minutes * bpm / beats_per_bar
    return max(phrase, int(round(bars / phrase)) * phrase)


def fit_structure(structure: list[tuple[str, int]], target_bars: int) -> list[tuple[str, int]]:
    """Scale section lengths to `target_bars`, keeping 8-bar phrasing (4 for very short sections)."""
    ref = sum(b for _, b in structure)
    ratio = target_bars / ref
    out = []
    for kind, bars in structure:
        unit = 4 if bars < 8 else 8
        out.append([kind, max(unit, int(round(bars * ratio / unit)) * unit)])
    diff = target_bars - sum(b for _, b in out)
    # Distribute the remainder over the longest sections in 8-bar (then 4-bar) steps.
    order = sorted(range(len(out)), key=lambda i: -out[i][1])
    for step in (8, 4):
        i = 0
        guard = 0
        while abs(diff) >= step and guard < 1000:
            idx = order[i % len(order)]
            if diff > 0:
                out[idx][1] += step
                diff -= step
            elif out[idx][1] - step >= 4:
                out[idx][1] -= step
                diff += step
            i += 1
            guard += 1
    return [(k, b) for k, b in out]


def build_arrangement(profile: GenreProfile, total_bars: int, roles: list[str], seed: int,
                      structure: list[tuple[str, int]] | None = None, beats_per_bar: int = 4) -> Arrangement:
    struct = fit_structure(list(structure or profile.structure), total_bars)
    sections: list[Section] = []
    counts: dict[str, int] = {}
    bar = 0
    for kind, bars in struct:
        counts[kind] = counts.get(kind, 0) + 1
        occ = counts[kind]
        energy = BASE_ENERGY.get(kind, 0.6)
        if occ > 1 and kind in ("drop", "chorus", "climax"):
            energy = min(1.0, energy + 0.05)  # later peaks hit harder
        name = DISPLAY.get(kind, kind.title()) + (f" {occ}" if occ > 1 or kind in ("drop", "build") else "")
        sections.append(Section(kind, name, bar, bars, energy, SECTION_COLORS.get(kind, "#888888"), occ))
        bar += bars
    arr = Arrangement(sections, list(roles), beats_per_bar)
    compute_activity(arr, seed)
    return arr


def compute_activity(arr: Arrangement, seed: int) -> None:
    rng = random.Random(seed * 7919 + 17)
    activity = {r: [0.0] * arr.total_bars for r in arr.roles}
    for s in arr.sections:
        base = dict(_ROLE_BASE.get(s.kind, {}))
        # Variation: later occurrences add layers; a random role is thinned in long sections.
        if s.occurrence > 1 and s.kind in ("drop", "chorus", "climax"):
            base["counter"] = max(base.get("counter", 0), 0.7)
            base["arp"] = max(base.get("arp", 0), 0.7)
        present = [r for r in arr.roles if base.get(r, 0) > 0]
        # Progressive entry inside intro / groove / outro sections.
        if s.kind in ("intro", "groove", "outro") and s.bars >= 16:
            ordered = [r for r in _ENTRY_ORDER if r in present] + [r for r in present if r not in _ENTRY_ORDER]
            if s.kind == "outro":
                ordered = list(reversed(ordered))
            phases = max(1, s.bars // 8)
            per_phase = max(1, -(-len(ordered) // phases))
            for idx, role in enumerate(ordered):
                phase = idx // per_phase
                for b in range(s.start_bar, s.end_bar):
                    rel = (b - s.start_bar) // 8
                    on = rel >= phase if s.kind != "outro" else rel < phases - phase
                    if on:
                        activity[role][b] = base[role]
            continue
        thinned = rng.choice(present) if present and s.bars >= 32 and s.kind not in ("build",) else None
        for role in present:
            for b in range(s.start_bar, s.end_bar):
                lvl = base[role]
                if s.kind == "build":
                    # Linear ramp over the build-up: tension rises into the drop.
                    lvl = lvl * (0.6 + 0.4 * (b - s.start_bar + 1) / s.bars)
                if role == thinned and (b - s.start_bar) // 8 % 2 == 0 and (b - s.start_bar) < s.bars // 2:
                    lvl = 0.0  # drop one element for the first half-phrase: call and response of layers
                activity[role][b] = round(lvl, 3)
        # Drums drop out for the last bar before a drop (classic tension gap), unless it's a build ramp.
    for i, s in enumerate(arr.sections[:-1]):
        nxt = arr.sections[i + 1]
        if s.kind == "build" and nxt.kind in ("drop", "climax", "chorus"):
            last = s.end_bar - 1
            for r in ("drums", "bass", "sub"):
                if r in activity:
                    activity[r][last] = 0.0
    arr.activity = activity


def extend_section(arr: Arrangement, index: int, bars: int, seed: int) -> Arrangement:
    """Lengthen (or shorten, with negative bars) section `index`, shifting everything after it."""
    if not 0 <= index < len(arr.sections):
        raise IndexError("section index out of range")
    s = arr.sections[index]
    new_len = s.bars + bars
    if new_len < 1:
        raise ValueError("section would become empty")
    s.bars = new_len
    pos = s.end_bar
    for nxt in arr.sections[index + 1:]:
        nxt.start_bar = pos
        pos = nxt.end_bar
    compute_activity(arr, seed)
    return arr
