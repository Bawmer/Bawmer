# Bubleon Producer

Connects **Claude Code** and **Codex** to your open **Ableton Live 12.3+** set over MCP.
Describe what you want in plain language; every AI action is one undo step, AI material is
marked `BL·`, and nothing of yours is ever deleted.

```
Claude Code / Codex ──stdio MCP──► blp-core (Python 3.11+) ──TCP 127.0.0.1:9911──► Remote Script "BubleonProducer" (inside Live)
```

## Install (Windows 11 / macOS)

```bash
uv tool install bubleon-producer        # or: uvx bubleon-producer …
bubleon-producer install-script         # copies the Remote Script into your User Library
```
Restart Live → **Settings → Link, Tempo & MIDI → Control Surface: BubleonProducer**.
Live's status bar shows `Bubleon Producer: waiting for client on :9911`.

```bash
bubleon-producer doctor                 # checks packages, script, connection, capabilities
```

### Hook up your agent
```bash
claude mcp add --scope user bubleon -- uvx bubleon-producer serve --client claude-code
```
```toml
# ~/.codex/config.toml
[mcp_servers.bubleon]
command = "uvx"
args = ["bubleon-producer", "serve", "--client", "codex"]
```
Both agents read `AGENTS.md` (Claude Code via `CLAUDE.md` → `@AGENTS.md`, or the skill in
`skills/bubleon-producer/`). Only one agent writes at a time; the other is read-only until the
lease is released or idles out (60 s).

## Config — `~/.bubleon/config.toml`
| key | default | meaning |
|---|---|---|
| `autonomy` | `"plan"` | `plan`: >3 changes need an approved plan · `auto`: run directly |
| `ai_color` | `0x00BFAE` | color of `BL·` tracks/clips/scenes |
| `port` | `9911` | Remote Script port (also `BLP_PORT`) |
| `udp_port` / `udp_device_port` | `9912` / `9913` | OSC between blp-core and the M4L devices |
| `capture_method` | `"auto"` | `auto` (BLP Capture if on Main, else fallback) · `m4l` · `fallback` |
| `preroll_bars` | `1.0` | pre-roll played and discarded before every capture |
| `target_profile` | `"streaming"` | `streaming` −14/−1 · `loud-streaming` −9/−1 · `club` −7.5/−0.5 |
| `preferred_plugins` | `[]` | your mastering plugins, offered first |
| `splice_folder` | `""` | local Splice downloads, if Live exposes no Splice browser node |
| `[guard]` | see file | auto-guard tolerances |

Data lives in `~/.bubleon/` (journal, plans, measurements, captures, cache, models).
Journal: `~/.bubleon/journal/<set>/<date>.jsonl`.

## Capture (measurements need real-time playback)
`install-script` also installs **BLP Capture** (Max for Live). Put it **last on Main**. Without Max
(Live Standard), captures use a `BL·CAPTURE` audio track with input *Resampling*, recorded into its
own clip slot and cleaned up afterwards. See [m4l/README.md](m4l/README.md).

## Tools
Session/read: `status` `capabilities` `get_set_overview` `get_track` `get_clip_notes`
`get_device_chain` `get_device_params` `get_locators` `get_selection` `lease` `journal_tail`
Edit: `create_track` `create_clip` `create_scene` `write_notes` `modify_notes`
`duplicate_to_arrangement` `set_mixer` `set_device_param` `bypass_device` `load_device`
`load_sample` `set_clip_audio` `write_clip_envelope` `set_locator` `set_song` `rename_color`
`delete_ai_object` (BL· only)
Plans/history: `propose_plan` `apply_plan` `get_plan` `revert_last`
Measure/mix/master: `capture` `measure` `compare` `measured_change` `mix_pass` `master_pass` `mix_report`
Jobs: `job_status` `job_result`
Escape hatch: `lom_get` `lom_set` `lom_call` (whitelisted roots, destructive names blocked, no exec)

Roadmap: [docs/MILESTONES.md](docs/MILESTONES.md).

## Development
```bash
uv venv && uv pip install -e ".[dev]"
pytest                                   # fake-LOM unit tests + TCP end-to-end + DSP accuracy
bubleon-producer debug send song.overview '{"depth":1}'
bubleon-producer debug send reload       # hot-reload handlers inside Live
```
Remote Script source: `src/blp_core/remote_script/BubleonProducer/` (standard library only;
all LOM access on Live's main thread via `update_display`). Live's log:
Win `%APPDATA%\Ableton\Live 12.x\Preferences\Log.txt`, mac `~/Library/Preferences/Ableton/Live 12.x/Log.txt`.
