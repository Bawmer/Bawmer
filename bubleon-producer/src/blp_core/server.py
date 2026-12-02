"""MCP server (stdio). Tools are thin wrappers over ``Producer``."""
from __future__ import annotations

import re
from typing import Any, Literal

try:  # mcp >= 2
    from mcp.server.mcpserver import MCPServer as _Server
except ImportError:  # mcp 1.x
    from mcp.server.fastmcp import FastMCP as _Server

from .config import load as load_config
from .producer import Producer

INSTRUCTIONS = """Bubleon Producer controls the user's open Ableton Live set.
Rules: every write is one undo step; AI objects are prefixed 'BL·'; never delete user material
(mute/bypass instead); for more than 3 changes call propose_plan, show the plan, then apply_plan
after the user approves; ask the user to press Ctrl/Cmd+S before multi-step jobs.
Start with status() and get_set_overview(). See AGENTS.md for the full operating guide."""

NOTE_NAMES = {"c": 0, "c#": 1, "db": 1, "d": 2, "d#": 3, "eb": 3, "e": 4, "f": 5, "f#": 6, "gb": 6,
              "g": 7, "g#": 8, "ab": 8, "a": 9, "a#": 10, "bb": 10, "b": 11}


def parse_key(key: str) -> tuple[int, str]:
    """'F# minor' / 'Am' / 'Eb major' -> (root_note, Live scale name)."""
    m = re.match(r"^\s*([A-Ga-g][#b]?)\s*(.*)$", key)
    if not m:
        raise ValueError(f"cannot parse key {key!r}")
    root = NOTE_NAMES[m.group(1).lower()]
    rest = m.group(2).strip().lower()
    if rest in ("", "maj", "major", "ionian"):
        scale = "Major"
    elif rest in ("m", "min", "minor", "aeolian"):
        scale = "Minor"
    else:
        scale = rest.title()
    return root, scale


