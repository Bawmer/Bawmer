"""Production pipeline: request -> plan -> composition -> project -> files -> verification -> report."""
from __future__ import annotations

import random
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from .engine.arrangement import bars_for_duration, build_arrangement
from .engine.genres import GenreProfile, find_profile, generic_profile
from .engine.midi_gen import ROLE_ORDER, GenContext, generate_tracks
from .engine.prompt_parser import ProductionRequest
from .engine.theory import parse_key, parse_progression
from .host import instruments
from .project import DEFAULT_MIX, ROLE_COLORS, Project, ProjectSpec, TrackState, new_project_id

STEPS = [
    "Interpret request", "Discover Cubase capabilities", "Determine genre, tempo, key and length",
    "Build production plan", "Select native instruments", "Search personal sample library",
    "Compose harmony, bass and melodies", "Build drums and percussion", "Construct arrangement",
    "Create section markers", "Apply automation", "Set initial mix balance", "Verify project state",
    "Save editable project", "Render preview", "Write production report",
]

Progress = Callable[[int, str, str], None]   # (step index, step name, detail)


class Cancelled(Exception):
    pass


@dataclass
class Plan:
    spec: ProjectSpec
    profile: GenreProfile
    structure: list[tuple[str, int]] | None = None


def _resolve_profile(genre: str | None, bpm: float | None) -> GenreProfile:
    prof = find_profile(genre or "")
    if prof:
        return prof
    return generic_profile(genre or "custom", int(bpm) if bpm else None)


def plan_from_request(req: ProductionRequest, overrides: dict | None = None) -> Plan:
    o = overrides or {}
    prof = _resolve_profile(o.get("genre") or req.genre, o.get("bpm") or req.bpm)
    seed = int(o.get("seed") or req.seed or random.SystemRandom().randint(1, 2**31 - 1))
    rng = random.Random(seed)
    bpm = float(o.get("bpm") or req.bpm or prof.default_bpm)
    if not 40 <= bpm <= 250:
        raise ValueError("bpm must be between 40 and 250")
    key_text = o.get("key") or req.key
    if not key_text:
        tonic = prof.default_key.split()[0]
        moods = set(req.moods)
        mode = "major" if moods & {"uplifting", "happy"} else "minor" if moods & {"dark", "emotional", "melancholic"} \
            else prof.default_key.split()[1]
        key_text = f"{tonic} {mode}"
    key = parse_key(key_text)
    progressions = list(prof.progressions)
    progression = o.get("progression") or rng.choice(progressions)
    parse_progression(progression)  # validate early
    ts = tuple(o.get("time_signature") or req.time_signature or prof.time_signature)
    roles = list(o.get("roles") or prof.roles)
    mode = o.get("mode") or req.mode
    if mode == "fast":
        roles = [r for r in roles if r not in ("counter", "atmos", "stab")]
    elif "counter" not in roles and "lead" in roles:
        roles.append("counter")
    minutes = float(o.get("minutes") or req.minutes or prof.default_minutes)
    if not 0.5 <= minutes <= 20:
        raise ValueError("minutes must be between 0.5 and 20")
    params = dict(o.get("params") or {})
    if "aggressive" in req.moods or "powerful" in req.moods:
        params.setdefault("bass", {})["aggressiveness"] = 0.75
    if "minimal" in req.moods:
        params.setdefault("lead", {})["density"] = 0.3
    name = o.get("name") or f"{prof.name.title()} {int(bpm)} {key.name().title()}"
    spec = ProjectSpec(
        name=name, genre=req.genre or prof.name, bpm=bpm, key=key.name(), time_signature=ts, minutes=minutes,
        seed=seed, mode=mode, moods=req.moods, progression=progression,
        chord_bars=int(o.get("chord_bars") or (1 if prof.name in ("hip-hop", "pop", "house", "trap") else 2)),
        drum_style=o.get("drum_style") or prof.drum_style, bass_style=o.get("bass_style") or prof.bass_style,
        swing=float(o.get("swing", prof.swing)), lead_density=prof.lead_density, roles=roles, params=params,
        use_sample_library=bool(o.get("use_sample_library", req.use_sample_library)), prompt=req.text)
    return Plan(spec, prof, o.get("structure"))


def make_context(project_spec: ProjectSpec, arrangement, role_seed_offsets: dict[str, int] | None = None) -> GenContext:
    s = project_spec
    return GenContext(key=parse_key(s.key), bpm=s.bpm, arrangement=arrangement,
                      progression=parse_progression(s.progression), seed=s.seed, chord_bars=s.chord_bars,
                      swing=s.swing, drum_style=s.drum_style, bass_style=s.bass_style, lead_density=s.lead_density,
                      params=s.params, detailed=s.mode != "fast")


def compose(spec: ProjectSpec, structure: list[tuple[str, int]] | None, profile: GenreProfile,
            only: set[str] | None = None, existing: dict | None = None, arrangement=None):
    bpb = int(spec.time_signature[0] * 4 / spec.time_signature[1])
    if arrangement is None:
        total = bars_for_duration(spec.minutes, spec.bpm, bpb)
        arrangement = build_arrangement(profile, total, spec.roles, spec.seed, structure, bpb)
    # Per-role reseeding: a role with a seed offset is generated with its own context seed. Roles are
    # generated in dependency order (the counter-melody listens to the lead).
    merged = dict(existing or {})
    for role in ROLE_ORDER:
        if role not in spec.roles or (only is not None and role not in only):
            continue
        ctx = make_context(spec, arrangement)
        ctx.seed = spec.seed + spec.role_seeds.get(role, 0)
        merged = generate_tracks(ctx, only={role}, existing=merged)
    return arrangement, merged


