# Connecting OpenAI Codex and Anthropic Claude Code

BUB LEON exposes one MCP endpoint inside the daemon: **`http://127.0.0.1:47800/mcp`** (streamable HTTP).
Both clients connect to it at the same time and share the same project, sample index and Cubase connection.
Authentication uses the official mechanism of each client (a bearer header); no web-session access is involved.

## 1. Start the daemon and get the token
```powershell
bubleon serve            # or start "BUB LEON" from the Start menu
type %APPDATA%\BubLeon\api_token
setx BUBLEON_TOKEN "<paste token>"     # new terminals inherit it
```
`bubleon mcp-config` prints ready-made snippets for your installation.

## 2. OpenAI Codex
`~/.codex/config.toml` (see `config/codex.config.toml`):
```toml
[mcp_servers.bubleon]
url = "http://127.0.0.1:47800/mcp"
bearer_token_env_var = "BUBLEON_TOKEN"
tool_timeout_sec = 600
```
Stdio alternative (the proxy forwards every call to the daemon and reads the token file itself):
```toml
[mcp_servers.bubleon]
command = "C:\\Program Files\\BUB LEON\\python\\python.exe"
args = ["-m", "bubleon", "mcp-stdio"]
```

## 3. Claude Code
```bash
claude mcp add --scope user --transport http bubleon http://127.0.0.1:47800/mcp \
  --header "Authorization: Bearer $BUBLEON_TOKEN"
claude mcp list          # expect: bubleon … (HTTP) - ✓ Connected
```
Or commit `config/claude.mcp.json` as `.mcp.json` in a project (Claude Code expands `${BUBLEON_TOKEN}`).
Stdio alternative: `claude mcp add bubleon -- "C:\Program Files\BUB LEON\python\python.exe" -m bubleon mcp-stdio`.

## 4. Check
- Desktop app sidebar shows **Codex (MCP)** / **Claude Code (MCP)** as connected after their first tool call.
- Ask either client: "call get_host_capabilities".

## Tools (47)
`get_host_capabilities, get_project_state, plan_production, create_project, generate_full_song, get_job,
cancel_job, create_track, generate_midi, regenerate_part, edit_arrangement, create_arrangement, import_midi,
import_audio, scan_sample_library, search_samples, analyze_sample, set_sample_flags, replace_sample, set_tempo,
set_time_signature, create_marker, load_instrument, select_preset, discover_instruments, get_mixer_state,
set_track_volume, set_track_pan, mute_track, solo_track, apply_initial_mix, set_channel_eq, add_insert_effect,
set_effect_parameter, create_automation, set_locators, transport_play, transport_stop, transport_seek,
transport_record, export_mixdown, analyze_mix, apply_mix_corrections, verify_project, save_project,
undo_operation, interpret_command`

All input schemas are strict (`additionalProperties: false`, ranges, enums) — `GET /api/tools` returns them.
Tool annotations mark read-only and destructive tools. Every call is validated, time-limited and logged to
`%APPDATA%\BubLeon\logs\transactions.jsonl`.
