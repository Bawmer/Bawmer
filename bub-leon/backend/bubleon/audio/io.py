"""Audio file I/O. Originals are only ever opened read-only."""
from __future__ import annotations

import shutil
import subprocess
from pathlib import Path

import numpy as np

AUDIO_EXTS = {".wav", ".aif", ".aiff", ".flac", ".ogg", ".mp3"}


def read_audio(path: str | Path, max_seconds: float | None = None) -> tuple[np.ndarray, int]:
    """Return (samples[frames, channels] float64 in -1..1, sample_rate)."""
    path = Path(path)
    try:
        import soundfile as sf
        with sf.SoundFile(str(path), mode="r") as f:
            sr = f.samplerate
            frames = -1 if max_seconds is None else int(max_seconds * sr)
            data = f.read(frames=frames, dtype="float64", always_2d=True)
        return data, sr
    except Exception as sf_err:  # noqa: BLE001 - fall back to ffmpeg for mp3 / exotic files
        ffmpeg = shutil.which("ffmpeg")
        if not ffmpeg:
            raise RuntimeError(f"cannot decode {path.name}: {sf_err}; ffmpeg not found") from sf_err
        cmd = [ffmpeg, "-v", "error", "-nostdin", "-i", str(path)]
        if max_seconds:
            cmd += ["-t", str(max_seconds)]
        probe_sr = 44100
        cmd += ["-f", "f32le", "-acodec", "pcm_f32le", "-ar", str(probe_sr), "-ac", "2", "-"]
        out = subprocess.run(cmd, capture_output=True, check=False, timeout=120)
        if out.returncode != 0:
            raise RuntimeError(f"ffmpeg failed on {path.name}: {out.stderr.decode(errors='replace')[:200]}")
        data = np.frombuffer(out.stdout, dtype=np.float32).astype(np.float64).reshape(-1, 2)
        return data, probe_sr


def write_wav(path: str | Path, data: np.ndarray, sr: int, subtype: str = "PCM_24") -> Path:
    import soundfile as sf
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists():
        raise FileExistsError(f"refusing to overwrite {path}")
    sf.write(str(path), data, sr, subtype=subtype)
    return path


def to_mono(x: np.ndarray) -> np.ndarray:
    return x.mean(axis=1) if x.ndim == 2 else x
