"""Sketch-preview renderer: a simple built-in synth so a generated song can be heard and measured
without Cubase. It is clearly labelled a sketch — the real sound comes from the Cubase instruments.
"""
from __future__ import annotations

import numpy as np

from ..engine.midifile import Note

SR = 44100


def _env(n: int, a: float, d: float, s: float, r: float, sr: int) -> np.ndarray:
    a_n, d_n, r_n = max(1, int(a * sr)), max(1, int(d * sr)), max(1, int(r * sr))
    env = np.full(n + r_n, s)
    env[: min(a_n, n)] = np.linspace(0, 1, a_n)[: min(a_n, n)]
    if a_n < n:
        seg = min(d_n, n - a_n)
        env[a_n:a_n + seg] = np.linspace(1, s, d_n)[:seg]
    env[n:] = np.linspace(env[n - 1] if n else s, 0, r_n)
    return env


def _osc(freq: float, n: int, kind: str, sr: int, detune: float = 0.0) -> np.ndarray:
    t = np.arange(n) / sr
    if kind == "sine":
        return np.sin(2 * np.pi * freq * t)
    out = np.zeros(n)
    harmonics = max(1, min(16, int(sr / 2 / max(freq, 1)) - 1))
    for k in range(1, harmonics + 1):
        if kind == "square" and k % 2 == 0:
            continue
        out += np.sin(2 * np.pi * freq * k * t * (1 + detune)) / k
    return out * (0.6 if kind == "saw" else 0.8)


def _drum(pitch: int, sr: int) -> np.ndarray:
    rng = np.random.default_rng(pitch)
    if pitch == 36:  # kick: pitch-swept sine
        n = int(0.35 * sr)
        t = np.arange(n) / sr
        f = 45 + 110 * np.exp(-t * 35)
        return np.sin(2 * np.pi * np.cumsum(f) / sr) * np.exp(-t * 9)
    if pitch in (38, 39, 37):
        n = int(0.22 * sr)
        t = np.arange(n) / sr
        noise = rng.standard_normal(n) * np.exp(-t * (22 if pitch != 37 else 45))
        body = np.sin(2 * np.pi * 190 * t) * np.exp(-t * 30) * (0.6 if pitch == 38 else 0.1)
        return (noise * 0.5 + body)
    if pitch in (42, 44, 46, 70):
        n = int((0.4 if pitch == 46 else 0.07) * sr)
        t = np.arange(n) / sr
        noise = rng.standard_normal(n)
        noise = np.diff(np.concatenate([[0], noise]))      # crude high-pass
        return noise * np.exp(-t * (8 if pitch == 46 else 60)) * 0.25
    if pitch in (49, 51):
        n = int(1.2 * sr)
        t = np.arange(n) / sr
        return np.diff(np.concatenate([[0], rng.standard_normal(n)])) * np.exp(-t * 3) * 0.12
    n = int(0.25 * sr)
    t = np.arange(n) / sr
    f = {41: 90, 45: 130, 48: 170, 62: 330, 64: 260, 75: 2500, 56: 800}.get(pitch, 400)
    return np.sin(2 * np.pi * f * t) * np.exp(-t * 18) * 0.5


VOICES = {  # role -> (osc, attack, decay, sustain, release, gain, pan)
    "bass": ("saw", 0.003, 0.08, 0.6, 0.03, 0.30, 0.0), "sub": ("sine", 0.005, 0.05, 0.9, 0.04, 0.45, 0.0),
    "chords": ("saw", 0.01, 0.3, 0.5, 0.2, 0.07, 0.0), "pad": ("saw", 0.4, 0.5, 0.7, 0.8, 0.05, 0.0),
    "stab": ("square", 0.002, 0.12, 0.0, 0.05, 0.08, 0.1), "pluck": ("square", 0.002, 0.18, 0.0, 0.06, 0.09, 0.15),
    "arp": ("square", 0.002, 0.12, 0.2, 0.05, 0.06, -0.2), "lead": ("saw", 0.01, 0.2, 0.7, 0.12, 0.10, 0.0),
    "counter": ("square", 0.02, 0.2, 0.6, 0.1, 0.06, -0.15), "fx": ("saw", 0.5, 0.5, 0.6, 0.5, 0.04, 0.0),
    "atmos": ("sine", 1.0, 1.0, 0.8, 1.5, 0.08, 0.0),
}


def render_preview(tracks: dict[str, list[Note]], bpm: float, total_beats: float,
                   drum_samples: dict[int, np.ndarray] | None = None, sr: int = SR) -> np.ndarray:
    spb = 60.0 / bpm
    n_total = int((total_beats * spb + 2.0) * sr)
    out = np.zeros((n_total, 2))
    cache: dict[int, np.ndarray] = {}
    for role, notes in tracks.items():
        if role in ("drums", "percussion"):
            for n in notes:
                one = (drum_samples or {}).get(n.pitch)
                if one is None:
                    one = cache.setdefault(n.pitch, _drum(n.pitch, sr))
                    one = np.repeat(one[:, None], 2, axis=1)
                pos = int(n.start * spb * sr)
                end = min(n_total, pos + len(one))
                g = (n.velocity / 127) ** 1.5 * (0.5 if role == "percussion" else 0.8)
                out[pos:end] += one[: end - pos] * g
            continue
        voice = VOICES.get(role)
        if not voice:
            continue
        kind, a, d, s, r, gain, pan = voice
        lg, rg = np.cos((pan + 1) * np.pi / 4), np.sin((pan + 1) * np.pi / 4)
        waves: dict[tuple[int, int], np.ndarray] = {}
        for n in notes:
            length = max(1, int(n.length * spb * sr / 64) * 64)   # 64-sample buckets => heavy reuse
            base = waves.get((n.pitch, length))
            if base is None:
                env = _env(length, a, d, s, r, sr)
                freq = 440.0 * 2 ** ((n.pitch - 69) / 12)
                base = _osc(freq, len(env), kind, sr, 0.003 if role in ("pad", "lead") else 0.0) * env * gain
                waves[(n.pitch, length)] = base
            wave = base * (n.velocity / 127)
            pos = int(n.start * spb * sr)
            end = min(n_total, pos + len(wave))
            out[pos:end, 0] += wave[: end - pos] * lg
            out[pos:end, 1] += wave[: end - pos] * rg
    peak = float(np.max(np.abs(out))) or 1.0
    out *= 0.7 / peak       # sketch level, -3 dBFS sample peak
    return out
