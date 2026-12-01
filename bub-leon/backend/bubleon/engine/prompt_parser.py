"""Deterministic natural-language interpreter.

Codex and Claude Code do the open-ended language understanding themselves and call the MCP tools
with structured arguments. This parser is the local, offline fallback used by the desktop UI's
command box: it understands a documented command grammar and never guesses silently — anything it
cannot map is returned as `unrecognised` so the UI can say so.
"""
from __future__ import annotations

import re
from dataclasses import asdict, dataclass, field

from .genres import PROFILES, find_profile
from .theory import parse_key

_NUM_WORDS = {"one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6, "seven": 7, "eight": 8,
              "first": 1, "second": 2, "third": 3, "fourth": 4, "last": -1, "final": -1}
_ROLE_WORDS = {
    "kick": "drums", "drum": "drums", "drums": "drums", "snare": "drums", "clap": "drums", "hats": "drums",
    "hat": "drums", "hi-hat": "drums", "percussion": "percussion", "perc": "percussion",
    "bassline": "bass", "bass": "bass", "sub": "sub", "sub-bass": "sub", "chords": "chords", "chord": "chords",
    "pad": "pad", "pads": "pad", "stab": "stab", "stabs": "stab", "pluck": "pluck", "plucks": "pluck",
    "arp": "arp", "arpeggio": "arp", "lead": "lead", "melody": "lead", "counter": "counter",
    "counter-melody": "counter", "fx": "fx", "risers": "fx", "atmos": "atmos", "atmosphere": "atmos",
    "atmospheric": "atmos", "textures": "atmos",
}
_SECTION_WORDS = {"intro": "intro", "groove": "groove", "verse": "verse", "pre-chorus": "prechorus",
                  "prechorus": "prechorus", "chorus": "chorus", "build": "build", "build-up": "build",
                  "buildup": "build", "drop": "drop", "breakdown": "breakdown", "bridge": "bridge",
                  "climax": "climax", "outro": "outro"}
_MOODS = ("dark", "emotional", "uplifting", "aggressive", "festival", "melancholic", "happy", "energetic",
          "minimal", "deep", "epic", "chill", "hypnotic", "powerful", "cinematic")


@dataclass
class ProductionRequest:
    text: str
    genre: str | None = None
    bpm: float | None = None
    key: str | None = None
    minutes: float | None = None
    time_signature: tuple[int, int] | None = None
    moods: list[str] = field(default_factory=list)
    use_sample_library: bool = False
    seed: int | None = None
    mode: str = "detailed"            # "fast" | "detailed"

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass
class Command:
    """A parsed edit / control command. `tool` and `args` map onto the MCP tool registry."""
    tool: str
    args: dict
    summary: str


def parse_production_request(text: str) -> ProductionRequest:
    t = text.lower()
    req = ProductionRequest(text=text)
    m = re.search(r"(\d{2,3}(?:\.\d+)?)\s*(?:bpm|beats per minute)", t)
    if m:
        req.bpm = float(m.group(1))
    m = re.search(r"\bin\s+([a-g](?:#|b|♯|♭| sharp| flat)?)\s*(major|minor|maj|min|m|dorian|phrygian|lydian|"
                  r"mixolydian|harmonic minor|melodic minor)?\b", t)
    if m:
        try:
            req.key = parse_key((m.group(1) + " " + (m.group(2) or "")).strip()).name()
        except ValueError:
            req.key = None
    m = re.search(r"(\d+(?:\.\d+)?)\s*(?:min|minute|minutes)\b", t)
    if m:
        req.minutes = float(m.group(1))
    m = re.search(r"\b(\d):(\d{2})\b", t)
    if m and not req.minutes:
        req.minutes = int(m.group(1)) + int(m.group(2)) / 60
    m = re.search(r"\b(\d{1,2})/(4|8|2)\b", t)
    if m:
        req.time_signature = (int(m.group(1)), int(m.group(2)))
    m = re.search(r"seed\s*[:=]?\s*(\d+)", t)
    if m:
        req.seed = int(m.group(1))
    prof = find_profile(t)
    if prof:
        req.genre = prof.name
        # keep the user's sub-genre wording when more specific than the profile name
        for alias in prof.aliases:
            if alias in t and len(alias) > len(req.genre or ""):
                req.genre = alias
    else:
        m = re.search(r"(?:create|make|produce|build|generate)\s+(?:a|an)\s+(.+?)\s+(?:track|song|tune|beat|"
                      r"arrangement|production)", t)
        if m:
            words = [w for w in m.group(1).split() if w not in _MOODS and not re.match(r"\d", w)]
            req.genre = " ".join(words) or None
    req.moods = [w for w in _MOODS if re.search(rf"\b{w}\b", t)]
    req.use_sample_library = bool(re.search(r"(my|personal|own)\s+(sample|samples|sample library|library|"
                                            r"drum samples|sounds)", t))
    if re.search(r"\b(fast|quick|sketch)\b", t):
        req.mode = "fast"
    return req


