"""Sample checks: is the file readable audio, how long, what rate."""
from __future__ import annotations

import wave
from dataclasses import dataclass
from pathlib import Path

try:
    import soundfile as _sf
except Exception:  # libsndfile missing: fall back to stdlib wave for .wav
    _sf = None


@dataclass
class AudioInfo:
    ok: bool
    frames: int = 0
    samplerate: int = 0
    channels: int = 0
    error: str = ""


def probe(path: Path) -> AudioInfo:
    path = Path(path)
    if not path.is_file():
        return AudioInfo(False, error="file not found")
    if _sf is not None:
        try:
            i = _sf.info(str(path))
            return AudioInfo(True, int(i.frames), int(i.samplerate), int(i.channels))
        except Exception as e:  # noqa: BLE001 - any decoder error = unreadable
            err = str(e)
    else:
        err = "soundfile not installed"
    if path.suffix.lower() == ".wav":
        try:
            with wave.open(str(path), "rb") as w:
                return AudioInfo(True, w.getnframes(), w.getframerate(), w.getnchannels())
        except Exception as e:  # noqa: BLE001
            err = str(e)
    return AudioInfo(False, error=err)
