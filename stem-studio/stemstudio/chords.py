"""Chord and key recognition for the whole song.

The network is BTC, the bi-directional transformer for chord recognition by Park et al.
(ISMIR 2019, https://github.com/jayg996/BTC-ISMIR19, MIT licence), 170-chord version.
assets/btc_chords.npz holds its published weights.
"""
from __future__ import annotations

from dataclasses import dataclass, replace
from pathlib import Path

import numpy as np
import soxr
import torch
from torch import nn
from torch.nn import functional as F

from .midi.notes import Note, Performance

SR = 22050
HOP = 2048
FRAME = HOP / SR  # 93 ms
WINDOW = 108  # frames the network sees at once, about 10 s
ONSET_LAG = -0.029  # seconds between an attack and the peak of its onset envelope, measured with clicks
WEIGHTS = Path(__file__).parent / "assets" / "btc_chords.npz"

# (name behind the root, semitones above the root), in the order of the network's outputs
QUALITIES = (("m", (0, 3, 7)), ("", (0, 4, 7)), ("dim", (0, 3, 6)), ("aug", (0, 4, 8)), ("m6", (0, 3, 7, 9)),
             ("6", (0, 4, 7, 9)), ("m7", (0, 3, 7, 10)), ("mMaj7", (0, 3, 7, 11)), ("maj7", (0, 4, 7, 11)),
             ("7", (0, 4, 7, 10)), ("dim7", (0, 3, 6, 9)), ("m7b5", (0, 3, 6, 10)), ("sus2", (0, 2, 7)),
             ("sus4", (0, 5, 7)))
UNKNOWN, NO_CHORD = 168, 169
SHARPS = ("C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B")
FLATS = ("C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B")


@dataclass(frozen=True)
class Chord:
    start: float  # seconds
    end: float
    root: int  # pitch class, C = 0
    quality: int  # index into QUALITIES
    bass: int | None = None  # pitch class, when it is not the root

    @property
    def tones(self) -> list[int]:
        return [(self.root + i) % 12 for i in QUALITIES[self.quality][1]]


@dataclass(frozen=True)
class Key:
    tonic: int
    minor: bool

    @property
    def names(self) -> tuple[str, ...]:
        major = (self.tonic + 3) % 12 if self.minor else self.tonic
        return FLATS if major in (5, 10, 3, 8, 1) else SHARPS

    def __str__(self) -> str:
        return f"{self.names[self.tonic]} {'minor' if self.minor else 'major'}"


def label(chord: Chord, key: Key | None) -> str:
    names = key.names if key else SHARPS
    text = names[chord.root] + QUALITIES[chord.quality][0]
    return text if chord.bass is None else f"{text}/{names[chord.bass]}"


# ---------------------------------------------------------------- network

class _Norm(nn.Module):
    def __init__(self, n: int):
        super().__init__()
        self.gamma, self.beta = nn.Parameter(torch.ones(n)), nn.Parameter(torch.zeros(n))

    def forward(self, x):
        return self.gamma * (x - x.mean(-1, keepdim=True)) / (x.std(-1, keepdim=True) + 1e-6) + self.beta


