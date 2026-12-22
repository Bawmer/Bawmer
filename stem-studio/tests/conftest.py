import numpy as np
import pytest
import torch


@pytest.fixture(autouse=True)
def home(tmp_path, monkeypatch):
    monkeypatch.setenv("STEMSTUDIO_HOME", str(tmp_path / "home"))


class ConstantHead(torch.nn.Module):
    """A head whose mask is a constant: the exact answer of the whole chain is then known."""

    def __init__(self, gain):
        super().__init__()
        self.gain = gain

    def forward(self, x):
        b, t = x.shape[:2]
        return torch.tensor([self.gain, 0.0]).repeat(b, t, 1025 * 2)


class NullTrunk(torch.nn.Module):
    def forward(self, x):
        return x[..., :1]


@pytest.fixture
def fake_models(monkeypatch):
    from stemstudio import models

    monkeypatch.setattr(models, "ensure", lambda *a, **k: None)
    monkeypatch.setattr(models, "load_trunk", NullTrunk)
    monkeypatch.setattr(models, "load_head", lambda stem: ConstantHead({"drums": 0.5}.get(stem, 0.1)))


@pytest.fixture
def song():
    """8 s stereo with a kick pattern at 120 BPM and a bass note; no DC."""
    sr = 44100
    t = np.arange(8 * sr) / sr
    beat = t % 0.5
    kick = np.sin(2 * np.pi * 55 * beat) * np.exp(-beat * 18)
    bass = 0.2 * np.sin(2 * np.pi * 110 * t)
    y = np.stack([kick * 0.5 + bass, kick * 0.5 + bass * 0.7]).astype(np.float32)
    return y - y.mean(axis=1, keepdims=True)
