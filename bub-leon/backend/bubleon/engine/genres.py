"""Genre profiles.

A profile is a *starting point*, not a template the engine is locked into: every field can be
overridden per request (tempo, structure, progression, drum style, bass style, swing, roles).
Unknown genres fall back to a profile synthesised from the closest descriptors.

Mix reference numbers are common-practice targets used by many engineers for orientation. They
are NOT standards and are labelled as such everywhere they are reported.
"""
from __future__ import annotations

from dataclasses import dataclass, field, replace

# Section kinds understood by the arrangement engine.
SECTION_KINDS = (
    "intro", "groove", "verse", "prechorus", "chorus", "build", "drop", "breakdown",
    "bridge", "climax", "outro",
)

SECTION_COLORS = {  # RGB hex, used for markers and the UI timeline
    "intro": "#5B6CFF", "groove": "#3FA7FF", "verse": "#2EC4B6", "prechorus": "#9BE564",
    "chorus": "#FFD166", "build": "#FF9F1C", "drop": "#FF3B6B", "breakdown": "#A06CFF",
    "bridge": "#C77DFF", "climax": "#FF006E", "outro": "#5B6CFF",
}


@dataclass(frozen=True)
class MixReference:
    lufs_integrated: tuple[float, float]       # common-practice range for released masters
    true_peak_max: float = -1.0                 # dBTP ceiling commonly requested by distributors
    # Approximate share of spectral energy per band (sub, bass, lowmid, mid, uppermid, presence, high), in %.
    band_balance: tuple[float, ...] = (14, 34, 14, 20, 10, 5, 3)
    min_correlation: float = 0.0
    note: str = "Common-practice orientation values, not a technical standard."


@dataclass(frozen=True)
class GenreProfile:
    name: str
    aliases: tuple[str, ...]
    bpm_range: tuple[int, int]
    default_bpm: int
    default_key: str
    structure: tuple[tuple[str, int], ...]    # (section kind, bars) at a reference length
    drum_style: str
    bass_style: str
    progressions: tuple[str, ...]
    roles: tuple[str, ...]
    swing: float = 0.0                         # 0..0.5 (fraction of a 16th delayed on off-16ths)
    time_signature: tuple[int, int] = (4, 4)
    default_minutes: float = 5.0
    mix: MixReference = field(default_factory=lambda: MixReference((-10.0, -7.0)))
    lead_density: float = 0.55                 # 0..1 average note density for the main melody
    arp: bool = False


_EDM_STRUCT = (("intro", 16), ("groove", 16), ("build", 8), ("drop", 32), ("breakdown", 32),
               ("build", 16), ("drop", 32), ("outro", 16))
_POP_STRUCT = (("intro", 8), ("verse", 16), ("prechorus", 8), ("chorus", 16), ("verse", 16),
               ("prechorus", 8), ("chorus", 16), ("bridge", 8), ("chorus", 16), ("outro", 8))

PROFILES: dict[str, GenreProfile] = {}


def _add(p: GenreProfile) -> None:
    PROFILES[p.name] = p


_add(GenreProfile(
    "techno", ("techno", "peak time techno", "industrial techno", "hard techno"), (125, 150), 132, "A minor",
    (("intro", 32), ("groove", 32), ("build", 16), ("drop", 32), ("breakdown", 16), ("build", 16),
     ("drop", 32), ("outro", 32)),
    "four_on_floor", "rolling", ("i", "i-VII", "i-iv"),
    ("drums", "percussion", "bass", "sub", "stab", "pad", "fx", "atmos"), swing=0.05,
    default_minutes=6.5, mix=MixReference((-9.0, -6.0), band_balance=(18, 34, 13, 18, 9, 5, 3)),
    lead_density=0.35))
_add(GenreProfile(
    "melodic techno", ("melodic techno", "melodic house and techno", "afterhours"), (120, 130), 124, "F minor",
    (("intro", 32), ("groove", 16), ("build", 16), ("drop", 32), ("breakdown", 32), ("build", 16),
     ("drop", 32), ("outro", 16)),
    "four_on_floor", "rolling", ("i-VI-III-VII", "i-VII-VI-VII", "i-iv-VI-v", "i-VI-iv-VII"),
    ("drums", "percussion", "bass", "sub", "pad", "lead", "arp", "counter", "fx", "atmos"),
    swing=0.04, default_minutes=6.0, mix=MixReference((-10.0, -7.0), band_balance=(16, 33, 14, 20, 10, 4, 3)),
    lead_density=0.45, arp=True))
