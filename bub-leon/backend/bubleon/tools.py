"""Tool registry shared by the MCP server (Codex, Claude Code) and the desktop REST API.

Each tool is a typed Python function; its JSON Schema is generated from the annotations (Pydantic),
arguments are validated before execution, every call has a timeout, mutating calls are logged, and
every result is a JSON object with a `status` field:
  verified | mismatch | unverified | indirect | dry_run | started | not_connected | unsupported |
  error | timeout | plan | partial | unrecognised
"""
from __future__ import annotations

import concurrent.futures as cf
import inspect
import time
from typing import Annotated, Any, Callable, Literal

from pydantic import Field, ValidationError, validate_call

from .security import ConfirmationRequired, PermissionDenied

_service = None
_pool = cf.ThreadPoolExecutor(max_workers=8, thread_name_prefix="bubleon-tool")

Role = Literal["drums", "percussion", "bass", "sub", "chords", "pad", "stab", "pluck", "arp", "lead", "counter",
               "fx", "atmos"]
SectionKind = Literal["intro", "groove", "verse", "prechorus", "chorus", "build", "drop", "breakdown", "bridge",
                      "climax", "outro"]
SampleCategory = Literal["kick", "clap", "snare", "closed_hat", "open_hat", "shaker", "percussion", "tom", "cymbal",
                         "drum_loop", "bass_loop", "melodic_loop", "vocal", "riser", "downlifter", "impact",
                         "atmosphere", "fx", "unknown"]
Occurrence = Annotated[int, Field(ge=-1, le=16, description="1 = first, 2 = second ... -1 = last")]
DryRun = Annotated[bool, Field(description="Validate and describe without executing")]


def bind(service) -> None:
    global _service
    _service = service


def svc():
    if _service is None:
        raise RuntimeError("service not bound")
    return _service


# ============================================================================ tools
def get_host_capabilities() -> dict:
    """Capability matrix: what BUB LEON can do in Cubase right now and through which mechanism
    (native MIDI Remote with read-back, indirect via imported files, plugin, offline, experimental, unsupported)."""
    return {"status": "verified", **svc().host_capabilities()}


def get_project_state(include_notes: Annotated[bool, Field(description="Include note lists (large)")] = False) -> dict:
    """Current BUB LEON project (plan, sections, tracks, mix intent, samples) plus live Cubase connection state."""
    return {"status": "verified", **svc().get_project_state(include_notes)}


def plan_production(prompt: Annotated[str, Field(max_length=2000)],
                    genre: str | None = None, bpm: Annotated[float | None, Field(ge=40, le=250)] = None,
                    key: str | None = None, minutes: Annotated[float | None, Field(ge=0.5, le=20)] = None,
                    seed: Annotated[int | None, Field(ge=1)] = None) -> dict:
    """Dry run: interpret a request and return the production plan (genre, tempo, key, sections, instruments)
    without generating or writing anything."""
    o = {k: v for k, v in dict(genre=genre, bpm=bpm, key=key, minutes=minutes, seed=seed).items() if v is not None}
    return svc().plan_only(prompt, o)


def create_project(prompt: Annotated[str, Field(max_length=2000, description="Natural-language production request")],
                   genre: Annotated[str | None, Field(description="Any genre; known profiles are used as a "
                                                                   "starting point only")] = None,
                   bpm: Annotated[float | None, Field(ge=40, le=250)] = None,
                   key: Annotated[str | None, Field(description="e.g. 'F minor', 'D dorian'")] = None,
                   minutes: Annotated[float | None, Field(ge=0.5, le=20)] = None,
                   time_signature: Annotated[list[int] | None, Field(min_length=2, max_length=2)] = None,
                   progression: Annotated[str | None, Field(description="Roman numerals, e.g. 'i-VI-III-VII'")] = None,
                   roles: list[Role] | None = None,
                   seed: Annotated[int | None, Field(ge=1, description="Same seed => same song")] = None,
                   mode: Literal["fast", "detailed"] | None = None,
                   use_sample_library: bool | None = None,
                   render_preview: Annotated[bool, Field(description="Render a sketch WAV with the built-in "
                                                                     "synth")] = False,
                   name: str | None = None) -> dict:
    """Generate a complete editable production (arrangement, all MIDI parts, markers, automation, mix intent),
    save it as a versioned BUB LEON project and export a Standard MIDI File for Cubase import."""
    o = {k: v for k, v in dict(genre=genre, bpm=bpm, key=key, minutes=minutes, progression=progression, roles=roles,
                               seed=seed, mode=mode, use_sample_library=use_sample_library, name=name,
                               time_signature=tuple(time_signature) if time_signature else None).items()
         if v is not None}
    return svc().create_project(prompt, o, render_preview)