def build_project(plan: Plan, progress: Progress | None = None, cancelled: Callable[[], bool] | None = None,
                  installed: dict | None = None) -> Project:
    def step(i: int, detail: str = "") -> None:
        if cancelled and cancelled():
            raise Cancelled()
        if progress:
            progress(i, STEPS[i], detail)

    spec = plan.spec
    step(4, "Choosing instruments")
    step(6, f"{spec.progression} in {spec.key}")
    arrangement, tracks = compose(spec, plan.structure, plan.profile)
    step(7, f"{spec.drum_style} drums")
    step(8, f"{arrangement.total_bars} bars, {len(arrangement.sections)} sections")
    step(9, ", ".join(s.name for s in arrangement.sections))
    step(10, "Filter, expression and modulation CC")
    states = {}
    for role, tr in tracks.items():
        vol, pan = DEFAULT_MIX.get(role, (-15.0, 0))
        states[role] = TrackState(role, tr, ROLE_COLORS.get(role, "#888888"), instruments.recommend(role, installed),
                                  {"volume_db": vol, "pan": pan})
    step(11, "Gain staging intent stored")
    return Project(new_project_id(), spec, arrangement, states)


def verify_project(project: Project) -> list[dict]:
    """Internal consistency checks on the generated content (host checks happen in the service)."""
    key = parse_key(project.spec.key)
    checks = []
    total_beats = project.arrangement.total_bars * project.arrangement.beats_per_bar
    for role, ts in project.tracks.items():
        notes = ts.track.notes
        ok = bool(notes)
        detail = f"{len(notes)} notes"
        if role not in ("drums", "percussion", "fx") and notes:
            out = [n for n in notes if not key.contains(n.pitch)]
            if out:
                ok = False
                detail += f", {len(out)} out of key"
        beyond = [n for n in notes if n.start > total_beats + 0.01]
        if beyond:
            ok = False
            detail += f", {len(beyond)} beyond song end"
        checks.append({"check": f"track:{ts.track.name}", "ok": ok, "detail": detail})
    checks.append({"check": "markers", "ok": len(project.arrangement.sections) >= 2,
                   "detail": f"{len(project.arrangement.sections)} section markers"})
    return checks


def report_markdown(project: Project, checks: list[dict], files: dict, host: dict, extra: list[str]) -> str:
    s = project.summary()
    lines = [f"# BUB LEON production report — {s['name']}", "",
             f"*Generated {time.strftime('%Y-%m-%d %H:%M')} · project v{s['version']} · seed {s['seed']}*", "",
             "## Musical plan", "",
             f"- Genre: **{s['genre']}** · Tempo **{s['bpm']:g} BPM** · Key **{s['key']}** · "
             f"Time signature {s['time_signature'][0]}/{s['time_signature'][1]}",
             f"- Progression: `{project.spec.progression}` ({project.spec.chord_bars} bar(s) per chord)",
             f"- Length: {s['total_bars']} bars ≈ {s['duration_s'] / 60:.1f} min", "", "## Arrangement", "",
             "| Bar | Section | Bars | Energy |", "|---:|---|---:|---:|"]
    for sec in s["sections"]:
        lines.append(f"| {sec['start_bar']} | {sec['name']} | {sec['bars']} | {sec['energy']:.2f} |")
    lines += ["", "## Tracks", "", "| Track | Notes | CC | Instrument (recommended) | Preset hint | Fader | Pan |",
              "|---|---:|---:|---|---|---:|---:|"]
    for t in s["tracks"]:
        ins = t["instrument"]
        lines.append(f"| {t['name']} | {t['notes']} | {t['cc_events']} | {ins.get('instrument', '')}"
                     f"{'' if ins.get('installed') in (True, None) else ' (not found)'} | {ins.get('preset_hint', '')} "
                     f"| {t['mix'].get('volume_db', 0):+.1f} dB | {t['mix'].get('pan', 0):+d} |")
    if s["samples"]:
        lines += ["", "## Personal samples used", ""]
        for cat, v in s["samples"].items():
            lines.append(f"- {cat}: {v['name']} ({v['pack']})" + (f" → stem `{Path(v['stem']).name}`" if v.get("stem")
                                                                 else ""))
    lines += ["", "## Verification", ""]
    for c in checks:
        lines.append(f"- {'PASS' if c['ok'] else 'FAIL'} — {c['check']}: {c['detail']}")
    lines += ["", "## Files", ""]
    for k, v in files.items():
        if isinstance(v, str):
            lines.append(f"- {k}: `{v}`")
    lines += ["", "## Cubase", ""]
    lines += [f"- {x}" for x in extra]
    lines += ["", f"MIDI Remote bridge online: **{host.get('midi_remote', {}).get('online', False)}** · "
                  f"BUB LEON Link plugin online: **{host.get('plugin', {}).get('online', False)}**"]
    return "\n".join(lines) + "\n"


IMPORT_STEPS = [
    "In Cubase: File > Import > MIDI File… and choose the .mid listed above (or drag it onto the project).",
    "Accept 'Import tempo track' so the project tempo and time signature match.",
    "Enable Preferences > MIDI > MIDI File > 'Import to Instrument Tracks' and 'Import Markers' beforehand to get "
    "instrument tracks and section markers.",
    "Load the recommended instrument/preset on each track (or start from the BUB LEON template).",
    "If personal drum stems were rendered, drag the Stems folder into the project at bar 1.",
    "Then ask BUB LEON to 'apply the initial mix' — faders are set and verified through the MIDI Remote bridge.",
]
