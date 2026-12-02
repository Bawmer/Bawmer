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
from . import chains, passes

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
        self.reports = passes.ReportStore(self)
        self._caps: dict[str, bool] = {}
        self._capture = None
        self._busy: str | None = None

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
        if self._busy and not from_plan:
            return {"ok": False, "busy": True,
                    "error": f"{self._busy} is running; writes would corrupt its measurements. "
                             "Wait for the job (job_status) to finish."}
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
        if plan.meta.get("kind") == "measured":
            return self._apply_measured(plan)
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

    # ------------------------------------------------------------ measured work (M2)
    def capture_engine(self):
        if self._capture is None:
            from .capture import CaptureEngine
            self._capture = CaptureEngine(self)
        return self._capture

    def _job(self, kind: str, fn) -> dict:
        if self._busy:
            return {"ok": False, "busy": True, "error": f"{self._busy} is already running"}
        self.ensure_connected()

        def run(progress):
            self._busy = kind
            try:
                return fn(progress)
            finally:
                self._busy = None

        job = self.jobs.submit(kind, run)
        return {"ok": True, "job_id": job.id, "kind": kind,
                "next": "Poll job_status(job_id); captures run in real time while Live plays the window."}

    def capture(self, window: Any = "loop", preroll_bars: float | None = None) -> dict:
        pr = self.cfg.preroll_bars if preroll_bars is None else preroll_bars
        return self._job("capture", lambda progress: self.capture_engine().capture(window, pr, progress))

    def measure(self, capture_id: str | None = None, path: str | None = None, preroll_s: float = 0.0) -> dict:
        if capture_id:
            meta = self.cfg.dir / "captures" / f"{capture_id}.json"
            if not meta.exists():
                return {"ok": False, "error": f"unknown capture {capture_id}"}
            import json as _json
            m = _json.loads(meta.read_text(encoding="utf-8"))
            doc = self.measurements.get(m["measurement_id"])
            return {"ok": True, "measurement_id": m["measurement_id"], "capture_id": capture_id,
                    "window": m["window"], "metrics": doc["metrics"], "track_peaks_db": m.get("track_peaks_db")}
        if path:
            return self.measure_path(path, preroll_s)
        return {"ok": False, "error": "capture_id or path required"}

    def _measured_plan_or_run(self, title: str, moves: list[dict], baseline: dict, window, profile: str,
                              extra: dict, after_move=None, progress=None) -> dict:
        if not moves:
            return {"ok": True, "title": title, "changes": [], "message": "nothing to change", **extra}
        if self.cfg.autonomy == "auto" and len(moves) <= self.cfg.plan_threshold:
            res = passes.run_moves(self, moves, window, profile, progress or (lambda f, m="": None),
                                   before=baseline, after_move=after_move)
            return {"ok": True, "title": title, "auto_applied": True, **res, **extra}
        plan = self.plans.create(title, [{"tool": "move", "args": m, "description": f"{m['label']}: {m.get('why', '')}"}
                                         for m in moves],
                                 meta={"kind": "measured", "window": window, "profile": profile,
                                       "baseline_id": baseline["measurement_id"],
                                       "limiter_followup": after_move is not None})
        out = plan.summary()
        out["next"] = (f"Show the user these measured changes. After approval and Ctrl/Cmd+S, call "
                       f"apply_plan(plan_id='{plan.id}', user_saved=true): each change is captured, compared "
                       f"and auto-reverted if a guarded metric gets worse.")
        return {"ok": True, **out, "baseline_measurement_id": baseline["measurement_id"],
                "baseline": _brief(baseline["metrics"]), **extra}

    def mix_pass(self, goal: str = "balance", window: Any = "loop", profile: str | None = None) -> dict:
        profile = profile or self.cfg.target_profile

        def run(progress):
            base = self.capture_engine().capture(window, self.cfg.preroll_bars,
                                                 lambda f, m="": progress(0.8 * f, f"baseline: {m}"))
            tracks = self.call("song.overview", {"depth": 1})["tracks"]
            moves, hints = chains.plan_mix(base["metrics"], base["track_peaks_db"], tracks, goal=goal)
            return self._measured_plan_or_run(f"Mix pass ({goal})", moves, base, window, profile,
                                              {"hints": hints, "track_peaks_db": base["track_peaks_db"]},
                                              progress=progress)
        return self._job("mix_pass", run)

    def master_pass(self, target_profile: str | None = None, chain_pref: str = "auto", window: Any = "loop",
                    options: list[str] | None = None) -> dict:
        profile = target_profile or self.cfg.target_profile

        def run(progress):
            base = self.capture_engine().capture(window, self.cfg.preroll_bars,
                                                 lambda f, m="": progress(0.8 * f, f"baseline: {m}"))
            moves, ctx = passes.master_moves(self, base["metrics"], profile, chain_pref, options or [])
            return self._measured_plan_or_run(f"Master pass → {profile}", moves, base, window, profile,
                                              {"chain_context": ctx}, after_move=passes.limiter_followup(profile),
                                              progress=progress)
        return self._job("master_pass", run)

    def _apply_measured(self, plan) -> dict:
        moves = [s.args for s in plan.steps]
        window, profile = plan.meta.get("window", "loop"), plan.meta.get("profile", self.cfg.target_profile)
        follow = passes.limiter_followup(profile) if plan.meta.get("limiter_followup") else None

        def run(progress):
            res = passes.run_moves(self, moves, window, profile, progress, after_move=follow)
            plan.results = res["moves"]
            plan.status = "applied" if res["applied"] == len(moves) else ("partial" if res["applied"] else "failed")
            self.plans.save(plan)
            return res
        return self._job("apply_plan", run)

    def measured_change(self, changes: list[dict], label: str, window: Any = "loop",
                        profile: str | None = None, override_guard: bool = False) -> dict:
        """One logical change from tool-style steps, measured before/after with the auto-guard."""
        ops = []
        for c in changes:
            tool = c.get("tool")
            if tool not in WRITE_TOOLS or tool in ("lom_set", "lom_call", "delete_ai_object"):
                return {"ok": False, "error": f"{tool!r} can't be used in a measured change"}
            ops.append({"method": WRITE_TOOLS[tool], "params": {k: v for k, v in (c.get("args") or {}).items()
                                                               if v is not None}})
        move = {"label": label, "why": "requested change", "ops": ops, "kind": "custom"}
        prof = profile or self.cfg.target_profile
        return self._job("measured_change", lambda progress: passes.run_moves(
            self, [move], window, prof, progress, override_guard=override_guard))

    def mix_report(self) -> dict:
        text, path = self.reports.markdown()
        return {"ok": True, "path": path, "markdown": text}

    # ------------------------------------------------------------ undo
    def revert_last(self, n: int = 1) -> dict:
        if self._busy:
            return {"ok": False, "busy": True, "error": f"{self._busy} is running"}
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


def _brief(m: dict) -> dict:
    return {k: m.get(k) for k in ("integrated_lufs", "true_peak_dbtp", "lra_lu", "plr_db", "bands_pct")} | {
        "correlation": (m.get("stereo") or {}).get("correlation")}


def now() -> float:
    return time.time()