def generate_full_song(prompt: Annotated[str, Field(max_length=2000)],
                       bpm: Annotated[float | None, Field(ge=40, le=250)] = None, key: str | None = None,
                       genre: str | None = None, minutes: Annotated[float | None, Field(ge=0.5, le=20)] = None,
                       seed: Annotated[int | None, Field(ge=1)] = None,
                       mode: Literal["fast", "detailed"] = "detailed",
                       use_sample_library: bool | None = None, render_preview: bool = True,
                       background: Annotated[bool, Field(description="Return a job id immediately; poll get_job")]
                       = True) -> dict:
    """One-click full song: the 16-step pipeline with progress and cancellation (job-based)."""
    o = {k: v for k, v in dict(bpm=bpm, key=key, genre=genre, minutes=minutes, seed=seed, mode=mode,
                               use_sample_library=use_sample_library).items() if v is not None}
    return svc().generate_full_song(prompt, o, render_preview, background)


def get_job(job_id: str) -> dict:
    """Progress / result of a background job (generation, sample scan, mixdown capture)."""
    job = svc().jobs.get(job_id)
    if not job:
        return {"status": "error", "message": f"no job {job_id}"}
    return {"status": "verified", "job": job.to_dict()}


def cancel_job(job_id: str) -> dict:
    """Request cancellation of a running background job."""
    job = svc().jobs.get(job_id)
    if not job:
        return {"status": "error", "message": f"no job {job_id}"}
    job.cancel_flag.set()
    return {"status": "verified", "message": "cancellation requested", "job": job.to_dict()}


def create_track(role: Role, name: str | None = None) -> dict:
    """Add a new part (role) to the project and generate its MIDI."""
    return svc().create_track(role, name)


def generate_midi(role: Role,
                  aggressiveness: Annotated[float | None, Field(ge=0, le=1)] = None,
                  density: Annotated[float | None, Field(ge=0, le=1)] = None,
                  octave: Annotated[int | None, Field(ge=-2, le=2)] = None,
                  humanize: Annotated[float | None, Field(ge=0, le=1)] = None,
                  variation: Annotated[float | None, Field(ge=0, le=1)] = None,
                  new_seed: bool = False) -> dict:
    """(Re)generate one part with explicit generator parameters."""
    params = {k: v for k, v in dict(aggressiveness=aggressiveness, density=density, octave=octave, humanize=humanize,
                                    variation=variation).items() if v is not None}
    return svc().regenerate_part(role, set_params=params, new_seed=new_seed)


def regenerate_part(role: Role,
                    adjust: Annotated[dict[str, float] | None, Field(description="Relative change, e.g. "
                                                                                  "{'aggressiveness': 0.3}")] = None,
                    new_seed: bool = False) -> dict:
    """Modify a part musically ('make the bassline more aggressive' => role=bass, adjust={'aggressiveness': 0.3})."""
    return svc().regenerate_part(role, adjust=adjust, new_seed=new_seed)


