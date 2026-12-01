# Architecture

## Principles

1. **Only documented interfaces.** Cubase is reached through the MIDI Remote API v1, Standard MIDI File import and
   a VST3 plugin's own audio stream. No reverse-engineered APIs, no assumptions that a plugin can reach the host.
2. **Read-back or it didn't happen.** Host values in BUB LEON are only ever written by Cubase's own feedback
   callbacks. Requested and confirmed values are reported side by side.
3. **One state, many clients.** A single daemon owns project, library and host connection. Codex, Claude Code and
   the desktop UI are views onto it.
4. **AI output is untrusted input.** Every tool call is schema-validated, range-clamped, path-checked, logged, and
   destructive actions require `confirm=true`.

## Components (the twelve modules of the brief)

| # | Module | Implementation |
|---|---|---|
| 1 | BUB LEON VST3 plugin | `plugin/` — *BUB LEON Link*: bit-transparent pass-through, BS.1770 meters (`dsp/include/bubleon/Meters.h`), lock-free master capture to WAV, UDP link |
| 2 | Desktop Control Center | `desktop/` — React/TS, served by the daemon; opened as an app window (Edge app mode) by the launcher |
| 3 | Local MCP server | `backend/bubleon/mcp_server.py` — streamable HTTP at `/mcp` inside the daemon; `mcp-stdio` proxy |
| 4 | Cubase host integration adapter | `host/cubase.py` (operations + verification), `host/bridge.py` (SysEx over MIDI), `cubase/midi-remote/…/BubLeon_Bridge.js` |
| 5 | AI music composition engine | `producer.py` (16-step pipeline), `engine/prompt_parser.py`, `engine/genres.py` |
| 6 | MIDI generation engine | `engine/midi_gen.py`, `engine/theory.py`, `engine/midifile.py` |
| 7 | Sample library database | `samples/library.py` (SQLite), `features.py`, `classify.py`, `render.py` |
| 8 | Arrangement engine | `engine/arrangement.py` |
| 9 | Audio analysis engine | `audio/loudness.py`, `audio/analysis.py` |
| 10 | Mixer control engine | `host/cubase.py` closed-loop setters, `service.py` mix intent / initial mix / corrections |
| 11 | Project state manager | `project.py` — versioned JSON, undo, never-overwrite exports |
| 12 | Security & permission manager | `security.py` + `api.py` middleware |

## Process view

```
┌──────────── Codex ────────────┐  ┌──────── Claude Code ────────┐   ┌──── Desktop UI (browser/app window) ───┐
│ MCP streamable HTTP + Bearer  │  │ MCP HTTP (or stdio proxy)   │   │ REST /api/* + WebSocket /ws (token)    │
└───────────────┬───────────────┘  └──────────────┬──────────────┘   └───────────────────┬───────────────────┘
                └────────────────────┬─────────────┴──────────────────────────────────────┘
                                     ▼  127.0.0.1:47800
                     ┌──────────────── BUB LEON daemon (Python) ────────────────┐
                     │ tools.py registry → service.py → producer / engines      │
                     │ ProjectStore · SampleLibrary(SQLite) · TransactionLog    │
                     │ CubaseAdapter ── MidiRemoteBridge ── PluginLink(UDP)     │
                     └──────┬───────────────────────────────────┬──────────────┘
          loopMIDI "Bridge In/Out" (SysEx)            UDP 127.0.0.1:47811 (meters, capture events)
                            ▼                                   ▲
            ┌──────────── Cubase 16 ────────────────────────────┴───────────┐
            │ MIDI Remote: BubLeon_Bridge.js   ·   Stereo Out: BUB LEON Link │
            └────────────────────────────────────────────────────────────────┘
```

## The MIDI Remote bridge

The driver script declares a 64-channel mixer bank zone, a 2-channel output zone, the transport, the selected
channel's EQ bands and sends, and a fixed list of key-command bindings — all bound to *invisible custom value
variables* (no surface layout needed). Protocol (both directions SysEx, `F0 7D 42 4C 01 <ASCII JSON> F7`):

