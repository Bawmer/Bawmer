# Roadmap and status

| Phase | Scope | Status |
|---|---|---|
| 1 Technical feasibility | Capability matrix from official interfaces (MIDI Remote API v1, SMF import, VST3) | ✅ `CAPABILITIES.md`. ⏳ confirmation on a Cubase 16 install (runtime `verified_on_host`) |
| 2 MVP | MCP server, Codex + Claude Code connection, sample scan, MIDI + arrangement generation, transport, MIDI/audio import workflow | ✅ implemented and tested; Claude Code CLI connection verified; Codex CLI not available in the build environment |
| 3 Advanced production | Instrument recommendation/discovery, mixer control with read-back, markers, automation (CC), full song pipeline | ✅ (instrument *loading* unsupported by Cubase) |
| 4 Audio intelligence | Capture/mixdown, BS.1770 analysis, genre profiles, reference tracks, approved corrections | ✅ |
| 5 Commercial | Desktop UI, VST3, installer, setup wizard, CI, docs, error recovery | ✅ UI, VST3 (builds with JUCE 8), Inno Setup + launcher, CI workflow, docs. ⏳ code signing, pluginval run on CI, Tauri-style native shell (currently Edge app mode) |

## Next milestones
1. Run the self-test on Cubase 16 / Windows 11; confirm key-command names; promote `experimental` entries.
2. MIDI Remote bank paging for projects with more than 64 channels.
3. Send-level and insert-parameter control for selected channels (plugin-specific maps for Steinberg effects).
4. Optional opt-in Windows UI Automation for File › Import (would remove the manual import step).
5. Code signing for installer, plugin and launcher.
