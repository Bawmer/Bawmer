"""Append-only operation journal: ~/.bubleon/journal/<set-name>/<date>.jsonl"""
from __future__ import annotations

import json
import re
import threading
import time
from datetime import datetime, timezone
from pathlib import Path


def _slug(name: str) -> str:
    s = re.sub(r"[^\w\-. ]+", "_", name or "untitled-set").strip() or "untitled-set"
    return s[:80]


class Journal:
    def __init__(self, root: Path, set_name: str = "untitled-set"):
        self.root = root
        self.set_name = set_name
        self._lock = threading.Lock()

    def path(self) -> Path:
        day = datetime.now().strftime("%Y-%m-%d")
        return self.root / _slug(self.set_name) / f"{day}.jsonl"

    def append(self, tool: str, args: dict, result: dict | None = None, *, ok: bool = True,
               undo_steps: int = 0, measurement_ids: list[str] | None = None, client: str | None = None,
               error: str | None = None) -> dict:
        entry = {
            "ts": datetime.now(timezone.utc).isoformat(timespec="milliseconds"),
            "tool": tool,
            "args": args,
            "ok": ok,
            "undo_steps": undo_steps,
            "diff": (result or {}).get("diff") if isinstance(result, dict) else None,
            "undo_grouped": (result or {}).get("undo_grouped") if isinstance(result, dict) else None,
            "measurement_ids": measurement_ids or [],
            "client": client,
        }
        if error:
            entry["error"] = error
        p = self.path()
        with self._lock:
            p.parent.mkdir(parents=True, exist_ok=True)
            with open(p, "a", encoding="utf-8") as f:
                f.write(json.dumps(entry, ensure_ascii=False, default=str) + "\n")
        return entry

    def tail(self, n: int = 20) -> list[dict]:
        p = self.path()
        if not p.exists():
            return []
        lines = p.read_text(encoding="utf-8").splitlines()[-n:]
        return [json.loads(x) for x in lines if x.strip()]

    PASSIVE = ("capture", "auto_guard_revert")

    def recent_undo_steps(self, n_actions: int) -> int:
        """Undo steps covering the last ``n_actions`` AI actions, including the undo history that
        captures (fallback method) and auto-guard reverts added after them."""
        steps = 0
        skip = 0  # actions already undone by an earlier revert_last
        for e in reversed(self.tail(1000)):
            if n_actions <= 0:
                break
            if not e.get("ok"):
                continue
            if e.get("tool") == "revert_last":
                skip += int((e.get("args") or {}).get("n", 0))
                continue
            if e.get("tool") in self.PASSIVE:
                if not skip:
                    steps += int(e.get("undo_steps") or 0)
                continue
            if e.get("undo_steps"):
                if skip:
                    skip -= 1
                    continue
                steps += int(e["undo_steps"])
                n_actions -= 1
        return steps


def now() -> float:
    return time.monotonic()
