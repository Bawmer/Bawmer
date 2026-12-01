"""BubLeonService: one in-process owner of project state, sample library, host adapter and jobs.

Both MCP transports and the desktop API call into the same instance, so Codex, Claude Code and the
UI always see the same project.
"""
from __future__ import annotations

import json
import logging
import threading
import time
import traceback
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

import numpy as np

from .audio import analysis as A
from .audio.io import read_audio, write_wav
from .audio.preview import render_preview
from .engine.arrangement import build_arrangement, compute_activity, extend_section
from .engine.genres import PROFILES, find_profile, generic_profile
from .engine.midifile import CC, read_song
from .engine.prompt_parser import ProductionRequest, parse_command, parse_production_request
from .host import capabilities as caps
from .host import instruments
from .host.bridge import MidiRemoteBridge, RtMidiTransport
from .host.cubase import CubaseAdapter, OperationResult
from .host.plugin_link import PluginLink
from .producer import IMPORT_STEPS, STEPS, Cancelled, Plan, build_project, compose, plan_from_request, \
    report_markdown, verify_project
from .project import DEFAULT_MIX, ROLE_COLORS, Project, ProjectStore, TrackState, slugify
from .samples.library import SampleLibrary
from .samples.render import PITCH_CATEGORY, load_oneshot, render_drum_stems
from .security import (Config, ConfirmationRequired, PathGuard, PermissionDenied, TransactionLog,
                       load_or_create_token, require_confirmation)

log = logging.getLogger("bubleon")
VERSION = "1.0.0"


class ToolError(Exception):
    """Expected, user-facing failure (bad input, missing project...)."""


@dataclass
class Job:
    id: str
    kind: str
    status: str = "running"            # running | done | error | cancelled
    step: int = 0
    step_name: str = ""
    detail: str = ""
    total_steps: int = 1
    result: Any = None
    error: str | None = None
    started: float = field(default_factory=time.time)
    finished: float | None = None
    cancel_flag: threading.Event = field(default_factory=threading.Event)

    def to_dict(self) -> dict:
        return {"id": self.id, "kind": self.kind, "status": self.status, "step": self.step,
                "step_name": self.step_name, "detail": self.detail, "total_steps": self.total_steps,
                "progress": round(min(1.0, self.step / max(1, self.total_steps)), 3), "error": self.error,
                "result": self.result if self.status == "done" else None,
                "elapsed_s": round((self.finished or time.time()) - self.started, 2)}