_add(GenreProfile(
    "progressive house", ("progressive house", "prog house", "festival progressive", "big room"), (124, 130), 128,
    "A minor", _EDM_STRUCT, "four_on_floor", "offbeat",
    ("vi-IV-I-V", "i-VI-III-VII", "VI-VII-i-i", "i-v-VI-IV"),
    ("drums", "percussion", "bass", "sub", "chords", "pluck", "lead", "pad", "fx", "atmos"),
    default_minutes=5.0, mix=MixReference((-9.0, -6.0)), lead_density=0.6, arp=True))
_add(GenreProfile(
    "house", ("house", "deep house", "tech house", "classic house", "garage house"), (118, 128), 124, "C minor",
    (("intro", 16), ("groove", 32), ("breakdown", 16), ("build", 8), ("drop", 32), ("groove", 16),
     ("outro", 16)),
    "four_on_floor_house", "house", ("i-iv", "ii-V-I-vi", "i-VII-VI-VII", "i7-iv7"),
    ("drums", "percussion", "bass", "chords", "stab", "pad", "fx"), swing=0.12,
    default_minutes=5.5, mix=MixReference((-10.0, -7.0)), lead_density=0.4))
_add(GenreProfile(
    "afro house", ("afro house", "afro", "afro tech", "organic house"), (118, 125), 122, "A minor",
    (("intro", 32), ("groove", 32), ("breakdown", 16), ("build", 8), ("drop", 32), ("breakdown", 16),
     ("drop", 32), ("outro", 16)),
    "afro", "afro", ("i-VII-VI-VII", "i-iv-v", "i-VI-VII"),
    ("drums", "percussion", "bass", "chords", "lead", "pad", "fx", "atmos"), swing=0.14,
    default_minutes=6.0, mix=MixReference((-10.0, -7.5)), lead_density=0.45))
_add(GenreProfile(
    "trance", ("trance", "uplifting trance", "cinematic trance", "psy trance", "vocal trance"), (132, 142), 138,
    "A minor",
    (("intro", 32), ("groove", 16), ("build", 16), ("drop", 32), ("breakdown", 32), ("build", 16),
     ("climax", 32), ("outro", 16)),
    "four_on_floor", "offbeat", ("i-VI-III-VII", "VI-VII-i-i", "i-VII-VI-v", "i-iv-VI-VII"),
    ("drums", "percussion", "bass", "sub", "chords", "pad", "lead", "arp", "counter", "fx", "atmos"),
    default_minutes=6.5, mix=MixReference((-9.0, -6.5)), lead_density=0.7, arp=True))
_add(GenreProfile(
    "hardstyle", ("hardstyle", "rawstyle", "euphoric hardstyle", "hardcore"), (148, 160), 150, "D minor",
    (("intro", 16), ("build", 16), ("drop", 32), ("breakdown", 32), ("build", 16), ("drop", 32),
     ("outro", 16)),
    "hardstyle", "hardstyle", ("i-VI-III-VII", "i-VII-VI-VII"),
    ("drums", "bass", "chords", "lead", "pad", "fx", "atmos"), default_minutes=4.5,
    mix=MixReference((-7.0, -4.5), band_balance=(20, 33, 12, 18, 10, 4, 3)), lead_density=0.6))
_add(GenreProfile(
    "drum and bass", ("drum and bass", "dnb", "d&b", "liquid", "neurofunk", "jungle"), (170, 176), 174,
    "F minor",
    (("intro", 32), ("build", 16), ("drop", 32), ("breakdown", 16), ("build", 16), ("drop", 32),
     ("outro", 16)),
    "breakbeat", "reese", ("i-VI-III-VII", "i-iv", "i-VII-VI-v"),
    ("drums", "percussion", "bass", "sub", "pad", "lead", "fx", "atmos"), default_minutes=5.0,
    mix=MixReference((-8.0, -5.5)), lead_density=0.45))
_add(GenreProfile(
    "hip-hop", ("hip-hop", "hip hop", "boom bap", "rap", "lofi", "lo-fi"), (80, 100), 90, "C minor",
    (("intro", 4), ("verse", 16), ("chorus", 8), ("verse", 16), ("chorus", 8), ("bridge", 8),
     ("chorus", 8), ("outro", 4)),
    "boom_bap", "sub808", ("i-iv", "i-VI-VII", "ii-V-I", "i7-iv7"),
    ("drums", "bass", "chords", "lead", "pad"), swing=0.2, default_minutes=3.5,
    mix=MixReference((-10.0, -7.0)), lead_density=0.35))
