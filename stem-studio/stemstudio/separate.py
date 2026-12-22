"""Chunked, overlap-added separation with constant memory use."""
from __future__ import annotations

import logging
from dataclasses import dataclass

import numpy as np
import torch

from . import roformer
from .roformer import SAMPLE_RATE

log = logging.getLogger(__name__)
CHUNK = 20 * SAMPLE_RATE  # what the checkpoint authors use for inference
MIN_CHUNK = 5 * SAMPLE_RATE


@dataclass(frozen=True)
class Quality:
    overlap: int
    tta: bool = False  # average with the channel-swapped pass
    full_precision: bool = False


QUALITY = {"fast": Quality(1), "studio": Quality(2), "max": Quality(4, tta=True, full_precision=True)}


def pick_device(name: str = "auto") -> torch.device:
    if name == "auto":
        name = "cuda" if torch.cuda.is_available() else "cpu"
    if name.startswith("cuda") and not torch.cuda.is_available():
        raise RuntimeError("No usable NVIDIA GPU found. Update the driver or switch the device to CPU.")
    return torch.device(name)


def _batch_size(device: torch.device) -> int:
    if device.type != "cuda":
        return 1
    free, _ = torch.cuda.mem_get_info(device)
    return 4 if free > 18e9 else 2 if free > 10e9 else 1


def _window(chunk: int, step: int) -> torch.Tensor:
    """Flat top with raised-cosine flanks as long as the overlap."""
    fade = min(chunk - step, chunk // 2)
    w = torch.ones(chunk)
    ramp = torch.sin(torch.linspace(0, torch.pi / 2, fade + 2)[1:-1]) ** 2
    w[:fade] = ramp
    w[-fade:] = ramp.flip(0)
    return w


def _overlap_add(audio, n, chunk, step, trunk, heads, sink, device, quality, progress, cancelled) -> None:
    names = list(heads)
    # float16, not bfloat16: its rounding error in the stems is about 20 dB lower.
    amp = torch.float16 if device.type == "cuda" and not quality.full_precision else None

    lead = chunk - step  # every real sample is covered by full-overlap windows
    padded = np.pad(audio, ((0, 0), (lead, lead + chunk)), mode="reflect" if n > lead + chunk else "constant")
    starts = list(range(0, lead + n, step))
    window = _window(chunk, step)
    acc = torch.zeros(len(names), 2, chunk)
    weight = torch.zeros(chunk)
    batch = _batch_size(device)

    written = 0
    i = 0
    while i < len(starts):
        cancelled()
        group = starts[i: i + batch]
        x = torch.from_numpy(np.stack([padded[:, s: s + chunk] for s in group]).astype(np.float32))
        try:
            out = _infer(x.to(device), trunk, heads, amp, quality.tta)
            if amp is not None and not torch.isfinite(out).all():
                log.warning("Half precision overflowed, repeating this chunk in full precision")
                out = _infer(x.to(device), trunk, heads, None, quality.tta)
        except torch.cuda.OutOfMemoryError:
            torch.cuda.empty_cache()
            if batch == 1:
                raise
            batch = max(1, batch // 2)
            log.warning("GPU memory is tight, batch size reduced to %d", batch)
            continue
        for j, start in enumerate(group):
            acc += out[:, j] * window
            weight += window
            # Samples before the next chunk's start are final.
            ready = acc[..., :step] / weight[:step].clamp_min(1e-8)
            a, b = max(0, lead - start), min(step, lead + n - start)
            if b > a:
                block = ready[..., a:b].numpy()
                for k, name in enumerate(names):
                    sink(name, block[k])
                written += b - a
            acc = torch.cat([acc[..., step:], torch.zeros(len(names), 2, step)], dim=-1)
            weight = torch.cat([weight[step:], torch.zeros(step)])
        i += len(group)
        progress(i / len(starts))
    assert written == n, (written, n)


@torch.inference_mode()
def _infer(x: torch.Tensor, trunk, heads, amp, tta: bool) -> torch.Tensor:
    """(batch, 2, n) -> (heads, batch, 2, n) on the CPU."""
    out = torch.zeros(len(heads), *x.shape)
    if x.abs().max() < 1e-5:
        return out
    passes = (False, True) if tta else (False,)
    for swap in passes:
        spec = roformer.stft(x.flip(1) if swap else x)
        feats = roformer.features(trunk, spec, amp)
        for k, head in enumerate(heads.values()):
            y = roformer.render(head, feats, spec, x.shape[-1])
            out[k] += (y.flip(1) if swap else y).cpu() / len(passes)
    return out


def run(audio, trunk, heads, make_sink, device, quality=QUALITY["studio"], progress=lambda f: None,
        cancelled=lambda: None) -> int:
    """separate(), retrying with shorter chunks on small GPUs. Returns the chunk length used.

    `make_sink()` must return a fresh sink: a retry starts the song again.
    """
    trunk.to(device)
    for h in heads.values():
        h.to(device)
    chunk = CHUNK
    while True:
        step = chunk // quality.overlap if quality.overlap > 1 else chunk - chunk // 10
        try:
            _overlap_add(audio, audio.shape[1], chunk, step, trunk, heads, make_sink(), device, quality,
                         progress, cancelled)
            return chunk
        except torch.cuda.OutOfMemoryError:
            torch.cuda.empty_cache()
            chunk //= 2
            if chunk < MIN_CHUNK:
                raise RuntimeError("The GPU does not have enough free memory. Close other GPU programs "
                                   "(DAW plug-ins, games, browsers) and try again.") from None
            log.warning("Out of GPU memory, retrying with %d s chunks", chunk // SAMPLE_RATE)
