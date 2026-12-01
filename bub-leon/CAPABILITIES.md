# BUB LEON — Cubase 16 capability matrix

This file is generated from `backend/bubleon/host/capabilities.py` (the single source of truth that the
`get_host_capabilities` MCP tool also returns). A test fails if the two drift apart.

## How BUB LEON reaches Cubase

| Mechanism | What it can do | What it cannot do |
|---|---|---|
| **MIDI Remote API v1** (documented JavaScript API; BUB LEON driver script + 2 loopMIDI ports) | Transport (play/stop/record/cycle/rewind/forward), mixer channels of the active project (title, volume, pan, mute, solo, select), output channel volume, selected-channel EQ and sends, key commands (locate markers, set locators, undo, save), value **read-back** of everything it binds | Create tracks, load plugins/presets, write tempo, edit events, route channels, insert effects, export audio |
| **Standard MIDI File import** (one user action) | Tracks with names, all notes/velocities/lengths, CC automation, pitch bend, tempo, time signature, key signature, section markers | — (content is fully editable in Cubase afterwards) |
| **BUB LEON Link VST3** (on the Stereo Out) | Live BS.1770 metering, real-time capture of the master bus to WAV for analysis | Anything outside its own audio stream — the VST3 SDK gives plugins no project access |
| **Local backend** | Composition, arrangement, sample database, mix analysis, reports | — |
| Windows UI Automation | Not implemented in v1.0 (would be opt-in) | — |

Status legend: **native** = documented MIDI Remote API with read-back · **indirect** = via an imported file ·
**plugin** = BUB LEON Link · **offline** = backend only · **experimental** = documented mechanism whose exact
behaviour on Cubase 16 (e.g. a key-command name) is not yet confirmed · **unsupported** = no documented
interface; the tool returns `unsupported` with the manual alternative.

Counts: experimental 5, indirect 11, native 14, offline 4, plugin 2, unsupported 11.

At runtime `get_host_capabilities` adds `available_now` (is the needed connection up?) and
`verified_on_host` (has a set → read-back round trip succeeded on *this* machine?).

## Matrix

