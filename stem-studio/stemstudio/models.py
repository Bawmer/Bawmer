"""Download, verify and cache checkpoints.

Each upstream file holds trunk + one head. They are split on disk so the trunk is
stored once and a head is ~25 MB instead of ~78 MB.
"""
from __future__ import annotations

import hashlib
import json
import os
import threading
import time
from pathlib import Path
from typing import Callable

import requests
import torch

from .roformer import Head, Trunk

ASSETS = Path(__file__).parent / "assets"
MANIFEST = json.loads((ASSETS / "mega53.json").read_text())
_PREFIX = "mask_estimators.0."
_lock = threading.Lock()
RETRIES = 6


def data_dir() -> Path:
    base = os.environ.get("STEMSTUDIO_HOME")
    if base:
        return Path(base)
    if os.name == "nt":
        return Path(os.environ.get("LOCALAPPDATA", Path.home())) / "StemStudio"
    return Path.home() / ".stemstudio"


def model_dir() -> Path:
    d = data_dir() / "models" / MANIFEST["revision"][:12]
    d.mkdir(parents=True, exist_ok=True)
    return d


def head_path(stem: str) -> Path:
    return model_dir() / f"{stem}.pt"


def missing(stems) -> list[str]:
    need = [s for s in stems if not head_path(s).exists()]
    if not (model_dir() / "trunk.pt").exists() and not need and stems:
        need = [stems[0]]
    return need


def _download(url: str, dest: Path, sha256: str, tick: Callable[[int, int], None], cancelled) -> None:
    digest = hashlib.sha256()
    try:
        with requests.get(url, stream=True, timeout=(15, 60)) as r:
            r.raise_for_status()
            total, done = int(r.headers.get("content-length", 0)), 0
            with open(dest, "wb") as f:
                for block in r.iter_content(1 << 20):
                    cancelled()
                    f.write(block)
                    digest.update(block)
                    done += len(block)
                    tick(done, total)
        if digest.hexdigest() != sha256:
            raise RuntimeError(f"Checksum mismatch for {url}. Nothing was installed; try again.")
    except BaseException:
        dest.unlink(missing_ok=True)
        raise


def _wait_time(error: requests.RequestException, attempt: int) -> float | None:
    """Seconds until a retry makes sense, or None when the error is permanent."""
    reply = getattr(error, "response", None)
    if reply is not None and reply.status_code != 429 and reply.status_code < 500:
        return None
    asked = reply.headers.get("retry-after", "") if reply is not None else ""
    return min(float(asked), 300) if asked.isdigit() else 5 * 2**attempt


def _download_patiently(url, dest, sha256, tick, cancelled, waiting: Callable[[], None]) -> None:
    """Ride out rate limits and dropped connections: a first run fetches up to 20 files."""
    for attempt in range(RETRIES + 1):
        try:
            return _download(url, dest, sha256, tick, cancelled)
        except requests.RequestException as e:
            wait = _wait_time(e, attempt)
            if wait is None or attempt == RETRIES:
                raise RuntimeError("The models could not be downloaded from huggingface.co. Check the internet "
                                   f"connection and try again; finished downloads are kept. ({e})") from e
        waiting()
        end = time.monotonic() + wait
        while time.monotonic() < end:
            cancelled()
            time.sleep(min(0.25, max(0.0, end - time.monotonic())))


def _save(obj, path: Path) -> None:
    tmp = path.with_name(f"{path.stem}-{os.getpid()}.tmp")
    torch.save(obj, tmp)
    os.replace(tmp, path)


def install(stem: str, ckpt: Path) -> None:
    state = torch.load(ckpt, map_location="cpu", weights_only=True)
    state = state.get("state_dict", state)
    trunk = model_dir() / "trunk.pt"
    if not trunk.exists():
        _save({k: v.clone() for k, v in state.items() if not k.startswith(_PREFIX)}, trunk)
    _save({k[len(_PREFIX):]: v.clone() for k, v in state.items() if k.startswith(_PREFIX)}, head_path(stem))


def ensure(stems, progress: Callable[[float, str], None] = lambda f, m: None, cancelled=lambda: None) -> None:
    with _lock:
        for left in model_dir().glob("*.download"):  # from a process that was killed long ago
            if time.time() - left.stat().st_mtime > 86400:
                left.unlink(missing_ok=True)
        todo = missing(stems)
        for i, stem in enumerate(todo):
            url = (f"https://huggingface.co/{MANIFEST['repo']}/resolve/{MANIFEST['revision']}"
                   f"/v1/bs_mega_53stem_{stem}_mvsep.ckpt")
            tmp = model_dir() / f"{stem}-{os.getpid()}.download"  # the app and the plugin's engine may both download
            message = f"Downloading model {i + 1} of {len(todo)}"
            _download_patiently(
                url, tmp, MANIFEST["sha256"][stem],
                lambda d, t: progress((i + (d / t if t else 0)) / len(todo), message), cancelled,
                lambda: progress(i / len(todo), "Model server is busy, retrying shortly"))
            try:
                install(stem, tmp)
            finally:
                tmp.unlink(missing_ok=True)


def _load(module: torch.nn.Module, path: Path) -> torch.nn.Module:
    state = torch.load(path, map_location="cpu", weights_only=True)
    module.load_state_dict({k: v.float() for k, v in state.items()})
    return module.eval().requires_grad_(False)


def load_trunk() -> Trunk:
    return _load(Trunk(), model_dir() / "trunk.pt")


def load_head(stem: str) -> Head:
    return _load(Head(), head_path(stem))