def edit_arrangement(section: SectionKind, bars: Annotated[int, Field(ge=-64, le=128)],
                     occurrence: Occurrence = 1, action: Literal["extend"] = "extend") -> dict:
    """Extend (positive bars) or shorten (negative) a section, e.g. 'extend the second drop by 16 bars'."""
    return svc().edit_arrangement(action, section, occurrence, bars)


def create_arrangement(structure: Annotated[list[dict], Field(description="[{'kind':'intro','bars':16}, ...]",
                                                               min_length=1, max_length=64)]) -> dict:
    """Replace the song structure and regenerate the parts to fit it."""
    for s in structure:
        if s.get("kind") not in SectionKind.__args__ or not 1 <= int(s.get("bars", 0)) <= 256:
            return {"status": "error", "message": f"invalid section {s}"}
    return svc().create_arrangement(structure)


def import_midi(path: Annotated[str, Field(description="Absolute path inside a granted folder")]) -> dict:
    """Import a Standard MIDI File into the BUB LEON project model."""
    return svc().import_midi(path)


def import_audio(path: str, category: SampleCategory | None = None) -> dict:
    """Copy an audio file (from a granted folder) into the project's Stems folder for Cubase import."""
    return svc().import_audio(path, category)


def scan_sample_library(folder: Annotated[str, Field(description="A sample folder the user granted in Settings")],
                        background: bool = True) -> dict:
    """Recursively scan and analyse a granted sample folder into the local SQLite index (originals untouched)."""
    return svc().scan_sample_library(folder, background)


def search_samples(query: str = "", category: SampleCategory | None = None,
                   bpm: Annotated[float | None, Field(ge=40, le=250)] = None, key: str | None = None,
                   pack: str | None = None, favorites_only: bool = False,
                   limit: Annotated[int, Field(ge=1, le=200)] = 30) -> dict:
    """Search the personal sample index by text, category, BPM (incl. half/double), key, pack, favourites."""
    rows = svc().library.search(query, category, bpm, 3.0, key, pack, favorites_only, limit=limit)
    for r in rows:
        r.pop("vector", None)
    return {"status": "verified", "count": len(rows), "samples": rows}


def analyze_sample(sample_id: int | None = None, path: str | None = None) -> dict:
    """Detailed analysis of one sample (BPM, key, level, spectrum, transients) and similar samples."""
    return svc().analyze_sample(sample_id, path)


def set_sample_flags(sample_id: int, favorite: bool | None = None, excluded: bool | None = None) -> dict:
    """Mark a sample as favourite or exclude it from automatic selection."""
    s = svc().library.set_flags(sample_id, favorite, excluded)
    s.pop("vector", None)
    return {"status": "verified", "sample": s}


def replace_sample(category: SampleCategory,
                   descriptors: Annotated[list[str] | None, Field(description="e.g. ['deeper','punchier']")] = None,
                   sample_id: int | None = None) -> dict:
    """Swap the sample used for a drum category and re-render its stem ('replace the kick with a deeper one')."""
    return svc().replace_sample(category, descriptors, sample_id)


def set_tempo(bpm: Annotated[float, Field(ge=40, le=250)]) -> dict:
    """Change the project tempo (written to the MIDI tempo track)."""
    return svc().set_tempo(bpm)


def set_time_signature(numerator: Annotated[int, Field(ge=1, le=15)], denominator: Literal[2, 4, 8, 16]) -> dict:
    """Change the time signature and re-fit the parts."""
    return svc().set_time_signature(numerator, denominator)


def create_marker(name: Annotated[str, Field(min_length=1, max_length=64)], bar: Annotated[int, Field(ge=1)]) -> dict:
    """Add a named marker (exported as an SMF marker event)."""
    return svc().create_marker(name, bar)


def load_instrument(role: Role, instrument: str | None = None) -> dict:
    """Recommend (and record) the native instrument for a part. Loading plugins in Cubase is not automatable."""
    s = svc()
    p = s._project()
    rec = {"instrument": instrument, "preset_hint": "", "installed": None} if instrument else \
        __import__("bubleon.host.instruments", fromlist=["recommend"]).recommend(role, s.installed_instruments())
    if role in p.tracks:
        p.tracks[role].instrument = rec
        s.store.commit(f"instrument for {role}: {rec['instrument']}")
    r = s.host.unsupported("load_instrument").to_dict()
    r["recommendation"] = rec
    return r


