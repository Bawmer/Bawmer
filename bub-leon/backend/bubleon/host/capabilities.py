"""Capability matrix — the single source of truth for what BUB LEON can do inside Cubase, and how.

Status values
-------------
native        Implemented through the documented Cubase MIDI Remote API (JavaScript, API v1) running the
              BUB LEON driver script. Requires the script and two virtual MIDI ports. Results are read back
              from Cubase's own value feedback. Becomes `verified_on_host` after the runtime self-test
              confirmed a round trip on the user's machine.
indirect      Achieved through a file Cubase imports (Standard MIDI File / WAV) — one user action
              (drag-and-drop or File > Import). Content is fully editable afterwards.
plugin        Implemented by the BUB LEON Link VST3 plugin (metering, capture of the master bus).
offline       Runs entirely in the BUB LEON backend (composition, analysis, sample database).
experimental  Implemented via a documented mechanism whose behaviour in Cubase 16 is not confirmed
              (e.g. a key-command name). Reported separately so nobody mistakes it for a guarantee.
unsupported   No documented interface exists. Not implemented. The tool returns `unsupported` with the
              recommended manual alternative.

A VST3 plugin cannot create tracks, load instruments or edit the project — the VST3 SDK gives plugins
no such access to the host. The MIDI Remote API exposes transport, mixer channels, the selected
channel's EQ/sends/inserts parameters, quick controls and key commands, but not track creation,
plugin loading, tempo writing or project file operations.
"""
from __future__ import annotations

from dataclasses import asdict, dataclass

NATIVE, INDIRECT, PLUGIN, OFFLINE, EXPERIMENTAL, UNSUPPORTED = (
    "native", "indirect", "plugin", "offline", "experimental", "unsupported")


@dataclass(frozen=True)
class Capability:
    operation: str
    status: str
    method: str
    notes: str = ""
    requires: tuple[str, ...] = ()       # "midi_remote", "plugin", "user_import"


