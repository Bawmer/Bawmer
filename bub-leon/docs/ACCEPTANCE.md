# Acceptance test report — v1.0

**Environment of this run:** Linux container (Python 3.13, Node 22, GCC 13, CMake, JUCE 8.0.4). **No Windows and
no Cubase 16 installation were available**, so every step that needs Cubase itself is reported as BLOCKED, not as
passed. Host-side logic was exercised against `backend/tests/fakes.py` (a test double of the MIDI Remote script
behaviour) and the real MIDI Remote script was exercised against a mock of the `midiremote_api_v1` module — this
proves BUB LEON's own code, not Cubase's behaviour.

| Test | Result | Evidence |
|---|---|---|
| **A** Melodic techno, 128 BPM, F minor, editable MIDI, personal drum samples | **PASS** (generation, MIDI file, samples) · **BLOCKED** (import into Cubase) | `test_acceptance_A_melodic_techno_with_personal_samples`: tracks Drums/Percussion/Bass/Sub/Pad/Arp/Lead/Counter/FX/Atmosphere all non-empty and in key, SMF re-read with tempo 128, key signature F minor (−4, minor), section markers; kick chosen from the user's pack and rendered to a stem; `host_verification = not_connected` (honestly reported) |
| **B** Modify a bassline by natural language | **PASS** (backend) · **BLOCKED** (re-import in Cubase) | `test_acceptance_B_modify_bassline`: "Make the bassline more aggressive." → `regenerate_part`, mean bass velocity rises, every other track bit-identical, new version + per-track MIDI file |
| **C** Adjust mixer volume and verify the actual Cubase value | **BLOCKED** (needs Cubase) · logic **PASS** against test double | `test_closed_loop_volume_is_verified_against_display` (4 targets, ±0.1 dB on the host's displayed value), `test_mismatch_is_reported_never_hidden`, `test_no_feedback_is_unverified`, `test_acceptance_C_D_with_bridge`; without Cubase the tool returns `not_connected` (`test_host_operations_without_cubase_are_not_faked`) |
| **D** Play, stop, navigate by AI command | **BLOCKED** (needs Cubase) · logic **PASS** against test double · arbitrary bar seek **UNSUPPORTED** | "Play the second drop" → cursor read back at the drop's bar before playback; "Stop playback" verified via transport state; locators via markers; `set_locators(34, 50)` → `unsupported` |
| **E** Export a mixdown and produce a measured analysis report | **PASS** (analysis + report on a rendered mixdown) · **BLOCKED** (automatic capture inside Cubase) | `test_acceptance_E_mixdown_analysis_report` (JSON + Markdown report, 7 bands, profile comparison); loudness verified against EBU Tech 3341/3342 and BS.1770-4 coefficients (`test_audio.py`, `plugin/tests/MeterTests.cpp` — integrated −23.0 ±0.1 LUFS at 44.1/48/96 kHz, gating, LRA 10 LU, true peak of an fs/4 sine ≈ 0 dBTP). The capture plugin builds (VST3, JUCE 8.0.4, Linux); not loaded in a host here |
| **F** Codex and Claude Code on the same MCP server | **PASS** (protocol, two concurrent clients) · Claude Code CLI **PASS** · Codex CLI **BLOCKED** (not installed in this environment) | `test_acceptance_F_two_mcp_clients_share_one_server`: client "codex-mcp-client" creates a project, client "claude-code" reads the same project (seed 77, A minor) over streamable HTTP; unauthenticated request → 401. Real Claude Code 2.1.333: `claude mcp list` → `bubleon: http://127.0.0.1:47900/mcp (HTTP) - √ Connected` |
| **G** Save and reopen without losing editable content | **PASS** (BUB LEON project) · **BLOCKED** (Cubase project save/reopen) | `test_acceptance_G_save_and_reopen`: a fresh service process reloads the last project; every note (pitch, start, length, velocity) identical |

## Test inventory of this run
- Backend: **112 passed** (`python -m pytest -q`, 23 s)
- MIDI Remote script: **8 passed** (`node cubase/midi-remote/tests/script.test.js`)
- Meter DSP (C++20): **all checks passed** (`plugin/tests/MeterTests.cpp`)
- VST3: `BUB LEON Link.vst3` built in Release with JUCE 8.0.4 (Linux). pluginval was **not run** here (downloading
  and executing the external binary was not permitted in this environment); it runs at strictness 10 in CI.
- Desktop UI: TypeScript strict typecheck + Vite build OK; all six modules rendered against a live daemon in
  headless Chromium with no console errors.

## To complete the BLOCKED items on Windows + Cubase 16
1. Install, create the loopMIDI ports, load the MIDI Remote script, insert BUB LEON Link (docs/CUBASE_SETUP.md).
2. A: `generate_full_song` with the A prompt and `use_sample_library`, import the MIDI file and stems →
   `verify_project` must return `verified`.
3. B: "Make the bassline more aggressive", re-import `Bass.mid`.
4. C: "Lower the kick by 2 dB" → status `verified`, `confirmed.display` equals the Cubase fader text.
5. D: "Play the second drop", "Stop playback", "Jump to the breakdown" → `verified` positions.
6. E: `export_mixdown` → capture file + report.
7. F: connect Codex with `config/codex.config.toml`; both clients appear in the desktop sidebar.
8. G: save in Cubase, reopen; parts remain MIDI/instrument tracks.