def select_preset(role: Role, preset: str) -> dict:
    """Record a preset choice for a part. Selecting presets inside Cubase is not automatable."""
    s = svc()
    p = s._project()
    if role in p.tracks:
        p.tracks[role].instrument["preset_hint"] = preset
        s.store.commit(f"preset for {role}: {preset}")
    return s.host.unsupported("select_preset", f"Recorded '{preset}' in the project for {role}.").to_dict()


def discover_instruments() -> dict:
    """List installed Steinberg instruments and other VST3 bundles (installation only, not licences)."""
    return {"status": "verified", **svc().installed_instruments()}


def get_mixer_state() -> dict:
    """Read the actual Cubase mixer (names, volume dB, pan, mute, solo) and compare with BUB LEON's mix intent."""
    return svc().get_mixer_state()


def set_track_volume(track: Annotated[str, Field(description="Cubase channel name or 'master'")],
                     db: Annotated[float | None, Field(ge=-60, le=6)] = None,
                     delta_db: Annotated[float | None, Field(ge=-24, le=24)] = None,
                     dry_run: DryRun = False) -> dict:
    """Set a fader to an absolute dB value or change it relatively; verified by Cubase's displayed value."""
    if db is None and delta_db is None:
        return {"status": "error", "message": "give db or delta_db"}
    return svc().set_track_volume(track, db, delta_db, dry_run)


def set_track_pan(track: str, pan: Annotated[float, Field(ge=-100, le=100, description="-100 = hard left")],
                  dry_run: DryRun = False) -> dict:
    """Set pan (−100..100); verified by read-back."""
    return svc().set_track_pan(track, pan, dry_run)


def mute_track(tracks: Annotated[list[str], Field(min_length=1, max_length=64)], state: bool = True,
               dry_run: DryRun = False) -> dict:
    """Mute or unmute tracks (names or role words like 'atmos'); verified by read-back."""
    return svc().switch_tracks("mute", tracks, state, dry_run)


def solo_track(tracks: Annotated[list[str], Field(min_length=1, max_length=64)], state: bool = True,
               dry_run: DryRun = False) -> dict:
    """Solo or unsolo tracks; verified by read-back."""
    return svc().switch_tracks("solo", tracks, state, dry_run)


def apply_initial_mix(dry_run: DryRun = False) -> dict:
    """Apply BUB LEON's gain-staging intent to the imported tracks in Cubase, verifying each fader."""
    return svc().apply_initial_mix(dry_run)


def set_channel_eq(track: str, band: Annotated[int, Field(ge=1, le=4)],
                   gain_db: Annotated[float | None, Field(ge=-24, le=24)] = None,
                   freq_hz: Annotated[float | None, Field(ge=20, le=20000)] = None,
                   enabled: bool | None = None, dry_run: DryRun = False) -> dict:
    """Adjust a band of the Cubase channel EQ (selects the channel, then sets band values with read-back)."""
    return svc().host.set_channel_eq(track, band, gain_db, freq_hz, enabled, dry_run).to_dict()


def add_insert_effect(track: str, effect: str) -> dict:
    """Not automatable in Cubase (no documented interface inserts plugins)."""
    return svc().host.unsupported("add_insert_effect", f"Insert '{effect}' on '{track}' manually.").to_dict()


def set_effect_parameter(track: str, slot: int, parameter: str, value: float) -> dict:
    """Not implemented in v1.0 (plugin-specific parameter order). Use set_channel_eq for EQ."""
    return svc().host.unsupported("set_effect_parameter").to_dict()


