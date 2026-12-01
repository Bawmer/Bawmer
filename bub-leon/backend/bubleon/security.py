"""Security and permission manager.

* Local services bind to 127.0.0.1 unless the user explicitly changes it.
* A random bearer token protects the HTTP API and the HTTP MCP endpoint.
* Filesystem access is restricted to folders the user granted (sample roots, workspace, reference
  folder). Every path coming from an AI client is resolved and checked against that allowlist.
* Destructive operations need `confirm=true`; every mutating call is written to a transaction log.
* Nothing here talks to the network: samples and project audio never leave the machine.
"""
from __future__ import annotations

import json
import os
import secrets
import stat
import threading
import time
from pathlib import Path


class PermissionDenied(Exception):
    pass


class ConfirmationRequired(Exception):
    pass


def default_home() -> Path:
    env = os.environ.get("BUBLEON_HOME")
    if env:
        return Path(env).expanduser()
    if os.name == "nt":
        return Path(os.environ.get("APPDATA", Path.home())) / "BubLeon"
    return Path.home() / ".bubleon"


class Config:
    """Persistent settings in <home>/config.json (no secrets besides the local API token file)."""

    DEFAULTS = {
        "host": "127.0.0.1",
        "port": 47800,
        "workspace": None,               # default: <home>/Projects
        "sample_roots": [],
        "allowed_read_roots": [],        # e.g. reference tracks / mixdown folder
        "midi_in_port": "BUB LEON Bridge Out",     # Cubase -> backend (loopMIDI)
        "midi_out_port": "BUB LEON Bridge In",     # backend -> Cubase
        "plugin_udp_port": 47811,
        "plugin_cmd_port": 47812,
        "ui_automation_enabled": False,
        "dry_run_default": False,
        "cubase_exe": None,
    }

    def __init__(self, home: Path | None = None):
        self.home = Path(home or default_home())
        self.home.mkdir(parents=True, exist_ok=True)
        self.path = self.home / "config.json"
        self._lock = threading.RLock()
        self.data = dict(self.DEFAULTS)
        if self.path.exists():
            try:
                self.data.update(json.loads(self.path.read_text(encoding="utf-8")))
            except (OSError, json.JSONDecodeError):
                backup = self.path.with_suffix(".corrupt.json")
                self.path.replace(backup)
        if not self.data.get("workspace"):
            self.data["workspace"] = str(self.home / "Projects")
        Path(self.data["workspace"]).mkdir(parents=True, exist_ok=True)
        self.save()

    def get(self, key: str):
        return self.data.get(key, self.DEFAULTS.get(key))

    def set(self, key: str, value) -> None:
        if key not in self.DEFAULTS:
            raise KeyError(f"unknown setting {key!r}")
        with self._lock:
            self.data[key] = value
            self.save()

    def save(self) -> None:
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(json.dumps(self.data, indent=2), encoding="utf-8")
        tmp.replace(self.path)

    @property
    def workspace(self) -> Path:
        return Path(self.data["workspace"])


def load_or_create_token(home: Path) -> str:
    """Local API token, created with owner-only permissions. Env BUBLEON_TOKEN overrides."""
    env = os.environ.get("BUBLEON_TOKEN")
    if env:
        return env
    path = home / "api_token"
    if path.exists():
        return path.read_text(encoding="utf-8").strip()
    token = secrets.token_urlsafe(32)
    fd = os.open(str(path), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(token)
    try:
        os.chmod(path, stat.S_IRUSR | stat.S_IWUSR)
    except OSError:
        pass  # Windows: file lives in the user's private %APPDATA% profile
    return token


class PathGuard:
    """Resolves and checks every path against the user's granted folders."""

    def __init__(self, config: Config):
        self.config = config

    def _roots(self, write: bool) -> list[Path]:
        roots = [self.config.workspace]
        if not write:
            roots += [Path(p) for p in self.config.get("sample_roots") or []]
            roots += [Path(p) for p in self.config.get("allowed_read_roots") or []]
        return [r.expanduser().resolve() for r in roots]

    def check(self, path: str | Path, write: bool = False) -> Path:
        p = Path(path).expanduser()
        if not p.is_absolute():
            p = self.config.workspace / p
        resolved = p.resolve()
        for root in self._roots(write):
            if resolved == root or resolved.is_relative_to(root):
                return resolved
        kind = "write to" if write else "read"
        raise PermissionDenied(
            f"not allowed to {kind} {resolved}. Grant the folder in Settings → Permissions "
            f"(sample library or reference folders) first.")

    def grant(self, folder: str | Path, kind: str) -> Path:
        """Called only from the local UI / CLI (a user action), never from AI tool calls."""
        p = Path(folder).expanduser().resolve()
        if not p.is_dir():
            raise NotADirectoryError(str(p))
        key = {"samples": "sample_roots", "read": "allowed_read_roots"}[kind]
        roots = list(self.config.get(key) or [])
        if str(p) not in roots:
            roots.append(str(p))
            self.config.set(key, roots)
        return p


class TransactionLog:
    """Append-only JSONL log of every mutating operation (plus a crash-recovery 'pending' marker)."""

    def __init__(self, home: Path):
        self.path = home / "logs" / "transactions.jsonl"
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self._lock = threading.Lock()

    def write(self, **entry) -> dict:
        entry = {"ts": time.time(), **entry}
        line = json.dumps(entry, default=str)
        with self._lock, self.path.open("a", encoding="utf-8") as f:
            f.write(line + "\n")
        return entry

    def tail(self, n: int = 100) -> list[dict]:
        if not self.path.exists():
            return []
        lines = self.path.read_text(encoding="utf-8").splitlines()[-n:]
        out = []
        for ln in lines:
            try:
                out.append(json.loads(ln))
            except json.JSONDecodeError:
                continue
        return out

    def unfinished(self) -> list[dict]:
        """Operations that started but never finished (process crashed) — shown in Diagnostics."""
        started: dict[str, dict] = {}
        for e in self.tail(2000):
            op = e.get("op_id")
            if not op:
                continue
            if e.get("phase") == "start":
                started[op] = e
            elif e.get("phase") in ("done", "error", "cancelled"):
                started.pop(op, None)
        return list(started.values())


def require_confirmation(confirm: bool, what: str) -> None:
    if not confirm:
        raise ConfirmationRequired(f"{what} is destructive. Repeat the call with confirm=true after the user "
                                   f"has approved it.")
