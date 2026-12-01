# Troubleshooting

| Symptom | Cause / fix |
|---|---|
| Sidebar: *Cubase (MIDI Remote) offline*, Settings shows "python-rtmidi not installed" | `pip install "bubleon[cubase]"` (the installer ships it). |
| "MIDI port 'BUB LEON Bridge In' not found" | Create both loopMIDI ports with the exact names; restart `bubleon serve`. Names can be changed in Settings (`midi_in_port`/`midi_out_port`). |
| Bridge online in Settings but tools say `not_connected` | Cubase project closed, or the MIDI Remote surface is deactivated. Reopen the project; check Studio › MIDI Remote Manager. |
| `set_track_volume` → `error: No Cubase mixer channel matches` | The track was not imported yet or is outside the first 64 channels. The response lists the names Cubase reported. |
| `unverified` results | Cubase acknowledged but sent no value feedback within the timeout (e.g. heavy CPU load). Retry, or check the value in Cubase. |
| `mismatch` on a fader | Cubase refused/limited the value (e.g. channel in automation Read mode). Disable Read automation for that channel. |
| "Play the second drop" → `mismatch` | Section markers missing: enable *Import Markers* before importing the MIDI file, or re-import. |
| Key-command operations do nothing | Key command names can differ between Cubase versions/languages; they are marked `experimental`. Use an English UI or report the names from Studio › Key Commands. |
| `export_mixdown` → `not_connected` | Insert BUB LEON Link on the Stereo Out *and* have the bridge online. Alternative: File › Export › Audio Mixdown into the project's `captures` folder, then `analyze_mix`. |
| `permission_denied` for a path | Grant the folder in Settings › Permissions (sample folders are read-only; reference/mixdown folders via "Grant read"). AI clients cannot grant folders. |
| UI says "UI not built" | `cd desktop && npm ci && npm run build`. |
| UI 401 / "Not authorised" in dev mode (`npm run dev`) | Paste the token from `%APPDATA%\BubLeon\api_token` in Settings › Token. |
| WebSocket offline in the UI | Install `websockets` (`pip install websockets`); uvicorn needs it for `/ws`. |
| Port 47800 in use | `bubleon serve --port 47810` and update the MCP URL. |
| Plugin shows "rejected command with invalid token" | The plugin reads `%APPDATA%\BubLeon\api_token`; set `BUBLEON_HOME` identically for Cubase and the daemon if you moved it. |
| "Unfinished operations" in Diagnostics | The daemon stopped during an operation. Check the project version history (`undo_operation`) and the Cubase state. |