def create_automation(role: Role, controller: Annotated[int, Field(ge=0, le=127, description="MIDI CC number "
                                                                                             "(74 = filter cutoff)")],
                      points: Annotated[list[dict], Field(description="[{'bar': 33, 'value': 20}, ...]",
                                                          min_length=1, max_length=512)]) -> dict:
    """Add MIDI CC automation to a part (exported in its MIDI file)."""
    return svc().create_automation(role, controller, points)


def set_locators(start_bar: Annotated[int, Field(ge=1)], end_bar: Annotated[int, Field(ge=2)],
                 cycle: bool = True) -> dict:
    """Set left/right locators (section boundaries only) and enable cycle — e.g. 'loop bars 33 to 49'."""
    return svc().set_locators(start_bar, end_bar, cycle)


def transport_play(section: SectionKind | None = None, occurrence: Occurrence = 1,
                   from_bar: Annotated[int | None, Field(ge=1)] = None) -> dict:
    """Start playback, optionally from a section ('play the second drop') or from bar 1."""
    return svc().transport_play(section, occurrence, from_bar)


def transport_stop() -> dict:
    """Stop playback (verified via transport state)."""
    return svc().transport_stop()


def transport_seek(section: SectionKind | None = None, occurrence: Occurrence = 1,
                   bar: Annotated[int | None, Field(ge=1)] = None,
                   position: Literal["start", "end"] | None = None) -> dict:
    """Move the cursor to a section, a section-start bar, or project start/end."""
    return svc().transport_seek(section, occurrence, bar, position)


def transport_record(confirm: bool = False) -> dict:
    """Start recording (requires confirm=true)."""
    if not confirm:
        return {"status": "error", "error_type": "confirmation_required",
                "message": "Recording writes into the Cubase project. Repeat with confirm=true after the user agrees."}
    return svc().host.transport_record().to_dict()


def export_mixdown(seconds: Annotated[float | None, Field(gt=0, le=1200)] = None,
                   section: SectionKind | None = None, analyse: bool = True) -> dict:
    """Capture the master bus in real time via the BUB LEON Link plugin while playing, then analyse it."""
    return svc().export_mixdown(seconds, section, analyse)


def analyze_mix(path: Annotated[str, Field(description="WAV/AIFF/FLAC/MP3 in a granted folder")],
                genre: str | None = None, reference_path: str | None = None) -> dict:
    """Measure LUFS (I/S/M), LRA, true peak, RMS, crest, spectrum bands, stereo/phase, clipping; compare with a
    genre profile or a reference track; return findings and recommendations."""
    return svc().analyze_mix(path, genre, reference_path)


def apply_mix_corrections(recommendation_ids: Annotated[list[str], Field(min_length=1)], confirm: bool = False,
                          dry_run: DryRun = False) -> dict:
    """Apply approved recommendations from the last analysis (requires confirm=true unless dry_run)."""
    return svc().apply_mix_corrections(recommendation_ids, confirm, dry_run)


def verify_project() -> dict:
    """Check that every BUB LEON track exists in the Cubase mixer (after import)."""
    return svc().verify_in_cubase()


def save_project(save_in_cubase: bool = False, confirm: bool = False) -> dict:
    """Save a new BUB LEON project version + MIDI export; optionally save Cubase too (confirm=true)."""
    return svc().save_project(save_in_cubase, confirm)


def undo_operation(scope: Literal["project", "cubase"] = "project", confirm: bool = False) -> dict:
    """Undo the last BUB LEON project change, or send Edit > Undo to Cubase (confirm=true)."""
    return svc().undo(scope, confirm)


def interpret_command(text: Annotated[str, Field(max_length=500)], dry_run: bool = True) -> dict:
    """Map a short command to a tool call with BUB LEON's deterministic interpreter (dry_run by default)."""
    return svc().command(text, dry_run)