class BubLeonService:
    def __init__(self, home: Path | None = None, enable_bridge: bool = True, enable_plugin_link: bool = True):
        self.config = Config(home)
        self.home = self.config.home
        self.token = load_or_create_token(self.home)
        self.guard = PathGuard(self.config)
        self.txlog = TransactionLog(self.home)
        self.store = ProjectStore(self.config.workspace)
        self.library = SampleLibrary(self.home / "samples.sqlite")
        self.jobs: dict[str, Job] = {}
        self.listeners: list[Callable[[dict], None]] = []
        self.last_report: A.MixReport | None = None
        self.clients: dict[str, dict] = {}          # MCP client sessions seen (name -> last seen)
        self._installed: dict | None = None
        self._lock = threading.RLock()
        bridge = None
        self.bridge_error: str | None = None
        if enable_bridge:
            try:
                # RtMidiTransport(in_name, out_name): backend reads midi_in_port, writes midi_out_port
                bridge = MidiRemoteBridge(RtMidiTransport(self.config.get("midi_in_port"),
                                                          self.config.get("midi_out_port")))
                bridge.on_event = lambda m: self.emit({"type": "host", "msg": m})
                bridge.start()
            except Exception as e:  # noqa: BLE001 - backend must run without Cubase
                self.bridge_error = str(e)
                bridge = None
        plugin = None
        if enable_plugin_link:
            try:
                plugin = PluginLink(self.token, int(self.config.get("plugin_udp_port")))
                plugin.start()
            except OSError as e:
                self.bridge_error = (self.bridge_error or "") + f" | plugin link: {e}"
                plugin = None
        self.host = CubaseAdapter(bridge, plugin)
        self._recover()

    # ------------------------------------------------------------------ infra
    def emit(self, event: dict) -> None:
        for fn in list(self.listeners):
            try:
                fn(event)
            except Exception:  # noqa: BLE001
                pass

    def _recover(self) -> None:
        unfinished = self.txlog.unfinished()
        if unfinished:
            log.warning("%d operation(s) did not finish before the last shutdown", len(unfinished))
        projects = self.store.list_projects()
        if projects:
            try:
                self.store.load(projects[0]["folder"])
            except (OSError, KeyError, ValueError, json.JSONDecodeError):
                log.exception("could not reopen last project")

    def run_logged(self, op: str, args: dict, fn: Callable[[], Any], mutating: bool) -> Any:
        op_id = uuid.uuid4().hex[:10]
        if mutating:
            self.txlog.write(op_id=op_id, op=op, phase="start", args=args)
        try:
            out = fn()
        except Exception as e:
            if mutating:
                self.txlog.write(op_id=op_id, op=op, phase="error", error=str(e))
            raise
        if mutating:
            status = out.get("status") if isinstance(out, dict) else None
            self.txlog.write(op_id=op_id, op=op, phase="done", status=status)
        return out

    def start_job(self, kind: str, fn: Callable[[Job], Any], total_steps: int = 1) -> Job:
        job = Job(uuid.uuid4().hex[:10], kind, total_steps=total_steps)
        self.jobs[job.id] = job

        def runner() -> None:
            try:
                job.result = fn(job)
                job.status = "cancelled" if job.cancel_flag.is_set() else "done"
            except Cancelled:
                job.status = "cancelled"
            except Exception as e:  # noqa: BLE001
                job.status, job.error = "error", f"{type(e).__name__}: {e}"
                log.error("job %s failed: %s", kind, traceback.format_exc())
            job.finished = time.time()
            self.emit({"type": "job", "job": job.to_dict()})

        threading.Thread(target=runner, name=f"job-{kind}", daemon=True).start()
        return job

    def job_progress(self, job: Job, step: int, name: str, detail: str = "") -> None:
        if job.cancel_flag.is_set():
            raise Cancelled()
        job.step, job.step_name, job.detail = step + 1, name, detail
        self.emit({"type": "job", "job": job.to_dict()})

    def _project(self) -> Project:
        if not self.store.current:
            raise ToolError("No project loaded. Create one with create_project / generate_full_song first.")
        return self.store.current

    def installed_instruments(self) -> dict:
        if self._installed is None:
            self._installed = instruments.discover()
        return self._installed

    # ------------------------------------------------------------------ status
    def host_capabilities(self) -> dict:
        st = self.host.status()
        online = st["midi_remote"].get("online", False)
        plugin = st["plugin"]["online"]
        verified = set(st["midi_remote"].get("verified", []))
        rows = []
        for c in caps.MATRIX:
            available = c.status in (caps.OFFLINE, caps.INDIRECT) or (
                ("midi_remote" not in c.requires or online) and ("plugin" not in c.requires or plugin)
                and c.status != caps.UNSUPPORTED)
            kind = {"set_track_volume": "volume", "set_track_pan": "pan", "mute_track": "mute",
                    "solo_track": "solo"}.get(c.operation)
            rows.append({**caps.asdict(c), "available_now": available,
                         "verified_on_host": bool(kind and kind in verified)})
        return {"version": VERSION, "cubase_target": "Cubase 16 (Windows 10/11 x64)",
                "midi_remote_online": online, "plugin_online": plugin, "bridge_error": self.bridge_error,
                "script_version": st["midi_remote"].get("script_version"), "capabilities": rows,
                "legend": {k: v for k, v in [(caps.NATIVE, "documented MIDI Remote API, value read-back"),
                                             (caps.INDIRECT, "via imported MIDI/WAV file"),
                                             (caps.PLUGIN, "BUB LEON Link VST3 plugin"),
                                             (caps.OFFLINE, "local backend"),
                                             (caps.EXPERIMENTAL, "documented mechanism, unconfirmed on Cubase 16"),
                                             (caps.UNSUPPORTED, "no documented interface; not implemented")]}}

    def status(self) -> dict:
        p = self.store.current
        return {"version": VERSION, "project": p.summary() if p else None,
                "project_folder": str(self.store.folder) if self.store.folder else None,
                "host": self.host.status(), "bridge_error": self.bridge_error,
                "clients": self.clients, "library": self.library.stats(),
                "jobs": [j.to_dict() for j in list(self.jobs.values())[-10:]],
                "unfinished_operations": self.txlog.unfinished()}

    def get_project_state(self, include_notes: bool = False) -> dict:
        p = self._project()
        out = {"project": p.summary(), "folder": str(self.store.folder), "host": self.host.status(),
               "arrangement_activity": p.arrangement.activity if include_notes else None}
        if include_notes:
            out["tracks"] = {r: [[n.pitch, n.start, n.length, n.velocity] for n in s.track.notes[:2000]]
                             for r, s in p.tracks.items()}
        return out

    # ------------------------------------------------------------------ production
    def create_project(self, prompt: str = "", overrides: dict | None = None, render_preview_audio: bool = False,
                       job: Job | None = None) -> dict:
        req = parse_production_request(prompt or "")
        plan = plan_from_request(req, overrides)

        def prog(i: int, name: str, detail: str = "") -> None:
            if job:
                self.job_progress(job, i, name, detail)

        prog(0, STEPS[0], f"genre={plan.spec.genre} bpm={plan.spec.bpm:g} key={plan.spec.key}")
        prog(1, STEPS[1], "MIDI Remote " + ("online" if self.host.connected else "offline"))
        prog(2, STEPS[2], f"{plan.spec.minutes:g} min")
        prog(3, STEPS[3], f"roles: {', '.join(plan.spec.roles)}")
        project = build_project(plan, progress=lambda i, n, d: prog(i, n, d),
                                cancelled=(job.cancel_flag.is_set if job else None),
                                installed=self.installed_instruments())
        folder = self.store.new_folder(project.spec.name)
        self.store.attach(project, folder)
        prog(5, STEPS[5], "personal library" if plan.spec.use_sample_library else "skipped (not requested)")
        sample_info = self._assign_samples(project, render=True) if plan.spec.use_sample_library else {}
        prog(12, STEPS[12])
        checks = verify_project(project)
        host_checks = self._host_track_check(project)
        prog(13, STEPS[13])
        files = self.store.export_midi()
        preview = None
        if render_preview_audio:
            prog(14, STEPS[14], "built-in sketch synth")
            preview = self._render_preview(project)
        prog(15, STEPS[15])
        extra = list(IMPORT_STEPS)
        if host_checks:
            extra.insert(0, host_checks["message"])
        rep_md = report_markdown(project, checks, {"midi": files["full"], **({"preview": preview} if preview else {})},
                                 self.host.status(), extra)
        rep_path = folder / "reports" / f"production_v{project.version:04d}.md"
        rep_path.write_text(rep_md, encoding="utf-8")
        self.store.commit("initial generation")
        self.emit({"type": "project", "project": project.summary()})
        return {"status": "indirect", "message": "Project generated. Import the MIDI file into Cubase to create the "
                "editable tracks (no documented API creates tracks directly).",
                "project": project.summary(), "folder": str(folder), "midi": files, "preview": preview,
                "samples": sample_info, "verification": checks, "host_verification": host_checks,
                "report": str(rep_path), "next_steps": IMPORT_STEPS}

    def generate_full_song(self, prompt: str, overrides: dict | None = None, render_preview_audio: bool = True,
                           background: bool = True) -> dict:
        if not background:
            return self.create_project(prompt, overrides, render_preview_audio)
        job = self.start_job("generate_full_song", lambda j: self.create_project(prompt, overrides,
                                                                                  render_preview_audio, j),
                             total_steps=len(STEPS))
        return {"status": "started", "job": job.to_dict()}

    def _host_track_check(self, project: Project) -> dict | None:
        if not self.host.connected:
            return {"status": "not_connected", "message": "Cubase not connected: track presence will be verified "
                    "after import (ask 'verify project')."}
        return self.verify_in_cubase()

    def verify_in_cubase(self) -> dict:
        p = self._project()
        if not self.host.connected:
            return {"status": "not_connected", "message": "Cubase MIDI Remote bridge offline."}
        found, missing = [], []
        for ts in p.tracks.values():
            (found if self.host.bridge.channel_index(ts.track.name) is not None else missing).append(ts.track.name)
        status = "verified" if not missing else "mismatch"
        return {"status": status, "found_in_cubase": found, "missing_in_cubase": missing,
                "message": f"{len(found)}/{len(p.tracks)} BUB LEON tracks present in the Cubase mixer."}

    def _render_preview(self, project: Project) -> str:
        bpb = project.arrangement.beats_per_bar
        drum_samples = {}
        for pitch, cat in PITCH_CATEGORY.items():
            rec = project.samples.get(cat)
            if rec and rec.get("path"):
                try:
                    drum_samples[pitch] = load_oneshot(rec["path"], 44100)
                except Exception:  # noqa: BLE001
                    continue
        audio = render_preview({r: s.track.notes for r, s in project.tracks.items() if not s.muted},
                               project.spec.bpm, project.arrangement.total_bars * bpb, drum_samples)
        out = self.store.folder / "reports" / f"preview_v{project.version:04d}.wav"
        k = 2
        while out.exists():
            out = out.with_name(f"preview_v{project.version:04d}_{k}.wav")
            k += 1
        write_wav(out, audio, 44100, subtype="PCM_16")
        return str(out)

    def _assign_samples(self, project: Project, render: bool, replace: dict | None = None) -> dict:
        needed = {PITCH_CATEGORY[n.pitch] for r in ("drums", "percussion") if r in project.tracks
                  for n in project.tracks[r].track.notes if n.pitch in PITCH_CATEGORY}
        picked = {}
        for cat in sorted(needed):
            if replace and cat in replace:
                rec = replace[cat]
            elif cat in project.samples:
                rec = project.samples[cat]
            else:
                rec = self.library.pick(cat, genre=project.spec.genre, seed=project.spec.seed)
            if rec:
                picked[cat] = {k: rec.get(k) for k in ("id", "path", "name", "pack", "category")}
        project.samples = picked
        result = {"assigned": {k: v["name"] for k, v in picked.items()},
                  "missing_categories": sorted(needed - set(picked))}
        if render and picked:
            notes = {r: project.tracks[r].track.notes for r in ("drums", "percussion") if r in project.tracks}
            stems = render_drum_stems(notes, {k: v["path"] for k, v in picked.items()}, project.spec.bpm,
                                      project.arrangement.total_bars * project.arrangement.beats_per_bar,
                                      self.store.folder / "stems", f"v{project.version:04d}")
            for cat, info in stems.items():
                project.samples[cat]["stem"] = info["path"]
            result["stems"] = stems
        return result

    def plan_only(self, prompt: str, overrides: dict | None = None) -> dict:
        plan = plan_from_request(parse_production_request(prompt or ""), overrides)
        s = plan.spec
        bpb = int(s.time_signature[0] * 4 / s.time_signature[1])
        from .engine.arrangement import bars_for_duration
        arr = build_arrangement(plan.profile, bars_for_duration(s.minutes, s.bpm, bpb), s.roles, s.seed,
                                plan.structure, bpb)
        return {"status": "dry_run", "spec": s.__dict__, "sections": [
            {"name": x.name, "start_bar": x.start_bar + 1, "bars": x.bars} for x in arr.sections],
            "instruments": {r: instruments.recommend(r, self.installed_instruments()) for r in s.roles}}

    # ------------------------------------------------------------------ editing
    def regenerate_part(self, role: str, adjust: dict | None = None, set_params: dict | None = None,
                        new_seed: bool = False) -> dict:
        p = self._project()
        if role not in p.spec.roles:
            raise ToolError(f"Role '{role}' is not in this project. Roles: {', '.join(p.spec.roles)}")
        params = dict(p.spec.params.get(role, {}))
        from .engine.midi_gen import DEFAULT_PARAMS
        for k, v in (adjust or {}).items():
            if k not in DEFAULT_PARAMS:
                raise ToolError(f"unknown parameter {k}; valid: {', '.join(DEFAULT_PARAMS)}")
            params[k] = round(max(-2.0 if k == "octave" else 0.0,
                                  min(2.0 if k == "octave" else 1.0, params.get(k, DEFAULT_PARAMS[k]) + v)), 3)
        for k, v in (set_params or {}).items():
            if k not in DEFAULT_PARAMS:
                raise ToolError(f"unknown parameter {k}")
            params[k] = v
        p.spec.params[role] = params
        if new_seed:
            p.spec.role_seeds[role] = p.spec.role_seeds.get(role, 0) + 1009
        before = len(p.tracks[role].track.notes) if role in p.tracks else 0
        _, tracks = compose(p.spec, None, None, only={role}, existing={r: s.track for r, s in p.tracks.items()},
                            arrangement=p.arrangement)
        p.tracks[role].track = tracks[role]
        v = self.store.commit(f"regenerate {role} {params}")
        files = self.store.export_midi()
        return {"status": "indirect", "message": f"{p.tracks[role].track.name} regenerated (v{v}). Re-import the "
                "track MIDI file in Cubase (replace the old part) — Cubase offers no API to replace events.",
                "role": role, "params": params, "notes_before": before, "notes_after": len(tracks[role].notes),
                "track_midi": files["tracks"].get(role), "full_midi": files["full"], "version": v}

    def edit_arrangement(self, action: str, section: str, occurrence: int = 1, bars: int = 8) -> dict:
        p = self._project()
        if action != "extend":
            raise ToolError("supported actions: extend (use negative bars to shorten)")
        occ = occurrence
        cands = [i for i, s in enumerate(p.arrangement.sections) if s.kind == section]
        if not cands:
            raise ToolError(f"No '{section}' section in this arrangement.")
        idx = cands[-1] if occ == -1 else (cands[occ - 1] if 0 < occ <= len(cands) else None)
        if idx is None:
            raise ToolError(f"Only {len(cands)} '{section}' section(s) exist.")
        sec = p.arrangement.sections[idx]
        old = sec.bars
        extend_section(p.arrangement, idx, int(bars), p.spec.seed)
        _, tracks = compose(p.spec, None, None, arrangement=p.arrangement)
        for r, t in tracks.items():
            if r in p.tracks:
                p.tracks[r].track = t
        if p.samples:
            self._assign_samples(p, render=True)
        v = self.store.commit(f"{sec.name}: {old} -> {sec.bars} bars")
        files = self.store.export_midi()
        return {"status": "indirect", "message": f"{sec.name} now {sec.bars} bars (was {old}); song is "
                f"{p.arrangement.total_bars} bars. Re-import the MIDI file to update Cubase.",
                "sections": p.summary()["sections"], "full_midi": files["full"], "version": v}

    def create_arrangement(self, structure: list[dict], regenerate: bool = True) -> dict:
        p = self._project()
        struct = [(s["kind"], int(s["bars"])) for s in structure]
        prof = find_profile(p.spec.genre) or generic_profile(p.spec.genre, int(p.spec.bpm))
        total = sum(b for _, b in struct)
        p.arrangement = build_arrangement(prof, total, p.spec.roles, p.spec.seed, struct, p.arrangement.beats_per_bar)
        if regenerate:
            _, tracks = compose(p.spec, None, None, arrangement=p.arrangement)
            for r, t in tracks.items():
                if r in p.tracks:
                    p.tracks[r].track = t
        v = self.store.commit("new arrangement")
        files = self.store.export_midi()
        return {"status": "indirect", "sections": p.summary()["sections"], "full_midi": files["full"], "version": v}

    def create_track(self, role: str, name: str | None = None) -> dict:
        p = self._project()
        from .engine.midi_gen import ROLE_ORDER
        if role not in ROLE_ORDER:
            raise ToolError(f"role must be one of {', '.join(ROLE_ORDER)}")
        if role not in p.spec.roles:
            p.spec.roles.append(role)
            p.arrangement.roles.append(role)
            compute_activity(p.arrangement, p.spec.seed)
        _, tracks = compose(p.spec, None, None, only={role}, existing={r: s.track for r, s in p.tracks.items()},
                            arrangement=p.arrangement)
        tr = tracks[role]
        if name:
            tr.name = name
        vol, pan = DEFAULT_MIX.get(role, (-15.0, 0))
        p.tracks[role] = TrackState(role, tr, ROLE_COLORS.get(role, "#888"),
                                    instruments.recommend(role, self.installed_instruments()),
                                    {"volume_db": vol, "pan": pan})
        v = self.store.commit(f"add track {role}")
        files = self.store.export_midi()
        return {"status": "indirect", "message": f"Track '{tr.name}' generated ({len(tr.notes)} notes). Import "
                "its MIDI file into Cubase to create the track.", "track_midi": files["tracks"].get(role),
                "instrument": p.tracks[role].instrument, "version": v}

    def create_marker(self, name: str, bar: int) -> dict:
        p = self._project()
        if not 1 <= bar <= p.arrangement.total_bars + 1:
            raise ToolError(f"bar must be within 1..{p.arrangement.total_bars + 1}")
        p.markers.append({"bar": int(bar), "name": name[:64]})
        v = self.store.commit(f"marker {name} @ {bar}")
        files = self.store.export_midi()
        return {"status": "indirect", "message": "Marker added to the MIDI export (imported with 'Import Markers').",
                "full_midi": files["full"], "version": v}

    def create_automation(self, role: str, controller: int, points: list[dict]) -> dict:
        p = self._project()
        if role not in p.tracks:
            raise ToolError(f"no track for role {role}")
        if not 0 <= controller <= 127:
            raise ToolError("controller must be 0..127")
        bpb = p.arrangement.beats_per_bar
        evs = []
        for pt in points:
            bar, val = float(pt["bar"]), int(pt["value"])
            if not 0 <= val <= 127:
                raise ToolError("values must be 0..127")
            evs.append(CC(controller, round((bar - 1) * bpb, 4), val))
        p.tracks[role].track.ccs += evs
        p.tracks[role].track.ccs.sort(key=lambda c: c.time)
        v = self.store.commit(f"automation CC{controller} on {role}")
        files = self.store.export_midi()
        return {"status": "indirect", "events_added": len(evs), "track_midi": files["tracks"].get(role), "version": v}

    def set_tempo(self, bpm: float) -> dict:
        p = self._project()
        if not 40 <= bpm <= 250:
            raise ToolError("bpm must be 40..250")
        old = p.spec.bpm
        p.spec.bpm = float(bpm)
        v = self.store.commit(f"tempo {old} -> {bpm}")
        files = self.store.export_midi()
        return {"status": "indirect", "message": "Tempo written to the MIDI file's tempo track. MIDI Remote cannot "
                "set Cubase's tempo; import the tempo track or type the tempo in the transport bar.",
                "full_midi": files["full"], "version": v}

    def set_time_signature(self, numerator: int, denominator: int) -> dict:
        p = self._project()
        if denominator not in (2, 4, 8, 16) or not 1 <= numerator <= 15:
            raise ToolError("invalid time signature")
        p.spec.time_signature = (numerator, denominator)
        bpb = int(numerator * 4 / denominator) or 1
        prof = find_profile(p.spec.genre) or generic_profile(p.spec.genre, int(p.spec.bpm))
        struct = [(s.kind, s.bars) for s in p.arrangement.sections]
        p.arrangement = build_arrangement(prof, sum(b for _, b in struct), p.spec.roles, p.spec.seed, struct, bpb)
        _, tracks = compose(p.spec, None, None, arrangement=p.arrangement)
        for r, t in tracks.items():
            if r in p.tracks:
                p.tracks[r].track = t
        v = self.store.commit(f"time signature {numerator}/{denominator}")
        files = self.store.export_midi()
        return {"status": "indirect", "full_midi": files["full"], "version": v}

    def import_midi(self, path: str) -> dict:
        p = self._project()
        src = self.guard.check(path)
        song = read_song(src.read_bytes())
        added = []
        for i, tr in enumerate(song.tracks):
            role = f"imported_{slugify(tr.name or str(i)).lower()}"
            p.tracks[role] = TrackState(role, tr, "#9AA0A6", {}, {"volume_db": -15.0, "pan": 0})
            added.append({"role": role, "name": tr.name, "notes": len(tr.notes)})
        v = self.store.commit(f"import MIDI {src.name}")
        return {"status": "verified", "message": f"{len(added)} track(s) imported into the BUB LEON project model.",
                "tracks": added, "source_tempo": song.bpm, "version": v}

    def import_audio(self, path: str, category: str | None = None) -> dict:
        p = self._project()
        src = self.guard.check(path)
        data, sr = read_audio(src, max_seconds=600)
        dest = self.store.folder / "stems" / f"import_{src.stem}.wav"
        k = 2
        while dest.exists():
            dest = dest.with_name(f"import_{src.stem}_{k}.wav")
            k += 1
        write_wav(dest, data, sr)           # converted copy; the original is untouched
        p.notes.append(f"imported audio {src.name} -> {dest.name}")
        self.store.commit(f"import audio {src.name}")
        return {"status": "indirect", "message": "Audio copied into the project's Stems folder. Drag it into Cubase "
                "(MIDI Remote cannot import audio).", "file": str(dest), "duration_s": round(len(data) / sr, 2),
                "category": category}

    def replace_sample(self, category: str, descriptors: list[str] | None = None, sample_id: int | None = None) -> dict:
        p = self._project()
        current = p.samples.get(category)
        if sample_id is not None:
            rec = self.library.get(sample_id)
            if not rec:
                raise ToolError(f"sample {sample_id} not found")
        else:
            rec = self.library.pick(category, genre=p.spec.genre, descriptors=descriptors or [],
                                    exclude_ids=[current["id"]] if current else [], seed=p.spec.seed + 1)
        if not rec:
            raise ToolError(f"No '{category}' samples in the library. Scan a sample folder first.")
        info = self._assign_samples(p, render=True, replace={category: rec})
        v = self.store.commit(f"replace {category}: {current and current.get('name')} -> {rec['name']}")
        return {"status": "indirect", "message": f"{category} replaced with {rec['name']} ({rec['pack']}). New stem "
                "rendered; drag it into Cubase in place of the old one.", "previous": current and current.get("name"),
                "new": {k: rec.get(k) for k in ("id", "name", "pack", "low_ratio", "centroid", "decay", "transient")},
                "stems": info.get("stems"), "version": v}

    def undo(self, scope: str = "project", confirm: bool = False) -> dict:
        if scope == "project":
            prev = self.store.undo()
            files = self.store.export_midi()
            return {"status": "verified", "message": f"Project restored (now v{prev.version}).",
                    "project": prev.summary(), "full_midi": files["full"]}
        if scope == "cubase":
            require_confirmation(confirm, "Undo in Cubase")
            return self.host.command("undo_operation", "Edit", "Undo").to_dict()
        raise ToolError("scope must be 'project' or 'cubase'")

    def save_project(self, save_in_cubase: bool = False, confirm: bool = False) -> dict:
        p = self._project()
        v = self.store.commit("save")
        files = self.store.export_midi()
        out = {"status": "verified", "message": f"BUB LEON project saved as v{v}.", "folder": str(self.store.folder),
               "full_midi": files["full"]}
        if save_in_cubase:
            require_confirmation(confirm, "Saving the Cubase project in place")
            out["cubase"] = self.host.command("save_project", "File", "Save").to_dict()
        del p
        return out

    # ------------------------------------------------------------------ mixer
    def get_mixer_state(self) -> dict:
        r = self.host.get_mixer_state().to_dict()
        p = self.store.current
        if p and r["status"] == "verified":
            intents = {s.track.name.lower(): s.mix for s in p.tracks.values()}
            for ch in r["confirmed"]["channels"]:
                intent = intents.get(ch["name"].lower())
                if intent:
                    ch["intended_volume_db"] = intent.get("volume_db")
                    if ch["volume_db"] is not None and intent.get("volume_db") is not None:
                        ch["discrepancy_db"] = round(ch["volume_db"] - intent["volume_db"], 2)
        return r

    def apply_initial_mix(self, dry_run: bool = False) -> dict:
        p = self._project()
        results = []
        for ts in p.tracks.values():
            r = self.host.set_track_volume(ts.track.name, db=ts.mix.get("volume_db"), dry_run=dry_run)
            results.append(r.to_dict())
            if ts.mix.get("pan"):
                results.append(self.host.set_track_pan(ts.track.name, ts.mix["pan"], dry_run=dry_run).to_dict())
        ok = sum(r["status"] in ("verified", "dry_run") for r in results)
        return {"status": "verified" if ok == len(results) else "partial", "applied": ok, "total": len(results),
                "results": results}

    def set_track_volume(self, track: str, db: float | None = None, delta_db: float | None = None,
                         dry_run: bool = False) -> dict:
        r = self.host.set_track_volume(track, db, delta_db, dry_run).to_dict()
        self._update_intent(track, "volume_db", r)
        return r

    def _update_intent(self, track: str, key: str, r: dict) -> None:
        p = self.store.current
        if not p or r["status"] != "verified":
            return
        for ts in p.tracks.values():
            if ts.track.name.lower() == (r["confirmed"] or {}).get("track", "").lower():
                ts.mix[key] = r["confirmed"].get("db" if key == "volume_db" else "pan")

    def set_track_pan(self, track: str, pan: float, dry_run: bool = False) -> dict:
        r = self.host.set_track_pan(track, pan, dry_run).to_dict()
        self._update_intent(track, "pan", r)
        return r

    def switch_tracks(self, kind: str, tracks: list[str], state: bool, dry_run: bool = False) -> dict:
        p = self.store.current
        names: list[str] = []
        for t in tracks:   # role words ("atmospheric", "drums") expand to project tracks
            from .engine.prompt_parser import _ROLE_WORDS
            role = _ROLE_WORDS.get(t.lower().rstrip("s")) or _ROLE_WORDS.get(t.lower())
            if p and role and role in p.tracks and self.host.bridge and \
                    self.host.bridge.channel_index(t) is None:
                names.append(p.tracks[role].track.name)
            else:
                names.append(t)
        op = "mute_track" if kind == "mute" else "solo_track"
        results = [self.host.set_switch(op, kind, n, state, dry_run).to_dict() for n in names]
        st = "verified" if all(r["status"] in ("verified", "dry_run") for r in results) else (
            results[0]["status"] if len(results) == 1 else "partial")
        return {"status": st, "results": results}

    # ------------------------------------------------------------------ transport
    def _section_index(self, section: str, occurrence: int) -> tuple[int, int]:
        p = self._project()
        cands = [i for i, s in enumerate(p.arrangement.sections) if s.kind == section]
        if not cands:
            raise ToolError(f"No '{section}' section in the current arrangement.")
        i = cands[-1] if occurrence == -1 else cands[min(len(cands), max(1, occurrence)) - 1]
        return i, p.arrangement.sections[i].start_bar + 1

    def _marker_steps(self, bar: int) -> int:
        """How many 'Locate Next Marker' presses lead from project start to the marker at `bar` (1-based)."""
        p = self._project()
        bars = {s.start_bar + 1 for s in p.arrangement.sections} | {int(m["bar"]) for m in p.markers}
        return len({b for b in bars if 1 < b <= bar})

    def _seek_bar(self, bar: int) -> dict:
        if bar == 1:
            return self.host.command("seek_to_section", "Transport", "To Project Start").to_dict()
        return self.host.seek_to_marker(self._marker_steps(bar), bar).to_dict()

    def transport_play(self, section: str | None = None, occurrence: int = 1, from_bar: int | None = None) -> dict:
        pre = None
        if section:
            _, bar = self._section_index(section, occurrence)
            pre = self._seek_bar(bar)
        elif from_bar is not None:
            if from_bar != 1:
                return self.host.unsupported("seek_to_bar", "Use a section name instead.").to_dict()
            pre = self._seek_bar(1)
        if pre and pre["status"] in ("not_connected", "error", "mismatch"):
            return {**pre, "message": pre["message"] + " Playback not started."}
        r = self.host.transport_play().to_dict()
        if pre:
            r["seek"] = pre
        return r

    def transport_stop(self) -> dict:
        return self.host.transport_stop().to_dict()

    def transport_seek(self, section: str | None = None, occurrence: int = 1, bar: int | None = None,
                       position: str | None = None) -> dict:
        if position in ("start", "end"):
            return self.host.command("seek_to_section", "Transport",
                                     "To Project Start" if position == "start" else "To Project End").to_dict()
        if section:
            _, b = self._section_index(section, occurrence)
            return self._seek_bar(b)
        if bar is not None:
            p = self.store.current
            marker_bars = ({s.start_bar + 1 for s in p.arrangement.sections} | {int(m["bar"]) for m in p.markers}
                           if p else set())
            if bar == 1 or bar in marker_bars:
                return self._seek_bar(bar)
            return self.host.unsupported("seek_to_bar", f"Bar {bar} is not a marker position "
                                         f"(markers: {sorted(marker_bars)}).").to_dict()
        raise ToolError("give section, bar or position")

    def set_locators(self, start_bar: int, end_bar: int, cycle: bool = True) -> dict:
        p = self._project()
        starts = {s.start_bar + 1: i for i, s in enumerate(p.arrangement.sections)}
        starts.update({int(m["bar"]): -1 for m in p.markers})
        if start_bar not in starts or end_bar not in starts:
            return self.host.unsupported(
                "seek_to_bar", f"Locators can only be placed on section boundaries via markers; bars {start_bar}–"
                f"{end_bar} are not both section starts (starts: {sorted(starts)}).").to_dict()
        steps = []
        for bar, cmd in ((start_bar, "Set Left Locator"), (end_bar, "Set Right Locator")):
            seek = self.transport_seek(bar=bar)
            steps.append(seek)
            if seek["status"] in ("not_connected", "error", "unsupported", "mismatch"):
                return {"status": seek["status"], "message": seek["message"], "steps": steps}
            steps.append(self.host.command("set_locators", "Transport", cmd).to_dict())
        if cycle:
            steps.append(self.host.set_cycle(True).to_dict())
        status = "verified" if steps[-1]["status"] == "verified" and all(
            s["status"] in ("verified", "unverified") for s in steps) else "unverified"
        return {"status": status, "message": f"Locators set to bars {start_bar}–{end_bar} via markers (key commands "
                "give no locator feedback; cycle state is read back).", "steps": steps}

    # ------------------------------------------------------------------ analysis
    def _reference_for(self, genre: str | None) -> dict | None:
        prof = find_profile(genre or "") or (PROFILES.get(genre) if genre else None)
        if not prof:
            return None
        names = [b[0] for b in A.BANDS]
        return {"name": f"{prof.name} profile", "band_balance_pct": dict(zip(names, prof.mix.band_balance)),
                "lufs_integrated": prof.mix.lufs_integrated, "note": prof.mix.note, "is_track": False}

    def analyze_mix(self, path: str, genre: str | None = None, reference_path: str | None = None) -> dict:
        src = self.guard.check(path)
        data, sr = read_audio(src, max_seconds=1200)
        rep = A.analyze(data, sr, src.name)
        ref = None
        if reference_path:
            rsrc = self.guard.check(reference_path)
            rdata, rsr = read_audio(rsrc, max_seconds=1200)
            ref = A.reference_from_report(A.analyze(rdata, rsr, rsrc.name), rsrc.name)
        else:
            g = genre or (self.store.current.spec.genre if self.store.current else None)
            ref = self._reference_for(g)
        roles = {s.track.name: r for r, s in self.store.current.tracks.items()} if self.store.current else {}
        A.evaluate(rep, ref, roles)
        self.last_report = rep
        d = rep.to_dict()
        if self.store.folder:
            out = self.store.folder / "reports" / f"mix_{time.strftime('%Y%m%d_%H%M%S')}.json"
            out.write_text(json.dumps(d, indent=1), encoding="utf-8")
            md = out.with_suffix(".md")
            md.write_text(mix_report_markdown(rep), encoding="utf-8")
            d["report_files"] = [str(out), str(md)]
        return {"status": "verified", "message": rep.assessment, "report": d}

    def apply_mix_corrections(self, recommendation_ids: list[str], confirm: bool = False,
                              dry_run: bool = False) -> dict:
        if not self.last_report:
            raise ToolError("No mix report yet. Run analyze_mix first.")
        if not dry_run:
            require_confirmation(confirm, "Applying mix corrections to the Cubase project")
        recs = {r.id: r for r in self.last_report.recommendations}
        unknown = [i for i in recommendation_ids if i not in recs]
        if unknown:
            raise ToolError(f"unknown recommendation id(s): {unknown}; available: {list(recs)}")
        results = []
        for rid in recommendation_ids:
            rec = recs[rid]
            if not rec.operations:
                results.append({"recommendation": rid, "status": "unsupported",
                                "message": f"Advisory only (no automatable host action): {rec.action}"})
                continue
            for opd in rec.operations:
                if opd["tool"] == "set_track_volume":
                    r = self.set_track_volume(dry_run=dry_run, **opd["args"])
                    results.append({"recommendation": rid, **r})
        return {"status": "verified" if results and all(r["status"] in ("verified", "dry_run") for r in results)
                else "partial", "results": results,
                "next": "Capture/bounce again and run analyze_mix to confirm the effect."}

    def export_mixdown(self, seconds: float | None = None, section: str | None = None, analyse: bool = True,
                       job: Job | None = None) -> dict:
        p = self.store.current
        if not (self.host.plugin and self.host.plugin.primary()) or not self.host.connected:
            dest = (self.store.folder / "captures") if self.store.folder else self.config.workspace
            return {"status": "not_connected",
                    "message": "Automatic capture needs both the BUB LEON Link plugin on the Stereo Out and the MIDI "
                    f"Remote bridge. Alternative: File > Export > Audio Mixdown into '{dest}', then call "
                    "analyze_mix with that file.", "export_folder": str(dest),
                    "plugin_online": bool(self.host.plugin and self.host.plugin.primary()),
                    "midi_remote_online": self.host.connected}
        if seconds is None:
            if not p:
                raise ToolError("give seconds or load a project")
            seconds = p.arrangement.total_bars * p.arrangement.beats_per_bar * 60 / p.spec.bpm + 2
        seconds = float(min(seconds, 1200))
        name = f"{slugify(p.spec.name) if p else 'mix'}_{time.strftime('%Y%m%d_%H%M%S')}"

        def start() -> OperationResult:
            if section:
                self.transport_seek(section=section)
            else:
                self.host.command("seek_to_section", "Transport", "To Project Start")
            return self.host.transport_play()

        r = self.host.capture_master(seconds, name, start, self.host.transport_stop,
                                     cancel=(job.cancel_flag.is_set if job else None)).to_dict()
        if r["status"] == "verified" and analyse:
            self.config.data.setdefault("allowed_read_roots", [])
            cap_dir = str(Path(r["confirmed"]["file"]).parent)
            if cap_dir not in self.config.get("allowed_read_roots"):
                self.config.set("allowed_read_roots", self.config.get("allowed_read_roots") + [cap_dir])
            r["analysis"] = self.analyze_mix(r["confirmed"]["file"])
        return r

    # ------------------------------------------------------------------ samples
    def scan_sample_library(self, folder: str, background: bool = False) -> dict:
        root = self.guard.check(folder)
        if str(root) not in [str(Path(x).resolve()) for x in self.config.get("sample_roots")]:
            raise PermissionDenied(f"{root} is not a granted sample folder. Add it in Settings → Sample library.")

        def work(job: Job | None) -> dict:
            def prog(i: int, n: int, name: str) -> None:
                if job:
                    job.total_steps = max(1, n)
                    if job.cancel_flag.is_set():
                        raise Cancelled()
                    job.step, job.step_name, job.detail = i, "Analysing samples", name
                    if i % 10 == 0:
                        self.emit({"type": "job", "job": job.to_dict()})
            return self.library.scan(root, progress=prog, cancel=(job.cancel_flag.is_set if job else None))

        if background:
            job = self.start_job("scan_sample_library", work)
            return {"status": "started", "job": job.to_dict()}
        return {"status": "verified", **work(None)}

    def analyze_sample(self, sample_id: int | None = None, path: str | None = None) -> dict:
        from .samples.classify import classify
        from .samples.features import compute_features
        if sample_id is not None:
            rec = self.library.get(sample_id)
            if not rec:
                raise ToolError(f"sample {sample_id} not found")
            path = rec["path"]
        if not path:
            raise ToolError("give sample_id or path")
        src = self.guard.check(path)
        data, sr = read_audio(src, max_seconds=60)
        f = compute_features(data, sr)
        cat, conf, how = classify(src, f)
        return {"status": "verified", "path": str(src), "features": f.to_dict(), "category": cat,
                "confidence": conf, "classified_by": how,
                "similar": self.library.similar(sample_id, 5) if sample_id is not None else []}

    # ------------------------------------------------------------------ natural language
    def command(self, text: str, dry_run: bool = False) -> dict:
        """Deterministic local interpreter used by the desktop command box."""
        cmd = parse_command(text)
        if cmd is None:
            req = parse_production_request(text)
            if req.genre or req.bpm:
                return {"status": "plan", "interpreted_as": "generate_full_song", "request": req.to_dict(),
                        "message": f"Production request: {req.genre or 'custom'} "
                                   f"{req.bpm or ''} {req.key or ''}".strip()}
            return {"status": "unrecognised", "message": "Command not understood by the built-in interpreter. "
                    "Open-ended requests work best from Codex or Claude Code connected via MCP.",
                    "examples": ["lower the kick by 2 dB", "make the bassline more aggressive",
                                 "extend the second drop by 16 bars", "play the second drop", "loop bars 33 to 49"]}
        if dry_run:
            return {"status": "dry_run", "tool": cmd.tool, "args": cmd.args, "summary": cmd.summary}
        from .tools import call_tool
        result = call_tool(self, cmd.tool, cmd.args)
        return {"status": result.get("status"), "tool": cmd.tool, "args": cmd.args, "summary": cmd.summary,
                "result": result}