MATRIX: list[Capability] = [
    # ----- project & tracks
    Capability("create_project", INDIRECT, "Opening/importing the generated Standard MIDI File creates a new "
               "project/tracks", "Cubase: File > Import > MIDI File (or open the .mid). No API creates a project.",
               ("user_import",)),
    Capability("create_track", INDIRECT, "One SMF track per part; Cubase creates a MIDI or instrument track per "
               "SMF track", "Enable Preferences > MIDI > MIDI File > 'Import to Instrument Tracks' for instrument "
               "tracks.", ("user_import",)),
    Capability("create_audio_track", INDIRECT, "Rendered WAV stems are dropped into the project",
               "Drag the stems folder into the project at bar 1.", ("user_import",)),
    Capability("create_group_channel", UNSUPPORTED, "—", "Not exposed by MIDI Remote. Use a BUB LEON project "
               "template that already contains Drums/Music/FX groups."),
    Capability("create_fx_channel", UNSUPPORTED, "—", "Not exposed by MIDI Remote. Use the BUB LEON template."),
    Capability("rename_track", INDIRECT, "Track names come from the SMF track-name meta event",
               "Names are verified after import by reading channel titles via MIDI Remote."),
    Capability("color_track", UNSUPPORTED, "—", "MIDI Remote can read channel colours but not set them. Section "
               "colours are applied in BUB LEON's own timeline."),
    Capability("import_audio", INDIRECT, "WAV files written to the project's Stems folder", "", ("user_import",)),
    Capability("import_midi", INDIRECT, "Standard MIDI File type 1 with tempo, time signature, key and markers",
               "", ("user_import",)),
    Capability("generate_midi", OFFLINE, "BUB LEON composition engine (deterministic seeds)"),
    Capability("duplicate_move_resize_events", INDIRECT, "Applied in BUB LEON's project model and re-exported "
               "as a new MIDI file version", "Cubase event editing is not exposed by any API."),
    Capability("set_tempo", INDIRECT, "Tempo meta event in the SMF (Cubase asks to import the tempo track)",
               "MIDI Remote cannot write the tempo."),
    Capability("set_time_signature", INDIRECT, "Time-signature meta event in the SMF"),
    Capability("create_marker", INDIRECT, "Marker meta events in the SMF (one per section)",
               "Cubase imports SMF markers into a marker track when 'Import Markers' is enabled in the MIDI File "
               "preferences."),
    Capability("insert_marker_at_cursor", EXPERIMENTAL, "Key command Transport/'Insert Marker' via MIDI Remote "
               "command binding", "Key-command name to be confirmed on Cubase 16.", ("midi_remote",)),
    Capability("load_instrument", UNSUPPORTED, "—", "No documented interface loads a VST instrument. BUB LEON "
               "recommends an instrument + preset per track and ships a template with them preloaded."),
    Capability("select_preset", UNSUPPORTED, "—", "Preset loading is not exposed. Recommendations are listed per "
               "track."),
    Capability("discover_instruments", OFFLINE, "Scan of installed VST3 bundles and Steinberg content folders",
               "Licence state cannot be read by third-party software; only installation is detected."),
    Capability("configure_routing", UNSUPPORTED, "—", "Not exposed by MIDI Remote."),
    Capability("add_insert_effect", UNSUPPORTED, "—", "Plugins cannot be inserted via MIDI Remote. Parameters of "
               "already-inserted effects are reachable through the selected channel's insert slots."),
    Capability("set_effect_parameter", UNSUPPORTED, "—", "Not implemented in v1.0: insert-slot parameter order is "
               "plugin-specific. Channel EQ (channel_eq) is supported natively."),
    Capability("save_project", EXPERIMENTAL, "Key command File/'Save'", "Saves the current project in place "
               "(Cubase keeps its own .bak). Requires confirm=true.", ("midi_remote",)),
    Capability("export_mixdown", PLUGIN, "Real-time capture of the master bus by the BUB LEON Link plugin while "
               "BUB LEON plays the range", "Offline 'Export Audio Mixdown' is not automatable; capture is "
               "sample-identical to playback.", ("plugin", "midi_remote")),
    Capability("undo_operation", NATIVE, "Key command Edit/'Undo' for host actions; BUB LEON keeps its own "
               "version history for musical content", "", ("midi_remote",)),
    # ----- mixer
    Capability("get_mixer_state", NATIVE, "Mixer bank zone value feedback (title, volume, pan, mute, solo)", "",
               ("midi_remote",)),
    Capability("set_track_volume", NATIVE, "Closed loop: set fader, read Cubase's displayed dB, correct until "
               "within 0.1 dB", "", ("midi_remote",)),
    Capability("set_track_pan", NATIVE, "Pan value binding with display read-back", "", ("midi_remote",)),
    Capability("mute_track", NATIVE, "Mute value binding with read-back", "", ("midi_remote",)),
    Capability("solo_track", NATIVE, "Solo value binding with read-back", "", ("midi_remote",)),
    Capability("set_master_volume", NATIVE, "Output channel bank zone", "", ("midi_remote",)),
    Capability("set_send_level", NATIVE, "Selected channel sends (select channel, then send slot level)",
               "Sends must already be routed.", ("midi_remote",)),
    Capability("channel_eq", NATIVE, "Selected channel EQ bands (gain/frequency/Q/on)", "", ("midi_remote",)),
    Capability("sidechain_compression", UNSUPPORTED, "—", "Routing a sidechain is not exposed. BUB LEON's "
               "arrangement already keeps sub notes off the kick (MIDI-level ducking)."),
    Capability("automation_write", INDIRECT, "MIDI CC automation (filter, expression, modulation, pitch bend) "
               "inside the SMF parts", "Mixer automation can be recorded live in Cubase while BUB LEON moves a "
               "fader in Write mode (manual arm).", ("user_import",)),
    # ----- transport
    Capability("transport_play", NATIVE, "Transport start binding, state read back", "", ("midi_remote",)),
    Capability("transport_stop", NATIVE, "Transport stop binding, state read back", "", ("midi_remote",)),
    Capability("transport_record", NATIVE, "Transport record binding (confirm=true)", "", ("midi_remote",)),
    Capability("transport_rewind_forward", NATIVE, "Rewind / forward bindings", "", ("midi_remote",)),
    Capability("transport_cycle", NATIVE, "Cycle on/off binding", "", ("midi_remote",)),
    Capability("transport_position", EXPERIMENTAL, "Transport locator display read-back", "Available in recent "
               "MIDI Remote API versions; reported as unknown if Cubase does not send it.", ("midi_remote",)),
    Capability("seek_to_section", EXPERIMENTAL, "To Project Start + Locate Next Marker × n (key commands)",
               "Needs the section markers imported with the MIDI file.", ("midi_remote",)),
    Capability("seek_to_bar", UNSUPPORTED, "—", "No documented call positions the cursor at an arbitrary bar. "
               "Section starts are reachable via markers."),
    Capability("set_locators", EXPERIMENTAL, "Locate to section markers + Set Left/Right Locator key commands",
               "Only section boundaries; arbitrary bars are unsupported.", ("midi_remote",)),
    # ----- analysis / library (fully local)
    Capability("scan_sample_library", OFFLINE, "Recursive scan + audio analysis + SQLite index"),
    Capability("analyze_mix", OFFLINE, "BS.1770-4 / EBU R128 analysis of a WAV/AIFF/FLAC file or plugin capture"),
    Capability("live_metering", PLUGIN, "BUB LEON Link plugin streams LUFS/true-peak/correlation/bands over UDP "
               "localhost", "", ("plugin",)),
    Capability("ui_automation", UNSUPPORTED, "—", "Windows UI Automation of Cubase is not implemented in v1.0. "
               "It would be opt-in only (Settings → Permissions)."),
]

BY_NAME = {c.operation: c for c in MATRIX}


def matrix_dicts() -> list[dict]:
    return [asdict(c) for c in MATRIX]


def to_markdown() -> str:
    lines = ["| Operation | Status | Method | Notes |", "|---|---|---|---|"]
    for c in MATRIX:
        lines.append(f"| `{c.operation}` | **{c.status}** | {c.method} | {c.notes} |")
    return "\n".join(lines)