TOOLS: list[Callable[..., dict]] = [
    get_host_capabilities, get_project_state, plan_production, create_project, generate_full_song, get_job,
    cancel_job, create_track, generate_midi, regenerate_part, edit_arrangement, create_arrangement, import_midi,
    import_audio, scan_sample_library, search_samples, analyze_sample, set_sample_flags, replace_sample, set_tempo,
    set_time_signature, create_marker, load_instrument, select_preset, discover_instruments, get_mixer_state,
    set_track_volume, set_track_pan, mute_track, solo_track, apply_initial_mix, set_channel_eq, add_insert_effect,
    set_effect_parameter, create_automation, set_locators, transport_play, transport_stop, transport_seek,
    transport_record, export_mixdown, analyze_mix, apply_mix_corrections, verify_project, save_project,
    undo_operation, interpret_command,
]
READ_ONLY = {"get_host_capabilities", "get_project_state", "plan_production", "get_job", "search_samples",
             "analyze_sample", "discover_instruments", "get_mixer_state", "analyze_mix", "verify_project",
             "interpret_command"}
TIMEOUTS = {"create_project": 600, "generate_full_song": 600, "scan_sample_library": 3600, "export_mixdown": 1300,
            "analyze_mix": 300, "edit_arrangement": 300, "set_time_signature": 300, "create_arrangement": 300,
            "apply_initial_mix": 180, "apply_mix_corrections": 180, "replace_sample": 180}
BY_NAME = {f.__name__: f for f in TOOLS}
_VALIDATED = {f.__name__: validate_call(f) for f in TOOLS}


def call_tool(service, name: str, args: dict | None, client: str = "local") -> dict:
    """Validate + execute a tool with timeout and structured errors (used by REST and the local interpreter)."""
    if name not in BY_NAME:
        return {"status": "error", "error_type": "unknown_tool", "message": f"unknown tool {name}"}
    bind(service)
    fn = _VALIDATED[name]
    started = time.time()

    def run() -> dict:
        return service.run_logged(name, {"client": client, **(args or {})}, lambda: fn(**(args or {})),
                                  mutating=name not in READ_ONLY)

    try:
        fut = _pool.submit(run)
        out = fut.result(timeout=TIMEOUTS.get(name, 60))
    except cf.TimeoutError:
        return {"status": "timeout", "error_type": "timeout",
                "message": f"{name} did not finish within {TIMEOUTS.get(name, 60)} s (it may still complete)."}
    except ValidationError as e:
        return {"status": "error", "error_type": "validation",
                "message": "; ".join(f"{'.'.join(map(str, x['loc']))}: {x['msg']}" for x in e.errors())}
    except ConfirmationRequired as e:
        return {"status": "error", "error_type": "confirmation_required", "message": str(e)}
    except PermissionDenied as e:
        return {"status": "error", "error_type": "permission_denied", "message": str(e)}
    except (FileNotFoundError, NotADirectoryError) as e:
        return {"status": "error", "error_type": "not_found", "message": str(e)}
    except Exception as e:  # noqa: BLE001 - every failure is reported, never swallowed
        return {"status": "error", "error_type": type(e).__name__, "message": str(e)}
    if isinstance(out, dict):
        out.setdefault("elapsed_s", round(time.time() - started, 3))
    return out


def schemas() -> list[dict]:
    """JSON Schemas of all tools (input), as published to MCP clients."""
    from pydantic import TypeAdapter
    out = []
    for f in TOOLS:
        sig = inspect.signature(f)
        props, required = {}, []
        for pname, p in sig.parameters.items():
            ann = f.__annotations__.get(pname, Any)
            if isinstance(ann, str):
                ann = eval(ann, f.__globals__)  # noqa: S307 - resolving our own annotations
            props[pname] = TypeAdapter(ann).json_schema()
            if p.default is inspect.Parameter.empty:
                required.append(pname)
            else:
                props[pname]["default"] = p.default
        out.append({"name": f.__name__, "description": inspect.getdoc(f), "inputSchema": {
            "type": "object", "properties": props, "required": required, "additionalProperties": False}})
    return out
