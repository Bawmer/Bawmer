# BUB LEON – AI Plugin Producer v1.0

**Imagine. Command. Produce.** — one natural-language request becomes a complete, fully editable production for
Steinberg **Cubase 16** (Windows 10/11 x64), driven by **OpenAI Codex** and **Anthropic Claude Code** through one
shared local **MCP** server.

```
"Create a dark melodic techno track at 128 BPM in F minor using my personal drum samples"
        │  Codex / Claude Code (MCP)  ·  Desktop Control Center
        ▼
BUB LEON daemon ── composition engine ── arrangement ── sample library ── mix analysis
        │                │                                            ▲
        │   Standard MIDI File (tracks, notes, CC, tempo, key, markers)│ BS.1770 / EBU R128
        ▼                ▼                                            │
Cubase 16 ◄── MIDI Remote script (transport, mixer, read-back) ── BUB LEON Link VST3 (meters, capture)
```

## What it does — honestly

| Area | Status |
|---|---|
| Interpret a request → genre, tempo, key, length, structure, progression, roles | ✅ deterministic, any genre (profiles are starting points, unknown genres are synthesised) |
| Compose drums, percussion, bass, sub, chords, pads, stabs, plucks, arps, lead, counter-melody, FX, atmospheres | ✅ seeded & reproducible, in key, voice-led, motif development, call & response, kick/bass interaction, fills, build-up rolls, humanisation, swing, CC automation, 808 glides |
| Full arrangement with sections, energy curve, progressive layering, tension gaps, colour-coded markers | ✅ |
| Personal sample library: recursive scan, classification (name + audio), BPM/key/level/spectrum/transient analysis, similarity, favourites/exclusions, SQLite | ✅ originals are opened read-only |
| Drum stems rendered sample-accurately from your one-shots | ✅ |
| Tracks appear in Cubase | ↪ **indirect**: import the generated MIDI file (one action). No documented Cubase API creates tracks. |
| Mixer: volume / pan / mute / solo / output / channel EQ with Cubase **read-back** | ✅ implemented via the documented MIDI Remote API; closed-loop fader setting until Cubase *displays* the requested dB. Awaiting confirmation on a Cubase 16 install (`verified_on_host`). |
| Transport: play / stop / record / cycle; jump to sections; locators at section boundaries | ✅ / experimental (key-command names). Arbitrary bar positioning: **unsupported** (no API). |
| Load instruments, select presets, insert effects, routing, sidechain | ❌ **unsupported** in Cubase's documented interfaces — BUB LEON recommends instrument + preset per track instead |
| Mixdown → analysis: integrated / short-term / momentary LUFS, LRA, true peak, RMS, crest, PLR, DR, 7 bands, correlation, mono compatibility, clipping, transients; genre profiles & reference tracks; approved corrections | ✅ analysis verified against BS.1770 / EBU test cases; automatic capture via the BUB LEON Link plugin |
| Codex + Claude Code on the same project | ✅ one streamable-HTTP MCP endpoint (plus a stdio proxy) |

Every tool result carries a `status`: `verified` (Cubase confirmed), `mismatch`, `unverified`, `indirect`,
`dry_run`, `not_connected`, `unsupported`, `error`. Nothing is simulated. Full matrix: [CAPABILITIES.md](CAPABILITIES.md).

## Repository layout

```
bub-leon/
├─ backend/            Python 3.11+ package `bubleon` (daemon, MCP server, engines, tests)
│  └─ bubleon/
│     ├─ engine/       theory · genres · arrangement · midi_gen · midifile · prompt_parser
│     ├─ samples/      features · classify · library (SQLite) · render (stems)
│     ├─ audio/        loudness (BS.1770) · analysis · preview synth · io
│     ├─ host/         capabilities · protocol · bridge (MIDI Remote) · cubase adapter · plugin_link · instruments
│     ├─ service.py    one in-process owner of all state      tools.py   typed tool registry (MCP + REST)
│     ├─ mcp_server.py MCP over streamable HTTP / stdio proxy  api.py     FastAPI + WebSocket + UI
│     └─ security.py   token, path allowlist, transaction log, confirmations
├─ cubase/midi-remote/ BubLeon_Bridge.js (MIDI Remote API v1) + Node test harness
├─ plugin/             BUB LEON Link VST3 (C++20, JUCE 8) + header-only meter DSP + tests
├─ desktop/            Desktop Control Center (React + TypeScript + Vite)
├─ installer/          Inno Setup script, launcher
├─ scripts/            build.ps1 (Windows, reproducible) · build.sh
├─ config/             Codex and Claude Code MCP config examples
└─ docs/               setup, MCP, troubleshooting, examples, acceptance report, roadmap
```

## Quick start (Windows 10/11)

Installer: run `BubLeon-Setup-1.0.0.exe` (built by CI or `scripts/build.ps1 -Installer`), then follow the
setup wizard. From source:

```powershell
cd bub-leon\backend
py -3.12 -m venv .venv; .\.venv\Scripts\Activate.ps1
pip install -e ".[cubase,dev]"
cd ..\desktop; npm ci; npm run build; cd ..\backend      # UI is served by the daemon
bubleon install-midi-remote                              # copies the Cubase script
bubleon serve                                            # http://127.0.0.1:47800  (MCP: /mcp)
```

1. **loopMIDI**: create ports `BUB LEON Bridge In` and `BUB LEON Bridge Out`.
2. **Cubase**: Studio › MIDI Remote Manager › Reload Scripts → add *BubLeon – Bridge*.
3. **Plugin**: copy `BUB LEON Link.vst3` to `C:\Program Files\Common Files\VST3`, insert it on the Stereo Out.
4. **AI clients**: `bubleon mcp-config` prints the Codex and Claude Code configuration — see [docs/MCP_SETUP.md](docs/MCP_SETUP.md).

Offline use works without Cubase: `bubleon generate "afro house 122 bpm" --preview`, `bubleon analyze mix.wav`.

## Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) — components, data flow, protocols, security model
- [CAPABILITIES.md](CAPABILITIES.md) — every Cubase operation and how (or whether) it is implemented
- [docs/CUBASE_SETUP.md](docs/CUBASE_SETUP.md) · [docs/MCP_SETUP.md](docs/MCP_SETUP.md) · [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md)
- [docs/EXAMPLES.md](docs/EXAMPLES.md) — production commands and the tool calls they map to
- [docs/ACCEPTANCE.md](docs/ACCEPTANCE.md) — acceptance tests A–G with PASS / BLOCKED evidence
- [docs/ROADMAP.md](docs/ROADMAP.md) — phases 1–5 and what remains
- [AGENTS.md](AGENTS.md) (Codex) · [CLAUDE.md](CLAUDE.md) (Claude Code) — guidance for AI agents

## Tests

```bash
cd backend && python -m pytest -q                 # 112 tests: engine, standards, samples, security, bridge, service, REST, MCP
node cubase/midi-remote/tests/script.test.js       # MIDI Remote script against a mock API module
cd plugin && cmake -B build && cmake --build build && ctest --test-dir build   # meter DSP (+ VST3 build)
cd desktop && npm run build                         # UI typecheck + bundle
```