def _section_ref(t: str) -> tuple[str, int] | None:
    m = re.search(r"\b(first|second|third|fourth|last|final|\d)?\s*(intro|groove|verse|pre-chorus|prechorus|"
                  r"chorus|build-up|buildup|build|drop|breakdown|bridge|climax|outro)\b\s*(\d)?", t)
    if not m:
        return None
    occ_word = m.group(1) or m.group(3) or "1"
    occ = int(occ_word) if occ_word.isdigit() else _NUM_WORDS[occ_word]
    return _SECTION_WORDS[m.group(2)], occ


def _role_ref(t: str) -> str | None:
    for word in sorted(_ROLE_WORDS, key=len, reverse=True):
        if re.search(rf"\b{re.escape(word)}\b", t):
            return _ROLE_WORDS[word]
    return None


def _track_names(t: str) -> list[str]:
    found = []
    for word in sorted(_ROLE_WORDS, key=len, reverse=True):
        if re.search(rf"\b{re.escape(word)}s?\b", t):
            found.append(word)
    return found


def parse_command(text: str) -> Command | None:
    """Map an edit / mixer / transport command to a tool call. Returns None if not understood."""
    t = text.lower().strip().rstrip(".!")

    # --- transport
    if re.fullmatch(r"(stop|stop playback|stop the playback)", t):
        return Command("transport_stop", {}, "Stop playback")
    m = re.search(r"\bloop\s+bars?\s+(\d+)\s*(?:to|-|through)\s*(\d+)", t)
    if m:
        a, b = int(m.group(1)), int(m.group(2))
        return Command("set_locators", {"start_bar": a, "end_bar": b + 1, "cycle": True},
                       f"Loop bars {a}-{b}")
    if re.search(r"\b(from the (beginning|start)|from the top)\b", t) and "play" in t:
        return Command("transport_play", {"from_bar": 1}, "Play from the beginning")
    m = re.search(r"\b(?:jump|go|skip)\s+to\s+bar\s+(\d+)", t)
    if m:
        return Command("transport_seek", {"bar": int(m.group(1))}, f"Jump to bar {m.group(1)}")
    sec = _section_ref(t)
    if re.match(r"(play|jump to|go to|skip to)\b", t) and sec:
        kind, occ = sec
        tool = "transport_play" if t.startswith("play") else "transport_seek"
        return Command(tool, {"section": kind, "occurrence": occ}, f"{tool} at {kind} {occ}")
    if re.fullmatch(r"(play|start|start playback|play the song)", t):
        return Command("transport_play", {}, "Start playback")

    # --- arrangement edits
    m = re.search(r"(extend|lengthen|shorten)\b.*?\bby\s+(\d+)\s*bars?", t)
    if m and sec:
        bars = int(m.group(2)) * (-1 if m.group(1) == "shorten" else 1)
        return Command("edit_arrangement", {"action": "extend", "section": sec[0], "occurrence": sec[1],
                                            "bars": bars}, f"{m.group(1)} {sec[0]} {sec[1]} by {abs(bars)} bars")

    # --- mixer
    m = re.search(r"(lower|reduce|turn down|raise|boost|turn up|increase)\s+(?:the\s+)?(.+?)\s+by\s+"
                  r"(\d+(?:\.\d+)?)\s*db", t)
    if m:
        sign = -1 if m.group(1) in ("lower", "reduce", "turn down") else 1
        return Command("set_track_volume", {"track": m.group(2).strip(), "delta_db": sign * float(m.group(3))},
                       f"{m.group(1)} {m.group(2)} by {m.group(3)} dB")
    m = re.search(r"set\s+(?:the\s+)?(.+?)\s+(?:volume\s+)?to\s+(-?\d+(?:\.\d+)?)\s*db", t)
    if m:
        return Command("set_track_volume", {"track": m.group(1).strip(), "db": float(m.group(2))},
                       f"Set {m.group(1)} to {m.group(2)} dB")
    m = re.search(r"pan\s+(?:the\s+)?(.+?)\s+(\d+)\s*(?:%|percent)\s*(left|right)", t)
    if m:
        v = int(m.group(2)) * (-1 if m.group(3) == "left" else 1)
        return Command("set_track_pan", {"track": m.group(1).strip(), "pan": v}, f"Pan {m.group(1)} {v}")
    m = re.match(r"(mute|unmute|solo|unsolo)\s+(?:all\s+)?(?:the\s+)?(.+)", t)
    if m:
        action, rest = m.group(1), m.group(2)
        names = [n.strip() for n in re.split(r"\s+and\s+|,", rest.replace(" tracks", "")) if n.strip()]
        tool = "mute_track" if "mute" in action else "solo_track"
        return Command(tool, {"tracks": names, "state": not action.startswith("un")}, f"{action} {', '.join(names)}")

    # --- musical regeneration
    role = _role_ref(t)
    if role and re.search(r"\b(more|less)\s+(aggressive|busy|dense|complex|simple|sparse|energetic)\b", t):
        more = " more " in f" {t} "
        word = re.search(r"\b(?:more|less)\s+(\w+)", t).group(1)
        param = "aggressiveness" if word in ("aggressive", "energetic") else "density"
        if word in ("simple", "sparse"):
            more = not more
        return Command("regenerate_part", {"role": role, "adjust": {param: 0.3 if more else -0.3}},
                       f"Regenerate {role}: {param} {'+' if more else '-'}0.3")
    if role and re.search(r"\b(new|different|another|regenerate|rewrite)\b", t):
        return Command("regenerate_part", {"role": role, "new_seed": True}, f"New variation of {role}")
    m = re.search(r"replace\s+the\s+(kick|snare|clap|hat|hats|closed hat|open hat|shaker|perc)\b.*?"
                  r"(?:with\s+(?:a\s+)?(.+?)\s+(?:sample|one))?$", t)
    if m:
        cat = {"kick": "kick", "snare": "snare", "clap": "clap", "hat": "closed_hat", "hats": "closed_hat",
               "closed hat": "closed_hat", "open hat": "open_hat", "shaker": "shaker", "perc": "percussion"}[m.group(1)]
        desc = (m.group(2) or "").strip()
        return Command("replace_sample", {"category": cat, "descriptors": desc.split() if desc else []},
                       f"Replace {cat} sample ({desc or 'best alternative'})")
    if re.search(r"\b(mix|analy[sz]e)\b.*\b(project|mix|song|track)\b", t):
        return Command("analyze_mix", {}, "Analyse the mix (requires a bounced/captured mixdown)")
    return None


def known_genres() -> list[str]:
    return sorted(PROFILES)
