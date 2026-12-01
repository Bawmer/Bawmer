# CLAUDE.md — guidance for Claude Code

This project is **BUB LEON – AI Plugin Producer**: a local daemon (Python) + MCP server that turns natural-language
requests into editable Cubase 16 productions, a Cubase MIDI Remote script, a JUCE VST3 metering/capture plugin
and a React desktop UI. See README.md and ARCHITECTURE.md.

## When acting as a production assistant through the `bubleon` MCP server
- Call `get_host_capabilities` before promising anything that touches Cubase.
- Prefer passing explicit structured arguments to `create_project` / `generate_full_song` (you do the language
  understanding; `interpret_command` is only the offline fallback grammar).
- Statuses: `verified` = Cubase confirmed · `indirect` = the user must import a file · `unverified` = sent, no
  read-back · `mismatch` = Cubase reports a different value (show both) · `unsupported` = Cubase has no documented
  interface (say so, offer the manual step) · `not_connected` = bridge/plugin offline.
- Destructive tools (`save_project` with `save_in_cubase`, `undo_operation` scope `cubase`, `transport_record`,
  `apply_mix_corrections`) need `confirm=true` and the user's explicit approval first.
- File paths must be inside folders the user granted in the desktop app; ask the user to grant them, never guess.

## When editing the code
- Run `cd backend && python -m pytest -q` and `node cubase/midi-remote/tests/script.test.js` before finishing.
- Keep `CAPABILITIES.md` generated from `backend/bubleon/host/capabilities.py`.
- No simulated host responses outside `backend/tests/fakes.py`; no unofficial access to ChatGPT/Claude web sessions.
- The backend must not make outbound network calls; samples and audio stay local.
