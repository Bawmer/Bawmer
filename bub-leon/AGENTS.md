# AGENTS.md — guidance for OpenAI Codex

## Using BUB LEON as a tool (MCP)
Connect to the shared endpoint (`docs/MCP_SETUP.md`). Then:

1. `get_host_capabilities` first — it tells you what is possible *right now* (Cubase connected? plugin present?).
2. Produce: `create_project` (synchronous) or `generate_full_song` (job; poll `get_job`). Pass structured
   arguments you inferred from the user's words (genre, bpm, key, minutes, progression, roles, seed).
3. The user imports the returned MIDI file into Cubase (status `indirect`). Then `verify_project`,
   `apply_initial_mix`.
4. Edit musically with `regenerate_part`, `edit_arrangement`, `replace_sample`, `create_automation`, `create_marker`.
5. Mix with `get_mixer_state`, `set_track_volume`, `set_track_pan`, `mute_track`, `solo_track`, `set_channel_eq`.
6. Analyse with `export_mixdown` (plugin capture) or `analyze_mix` (file), then `apply_mix_corrections` with
   `confirm=true` **only after the user approved the listed recommendations**.

Rules: report statuses truthfully — only `verified` means Cubase confirmed. Explain `unsupported` results and offer
the manual alternative from the message. Never retry destructive tools with `confirm=true` on your own initiative.
Use `dry_run=true` to preview.

## Working on this repository
- Backend: `cd backend && pip install -e ".[dev]" && python -m pytest -q` (must stay green).
- MIDI Remote script: `node cubase/midi-remote/tests/script.test.js`.
- Plugin: `cd plugin && cmake -B build && cmake --build build && ctest --test-dir build`.
- UI: `cd desktop && npm ci && npm run build` (outputs into `backend/bubleon/ui`).
- `host/capabilities.py` is the single source of truth; regenerate `CAPABILITIES.md` when it changes
  (`tests/test_docs.py` enforces it).
- Never add code that fabricates host state. Test doubles live only in `backend/tests/fakes.py`.
- Do not invent Cubase APIs. If something needs a MIDI Remote feature, cite the API object you use and mark it
  `experimental` until confirmed on a Cubase install.