_add(GenreProfile(
    "trap", ("trap", "drill", "phonk"), (130, 160), 140, "C# minor",
    (("intro", 8), ("chorus", 16), ("verse", 16), ("chorus", 16), ("verse", 16), ("chorus", 16),
     ("outro", 8)),
    "trap", "sub808", ("i-VI", "i-iv-VI-v", "i-VII-VI"),
    ("drums", "bass", "lead", "pad", "fx"), default_minutes=3.0,
    mix=MixReference((-9.0, -6.0), band_balance=(22, 32, 12, 18, 9, 4, 3)), lead_density=0.4))
_add(GenreProfile(
    "pop", ("pop", "synth pop", "electropop", "dance pop", "indie pop"), (96, 128), 118, "C major",
    _POP_STRUCT, "pop", "pop", ("I-V-vi-IV", "vi-IV-I-V", "I-vi-IV-V", "IV-I-V-vi"),
    ("drums", "percussion", "bass", "chords", "pluck", "lead", "pad", "fx"), default_minutes=3.5,
    mix=MixReference((-11.0, -8.0)), lead_density=0.6))
_add(GenreProfile(
    "ambient", ("ambient", "drone", "chill", "downtempo", "new age"), (60, 100), 80, "D major",
    (("intro", 16), ("verse", 32), ("bridge", 16), ("chorus", 32), ("outro", 16)),
    "minimal", "drone", ("I-IV", "I-iii-IV", "vi-IV", "Isus2-IV"),
    ("pad", "atmos", "lead", "arp", "bass", "fx"), default_minutes=6.0,
    mix=MixReference((-18.0, -12.0), band_balance=(8, 28, 16, 24, 13, 7, 4)), lead_density=0.2, arp=True))
_add(GenreProfile(
    "cinematic", ("cinematic", "score", "film", "epic", "orchestral", "trailer"), (70, 110), 90, "D minor",
    (("intro", 16), ("verse", 16), ("build", 16), ("climax", 24), ("breakdown", 16), ("build", 8),
     ("climax", 24), ("outro", 16)),
    "cinematic", "drone", ("i-VI-III-VII", "i-iv-VI-V", "VI-VII-i", "i-III-VII-iv"),
    ("drums", "percussion", "bass", "chords", "pad", "lead", "counter", "fx", "atmos"),
    default_minutes=4.0, mix=MixReference((-16.0, -10.0)), lead_density=0.4))
_add(GenreProfile(
    "experimental", ("experimental", "idm", "glitch", "leftfield", "avant"), (80, 170), 110, "E phrygian",
    (("intro", 16), ("verse", 24), ("breakdown", 12), ("drop", 24), ("bridge", 12), ("outro", 16)),
    "broken", "rolling", ("i-II", "i-VII-II", "i-iv-II"),
    ("drums", "percussion", "bass", "pad", "lead", "fx", "atmos"), swing=0.08, default_minutes=4.5,
    mix=MixReference((-14.0, -8.0)), lead_density=0.5))



def find_profile(text: str | None) -> GenreProfile | None:
    """Return the profile whose longest alias appears in `text` (case-insensitive)."""
    if not text:
        return None
    t = " " + text.lower().replace("-", " ").replace("_", " ") + " "
    best: tuple[int, GenreProfile] | None = None
    for p in PROFILES.values():
        for alias in p.aliases:
            a = " " + alias.replace("-", " ") + " "
            if a in t and (best is None or len(alias) > best[0]):
                best = (len(alias), p)
    return best[1] if best else None


def generic_profile(name: str, bpm: int | None = None) -> GenreProfile:
    """Profile for genres not in the table: tempo decides the closest feel, nothing is refused."""
    bpm = bpm or 120
    if bpm >= 165:
        base = PROFILES["drum and bass"]
    elif bpm >= 145:
        base = PROFILES["hardstyle"]
    elif bpm >= 131:
        base = PROFILES["trance"]
    elif bpm >= 115:
        base = PROFILES["house"]
    elif bpm >= 95:
        base = PROFILES["pop"]
    else:
        base = PROFILES["hip-hop"]
    return replace(base, name=name or "custom", aliases=(name,), default_bpm=bpm)