class _Attention(nn.Module):
    """One direction: every frame sees itself and what came before (or after) it."""

    def __init__(self, n: int, backward: bool):
        super().__init__()
        self.backward = backward
        self.norm1, self.norm2 = _Norm(n), _Norm(n)
        self.q, self.k, self.v, self.out = (nn.Linear(n, n, bias=False) for _ in range(4))
        self.conv1, self.conv2 = nn.Conv1d(n, n, 3, padding=1), nn.Conv1d(n, n, 3, padding=1)

    def forward(self, x):
        b, t, n = x.shape
        y = self.norm1(x)
        q, k, v = (f(y).view(b, t, 4, n // 4).transpose(1, 2) for f in (self.q, self.k, self.v))
        mask = torch.ones(t, t, dtype=torch.bool, device=x.device)
        mask = mask.triu() if self.backward else mask.tril()
        y = F.scaled_dot_product_attention(q, k, v, attn_mask=mask).transpose(1, 2).reshape(b, t, n)
        x = x + self.out(y)
        y = self.norm2(x).transpose(1, 2)
        return x + F.relu(self.conv2(F.relu(self.conv1(y)))).transpose(1, 2)


class _Layer(nn.Module):
    def __init__(self, n: int):
        super().__init__()
        self.forth, self.back, self.join = _Attention(n, False), _Attention(n, True), nn.Linear(2 * n, n)

    def forward(self, x):
        return self.join(torch.cat([self.forth(x), self.back(x)], -1))


class BTC(nn.Module):
    def __init__(self, n: int = 128, layers: int = 8):
        super().__init__()
        self.embed = nn.Linear(144, n, bias=False)
        self.layers = nn.Sequential(*(_Layer(n) for _ in range(layers)))
        self.norm = _Norm(n)
        self.head = nn.Linear(n, 170)
        angle = torch.arange(WINDOW)[:, None] * 10000.0 ** -(torch.arange(n // 2) / (n // 2 - 1))
        self.register_buffer("position", torch.cat([angle.sin(), angle.cos()], 1), persistent=False)

    def forward(self, x):  # (batch, WINDOW, 144) -> (batch, WINDOW, 170)
        return self.head(self.norm(self.layers(self.embed(x) + self.position)))


def load() -> tuple[BTC, float, float]:
    with np.load(WEIGHTS) as z:
        weights = {k: torch.from_numpy(z[k].astype(np.float32)) for k in z.files if k not in ("mean", "std")}
        mean, std = float(z["mean"]), float(z["std"])
    net = BTC()
    net.load_state_dict(weights)
    return net.eval(), mean, std


def tuning(mono: np.ndarray) -> float:
    """Cents the music is away from A440, -50 to 50: the circular mean of its spectral peaks.

    Own code because it also says when there is no common tuning at all.
    """
    size = 8192
    if len(mono) < size:
        return 0.0
    frames = np.lib.stride_tricks.sliding_window_view(mono, size)[::size // 2]
    frames = frames[:: max(1, len(frames) // 400)]
    level = np.log(np.abs(np.fft.rfft(frames * np.hanning(size), axis=1)) + 1e-9)
    a, b, c = level[:, :-2], level[:, 1:-1], level[:, 2:]
    peak = (b > a) & (b >= c) & (b > level.max(axis=1, keepdims=True) - 5)
    a, b, c = a[peak], b[peak], c[peak]
    hz = (np.nonzero(peak)[1] + 1 + 0.5 * (a - c) / (a - 2 * b + c)) * SR / size
    use = (hz > 150) & (hz < 2000)
    if not use.any():
        return 0.0
    pull = np.exp(b[use]) * np.exp(24j * np.pi * np.log2(hz[use] / 440))
    if abs(pull.sum()) < 0.2 * np.abs(pull).sum():  # no common tuning
        return 0.0
    return float(np.angle(pull.sum()) / (2 * np.pi) * 100)


@torch.inference_mode()
def scores(audio44: np.ndarray, device: torch.device) -> np.ndarray:
    """Log probability of every chord in every frame, (frames, 170)."""
    import librosa

    mono = soxr.resample(audio44.mean(axis=0), 44100, SR)
    mono = np.pad(mono, (0, max(0, SR - len(mono))))
    # The network copes with small deviations; beyond them chords flip to the neighbouring semitone.
    cents = tuning(mono)
    bins = cents / 50 if abs(cents) > 25 else 0.0
    cqt = np.abs(librosa.cqt(mono, sr=SR, hop_length=HOP, n_bins=144, bins_per_octave=24, tuning=bins))
    net, mean, std = load()
    net.to(device)
    x = (np.log(cqt.T + 1e-6) - mean) / std
    frames = len(x)
    # Half-overlapping windows, weighted towards their middle where the context is complete.
    starts = list(range(0, max(1, frames - WINDOW // 2), WINDOW // 2))
    length = starts[-1] + WINDOW
    x = np.pad(x, ((0, max(0, length - frames)), (0, 0)))
    batch = torch.from_numpy(np.stack([x[s: s + WINDOW] for s in starts]).astype(np.float32))
    weight = np.bartlett(WINDOW + 2)[1:-1, None]
    total, norm = np.zeros((length, 170)), np.zeros((length, 1))
    for i in range(0, len(batch), 32):
        out = net(batch[i: i + 32].to(device)).log_softmax(-1).cpu().numpy()
        for s, y in zip(starts[i: i + 32], out):
            total[s: s + WINDOW] += y * weight
            norm[s: s + WINDOW] += weight
    return (total / norm)[:frames]


# ---------------------------------------------------------------- decoding

def decode(logp: np.ndarray, change: float = 6.0) -> list[tuple[int, int, int]]:
    """Most likely sequence of (first frame, end frame, class) when every change costs `change`."""
    logp = logp.copy()
    logp[:, UNKNOWN] = -1e9  # "some other chord" helps nobody; take the best named one
    n = len(logp)
    best = logp[0].copy()
    came = np.empty((n, logp.shape[1]), np.int32)
    stay = np.arange(logp.shape[1])
    for t in range(1, n):
        top = int(best.argmax())
        jump = best[top] - change > best
        came[t] = np.where(jump, top, stay)
        best = np.where(jump, best[top] - change, best) + logp[t]
    path = [int(best.argmax())]
    for t in range(n - 1, 0, -1):
        path.append(int(came[t, path[-1]]))
    path.reverse()
    edges = [0, *(i for i in range(1, n) if path[i] != path[i - 1]), n]
    return [(a, b, path[a]) for a, b in zip(edges, edges[1:])]


def beat_grid(audio44: np.ndarray, bpm: float) -> float | None:
    """Time of the first beat, or None when the song does not follow a steady `bpm`."""
    import librosa

    mono = soxr.resample(audio44.mean(axis=0), 44100, SR)
    if np.abs(mono).max() < 1e-4:
        return None
    hop = 128
    envelope = librosa.onset.onset_strength(y=mono, sr=SR, hop_length=hop, n_fft=512)
    envelope = np.maximum(envelope - np.median(envelope), 0)
    period = 60 / bpm
    phase = (np.arange(len(envelope)) * hop / SR + ONSET_LAG) % period
    # A comb of 60 ms teeth, one per beat: the offset that collects the most onsets wins.
    offsets = np.arange(0, period, 0.005)
    hits = np.array([envelope[np.abs((phase - o + period / 2) % period - period / 2) < 0.03].sum() for o in offsets])
    by_chance = envelope.sum() * 0.06 / period
    if hits.max() < 2.0 * by_chance:
        return None
    return float(offsets[int(hits.argmax())])


def find_key(chords: list[Chord]) -> Key | None:
    """The key whose scale holds the most chord tones; tonic chords decide between relatives."""
    if not chords:
        return None
    best = None
    for minor in (False, True):
        scale = {0, 2, 3, 5, 7, 8, 10} if minor else {0, 2, 4, 5, 7, 9, 11}
        for tonic in range(12):
            score = 0.0
            for i, c in enumerate(chords):
                length = c.end - c.start
                inside = np.mean([(p - tonic) % 12 in scale for p in c.tones])
                score += length * (inside == 1.0) + 0.5 * length * inside
                minor_third = QUALITIES[c.quality][1][1] == 3
                if c.root == tonic and minor_third == minor:
                    score += 0.35 * length + (0.5 * length if i in (0, len(chords) - 1) else 0)
                if (c.root - tonic) % 12 == 7 and QUALITIES[c.quality][0] in ("", "7"):  # dominant, also in minor
                    score += 0.15 * length
            if best is None or score > best[0]:
                best = (score, Key(tonic, minor))
    return best[1]


def detect(audio44: np.ndarray, device: torch.device, bpm: float | None = None) -> list[Chord]:
    """Chords of the song. With a tempo, changes are moved onto the nearest beat."""
    seconds = audio44.shape[1] / 44100
    if np.abs(audio44).max() < 1e-4:
        return []
    first = beat_grid(audio44, bpm) if bpm else None

    def time(frame: int) -> float:
        t = frame * FRAME
        if first is not None:
            beat = first + round((t - first) * bpm / 60) * 60 / bpm
            if abs(beat - t) < min(0.2, 21 / bpm):  # 0.35 beats: leaves real off-beat changes alone
                t = beat
        return min(max(t, 0.0), seconds)

    parts = decode(scores(audio44, device))
    # Moving one change but not its neighbour must not turn the order around.
    edges = np.maximum.accumulate([0.0, *(time(a) for a, _, _ in parts[1:]), seconds])
    return [Chord(float(start), float(end), c // 14, c % 14)
            for start, end, (_, _, c) in zip(edges, edges[1:], parts) if c != NO_CHORD and end - start > 0.05]


def add_bass(chords: list[Chord], bass: list[Note]) -> list[Chord]:
    """Name inversions (C/E) where the bass part clearly rests on another chord tone."""
    out = []
    for c in chords:
        held = np.zeros(12)
        for n in bass:
            held[n.pitch % 12] += max(0.0, min(n.end, c.end) - max(n.start, c.start))
        low = int(held.argmax())
        clear = held[low] > 0.6 * held.sum() and held[low] > 0.25 * (c.end - c.start)
        out.append(replace(c, bass=low) if clear and low != c.root and low in c.tones else c)
    return out


def performance(chords: list[Chord]) -> Performance:
    """Playable block chords: bass note plus the chord around middle C, so voices move little."""
    notes = []
    for c in chords:
        low = 36 + (c.root if c.bass is None else c.bass)
        for pitch in [low, *sorted(55 + (p - 55) % 12 for p in c.tones)]:
            notes.append(Note(c.start, c.end, pitch, 80))
    return Performance(notes)
