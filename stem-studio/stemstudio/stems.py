"""Catalogue of everything the separator can extract, and the session presets."""
from __future__ import annotations

from dataclasses import dataclass

MAX_STEMS = 18
RESIDUAL = "residual"


@dataclass(frozen=True)
class Stem:
    id: str
    label: str
    group: str
    midi: str | None  # "poly", "mono", "piano", "drum" or None
    program: int = 0  # General MIDI program (0-based)
    note: int = 0  # General MIDI drum note
    low: int = 21  # playable range, used to reject octave ghosts
    high: int = 108
    derived: bool = False  # computed from other stems, no checkpoint of its own


def _s(*args, **kw) -> Stem:
    return Stem(*args, **kw)


STEMS: dict[str, Stem] = {
    s.id: s
    for s in [
        _s("vocal", "Vocals", "Vocals", "mono", 53, low=36, high=88),
        _s("lead-vocal", "Lead Vocal", "Vocals", "mono", 53, low=36, high=88),
        _s("back-vocal", "Backing Vocals", "Vocals", "poly", 52, low=36, high=88),
        _s("drums", "Drum Kit", "Drums", None),
        _s("kick", "Kick", "Drums", "drum", note=36),
        _s("snare", "Snare", "Drums", "drum", note=38),
        _s("hh", "Hi-Hat", "Drums", "drum", note=42),
        _s("toms", "Toms", "Drums", "drum", note=47),
        _s("cymbals", "Cymbals / OH", "Drums", "drum", note=49, derived=True),
        _s("percussion", "Percussion", "Percussion", "drum", note=39),
        _s("congas", "Congas", "Percussion", "drum", note=63),
        _s("tambourine", "Tambourine", "Percussion", "drum", note=54),
        _s("triangle", "Triangle", "Percussion", "drum", note=81),
        _s("bells", "Bells", "Percussion", "poly", 14, low=48),
        _s("wind-chimes", "Wind Chimes", "Percussion", None),
        _s("glockenspiel", "Glockenspiel", "Percussion", "poly", 9, low=60),
        _s("marimba", "Marimba", "Percussion", "poly", 12, low=45),
        _s("timpani", "Timpani", "Percussion", "poly", 47, low=36, high=60),
        _s("bass", "Bass", "Bass", "mono", 33, low=23, high=67),
        _s("double-bass", "Double Bass", "Bass", "mono", 32, low=23, high=67),
        _s("guitar", "Guitars", "Guitar", "poly", 25, low=38, high=88),
        _s("acoustic-guitar", "Acoustic Guitar", "Guitar", "poly", 25, low=38, high=88),
        _s("electric-guitar", "Electric Guitar", "Guitar", "poly", 27, low=38, high=88),
        _s("dobro", "Dobro", "Guitar", "poly", 25, low=38, high=88),
        _s("banjo", "Banjo", "Guitar", "poly", 105, low=48, high=88),
        _s("mandolin", "Mandolin", "Guitar", "poly", 25, low=55, high=96),
        _s("ukulele", "Ukulele", "Guitar", "poly", 24, low=55, high=88),
        _s("sitar", "Sitar", "Guitar", "poly", 104, low=36, high=88),
        _s("harp", "Harp", "Guitar", "poly", 46),
        _s("keys", "Keys", "Keys", "poly", 4),
        _s("piano", "Piano", "Keys", "piano", 0),
        _s("digital-piano", "Electric Piano", "Keys", "poly", 4),
        _s("organ", "Organ", "Keys", "poly", 16, low=24),
        _s("harpsichord", "Harpsichord", "Keys", "poly", 6),
        _s("accordion", "Accordion", "Keys", "poly", 21),
        _s("harmonica", "Harmonica", "Keys", "poly", 22, low=48),
        _s("synth", "Synth", "Synth", "poly", 81, low=24),
        _s("strings", "Strings", "Strings", "poly", 48, low=28),
        _s("bowed_strings", "Bowed Strings", "Strings", "poly", 48, low=28),
        _s("violin", "Violin", "Strings", "poly", 40, low=55, high=103),
        _s("viola", "Viola", "Strings", "poly", 41, low=48, high=91),
        _s("cello", "Cello", "Strings", "poly", 42, low=36, high=81),
        _s("wind", "Winds", "Winds", "poly", 61, low=34),
        _s("brass", "Brass", "Winds", "poly", 61, low=34, high=89),
        _s("trumpet", "Trumpet", "Winds", "mono", 56, low=52, high=89),
        _s("trombone", "Trombone", "Winds", "mono", 57, low=34, high=77),
        _s("french-horn", "French Horn", "Winds", "mono", 60, low=34, high=77),
        _s("tuba", "Tuba", "Winds", "mono", 58, low=24, high=65),
        _s("woodwind", "Woodwinds", "Winds", "poly", 73, low=34, high=100),
        _s("saxophone", "Saxophone", "Winds", "mono", 65, low=37, high=88),
        _s("flute", "Flute", "Winds", "mono", 73, low=59, high=100),
        _s("clarinet", "Clarinet", "Winds", "mono", 71, low=49, high=94),
        _s("oboe", "Oboe", "Winds", "mono", 68, low=57, high=93),
        _s("bassoon", "Bassoon", "Winds", "mono", 70, low=33, high=77),
    ]
}

