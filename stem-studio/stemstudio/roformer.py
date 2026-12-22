"""BS-RoFormer inference: one shared transformer trunk, any number of stem heads.

The per-instrument checkpoints of MVSep Mega 53 contain bit-identical trunks and
differ only in the mask estimator. Running the trunk once per chunk and looping
over the heads makes 18 stems cost little more than one.

Module names match the reference implementation in Music-Source-Separation-Training
(MIT, (c) 2024 Roman Solovyev), so its state dicts load unchanged.
"""
from __future__ import annotations

import torch
import torch.nn.functional as F
from torch import Tensor, nn

BANDS = (2,) * 24 + (4,) * 12 + (12,) * 8 + (24,) * 8 + (48,) * 8 + (128, 129)
N_FFT, HOP = 2048, 512
SAMPLE_RATE = 44100
CHANNELS = 2


class RMSNorm(nn.Module):
    def __init__(self, dim: int):
        super().__init__()
        self.scale = dim**0.5
        self.gamma = nn.Parameter(torch.ones(dim))

    def forward(self, x: Tensor) -> Tensor:
        return F.normalize(x, dim=-1) * self.scale * self.gamma


class Rotary(nn.Module):
    def __init__(self, dim: int):
        super().__init__()
        self.freqs = nn.Parameter(1.0 / (10000 ** (torch.arange(0, dim, 2).float() / dim)), requires_grad=False)

    def tables(self, n: int) -> tuple[Tensor, Tensor]:
        # Always float32: positions up to ~1700 lose precision in half floats.
        with torch.autocast(self.freqs.device.type, enabled=False):
            angle = torch.arange(n, device=self.freqs.device, dtype=torch.float32)[:, None] * self.freqs.float()
            return angle.cos(), angle.sin()


def rotate(x: Tensor, cos: Tensor, sin: Tensor) -> Tensor:
    a, b = x[..., ::2], x[..., 1::2]
    cos, sin = cos.to(x.dtype), sin.to(x.dtype)
    return torch.stack((a * cos - b * sin, b * cos + a * sin), dim=-1).flatten(-2)


class Attention(nn.Module):
    def __init__(self, dim: int, heads: int, dim_head: int, rotary: Rotary):
        super().__init__()
        self.heads = heads
        self.rotary_embed = rotary
        self.norm = RMSNorm(dim)
        self.to_qkv = nn.Linear(dim, heads * dim_head * 3, bias=False)
        self.to_gates = nn.Linear(dim, heads)
        self.to_out = nn.Sequential(nn.Linear(heads * dim_head, dim, bias=False))

    def forward(self, x: Tensor) -> Tensor:
        x = self.norm(x)
        b, n, _ = x.shape
        q, k, v = self.to_qkv(x).view(b, n, 3, self.heads, -1).permute(2, 0, 3, 1, 4)
        cos, sin = self.rotary_embed.tables(n)
        out = F.scaled_dot_product_attention(rotate(q, cos, sin), rotate(k, cos, sin), v)
        out = out * self.to_gates(x).transpose(1, 2).unsqueeze(-1).sigmoid()
        return self.to_out(out.transpose(1, 2).reshape(b, n, -1))


class FeedForward(nn.Module):
    def __init__(self, dim: int):
        super().__init__()
        self.net = nn.Sequential(
            RMSNorm(dim), nn.Linear(dim, dim * 4), nn.GELU(), nn.Identity(), nn.Linear(dim * 4, dim)
        )

    def forward(self, x: Tensor) -> Tensor:
        return self.net(x)


class Transformer(nn.Module):
    def __init__(self, dim: int, heads: int, dim_head: int, rotary: Rotary):
        super().__init__()
        self.layers = nn.ModuleList(
            [nn.ModuleList([Attention(dim, heads, dim_head, rotary), FeedForward(dim)])]
        )

    def forward(self, x: Tensor) -> Tensor:
        for attn, ff in self.layers:
            x = attn(x) + x
            x = ff(x) + x
        return x


