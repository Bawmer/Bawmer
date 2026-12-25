"""Reading any audio file and writing sample-aligned stems."""
from __future__ import annotations

import shutil
import subprocess
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf
import soxr

MODEL_SR = 44100
FORMATS = {
    "wav32f": ("wav", "FLOAT"),
    "wav24": ("wav", "PCM_24"),
    "flac24": ("flac", "PCM_24"),
}


def ffmpeg() -> str | None:
    found = shutil.which("ffmpeg")
    if found:
        return found
    try:
        import imageio_ffmpeg

        return imageio_ffmpeg.get_ffmpeg_exe()
    except Exception:
        return None


def read(path: Path) -> tuple[np.ndarray, int]:
    """Any audio (or video) file -> float32 (2, samples) and its sample rate."""
    try:
        data, sr = sf.read(path, dtype="float32", always_2d=True)
    except sf.LibsndfileError:
        data, sr = _read_ffmpeg(path)
    if not len(data):
        raise ValueError("The file contains no audio.")
    if data.shape[1] > 2:
        raise ValueError(f"The file has {data.shape[1]} channels. Export a stereo mix first.")
    if data.shape[1] == 1:
        data = np.repeat(data, 2, axis=1)
    if not np.isfinite(data).all():
        raise ValueError("The file contains invalid samples (NaN or infinity).")
    return data.T.copy(), sr


def _read_ffmpeg(path: Path) -> tuple[np.ndarray, int]:
    exe = ffmpeg()
    if not exe:
        raise ValueError("This format needs FFmpeg, which was not found. Use WAV, AIFF, FLAC or MP3.")
    # Never next to the source: that is the user's folder, and a file of that name may exist.
    with tempfile.TemporaryDirectory(prefix="stemstudio-") as folder:
        decoded = Path(folder) / "decoded.wav"
        # Keeps the source sample rate.
        result = subprocess.run(
            [exe, "-v", "error", "-nostdin", "-y", "-i", str(path), "-vn", "-c:a", "pcm_f32le", str(decoded)],
            capture_output=True, text=True, errors="replace")
        if result.returncode:
            raise ValueError("This file could not be decoded. Is it an audio file?")
        return sf.read(decoded, dtype="float32", always_2d=True)


def resample(audio: np.ndarray, source: int, target: int, length: int | None = None) -> np.ndarray:
    """Very-high-quality linear-phase resampling; `length` forces the exact sample count."""
    if source != target:
        audio = soxr.resample(audio.T, source, target, quality="VHQ").T
    if length is not None and audio.shape[1] != length:
        audio = audio[:, :length]
        audio = np.pad(audio, ((0, 0), (0, length - audio.shape[1])))
    return audio.astype(np.float32, copy=False)


def write(path: Path, audio: np.ndarray, sr: int, fmt: str) -> None:
    sf.write(path, audio.T, sr, subtype=FORMATS[fmt][1])


def rms_db(audio: np.ndarray) -> float:
    return float(10 * np.log10(np.mean(np.square(audio, dtype=np.float64)) + 1e-20))


def loudest_db(audio: np.ndarray, sr: int, seconds: float = 0.4) -> float:
    """RMS of the loudest moment, so a part that only plays in the bridge still counts."""
    n = max(1, int(sr * seconds))
    power = np.square(audio, dtype=np.float64).mean(axis=0)
    usable = len(power) // n * n
    blocks = power[:usable].reshape(-1, n).mean(axis=1) if usable else np.array([power.mean()])
    return float(10 * np.log10(blocks.max() + 1e-20))


def peaks(audio: np.ndarray, buckets: int = 2000) -> list[list[float]]:
    """Min/max pairs for drawing a waveform."""
    mono = audio.mean(axis=0)
    size = max(1, -(-len(mono) // buckets))
    padded = np.pad(mono, (0, -len(mono) % size)).reshape(-1, size)
    return [[round(float(a), 4), round(float(b), 4)] for a, b in zip(padded.min(axis=1), padded.max(axis=1))]
