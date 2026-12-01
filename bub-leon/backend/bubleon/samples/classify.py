"""Sample classification from filename/folder tokens, embedded metadata and audio features."""
from __future__ import annotations

import re
from pathlib import Path

from .features import SampleFeatures

CATEGORIES = ["kick", "clap", "snare", "closed_hat", "open_hat", "shaker", "percussion", "tom", "cymbal",
              "drum_loop", "bass_loop", "melodic_loop", "vocal", "riser", "downlifter", "impact", "atmosphere",
              "fx", "unknown"]

# (regex on tokenised path, category, weight). Earlier = more specific.
_RULES: list[tuple[str, str, float]] = [
    (r"\b(downlifter|down ?sweep|sweep ?down|fall|downer)\b", "downlifter", 3),
    (r"\b(riser|uplifter|up ?sweep|sweep ?up|build ?up|noise ?up|rise)\b", "riser", 3),
    (r"\b(impact|boom|sub ?drop|hit ?fx|slam)\b", "impact", 2.5),
    (r"\b(vocal|vox|acapella|chant|spoken|vocals)\b", "vocal", 2.5),
    (r"\b(atmos|atmosphere|ambience|ambient|texture|drone|soundscape|field ?rec)\b", "atmosphere", 2.2),
    (r"\b(drum ?loop|top ?loop|beat ?loop|groove ?loop|perc ?loop|full ?drum|drumloop|toploop)\b", "drum_loop", 3),
    (r"\b(bass ?loop|bassline|bass loop|808 ?loop|sub ?loop)\b", "bass_loop", 3),
    (r"\b(synth ?loop|chord ?loop|melody|melodic|music ?loop|lead ?loop|arp ?loop|keys ?loop|pad ?loop|"
     r"piano ?loop|guitar)\b", "melodic_loop", 2.5),
    (r"\b(open ?hat|open ?hh|ohh|oh|open)\b", "open_hat", 2.2),
    (r"\b(closed ?hat|closed ?hh|chh|ch|hihat|hi ?hat|hh|hat|hats)\b", "closed_hat", 2),
    (r"\b(kick|kik|bd|bassdrum|bass ?drum|kck)\b", "kick", 2.5),
    (r"\b(clap|clp|handclap)\b", "clap", 2.5),
    (r"\b(snare|snr|sd|rimshot)\b", "snare", 2.3),
    (r"\b(shaker|shk|maraca|cabasa|tamb|tambourine)\b", "shaker", 2.3),
    (r"\b(tom|toms|floor ?tom)\b", "tom", 2.2),
    (r"\b(crash|ride|cymbal|china|splash)\b", "cymbal", 2.2),
    (r"\b(perc|percussion|conga|bongo|rim|clave|cowbell|block|djembe|shekere|timbale|agogo|log)\b",
     "percussion", 2),
    (r"\b(fx|sfx|effect|glitch|zap|laser|whoosh|swoosh)\b", "fx", 1.5),
    (r"\b(loop|loops)\b", "drum_loop", 0.6),
]


def tokenise(path: Path, root: Path | None = None) -> str:
    rel = path.relative_to(root) if root and path.is_relative_to(root) else Path(path.name)
    text = " ".join(rel.with_suffix("").parts).lower()
    text = re.sub(r"([a-z])([0-9])", r"\1 \2", text)
    text = re.sub(r"[_\-\.\(\)\[\]&+,]+", " ", text)
    return " " + re.sub(r"\s+", " ", text) + " "


def classify(path: Path, feats: SampleFeatures | None, root: Path | None = None) -> tuple[str, float, str]:
    """Return (category, confidence 0..1, source: 'name'|'audio'|'name+audio')."""
    tokens = tokenise(path, root)
    filename_tokens = tokenise(Path(path.name))
    scores: dict[str, float] = {}
    for pattern, cat, weight in _RULES:
        if re.search(pattern, filename_tokens):
            scores[cat] = scores.get(cat, 0) + weight * 1.5     # filename beats folder name
        elif re.search(pattern, tokens):
            scores[cat] = scores.get(cat, 0) + weight
    audio_cat, audio_conf = _audio_guess(feats) if feats else ("unknown", 0.0)
    if scores:
        cat = max(scores, key=scores.get)
        conf = min(1.0, scores[cat] / 4)
        # Loops vs one-shots: a "kick" longer than 3 s with a stable tempo is a loop.
        if feats and cat in ("kick", "clap", "snare", "closed_hat", "open_hat", "percussion") and feats.duration_s > 3 \
                and feats.bpm and feats.bpm_confidence > 0.3:
            cat = "drum_loop"
        if feats and audio_cat == cat:
            return cat, min(1.0, conf + 0.2), "name+audio"
        return cat, conf, "name"
    return audio_cat, audio_conf, "audio"


def _audio_guess(f: SampleFeatures) -> tuple[str, float]:
    d = f.duration_s
    if d > 3.0:
        if f.bpm and f.bpm_confidence > 0.3:
            if f.low_ratio > 0.45 and f.tonalness > 0.3:
                return "bass_loop", 0.45
            if f.tonalness > 0.45:
                return "melodic_loop", 0.4
            return "drum_loop", 0.45
        return "atmosphere", 0.3
    if d < 1.2 and f.transient > 0.6:
        if f.low_ratio > 0.5 and f.centroid_hz < 600:
            return "kick", 0.55
        if f.high_ratio > 0.45 and f.decay_s < 0.12:
            return "closed_hat", 0.45
        if f.high_ratio > 0.4:
            return "open_hat" if f.decay_s > 0.2 else "shaker", 0.35
        if 1000 < f.centroid_hz < 5000:
            return "clap" if f.tonalness < 0.3 else "percussion", 0.35
        return "percussion", 0.3
    if d >= 1.2 and f.transient > 0.6 and f.low_ratio > 0.4:
        return "impact", 0.35
    return "fx", 0.2
