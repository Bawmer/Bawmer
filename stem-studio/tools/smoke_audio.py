"""Write a short synthetic groove (kick, snare, bass, chords) for smoke tests."""
import sys

import numpy as np
import soundfile as sf

SR = 44100
t = np.arange(SR * 12) / SR
rng = np.random.default_rng(0)
beat = t % 0.5
back = (t - 0.5) % 1.0
kick = np.sin(2 * np.pi * (50 * beat - 6 * np.exp(-beat * 30))) * np.exp(-beat * 14)
snare = (rng.standard_normal(len(t)) * 0.5 + np.sin(2 * np.pi * 190 * back)) * np.exp(-back * 22) * (t > 0.5)
root = np.array([55, 43.65, 65.41, 49])[(t // 2 % 4).astype(int)]
phase = 2 * np.pi * np.cumsum(root) / SR
bass = np.tanh(2 * np.sin(phase)) * np.exp(-(t % 0.25) * 4)
chord = sum(np.sin(phase * r * h) / h**2 for r in (4, 5, 6) for h in (1, 2, 3)) * np.exp(-(t % 2) * 1.5)
mix = 0.5 * kick + 0.25 * snare + 0.25 * bass
stereo = np.stack([mix + 0.10 * chord, mix + 0.07 * chord], axis=1)
sf.write(sys.argv[1], stereo / np.abs(stereo).max() * 0.9, SR, subtype="PCM_24")
