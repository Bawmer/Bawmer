# Milestones

| # | Scope | Status |
|---|-------|--------|
| **M1** | Remote Script (socket thread → main-thread pump, JSON-RPC 2.0, capability probe, version handshake, status bar, hot reload, single-writer lease, undo grouping), blp-core (`serve`, `install-script`, `doctor`, `debug send`), session/read/edit tools, guarded `lom_*`, plan-first gate + `propose_plan`/`apply_plan`, Ctrl+S gate, journal, `revert_last`, measurement engine (`measure`, `compare`, auto-guard verdict), AGENTS.md / CLAUDE.md / skill, tests | **done** |
| **M2** | Capture: BLP Capture M4L device (`sfrecord~`, UDP meters) + no-Max `BL·CAPTURE` resampling fallback; `capture(window)` with 1-bar pre-roll; per-track meter sampling; auto-guard revert (exact inverse batch); `measured_change`; `mix_pass`, `master_pass` (chain after user devices, `preferred_plugins` first), `mix_report` | **done** |
| M3 | Library indexer (SQLite: packs, user library, Live browser walk chunked ≤20 ms/tick, plugins, Splice browser node or local folder), `search_library`, `list_plugins`, `list_packs`, `quick_loop`, `shuffle`, `shuffle_back`, BLP Panel M4L device | next |
| M4 | `analyze_reference` (BPM/downbeats, key, sections, energy, groove, loudness) → Reference Blueprint; `build_from_reference`; originality check (DTW + n-gram) | |
| M5 | `create_sample_pack` (Demucs `[stems]`, loops/one-shots/vocal phrases, naming, `pack.json`, rights tags) | |
| M6 | `plan_arrangement_from_loop`, sound-shaping mapping tables (`mappings/*.yaml`), macOS polish | |

## Open items to verify on real Live 12.3
- `Song.begin_undo_step/end_undo_step` availability (probed; falls back to per-primitive undo).
- `Track.create_midi_clip`, `Track.create_audio_clip`, `ClipSlot.create_audio_clip`, `Track.insert_device` (probed).
- A Splice browser root in 12.3 (probed by attribute name and by node name).
- Set name for the journal (`song.name` / document name; falls back to `untitled-set`).
- `ClipSlot.fire(record_length=…)` and the Resampling input for the BL·CAPTURE fallback; whether a
  recording and its deletion are exactly one undo step each (journal assumes 3 steps per fallback capture).
- Max: `sfrecord~` picks WAV from the `.wav` extension and accepts `samptype float32`; the generated
  `.amxd` container loads (else use the 3-step fallback in m4l/README.md).
- `output_meter_left/right` treated as linear amplitude for per-track peak dBFS (approximate).
- Stock device parameter names/value items (EQ Eight "1 Filter Type A", Limiter "Ceiling"/"Gain",
  Glue "Threshold", Utility "Bass Mono"); uncertain ones are marked optional and skipped if absent.
