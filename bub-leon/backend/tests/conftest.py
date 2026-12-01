import sys
from pathlib import Path

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))


@pytest.fixture()
def home(tmp_path, monkeypatch):
    h = tmp_path / "home"
    monkeypatch.setenv("BUBLEON_HOME", str(h))
    monkeypatch.delenv("BUBLEON_TOKEN", raising=False)
    return h


@pytest.fixture()
def service(home):
    from bubleon.service import BubLeonService
    return BubLeonService(home, enable_bridge=False, enable_plugin_link=False)


def sine(freq, seconds, sr=48000, amp=1.0, channels=2, phase=0.0):
    t = np.arange(int(seconds * sr)) / sr
    x = amp * np.sin(2 * np.pi * freq * t + phase)
    return np.repeat(x[:, None], channels, axis=1)


@pytest.fixture()
def sample_pack(tmp_path):
    """A small synthetic sample pack with realistic names and audio content."""
    import soundfile as sf
    sr = 44100
    root = tmp_path / "Samples"
    pack = root / "Techno Pack Vol 1"
    (pack / "Kicks").mkdir(parents=True)
    (pack / "Hats").mkdir()
    (pack / "Loops").mkdir()
    rng = np.random.default_rng(1)

    def kick(f0, decay):
        t = np.arange(int(0.5 * sr)) / sr
        f = f0 + 120 * np.exp(-t * 40)
        return 0.9 * np.sin(2 * np.pi * np.cumsum(f) / sr) * np.exp(-t * decay)

    sf.write(pack / "Kicks" / "TP_Kick_Deep_01.wav", kick(42, 6), sr)
    sf.write(pack / "Kicks" / "TP_Kick_Punchy_02.wav", kick(60, 14), sr)
    sf.write(pack / "Kicks" / "TP_Kick_Tight_03.wav", kick(70, 22), sr)
    t = np.arange(int(0.08 * sr)) / sr
    hat = np.diff(np.concatenate([[0], rng.standard_normal(len(t))])) * np.exp(-t * 60) * 0.3
    sf.write(pack / "Hats" / "TP_ClosedHat_01.wav", hat, sr)
    t = np.arange(int(0.25 * sr)) / sr
    clap = rng.standard_normal(len(t)) * np.exp(-t * 25) * 0.5
    sf.write(pack / "TP_Clap_01.wav", clap, sr)
    # 2-bar 128 BPM drum loop (3.75 s)
    loop = np.zeros(int(3.75 * sr))
    k = kick(55, 12)
    for beat in range(8):
        pos = int(beat * 60 / 128 * sr)
        loop[pos:pos + len(k)] += k[: len(loop) - pos]
    sf.write(pack / "Loops" / "TP_Drum_Loop_128.wav", loop * 0.8, sr)
    # unnamed one-shot that must be classified from audio alone
    sf.write(pack / "mystery_001.wav", kick(50, 10), sr)
    return root
