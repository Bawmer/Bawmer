"""Core service: lease-aware Live access, plan gate, journal, measurements.

The MCP server (server.py) is a thin layer over this class, so it is testable
without an MCP client.
"""
from __future__ import annotations

import os
import time
from pathlib import Path
from typing import Any

from . import __version__
from .config import Config, ensure_dirs
from .jobs import JobQueue
from .journal import Journal
from .live_client import LiveClient, LiveError, NotConnected
from .measure import MeasurementStore, measure_file
from .measure.compare import compare as compare_metrics
from .plans import PlanStore, WriteGate

# MCP write tool -> Remote Script method
WRITE_TOOLS: dict[str, str] = {
    "create_track": "track.create",
    "create_clip": "clip.create",
    "create_scene": "scene.create",
    "write_notes": "clip.notes.write",
    "modify_notes": "clip.notes.modify",
    "duplicate_to_arrangement": "arrangement.duplicate",
    "set_mixer": "mixer.set",
    "set_device_param": "device.set_param",
    "bypass_device": "device.bypass",
    "load_device": "device.load",
    "load_sample": "sample.load",
    "set_clip_audio": "clip.audio.set",
    "write_clip_envelope": "clip.envelope.write",
    "set_locator": "locator.set",
    "set_song": "song.set",
    "rename_color": "object.rename_color",
    "delete_ai_object": "bl.delete",
    "lom_set": "lom.set",
    "lom_call": "lom.call",
}

# capabilities each tool needs (from the Remote Script probe)
TOOL_REQUIREMENTS: dict[str, list[str]] = {
    "get_clip_notes": ["clip.get_notes_extended"],
    "write_notes": ["clip.get_notes_extended", "clip.add_new_notes", "clip.remove_notes_extended"],
    "modify_notes": ["clip.get_notes_extended", "clip.add_new_notes", "clip.remove_notes_extended"],
    "duplicate_to_arrangement": ["track.duplicate_clip_to_arrangement"],
    "write_clip_envelope": ["clip.automation_envelope"],
    "set_locator": ["song.set_or_delete_cue"],
    "revert_last": ["song.undo"],
    "load_device": ["browser.load_item"],
}


def detect_client() -> str:
    if os.environ.get("BLP_CLIENT"):
        return os.environ["BLP_CLIENT"]
    if os.environ.get("CLAUDECODE") or os.environ.get("CLAUDE_CODE_ENTRYPOINT"):
        return "claude-code"
    if any(k.startswith("CODEX") for k in os.environ):
        return "codex"
    return "mcp-client"


