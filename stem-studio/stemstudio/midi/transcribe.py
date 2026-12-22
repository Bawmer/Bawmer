from __future__ import annotations

import logging

import numpy as np
import soxr

from ..stems import STEMS
from . import piano
from .drums import transcribe_drums
from .notes import Performance, drop_harmonics, monophonic
from .pitched import SR, transcribe_pitched

log = logging.getLogger(__name__)


def transcribe(stem_id: str, audio44: np.ndarray, device, sensitivity: float = 0.5, bends: bool = False,
               cancelled=lambda: None) -> Performance:
    """(2, samples) at 44.1 kHz -> notes, with the method that suits the instrument."""
    stem = STEMS[stem_id]
    if stem.midi is None:
        return Performance()
    mono = audio44.mean(axis=0)
    if stem.midi == "drum":
        return Performance(transcribe_drums(mono, 44100, stem_id, stem.note, sensitivity))
    if stem.midi == "piano" and piano.available():
        try:
            return piano.transcribe_piano(audio44, device)
        except Exception:  # an optional model must never cost the user the whole job
            log.exception("Piano model failed, using the general transcriber")
    mono_line = stem.midi == "mono"
    notes = transcribe_pitched(soxr.resample(mono, 44100, SR), stem.low, stem.high, sensitivity,
                               bends=bends and mono_line, cancelled=cancelled)
    if mono_line:
        notes = monophonic(notes)
    else:  # plucked steel strings have the strongest overtones
        notes = drop_harmonics(notes, 0.7 if stem.group == "Guitar" else 0.6)
    return Performance(notes)