| Operation | Status | Method | Notes |
|---|---|---|---|
| `create_project` | **indirect** | Opening/importing the generated Standard MIDI File creates a new project/tracks | Cubase: File > Import > MIDI File (or open the .mid). No API creates a project. |
| `create_track` | **indirect** | One SMF track per part; Cubase creates a MIDI or instrument track per SMF track | Enable Preferences > MIDI > MIDI File > 'Import to Instrument Tracks' for instrument tracks. |
| `create_audio_track` | **indirect** | Rendered WAV stems are dropped into the project | Drag the stems folder into the project at bar 1. |
| `create_group_channel` | **unsupported** | — | Not exposed by MIDI Remote. Use a BUB LEON project template that already contains Drums/Music/FX groups. |
| `create_fx_channel` | **unsupported** | — | Not exposed by MIDI Remote. Use the BUB LEON template. |
| `rename_track` | **indirect** | Track names come from the SMF track-name meta event | Names are verified after import by reading channel titles via MIDI Remote. |
| `color_track` | **unsupported** | — | MIDI Remote can read channel colours but not set them. Section colours are applied in BUB LEON's own timeline. |
| `import_audio` | **indirect** | WAV files written to the project's Stems folder |  |
| `import_midi` | **indirect** | Standard MIDI File type 1 with tempo, time signature, key and markers |  |
| `generate_midi` | **offline** | BUB LEON composition engine (deterministic seeds) |  |
| `duplicate_move_resize_events` | **indirect** | Applied in BUB LEON's project model and re-exported as a new MIDI file version | Cubase event editing is not exposed by any API. |
| `set_tempo` | **indirect** | Tempo meta event in the SMF (Cubase asks to import the tempo track) | MIDI Remote cannot write the tempo. |
| `set_time_signature` | **indirect** | Time-signature meta event in the SMF |  |
| `create_marker` | **indirect** | Marker meta events in the SMF (one per section) | Cubase imports SMF markers into a marker track when 'Import Markers' is enabled in the MIDI File preferences. |
| `insert_marker_at_cursor` | **experimental** | Key command Transport/'Insert Marker' via MIDI Remote command binding | Key-command name to be confirmed on Cubase 16. |
| `load_instrument` | **unsupported** | — | No documented interface loads a VST instrument. BUB LEON recommends an instrument + preset per track and ships a template with them preloaded. |
| `select_preset` | **unsupported** | — | Preset loading is not exposed. Recommendations are listed per track. |
| `discover_instruments` | **offline** | Scan of installed VST3 bundles and Steinberg content folders | Licence state cannot be read by third-party software; only installation is detected. |
| `configure_routing` | **unsupported** | — | Not exposed by MIDI Remote. |
| `add_insert_effect` | **unsupported** | — | Plugins cannot be inserted via MIDI Remote. Parameters of already-inserted effects are reachable through the selected channel's insert slots. |
| `set_effect_parameter` | **unsupported** | — | Not implemented in v1.0: insert-slot parameter order is plugin-specific. Channel EQ (channel_eq) is supported natively. |
| `save_project` | **experimental** | Key command File/'Save' | Saves the current project in place (Cubase keeps its own .bak). Requires confirm=true. |
| `export_mixdown` | **plugin** | Real-time capture of the master bus by the BUB LEON Link plugin while BUB LEON plays the range | Offline 'Export Audio Mixdown' is not automatable; capture is sample-identical to playback. |
| `undo_operation` | **native** | Key command Edit/'Undo' for host actions; BUB LEON keeps its own version history for musical content |  |
| `get_mixer_state` | **native** | Mixer bank zone value feedback (title, volume, pan, mute, solo) |  |
| `set_track_volume` | **native** | Closed loop: set fader, read Cubase's displayed dB, correct until within 0.1 dB |  |
| `set_track_pan` | **native** | Pan value binding with display read-back |  |
| `mute_track` | **native** | Mute value binding with read-back |  |
| `solo_track` | **native** | Solo value binding with read-back |  |
| `set_master_volume` | **native** | Output channel bank zone |  |
| `set_send_level` | **native** | Selected channel sends (select channel, then send slot level) | Sends must already be routed. |
| `channel_eq` | **native** | Selected channel EQ bands (gain/frequency/Q/on) |  |
| `sidechain_compression` | **unsupported** | — | Routing a sidechain is not exposed. BUB LEON's arrangement already keeps sub notes off the kick (MIDI-level ducking). |
| `automation_write` | **indirect** | MIDI CC automation (filter, expression, modulation, pitch bend) inside the SMF parts | Mixer automation can be recorded live in Cubase while BUB LEON moves a fader in Write mode (manual arm). |
| `transport_play` | **native** | Transport start binding, state read back |  |
| `transport_stop` | **native** | Transport stop binding, state read back |  |
| `transport_record` | **native** | Transport record binding (confirm=true) |  |
| `transport_rewind_forward` | **native** | Rewind / forward bindings |  |
| `transport_cycle` | **native** | Cycle on/off binding |  |
| `transport_position` | **experimental** | Transport locator display read-back | Available in recent MIDI Remote API versions; reported as unknown if Cubase does not send it. |
| `seek_to_section` | **experimental** | To Project Start + Locate Next Marker × n (key commands) | Needs the section markers imported with the MIDI file. |
| `seek_to_bar` | **unsupported** | — | No documented call positions the cursor at an arbitrary bar. Section starts are reachable via markers. |
| `set_locators` | **experimental** | Locate to section markers + Set Left/Right Locator key commands | Only section boundaries; arbitrary bars are unsupported. |
| `scan_sample_library` | **offline** | Recursive scan + audio analysis + SQLite index |  |
| `analyze_mix` | **offline** | BS.1770-4 / EBU R128 analysis of a WAV/AIFF/FLAC file or plugin capture |  |
| `live_metering` | **plugin** | BUB LEON Link plugin streams LUFS/true-peak/correlation/bands over UDP localhost |  |
| `ui_automation` | **unsupported** | — | Windows UI Automation of Cubase is not implemented in v1.0. It would be opt-in only (Settings → Permissions). |

## Verification status of the native path

The MIDI Remote script and the backend's closed-loop logic are tested automatically:
`cubase/midi-remote/tests/script.test.js` runs the real script against a mock of the API module, and
`backend/tests/test_bridge.py` runs the real bridge/adapter against a test double that behaves like the script.
Neither replaces a run inside Cubase 16. Until a user's machine reports `verified_on_host`, treat native
operations as *implemented, awaiting host verification* — see `docs/ACCEPTANCE.md`.