KIT = ("kick", "snare", "hh", "toms", "cymbals")

# A family stem contains its members. Selecting both would print the same audio twice.
MEMBERS: dict[str, tuple[str, ...]] = {
    "vocal": ("lead-vocal", "back-vocal"),
    "drums": KIT,
    "percussion": ("congas", "tambourine", "triangle", "bells", "wind-chimes", "glockenspiel", "marimba", "timpani"),
    "guitar": ("acoustic-guitar", "electric-guitar", "dobro"),
    "keys": ("piano", "digital-piano", "organ", "harpsichord"),
    "strings": ("bowed_strings", "violin", "viola", "cello"),
    "bowed_strings": ("violin", "viola", "cello"),
    "bass": ("double-bass",),
    "wind": ("brass", "woodwind", "trumpet", "trombone", "french-horn", "tuba", "saxophone", "flute", "clarinet",
             "oboe", "bassoon"),
    "brass": ("trumpet", "trombone", "french-horn", "tuba"),
    "woodwind": ("saxophone", "flute", "clarinet", "oboe", "bassoon"),
}

PRESETS: dict[str, tuple[str, ...]] = {
    "Full session (18)": (
        "lead-vocal", "back-vocal", "kick", "snare", "hh", "toms", "cymbals", "percussion", "bass",
        "acoustic-guitar", "electric-guitar", "piano", "digital-piano", "organ", "synth", "strings", "brass",
        "woodwind"),
    "Band (12)": (
        "lead-vocal", "back-vocal", "kick", "snare", "hh", "toms", "cymbals", "bass", "acoustic-guitar",
        "electric-guitar", "piano", "organ"),
    "Electronic / Hip-Hop (10)": (
        "lead-vocal", "back-vocal", "kick", "snare", "hh", "cymbals", "percussion", "bass", "keys", "synth"),
    "Orchestral (14)": (
        "violin", "viola", "cello", "double-bass", "flute", "clarinet", "oboe", "bassoon", "trumpet", "trombone",
        "french-horn", "tuba", "timpani", "harp"),
    "Quick (6)": ("vocal", "drums", "bass", "guitar", "keys", "synth"),
}


def order(ids) -> list[str]:
    """Console order: the order of the catalogue."""
    wanted = set(ids)
    return [s for s in STEMS if s in wanted]


def conflicts(ids) -> list[tuple[str, str]]:
    chosen = set(ids)
    return [(p, m) for p, members in MEMBERS.items() if p in chosen for m in members if m in chosen]


def validate(ids) -> list[str]:
    ids = list(dict.fromkeys(ids))
    unknown = [i for i in ids if i not in STEMS]
    if unknown:
        raise ValueError(f"Unknown stem: {', '.join(unknown)}")
    if not 1 <= len(ids) <= MAX_STEMS:
        raise ValueError(f"Choose between 1 and {MAX_STEMS} stems.")
    clash = conflicts(ids)
    if clash:
        a, b = (STEMS[x].label for x in clash[0])
        raise ValueError(f"{a} already contains {b}. Choose one of the two.")
    return order(ids)


def required_heads(ids) -> list[str]:
    """Checkpoints to run.

    Cymbals = kit minus the close-mic pieces, so it needs all of those. Lead and backing
    vocals are shares of the complete vocal, see pipeline.split_vocals().
    """
    need = set(ids)
    if need & {"lead-vocal", "back-vocal"}:
        need |= {"vocal", "lead-vocal", "back-vocal"}
    if "cymbals" in need:
        need |= {"drums", "kick", "snare", "hh", "toms"}
    return [i for i in STEMS if i in need and not STEMS[i].derived]
