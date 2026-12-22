"""Acoustic piano with Transkun v2 (Yan & Duan, ISMIR 2024, MIT): velocity and sustain pedal."""
from __future__ import annotations

import importlib.util
import json
import sys
import types
from pathlib import Path

import numpy as np

from .notes import Note, Performance

_model = None


def available() -> bool:
    return importlib.util.find_spec("transkun") is not None


def _compat(torch) -> None:
    """Transkun 2.0.1 predates current PyTorch and imports torchaudio for one constant."""
    if not hasattr(torch.jit, "script"):  # removed upstream; only used as a speed-up
        torch.jit.script = lambda fn: fn
    if importlib.util.find_spec("torchaudio") is None and "torchaudio" not in sys.modules:
        stub = types.ModuleType("torchaudio")
        # The real mel matrix is a buffer in the checkpoint and overwrites this placeholder.
        stub.functional = types.SimpleNamespace(
            melscale_fbanks=lambda n_freqs, n_mels, **_: torch.zeros(n_freqs, n_mels))
        sys.modules["torchaudio"] = stub


def _load(device):
    global _model
    import torch

    if _model is None:
        _compat(torch)
        from transkun.ModelTransformer import Config, TransKun

        root = Path(importlib.util.find_spec("transkun").origin).parent / "pretrained"
        conf = Config()
        for k, v in json.loads((root / "2.0.conf").read_text())["Model"]["config"].items():
            setattr(conf, k, v)
        state = torch.load(root / "2.0.pt", map_location="cpu", weights_only=True)
        model = TransKun(conf=conf)
        weights = state.get("best_state_dict", state.get("state_dict"))
        missing = model.load_state_dict(weights, strict=False).missing_keys
        if missing:
            raise RuntimeError(f"Piano checkpoint is incomplete: {missing[:3]}")
        _model = model.eval()
    return _model.to(device)


def unload() -> None:
    global _model
    _model = None


def transcribe_piano(stereo44: np.ndarray, device) -> Performance:
    import torch

    model = _load(device)
    with torch.inference_mode():
        events = model.transcribe(torch.from_numpy(stereo44.T.astype(np.float32).copy()).to(device))
    result = Performance()
    for e in events:
        if e.pitch > 0:
            result.notes.append(Note(float(e.start), float(max(e.end, e.start + 0.02)), int(e.pitch),
                                     int(np.clip(e.velocity, 1, 127))))
        elif e.pitch == -64:
            result.pedal.append((float(e.start), float(e.end)))
    return result