class Producer:
    def __init__(self, cfg: Config, client_name: str | None = None, live: LiveClient | None = None):
        self.cfg = cfg
        ensure_dirs(cfg)
        self.client_name = client_name or detect_client()
        self.client_id = f"{self.client_name}-{os.getpid()}"
        self.live = live or LiveClient(cfg.host, cfg.port, client_id=self.client_id, client_name=self.client_name,
                                       timeout=cfg.request_timeout_s,
                                       hello_extra={"ai_color": cfg.ai_color, "lease_timeout_s": cfg.lease_timeout_s})
        self.journal = Journal(cfg.dir / "journal")
        self.plans = PlanStore(cfg.dir / "plans")
        self.gate = WriteGate(cfg.autonomy, cfg.plan_threshold, cfg.plan_guard_window_s)
        self.measurements = MeasurementStore(cfg.dir / "measurements")
        self.jobs = JobQueue()
        self._caps: dict[str, bool] = {}

    # ------------------------------------------------------------ connection
    def ensure_connected(self) -> dict:
        if not self.live.connected or self.live.handshake is None:
            hs = self.live.connect()
            self._caps = (hs.get("capabilities") or {}).get("caps", {})
            if hs.get("set_name"):
                self.journal.set_name = str(hs["set_name"])
        return self.live.handshake or {}

    def call(self, method: str, params: dict | None = None) -> Any:
        self.ensure_connected()
        return self.live.call(method, params or {})

    # ------------------------------------------------------------ reads
    def status(self) -> dict:
        out: dict[str, Any] = {"core_version": __version__, "client": self.client_name,
                               "autonomy": self.cfg.autonomy, "plan_threshold": self.cfg.plan_threshold}
        try:
            hs = self.ensure_connected()
            out.update({
                "connected": True, "live_version": hs.get("live_version"), "live_python": hs.get("python"),
                "script_version": hs.get("script_version"), "set_name": self.journal.set_name,
                "lease": self.live.call("lease.status"),
                "undo_grouping": self._caps.get("song.undo_grouping", False),
                "splice": (hs.get("capabilities") or {}).get("splice"),
            })
        except LiveError as e:
            out.update({"connected": False, "error": e.message})
        return out

    def capabilities(self) -> dict:
        self.ensure_connected()
        tools = {}
        for tool, reqs in TOOL_REQUIREMENTS.items():
            missing = [r for r in reqs if not self._caps.get(r, False)]
            tools[tool] = {"available": not missing, "missing": missing}
        return {"lom": self._caps, "tools": tools,
                "fallbacks": {
                    "undo_grouping": "each primitive is its own undo step" if not self._caps.get("song.undo_grouping") else None,
                    "arrangement_midi_clip": None if self._caps.get("track.create_midi_clip")
                    else "create in Session and duplicate_to_arrangement",
                    "insert_device": None if self._caps.get("track.insert_device") else "browser.load_item",
                }}

    # ------------------------------------------------------------ writes
    def write(self, tool: str, args: dict, *, from_plan: bool = False) -> dict:
        method = WRITE_TOOLS[tool]
        clean = {k: v for k, v in args.items() if v is not None}
        if not from_plan:
            refusal = self.gate.check()
            if refusal:
                return {"ok": False, "needs_plan": True, "error": refusal}
        try:
            result = self.call(method, clean)
        except LiveError as e:
            self.journal.append(tool, clean, ok=False, error=e.message, client=self.client_name)
            out = {"ok": False, **e.to_dict()}
            if e.code == -32001:
                out["hint"] = "Another agent holds the write lease. You have read-only access until it is released."
            return out
        if not from_plan:
            self.gate.record()
        self.journal.append(tool, clean, result, undo_steps=1, client=self.client_name)
        return {"ok": True, **(result or {})}

    def read(self, method: str, params: dict | None = None) -> dict:
        try:
            return self.call(method, {k: v for k, v in (params or {}).items() if v is not None})
        except LiveError as e:
            return {"ok": False, **e.to_dict()}

    # ------------------------------------------------------------ plans
    def propose_plan(self, title: str, steps: list[dict], meta: dict | None = None) -> dict:
        bad = [s.get("tool") for s in steps if s.get("tool") not in WRITE_TOOLS]
        if bad:
            return {"ok": False, "error": f"unknown write tools in plan: {bad}", "allowed": sorted(WRITE_TOOLS)}
        plan = self.plans.create(title, steps, meta)
        return {"ok": True, **plan.summary()}

    def apply_plan(self, plan_id: str, user_saved: bool = False, stop_on_error: bool = True) -> dict:
        plan = self.plans.get(plan_id)
        if plan is None:
            return {"ok": False, "error": f"unknown plan {plan_id}"}
        if plan.status == "applied":
            return {"ok": False, "error": "plan already applied"}
        if len(plan.steps) > 1 and not user_saved:
            return {"ok": False, "needs_save": True,
                    "error": "Live's API cannot save. Ask the user to press Ctrl+S (Cmd+S on macOS), "
                             "then call apply_plan again with user_saved=true."}
        results, done = [], 0
        for i, step in enumerate(plan.steps):
            r = self.write(step.tool, step.args, from_plan=True)
            results.append({"n": i + 1, "tool": step.tool, "ok": r.get("ok", False),
                            "diff": r.get("diff"), "error": r.get("error")})
            if r.get("ok"):
                done += 1
            elif stop_on_error:
                break
        plan.results = results
        plan.status = "applied" if done == len(plan.steps) else ("partial" if done else "failed")
        self.plans.save(plan)
        self.gate.reset()
        return {"ok": plan.status == "applied", "plan_id": plan.id, "status": plan.status,
                "applied": done, "total": len(plan.steps), "undo_count": done, "results": results,
                "revert": f"revert_last(n={done})" if done else None}

    # ------------------------------------------------------------ undo
    def revert_last(self, n: int = 1) -> dict:
        steps = self.journal.recent_undo_steps(n)
        if steps <= 0:
            return {"ok": False, "error": "no journaled AI actions to revert in this session's journal"}
        try:
            r = self.call("song.undo", {"n": steps})
        except LiveError as e:
            return {"ok": False, **e.to_dict()}
        self.journal.append("revert_last", {"n": n}, {"diff": f"undo x{r.get('undone')}"}, client=self.client_name)
        return {"ok": True, "actions": n, "undo_steps": r.get("undone")}

    # ------------------------------------------------------------ measurement
    def measure_path(self, path: str, preroll_s: float = 0.0, label: str | None = None) -> dict:
        p = Path(path).expanduser()
        if not p.exists():
            return {"ok": False, "error": f"file not found: {p}"}
        m = measure_file(p, preroll_s)
        mid = self.measurements.save(m, {"label": label, "path": str(p), "preroll_s": preroll_s})
        return {"ok": True, "measurement_id": mid, "metrics": m}

    def compare(self, before_id: str, after_id: str, profile: str | None = None) -> dict:
        b = self.measurements.get(before_id)["metrics"]
        a = self.measurements.get(after_id)["metrics"]
        out = compare_metrics(b, a, profile or self.cfg.target_profile, self.cfg.guard)
        out.update({"before_id": before_id, "after_id": after_id})
        return out


def now() -> float:
    return time.time()