- backend → Cubase: `set` (normalized value), `trig` (press+release), `cmd` (key command), `ping`, `dump`
- Cubase → backend: `ack`, `val` (normalized + display text + units), `title`, `hello`, `pos`

**Closed-loop setting.** Cubase's fader law is not documented, so `set_track_volume(-2 dB)` brackets the
normalized value and iterates (Illinois/regula falsi) on Cubase's *displayed* dB until within 0.1 dB. Each probe is
a real set + read-back and is returned as evidence. If Cubase reports something else, the status is `mismatch`;
if no feedback arrives, `unverified`.

**Navigation.** "Play the second drop" → `To Project Start` + *n* × `Locate Next Marker` (n = markers between bar
1 and the target, from the exported marker list), then the cursor position reported by Cubase is compared with
the expected bar before playback starts.

## Generation pipeline (GENERATE FULL SONG)

1 interpret → 2 capabilities → 3 genre/tempo/key/length → 4 plan → 5 instruments → 6 sample search →
7 harmony/bass/melody → 8 drums → 9 arrangement → 10 markers → 11 automation → 12 mix intent →
13 verification → 14 save (versioned JSON + SMF + per-track SMF + stems) → 15 preview (optional sketch synth) →
16 report. Runs as a cancellable job with progress events; `fast` mode drops secondary layers.

Determinism: every random decision uses `random.Random("<seed>:<role>:<bar>…")`, so the same seed reproduces the
same song on any machine, and regenerating one role (`regenerate_part`) leaves all other parts bit-identical.

## Musical intelligence (highlights)

- Diatonic chords from Roman numerals (triads, 7ths, 9ths, sus), every mode in `theory.SCALES`.
- Voice leading: all inversions/octaves scored by total movement + range centre.
- Melody: 2-bar seeded motif → statement / transposed answer / inversion variation / resolving response;
  strong beats snap to chord tones; later peaks lift the line.
- Counter-melody fills the lead's rhythmic gaps, or sustains under a busy lead.
- Bass/kick interaction: rolling basses skip kick steps; sub sits between kicks in four-on-the-floor styles.
- Drums per style (four-on-floor, house shuffle, afro with 3:2 clave and 3-against-4 toms, breakbeat, boom-bap,
  trap hat rolls, hardstyle, cinematic toms, euclidean "broken"); phrase-end fills; accelerating build-up rolls;
  one-bar tension gap before drops.
- Arrangement: progressive entry in intros, reverse in outros, thinning of one layer for half-phrases in long
  sections, extra layers on later drops.

## Audio analysis

`audio/loudness.py` implements BS.1770-4 (K-weighting designed for any sample rate, verified against the
published 48 kHz coefficients), gating, momentary/short-term/integrated, LRA (EBU Tech 3342), 4× true peak.
Tests reproduce EBU Tech 3341/3342 reference cases. The same algorithms are implemented in C++ for the plugin and
verified by `plugin/tests/MeterTests.cpp`. Genre targets are configurable orientation values, always labelled as
such; reference tracks give measured targets.

## Security model

| Threat | Control |
|---|---|
| Other machines | binds `127.0.0.1` only |
| Other local processes / web pages | Bearer token (random, 0600 file / user profile) on REST, WS and MCP; Host-header allowlist (DNS rebinding); MCP SDK origin checks; no CORS; CSP + `X-Frame-Options: DENY` on the UI |
| AI client asks for arbitrary files | `PathGuard`: only workspace + folders the *user* granted in the UI/CLI; sample folders read-only; grants are not an MCP tool |
| Destructive host actions | `confirm=true` required (save in Cubase, Cubase undo, record, apply corrections); `dry_run` everywhere |
| Overwrites | every export/stem/capture gets a new name; project history is append-only (undo creates a new version) |
| Crashes | transaction log with start/done markers → unfinished operations surfaced in Diagnostics; atomic JSON writes |
| Data exfiltration | the backend makes no outbound network calls; samples and audio never leave the machine |
| Plugin command spoofing | plugin accepts commands only from 127.0.0.1 with the API token, writes only to its own captures folder |