def mix_report_markdown(rep: A.MixReport) -> str:
    def f(v: float | None, unit: str = "") -> str:
        return "n/a" if v is None or (isinstance(v, float) and (np.isinf(v) or np.isnan(v))) else f"{v:.2f}{unit}"

    lines = [f"# Mix analysis — {rep.file}", "", f"**Assessment:** {rep.assessment}", "",
             f"_{rep.standards}_", "", "## Loudness & peaks", "", "| Metric | Value |", "|---|---:|",
             f"| Integrated loudness | {f(rep.integrated_lufs, ' LUFS')} |",
             f"| Short-term max | {f(rep.short_term_max_lufs, ' LUFS')} |",
             f"| Momentary max | {f(rep.momentary_max_lufs, ' LUFS')} |",
             f"| Loudness range (LRA) | {f(rep.loudness_range_lu, ' LU')} |",
             f"| True peak | {f(rep.true_peak_dbtp, ' dBTP')} |", f"| Sample peak | {f(rep.sample_peak_dbfs, ' dBFS')} |",
             f"| RMS | {f(rep.rms_dbfs, ' dBFS')} |", f"| Crest factor | {f(rep.crest_factor_db, ' dB')} |",
             f"| PLR (true peak − integrated) | {f(rep.plr_db, ' dB')} |",
             f"| Dynamic range (ST loudness P95−P10) | {f(rep.dynamic_range_db, ' dB')} |",
             f"| Clipping events | {rep.clip_events} ({rep.clipped_samples} samples) |", "",
             "## Frequency balance", "", "| Band | Share | Level |", "|---|---:|---:|"]
    for name, *_ in A.BANDS:
        lines.append(f"| {A.BAND_LABELS[name]} | {rep.band_energy_pct[name]:.1f}% | {rep.band_energy_db[name]:.1f} dB |")
    lines += ["", "## Stereo", "", f"- Correlation: {rep.correlation:.2f} (min {rep.correlation_min:.2f}, "
              f"{rep.negative_correlation_pct:.0f}% negative windows)",
              f"- Low-end (<150 Hz) correlation: {rep.low_end_correlation:.2f}",
              f"- Width (side/mid): {rep.stereo_width:.2f} · Mono fold-down loss: {rep.mono_loudness_drop_lu:.2f} LU",
              f"- Transient strength: {rep.transient_strength:.1f} dB", ""]
    if rep.reference_name:
        lines += [f"Compared with: **{rep.reference_name}** — {rep.reference_note}", ""]
    lines += ["## Findings", ""] + [f"- {x}" for x in rep.findings or ["No issues detected."]]
    lines += ["", "## Recommended actions", ""]
    for r in rep.recommendations:
        lines.append(f"- **[{r.id}] {r.issue}** ({r.severity}): {r.action} _{r.rationale}_")
    return "\n".join(lines) + "\n"


__all__ = ["BubLeonService", "ToolError", "ConfirmationRequired", "PermissionDenied", "ProductionRequest", "Plan"]
