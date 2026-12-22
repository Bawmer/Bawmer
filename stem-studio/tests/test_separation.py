import numpy as np
import pytest
import torch

from stemstudio import models, roformer, separate, stems

from .conftest import ConstantHead, NullTrunk

CPU = torch.device("cpu")


def collect(audio, quality, heads=None):
    result = {}

    def make():
        result.clear()
        return lambda name, block: result.setdefault(name, []).append(block.copy())

    separate.run(audio, NullTrunk(), heads or {"a": ConstantHead(1.0)}, make, CPU, separate.QUALITY[quality])
    return {k: np.concatenate(v, axis=1) for k, v in result.items()}


@pytest.mark.parametrize("quality", ["fast", "studio", "max"])
@pytest.mark.parametrize("seconds", [1.0, 19.99, 20.0, 47.123])
def test_overlap_add_is_transparent(quality, seconds):
    n = int(seconds * 44100)
    audio = np.random.default_rng(1).standard_normal((2, n)).astype(np.float32) * 0.1
    out = collect(audio, quality)["a"]
    assert out.shape == audio.shape
    # Only the DC bin is removed by design; white noise has next to none of it.
    assert np.sqrt(np.mean((out - audio) ** 2)) < 0.1 * 0.05


def test_channels_stay_in_place():
    audio = np.zeros((2, 44100), np.float32)
    audio[0] = np.sin(np.arange(44100) * 0.1)
    for quality in separate.QUALITY:
        out = collect(audio, quality)["a"]
        assert np.abs(out[1]).max() < 1e-4 and np.abs(out[0]).max() > 0.9


def test_silence_stays_silent():
    assert not collect(np.zeros((2, 50000), np.float32), "studio")["a"].any()


def test_out_of_memory_retries_with_shorter_chunks(monkeypatch):
    sizes = []
    real = separate._infer

    def limited(x, *args):
        sizes.append(x.shape[-1])
        if x.shape[-1] > 10 * 44100:
            raise torch.cuda.OutOfMemoryError("test")
        return real(x, *args)

    monkeypatch.setattr(separate, "_infer", limited)
    audio = np.random.default_rng(2).standard_normal((2, 30 * 44100)).astype(np.float32) * 0.1
    out = collect(audio, "studio")["a"]
    assert out.shape == audio.shape and sizes[0] == 20 * 44100 and sizes[-1] == 10 * 44100


def test_out_of_memory_gives_up_with_a_readable_message(monkeypatch):
    def full(*args):
        raise torch.cuda.OutOfMemoryError("test")

    monkeypatch.setattr(separate, "_infer", full)
    with pytest.raises(RuntimeError, match="enough free memory"):
        collect(np.ones((2, 44100), np.float32), "fast")


def test_network_shapes():
    trunk, head = roformer.Trunk(dim=32, depth=1, heads=2, dim_head=8), roformer.Head(dim=32)
    x = torch.randn(1, 2, 44100)
    spec = roformer.stft(x)
    y = roformer.render(head, roformer.features(trunk, spec, None), spec, x.shape[-1])
    assert y.shape == x.shape and torch.isfinite(y).all()


def test_checkpoint_is_split_and_reloaded():
    trunk, head = roformer.Trunk(), roformer.Head()
    state = {k: v.half() for k, v in trunk.state_dict().items()}
    state |= {f"mask_estimators.0.{k}": v.half() for k, v in head.state_dict().items()}
    file = models.model_dir() / "x.download"
    torch.save(state, file)
    assert models.missing(["kick"]) == ["kick"]
    models.install("kick", file)
    assert models.missing(["kick"]) == []
    loaded = models.load_head("kick").state_dict()
    assert all(torch.allclose(loaded[k], v, atol=1e-3) for k, v in head.state_dict().items())
    models.load_trunk()


def test_corrupt_download_is_rejected(monkeypatch):
    class Reply:
        headers = {"content-length": "3"}
        def __enter__(self): return self
        def __exit__(self, *a): pass
        def raise_for_status(self): pass
        def iter_content(self, n): yield b"bad"

    monkeypatch.setattr(models.requests, "get", lambda *a, **k: Reply())
    with pytest.raises(RuntimeError, match="Checksum"):
        models.ensure(["kick"])
    assert list(models.model_dir().iterdir()) == []


def test_catalogue():
    for name, ids in stems.PRESETS.items():
        assert stems.validate(ids), name
    assert len(stems.PRESETS["Full session (18)"]) == stems.MAX_STEMS
    for s in stems.STEMS.values():
        assert s.derived or s.id in models.MANIFEST["sha256"]
    assert {m for ms in stems.MEMBERS.values() for m in ms} <= set(stems.STEMS)
    assert stems.required_heads(["cymbals"]) == ["drums", "kick", "snare", "hh", "toms"]


@pytest.mark.parametrize("bad", [[], ["nope"], ["drums", "kick"], ["vocal", "lead-vocal"],
                                 [s for s in stems.STEMS][:19]])
def test_bad_selections(bad):
    with pytest.raises(ValueError):
        stems.validate(bad)


def _failing_server(monkeypatch, status, headers):
    calls = []

    def get(url, **kw):
        calls.append(url)
        reply = models.requests.Response()
        reply.status_code, reply.url = status, url
        reply.headers.update(headers)
        reply.close = lambda: None
        return reply

    monkeypatch.setattr(models.requests, "get", get)
    return calls


def test_rate_limit_is_retried(monkeypatch):
    calls = _failing_server(monkeypatch, 429, {"retry-after": "0"})
    messages = []
    with pytest.raises(RuntimeError, match="could not be downloaded"):
        models.ensure(["kick"], lambda f, m: messages.append(m))
    assert len(calls) == models.RETRIES + 1 and any("busy" in m for m in messages)


def test_permanent_download_error_is_not_retried(monkeypatch):
    calls = _failing_server(monkeypatch, 404, {})
    with pytest.raises(RuntimeError, match="could not be downloaded"):
        models.ensure(["kick"])
    assert len(calls) == 1