def build_server(producer: Producer | None = None) -> Any:
    P = producer or Producer(load_config())
    mcp = _Server("bubleon-producer", instructions=INSTRUCTIONS)

    # ================================================================ session / read
    @mcp.tool()
    def status() -> dict:
        """Connection, Live/script versions, lease holder, autonomy mode and Splice mode."""
        return P.status()

    @mcp.tool()
    def capabilities() -> dict:
        """LOM capability map from the Remote Script probe and which tools are available or rerouted."""
        return P.capabilities()

    @mcp.tool()
    def get_set_overview(depth: int = 1) -> dict:
        """Compact set overview: tempo, key, tracks (devices/clips at depth>=1), returns, locators (depth>=2)."""
        return P.read("song.overview", {"depth": depth})

    @mcp.tool()
    def get_track(track: int | str) -> dict:
        """One track: mixer, meters, devices, session and arrangement clips. track = index, name, 'master' or 'return:A'."""
        return P.read("track.get", {"track": track})

    @mcp.tool()
    def get_clip_notes(track: int | str, slot: int | None = None, arr_index: int | None = None,
                       limit: int = 2000) -> dict:
        """MIDI notes of a Session clip (slot) or Arrangement clip (arr_index)."""
        return P.read("clip.notes.get", {"track": track, "slot": slot, "arr_index": arr_index, "limit": limit})

    @mcp.tool()
    def get_device_chain(track: int | str) -> dict:
        """Devices on a track (racks expanded two levels), with on/off state."""
        return P.read("device.chain", {"track": track})

    @mcp.tool()
    def get_device_params(track: int | str, device: int | str, filter: str | None = None) -> dict:
        """Parameters of one device with raw and display values. filter = substring of parameter name."""
        return P.read("device.params", {"track": track, "device": device, "filter": filter})

    @mcp.tool()
    def get_locators() -> dict:
        """Arrangement locators (cue points) sorted by time in beats."""
        return P.read("song.locators")

    @mcp.tool()
    def get_selection() -> dict:
        """Currently selected track, scene, clip and device in Live."""
        return P.read("song.selection")

    # ================================================================ edit
    @mcp.tool()
    def create_track(type: Literal["midi", "audio", "return"] = "midi", name: str = "Track",
                     index: int = -1) -> dict:
        """Create a BL· track (AI color). index -1 = end."""
        return P.write("create_track", {"type": type, "name": name, "index": index})

    @mcp.tool()
    def create_clip(track: int | str, length: float, slot: int | None = None, time: float | None = None,
                    name: str = "Clip") -> dict:
        """Create an empty BL· MIDI clip in a Session slot or at an Arrangement time (beats)."""
        return P.write("create_clip", {"track": track, "slot": slot, "time": time, "length": length, "name": name})

    @mcp.tool()
    def create_scene(name: str = "Scene", index: int = -1) -> dict:
        """Create a BL· scene."""
        return P.write("create_scene", {"name": name, "index": index})

    @mcp.tool()
    def write_notes(track: int | str, notes: list[dict], slot: int | None = None, arr_index: int | None = None,
                    mode: Literal["add", "replace_range"] = "add", range: dict | None = None) -> dict:
        """Write MIDI notes. note = {pitch, start_time, duration, velocity, mute?, probability?} in beats.
        replace_range clears range {start, end} (beats) first. Returns before/after note counts."""
        return P.write("write_notes", {"track": track, "slot": slot, "arr_index": arr_index,
                                       "notes": notes, "mode": mode, "range": range})

    @mcp.tool()
    def modify_notes(track: int | str, ops: list[dict], slot: int | None = None,
                     arr_index: int | None = None) -> dict:
        """Transform notes in place. ops, applied in order, e.g.
        {"op":"quantize","grid":0.25,"strength":0.8} {"op":"humanize","timing_ms":8,"velocity":6,"seed":1}
        {"op":"transpose","semitones":3,"scale_aware":true} or {"op":"transpose","steps":2}
        {"op":"velocity","mode":"set|add|scale|ramp|compress","amount":..} {"op":"legato"}
        {"op":"remove","pitch":42} {"op":"swing","amount":0.58,"grid":0.25} {"op":"octave","octaves":1}.
        Scale-aware ops use the song's root_note/scale_name."""
        return P.write("modify_notes", {"track": track, "slot": slot, "arr_index": arr_index, "ops": ops})

    @mcp.tool()
    def duplicate_to_arrangement(track: int | str, slot: int, times: list[float]) -> dict:
        """Copy a Session clip into the Arrangement at each time (beats)."""
        return P.write("duplicate_to_arrangement", {"track": track, "slot": slot, "times": times})

    @mcp.tool()
    def set_mixer(track: int | str, volume_db: float | None = None, pan: float | None = None,
                  sends: dict | None = None, mute: bool | None = None) -> dict:
        """Set volume (dB), pan (-1..1), sends {"A": -12.0 (dB) | 0..1}, mute. Logs old→new."""
        return P.write("set_mixer", {"track": track, "volume_db": volume_db, "pan": pan, "sends": sends, "mute": mute})

    @mcp.tool()
    def set_device_param(track: int | str, device: int | str, param: int | str, value: float | None = None,
                         display_value: str | None = None) -> dict:
        """Set a device parameter by raw value or by display value (e.g. "-3.5 dB", "2.4 kHz", "Low Shelf")."""
        return P.write("set_device_param", {"track": track, "device": device, "param": param,
                                            "value": value, "display_value": display_value})

    @mcp.tool()
    def bypass_device(track: int | str, device: int | str, on: bool = False) -> dict:
        """Turn a device off (bypass) or back on. Use instead of deleting user devices."""
        return P.write("bypass_device", {"track": track, "device": device, "on": on})

    @mcp.tool()
    def load_device(track: int | str, name: str | None = None, uri: str | None = None,
                    position: int | None = None) -> dict:
        """Load a Live device/instrument/plugin by name or browser URI. position = chain index (default end)."""
        return P.write("load_device", {"track": track, "name": name, "uri": uri, "position": position})

    @mcp.tool()
    def load_sample(track: int | str, path: str, slot: int | None = None, time: float | None = None,
                    name: str | None = None) -> dict:
        """Load an audio file as a BL· clip into a Session slot or at an Arrangement time (beats)."""
        return P.write("load_sample", {"track": track, "path": path, "slot": slot, "time": time, "name": name})

    @mcp.tool()
    def set_clip_audio(track: int | str, slot: int | None = None, arr_index: int | None = None,
                       warp: bool | None = None, warp_mode: int | None = None, transpose: int | None = None,
                       fine: float | None = None, gain: float | None = None) -> dict:
        """Audio clip warp on/off, warp_mode (0 Beats,1 Tones,2 Texture,3 Re-Pitch,4 Complex,6 Complex Pro),
        transpose (semitones), fine (cents), gain (0..1 raw)."""
        return P.write("set_clip_audio", {"track": track, "slot": slot, "arr_index": arr_index, "warp": warp,
                                          "warp_mode": warp_mode, "transpose": transpose, "fine": fine, "gain": gain})

    @mcp.tool()
    def write_clip_envelope(track: int | str, param: str, points: list[list[float]], device: int | str | None = None,
                            slot: int | None = None, arr_index: int | None = None, normalized: bool = True,
                            resolution: float = 0.25) -> dict:
        """Clip envelope for a device param (or device=None/'mixer' with param volume|pan|send A).
        points = [[beat, value], ...]; values 0..1 when normalized. Linear ramps between points."""
        return P.write("write_clip_envelope", {"track": track, "device": device, "param": param, "points": points,
                                               "slot": slot, "arr_index": arr_index, "normalized": normalized,
                                               "resolution": resolution})

    @mcp.tool()
    def set_locator(time: float, name: str) -> dict:
        """Create or rename an Arrangement locator at time (beats)."""
        return P.write("set_locator", {"time": time, "name": name})

    @mcp.tool()
    def set_song(tempo: float | None = None, key: str | None = None, root_note: int | None = None,
                 scale_name: str | None = None, loop_start: float | None = None,
                 loop_length: float | None = None) -> dict:
        """Tempo, key ('F# minor') or root_note/scale_name, loop region (beats)."""
        if key:
            root_note, scale_name = parse_key(key)
        loop = {k: v for k, v in (("start", loop_start), ("length", loop_length)) if v is not None}
        return P.write("set_song", {"tempo": tempo, "root_note": root_note, "scale_name": scale_name,
                                    "loop": loop or None})

    @mcp.tool()
    def rename_color(target: dict, name: str | None = None, color: int | None = None) -> dict:
        """Rename/recolor. target = {"kind":"track","track":..} | {"kind":"clip","track":..,"slot":..} |
        {"kind":"scene","index":..}. color = 0xRRGGBB integer."""
        return P.write("rename_color", {"target": target, "name": name, "color": color})

    @mcp.tool()
    def delete_ai_object(track: int | str, kind: Literal["clip", "track"] = "clip", slot: int | None = None,
                         arr_index: int | None = None) -> dict:
        """Delete a BL· (AI-created) clip or track. Refuses user material — mute it instead."""
        return P.write("delete_ai_object", {"track": track, "kind": kind, "slot": slot, "arr_index": arr_index})

    # ================================================================ plans / history
    @mcp.tool()
    def propose_plan(title: str, steps: list[dict]) -> dict:
        """Create a plan for >3 changes. steps = [{"tool": <write tool>, "args": {...}, "description": "..."}].
        Returns the change list, affected tracks and undo count. Nothing runs until apply_plan."""
        return P.propose_plan(title, steps)

    @mcp.tool()
    def apply_plan(plan_id: str, user_saved: bool = False) -> dict:
        """Run an approved plan. Each step is one undo step. Ask the user to press Ctrl/Cmd+S first,
        then pass user_saved=true."""
        return P.apply_plan(plan_id, user_saved)

    @mcp.tool()
    def get_plan(plan_id: str) -> dict:
        """Show a stored plan and its results."""
        plan = P.plans.get(plan_id)
        return plan.summary() | {"results": plan.results} if plan else {"ok": False, "error": "unknown plan"}

    @mcp.tool()
    def revert_last(n: int = 1) -> dict:
        """Undo the last n AI actions (by journal undo-step count)."""
        return P.revert_last(n)

    @mcp.tool()
    def journal_tail(n: int = 20) -> dict:
        """Last n journal entries for this set."""
        return {"set": P.journal.set_name, "entries": P.journal.tail(n)}

    @mcp.tool()
    def lease(action: Literal["status", "acquire", "release"] = "status") -> dict:
        """Single-writer lease: status, acquire or release (let another agent write)."""
        return P.read(f"lease.{action}")

    # ================================================================ measurement
    @mcp.tool()
    def capture(window: str | dict = "loop", preroll_bars: float | None = None) -> dict:
        """Record the master output in real time for a window and measure it (job).
        window: "loop" | "full" | section/locator name | {"section": "Drop"} | {"start": beats, "end": beats}
        | {"start_bar": 17, "end_bar": 25}. A pre-roll (default 1 bar) is played and discarded.
        Uses the BLP Capture device on Main if present, else a BL·CAPTURE resampling track."""
        return P.capture(window, preroll_bars)

    @mcp.tool()
    def measure(capture_id: str | None = None, path: str | None = None, preroll_s: float = 0.0) -> dict:
        """Metrics of a capture (capture_id) or any WAV (path): LUFS integrated/short-term/momentary, LRA,
        true peak, clips, PLR, crest, 6-band balance, correlation (overall/per band), mono-fold loss,
        low-end mono, per-track peaks. Returns measurement_id."""
        return P.measure(capture_id, path, preroll_s)

    @mcp.tool()
    def compare(before_id: str, after_id: str, profile: str | None = None) -> dict:
        """Delta table between two measurements with targets and the auto-guard verdict."""
        return P.compare(before_id, after_id, profile)

    @mcp.tool()
    def measured_change(changes: list[dict], label: str, window: str | dict = "loop",
                        override_guard: bool = False) -> dict:
        """Apply ONE logical change (one undo step) measured before/after (job). changes =
        [{"tool": "set_device_param", "args": {...}}, ...] using write tool names. If a guarded metric
        gets worse (true peak over ceiling, mono-fold loss > 3 dB, correlation < 0, LRA collapse > 40 %,
        new clipping) it is reverted automatically unless override_guard=true (only if the user asks)."""
        return P.measured_change(changes, label, window, override_guard=override_guard)

    @mcp.tool()
    def mix_pass(goal: str = "balance", window: str | dict = "loop", profile: str | None = None) -> dict:
        """Measure the mix and propose measured moves (job): gain staging to ≈−6 dBFS track peaks,
        kick/bass low-end ownership, bus glue on BL· groups, plus masking hints. Result is a plan
        (autonomy=plan) — apply with apply_plan."""
        return P.mix_pass(goal, window, profile)

    @mcp.tool()
    def master_pass(target_profile: str | None = None, chain_pref: Literal["auto", "stock", "preferred"] = "auto",
                    window: str | dict = "loop", options: list[str] | None = None) -> dict:
        """Measure and propose a master chain on Main AFTER the user's devices (job):
        EQ Eight → Glue → [Multiband] → [Saturator] → Limiter (or the user's preferred plugin) → Utility
        bass mono if needed. target_profile: streaming | loud-streaming | club | custom.
        options: ["multiband", "saturation"]. Each device is a measured, guarded move; the limiter gain is
        trimmed toward the target after measuring."""
        return P.master_pass(target_profile, chain_pref, window, options)

    @mcp.tool()
    def mix_report() -> dict:
        """Markdown summary of every measured change this session with its delta table (also saved to disk)."""
        return P.mix_report()

    # ================================================================ jobs
    @mcp.tool()
    def job_status(job_id: str) -> dict:
        """Progress of a background job."""
        j = P.jobs.get(job_id)
        return j.view() if j else {"ok": False, "error": "unknown job"}

    @mcp.tool()
    def job_result(job_id: str) -> dict:
        """Result of a finished background job."""
        j = P.jobs.get(job_id)
        return j.view(with_result=True) if j else {"ok": False, "error": "unknown job"}

    # ================================================================ escape hatch
    @mcp.tool()
    def lom_get(path: str) -> dict:
        """Guarded LOM read, e.g. 'song.tracks.0.mixer_device.volume'. Roots: song, application."""
        return P.read("lom.get", {"path": path})

    @mcp.tool()
    def lom_set(path: str, value: bool | int | float | str) -> dict:
        """Guarded LOM property write (one undo step). Destructive names are blocked."""
        return P.write("lom_set", {"path": path, "value": value})

    @mcp.tool()
    def lom_call(path: str, args: list | None = None) -> dict:
        """Guarded LOM method call with scalar args. delete/freeze/flatten/consolidate etc. are blocked."""
        return P.write("lom_call", {"path": path, "args": args or []})

    return mcp


def serve(client: str | None = None) -> None:
    producer = Producer(load_config(), client_name=client)
    build_server(producer).run("stdio")