class BandSplit(nn.Module):
    def __init__(self, dim: int, widths: tuple[int, ...]):
        super().__init__()
        self.widths = widths
        self.to_features = nn.ModuleList([nn.Sequential(RMSNorm(w), nn.Linear(w, dim)) for w in widths])

    def forward(self, x: Tensor) -> Tensor:
        return torch.stack([f(p) for f, p in zip(self.to_features, x.split(self.widths, -1))], dim=-2)


class Head(nn.Module):
    """Mask estimator of one instrument."""

    def __init__(self, dim: int = 256, expansion: int = 2, bands: tuple[int, ...] = BANDS):
        super().__init__()
        hidden = dim * expansion
        self.to_freqs = nn.ModuleList(
            [
                nn.Sequential(
                    nn.Sequential(nn.Linear(dim, hidden), nn.Tanh(), nn.Linear(hidden, w * 2 * CHANNELS * 2)),
                    nn.GLU(dim=-1),
                )
                for w in bands
            ]
        )

    def forward(self, x: Tensor) -> Tensor:
        return torch.cat([net(band) for net, band in zip(self.to_freqs, x.unbind(-2))], dim=-1)


class Trunk(nn.Module):
    def __init__(self, dim: int = 256, depth: int = 12, heads: int = 8, dim_head: int = 64,
                 bands: tuple[int, ...] = BANDS):
        super().__init__()
        time_rot, freq_rot = Rotary(dim_head), Rotary(dim_head)
        self.band_split = BandSplit(dim, tuple(w * 2 * CHANNELS for w in bands))
        self.layers = nn.ModuleList(
            [
                nn.ModuleList(
                    [Transformer(dim, heads, dim_head, time_rot), Transformer(dim, heads, dim_head, freq_rot)]
                )
                for _ in range(depth)
            ]
        )
        self.final_norm = RMSNorm(dim)

    def forward(self, x: Tensor) -> Tensor:
        x = self.band_split(x)
        b, t, f, d = x.shape
        for time_block, freq_block in self.layers:
            x = time_block(x.transpose(1, 2).reshape(b * f, t, d)).view(b, f, t, d).transpose(1, 2)
            x = freq_block(x.reshape(b * t, f, d)).view(b, t, f, d)
        return self.final_norm(x)


def stft(audio: Tensor) -> Tensor:
    """(batch, 2, samples) -> complex (batch, time, freq * 2), left/right interleaved per bin."""
    b, c, n = audio.shape
    spec = torch.stft(audio.reshape(b * c, n), N_FFT, HOP, window=torch.hann_window(N_FFT, device=audio.device),
                      return_complex=True)
    f, t = spec.shape[-2:]
    return spec.view(b, c, f, t).permute(0, 3, 2, 1).reshape(b, t, f * c)


def istft(spec: Tensor, length: int) -> Tensor:
    b, t, fc = spec.shape
    spec = spec.view(b, t, fc // CHANNELS, CHANNELS).permute(0, 3, 2, 1).reshape(b * CHANNELS, fc // CHANNELS, t)
    spec = spec.clone()
    spec[:, 0] = 0  # the network was trained with DC removed
    audio = torch.istft(spec, N_FFT, HOP, window=torch.hann_window(N_FFT, device=spec.device), length=length)
    return audio.view(b, CHANNELS, length)


def features(trunk: Trunk, spec: Tensor, amp: torch.dtype | None) -> Tensor:
    x = torch.view_as_real(spec).flatten(-2)
    with torch.autocast(spec.device.type, dtype=amp or torch.float32, enabled=amp is not None):
        return trunk(x).float()


def render(head: Head, feats: Tensor, spec: Tensor, length: int) -> Tensor:
    """Apply one instrument head in float32 so 24-bit exports are not limited by half precision."""
    mask = torch.view_as_complex(head(feats).unflatten(-1, (-1, 2)).contiguous())
    return istft(spec * mask, length)
