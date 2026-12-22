"""Polyphonic transcription with Spotify's Basic Pitch network (Apache-2.0, ICASSP 2022).

Only the bundled ONNX network is used; windowing and note decoding follow the original
algorithm and are reimplemented here to avoid its TensorFlow dependency.
"""
from __future__ import annotations

from functools import lru_cache
from pathlib import Path

import numpy as np
from scipy.signal import argrelmax
from scipy.signal.windows import gaussian

from .notes import Note

SR = 22050
HOP = 256
FPS = SR // HOP  # 86, the frame rate the network was trained with
WINDOW = SR * 2 - HOP
FRAMES = FPS * 2
OVERLAP = 30  # frames
LOWEST = 21  # MIDI note of the first output bin
RELEASE = 11  # frames below threshold that end a note


@lru_cache(maxsize=1)
def _session():
    import onnxruntime as ort

    options = ort.SessionOptions()
    options.log_severity_level = 3
    path = Path(__file__).parent.parent / "assets" / "basic_pitch.onnx"
    return ort.InferenceSession(str(path), options, providers=["CPUExecutionProvider"])


def activations(mono: np.ndarray, cancelled=lambda: None) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """22.05 kHz mono -> (note, onset, contour) activations per frame."""
    pad = OVERLAP * HOP // 2
    hop = WINDOW - OVERLAP * HOP
    x = np.concatenate([np.zeros(pad, np.float32), mono.astype(np.float32)])
    outputs: list[list[np.ndarray]] = [[], [], []]
    names = ["StatefulPartitionedCall:1", "StatefulPartitionedCall:2", "StatefulPartitionedCall:0"]
    windows = []
    for i in range(0, len(x), hop):
        w = x[i: i + WINDOW]
        windows.append(np.pad(w, (0, WINDOW - len(w))))
    for i in range(0, len(windows), 16):
        cancelled()
        batch = np.stack(windows[i: i + 16])[..., None]
        for out, y in zip(outputs, _session().run(names, {"serving_default_input_2:0": batch})):
            out.append(y[:, OVERLAP // 2: -(OVERLAP // 2)])
    total = int(len(mono) * FPS / SR)
    return tuple(np.concatenate(o).reshape(-1, o[0].shape[-1])[:total] for o in outputs)


def frame_times(n: int) -> np.ndarray:
    """Frames of one window are HOP apart; the seam between windows is not, so correct for it."""
    offset = HOP / SR * (FRAMES - WINDOW / HOP) + 0.0018
    idx = np.arange(n)
    return idx * HOP / SR - offset * (idx // FRAMES)


def _infer_onsets(onset: np.ndarray, note: np.ndarray) -> np.ndarray:
    diffs = []
    for k in (1, 2):
        shifted = np.concatenate([np.zeros((k, note.shape[1]), note.dtype), note[:-k]])
        diffs.append(note - shifted)
    rise = np.clip(np.min(diffs, axis=0), 0, None)
    rise[:2] = 0
    peak = rise.max()
    return np.maximum(onset, rise * onset.max() / peak) if peak > 0 else onset


def decode(note, onset, onset_threshold, frame_threshold, min_frames) -> list[tuple[int, int, int, float]]:
    n_frames, n_bins = note.shape
    onset = _infer_onsets(onset, note)
    energy = note.copy()
    found = []

    def clear(a: int, b: int, f: int) -> None:
        energy[a:b, max(0, f - 1): f + 2] = 0

    def follow(start: int, f: int, direction: int) -> int:
        """Walk until the note has been silent for RELEASE frames; returns the last sounding frame."""
        i, last, quiet = start + direction, start, 0
        while 0 <= i < n_frames and quiet < RELEASE:
            if energy[i, f] < frame_threshold:
                quiet += 1
            else:
                quiet, last = 0, i
            i += direction
        return last

    t_idx, f_idx = argrelmax(onset, axis=0)
    strong = onset[t_idx, f_idx] >= onset_threshold
    peaks = sorted(zip(t_idx[strong].tolist(), f_idx[strong].tolist()), reverse=True)
    for t, f in peaks:  # backwards in time, so a repeated note ends where the next one starts
        end = follow(t, f, 1) + 1
        if end - t > min_frames:
            found.append((t, end, f + LOWEST, float(note[t:end, f].mean())))
            clear(t, end, f)

    while True:  # notes without a clear attack, strongest first
        t, f = np.unravel_index(int(energy.argmax()), energy.shape)
        if energy[t, f] <= frame_threshold:
            break
        a, b = follow(t, f, -1), follow(t, f, 1) + 1
        if b - a > min_frames:
            found.append((a, b, int(f) + LOWEST, float(note[a:b, f].mean())))
        clear(a, b, f)
    return sorted(found)


def _bends(contour: np.ndarray, a: int, b: int, pitch: int, times: np.ndarray) -> list[tuple[float, float]]:
    """Pitch curve in semitones; the contour has three bins per semitone."""
    centre = (pitch - LOWEST) * 3
    lo, hi = max(0, centre - 6), min(contour.shape[1], centre + 7)
    weight = gaussian(13, std=5)[lo - centre + 6: hi - centre + 6]
    curve = ((contour[a:b, lo:hi] * weight).argmax(axis=1) + lo - centre) / 3
    if len(curve) >= 5:
        curve = np.convolve(np.pad(curve, 2, mode="edge"), np.ones(5) / 5, mode="valid")
    out: list[tuple[float, float]] = []
    for t, value in zip(times[a:b], curve):
        if not out or abs(value - out[-1][1]) > 0.05:
            out.append((float(t), float(np.clip(value, -2, 2))))
    return out


def transcribe_pitched(mono: np.ndarray, low: int, high: int, sensitivity: float = 0.5, min_ms: float = 58,
                       bends: bool = False, cancelled=lambda: None) -> list[Note]:
    note, onset, contour = activations(mono, cancelled)
    if not len(note):
        return []
    for m in (note, onset):
        m[:, : max(0, low - LOWEST)] = 0
        m[:, high - LOWEST + 1:] = 0
    # Sensitivity 0..1. The middle is stricter than the published defaults (0.5 / 0.3):
    # separated stems carry faint bleed that would otherwise become notes.
    raw = decode(note, onset, 0.92 - 0.6 * sensitivity, 0.51 - 0.3 * sensitivity, round(min_ms / 1000 * FPS))
    times = frame_times(len(note) + 1)
    return [
        Note(float(times[a]), float(times[b]), p, int(np.clip(round(127 * amp), 1, 127)),
             _bends(contour, a, b, p, times) if bends else [])
        for a, b, p, amp in raw
    ]
