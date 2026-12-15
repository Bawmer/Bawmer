# HarmonyForge — vocal harmony VST3 plug-in (Windows x64)

HarmonyForge takes a dry, solo vocal and adds up to four harmony voices. Each voice is pitch-shifted
in real time with formants preserved, so it sounds like another singer rather than a sped-up
copy of the lead. The lead passes through untouched (high-pass filter and level only).
Harmonies can follow fixed semitone intervals, the song's key (diatonic intervals with automatic
key detection), one-click chord voicings, or chords played on MIDI.

![HarmonyForge editor](docs/screenshot.png)

* **Format:** VST3, 64-bit. Built and validated for Windows 10 21H2+ / Windows 11 (x64). The code
  also builds on Linux and macOS (not release targets).
* **Framework:** Steinberg VST 3 SDK 3.8 (MIT) and VSTGUI 4 (BSD). No JUCE and no GPL/LGPL code.
  Everything is statically linked, there are no runtime dependencies, and nothing goes online.
* **DSP:** a YIN pitch tracker, pitch-synchronous TD-PSOLA synthesis (formant-preserving), and
  Krumhansl key detection. The wet bus has low/high cut, a split-band de-esser, stereo width and
  an algorithmic reverb. See [docs/TECHNICAL_NOTE.md](docs/TECHNICAL_NOTE.md).

| Quality mode | Latency (reported to host) | Lowest tracked note | CPU, 4 voices, 48 kHz / 512\* |
|---|---|---|---|
| Fast     | 24.6 ms  | ~85 Hz (E2/F2) | 2.05 % of one core |
| Balanced | 51.0 ms  | 60 Hz (B1)     | 2.45 % |
| High     | 101.0 ms | 50 Hz (G1)     | 3.11 % |

\* Measured by `hf_bench` in the Windows CI job (GitHub-hosted `windows-2022` VM, MSVC Release).
At 96 kHz, High uses 5.2 %. Run `hf_bench` on your own machine to get local figures.

---

## Building

### Prerequisites (Windows)
* Visual Studio 2022 (v143 toolset) with "Desktop development with C++" and a Windows 10/11 SDK
* CMake ≥ 3.25 (the one bundled with VS 2022 works)
* Git (CMake downloads the VST3 SDK v3.8.0 and GoogleTest v1.15.2 at configure time)
* Optional: [Inno Setup 6](https://jrsoftware.org/isinfo.php) for the installer

### One-command build (x64 Release)
```bat
cd harmony-forge
cmake -B build -G "Visual Studio 17 2022" -A x64
cmake --build build --config Release --parallel
ctest --test-dir build -C Release --output-on-failure
```
The plug-in is written to `build\VST3\Release\HarmonyForge.vst3`, with symbols in
`build\...\HarmonyForge.pdb`. After every build of the plug-in, the **Steinberg validator runs
automatically**. A failed validation fails the build.

Options:

| CMake option | Default | Purpose |
|---|---|---|
| `-DHF_VST3SDK_DIR=C:\path\vst3sdk` | (download) | use a local VST3 SDK checkout (with submodules) |
| `-DSMTG_CREATE_PLUGIN_LINK=ON` | OFF | after each build, link the plug-in into the system VST3 folder (needs admin / developer mode) |
| `-DHF_BUILD_TESTS=OFF` | ON | skip GoogleTest |
| `-DHF_BUILD_PLUGIN=OFF` | ON | build only the SDK-free DSP library + tests |
| `-DHF_WARNINGS_AS_ERRORS=OFF` | ON | do not treat warnings as errors in HarmonyForge sources |

To open the project in the IDE, open `build\HarmonyForge.sln` (Release / RelWithDebInfo x64).

### Linux (development only)
```bash
sudo apt-get install ninja-build libx11-xcb-dev libxcb-util-dev libxcb-cursor-dev libxcb-xkb-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libfontconfig1-dev libcairo2-dev libgtkmm-3.0-dev \
  libsqlite3-dev libxcb-keysyms1-dev
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release && cmake --build build && ctest --test-dir build
```

### Installer
```bat
build\bin\Release\hf_export_presets.exe build\presets
iscc installer\HarmonyForge.iss
```
This produces `build\installer-output\HarmonyForge-1.0.0-Setup-x64.exe`. The installer lets you
choose who to install for:
* **All users:** `C:\Program Files\Common Files\VST3\HarmonyForge.vst3` (needs elevation).
* **Only me:** `%LOCALAPPDATA%\Programs\Common\VST3\HarmonyForge.vst3` (no admin rights; the
  per-user VST3 location).

It creates Start-menu entries (user guide, factory presets, uninstall). The uninstaller removes
the bundle and docs but keeps your user presets.

### Manual deployment
Copy the whole `HarmonyForge.vst3` folder to `C:\Program Files\Common Files\VST3\`, then rescan
plug-ins in your DAW.

### Continuous integration
`.github/workflows/harmony-forge.yml` builds on **Windows (MSVC 2022 x64)** and Linux. On each run it:
1. runs the unit tests
2. runs the Steinberg validator (post-build and `-e` extensive)
3. runs **pluginval at strictness 10**. On Windows this includes the editor tests. On Linux the
   GUI tests are skipped (see Troubleshooting).
4. runs the DSP tests under AddressSanitizer + UBSan (Linux)
5. builds the Inno Setup installer (Windows)

It then uploads the plug-in, the installer, the `.pdb` and the validation logs.

---

## Directory layout
```
harmony-forge/
├── src/common/     Params.h (parameter table, stable IDs), Presets.h (factory bank, .hfp format)
├── src/analysis/   PitchTracker.h (YIN), KeyDetector.h (Krumhansl profiles)
├── src/dsp/        Psola.h (pitch marks + TD-PSOLA voices), HarmonyEngine.h (complete chain),
│                   MusicTheory.h (scales, diatonic/chord/MIDI mapping), WetBus.h, DspCommon.h
├── src/plugin/     Processor, Controller, Factory, StateIO (binary state), Ids, Version
├── src/gui/        Editor (layout, presets, A/B, undo, resize), Widgets (custom-drawn controls)
├── tests/          DspTests.cpp (93 tests), PluginTests.cpp (VST3-level), TestSignals.h
├── tools/          hf_bench (CPU), hf_render (offline WAV render), hf_export_presets, hf_ui_snapshot,
│                   hf_make_demos + VoiceSynth.h (singing synthesizer for test/demo material)
├── presets/        factory bank as .hfp files
├── installer/      Inno Setup script
├── resources/      Windows version resource
└── docs/           technical note, test plan + results, user guide, test-audio description
```
The DSP (`src/common`, `src/analysis`, `src/dsp`) is header-only and does not depend on the
SDK. Tests and tools use it directly.

---

## Signal flow
```
in ─┬─ dry delay (= latency) ─ HPF ─ dry level ───────────────────────────────┐
    │                                                                         ├─ mix ─ master ─ bypass ─ out
    └─ mono source ─┬─ YIN pitch tracker ─ key detector                       │   (bypass = latency-
                    └─ pitch marks ─┬─ V1 PSOLA ─ delay ─ level/pan ─┐        │    compensated dry)
                                    ├─ V2 …                          ├─ wet bus ┘
                                    ├─ V3 …                          │  low cut ─ high cut ─ de-ess
                                    └─ V4 …                          ┘  ─ width ─ reverb ─ wet level
```

## Parameters
All parameters can be automated, are smoothed on the audio thread, and are saved with the
project. Their IDs are stable: never renumber them.

**Global**

| ID | Name | Range | Default |
|---|---|---|---|
| 0 | Bypass | off/on (click-free, latency-compensated) | off |
| 1 / 2 / 3 | Dry Level / Wet Level / Master Trim | −∞ (−60) … +12 dB | 0 dB |
| 4 | Dry/Wet Mix | 0–100 % (50 % = both at unity) | 50 % |
| 5 | Dry HPF Freq | 20–400 Hz, 12 dB/oct | 40 Hz |
| 6 / 7 | Wet Low Cut / Wet High Cut | 20–200 Hz / 5–16 kHz, 12 dB/oct | 110 Hz / 14 kHz |
| 8 / 9 | De-ess Freq / Threshold | 4–9 kHz / −40…0 dB | 6.5 kHz / −24 dB |
| 10 | Wet Width | 0–200 % | 100 % |
| 11–14 | Reverb Amount / Decay / Pre-delay / Tone | 0–100 % / 0.3–4 s / 0–100 ms / dark–bright | 15 % / 1.6 s / 20 ms / 50 % |
| 15 | Auto Key Detect | off/on | on |
| 16 / 17 | Key Root / Scale | C…B / Major, Natural Minor, Harmonic Minor, Dorian, Mixolydian, Pentatonic Major/Minor | C / Major |
| 18 / 19 | Humanize All / Tight Mode | 0–100 % / off/on | 0 % / off |
| 20 | Quality Mode | Fast / Balanced / High | Balanced |
| 21 | Chord Preset | 12 voicings (see below) | Major Triad |
| 22 | Tracker Smoothing | 0–100 % | 35 % |
| 23 | Voice Routing | Stereo Bus / V1-V2 Split L/R | Stereo Bus |
| 24 | Formant Preservation | off/on | on |
| 25 / 26 / 27 | MIDI Mode / Channel / Velocity Sensitivity | Off, Chord Follow, Fixed Notes / Omni, 1–16 / 0–100 % | Off / Omni / 0 % |
| 28 | Ensemble | 0–100 % (slow detune LFO on the voices) | 0 % |
| 29 | Program | factory presets (program-change parameter) | — |

**Per voice** (V1–V4, ID = 100 + 20·voice + offset)

| Offset | Name | Range |
|---|---|---|
| 0 / 1 / 2 | Enable / Mute / Solo | off/on |
| 3 / 4 | Level / Pan | −∞…+12 dB / −100…+100 |
| 5 | Interval Mode | Semitone / Diatonic / Chord |
| 6 | Semitone Interval | −12 … +12 st |
| 7 | Diatonic Interval | 8th below … unison … 8th above (scale steps) |
| 8 / 9 | Octave Offset / Detune | −2…+2 oct / ±50 cents |
| 10 | Formant Shift | ±4 semitones |
| 11 / 12 / 13 | Vibrato Rate / Depth / Follow | 2–8 Hz / 0–100 cents / 0–100 % of the lead's own vibrato |
| 14 / 15 | Delay / Humanize | 0–80 ms / 0–100 % |

**Chord presets:** Octave Doubling, Unison Doubles, Major Triad, Minor Triad, Major 7th, Minor 7th,
Dominant 7th, 9th, Suspended 2nd, Suspended 4th, Lower Thirds, Upper Thirds. The thirds stacks are
diatonic, so they follow the key.

## Factory presets
Init (Thirds Above & Below) · Pop Upper Thirds · Rock Lower Thirds · Gospel Stack (3 voices) ·
Ballad Octave Doubles · Tight Pop Doubles x2 · Ethereal High Fifth · Lo-fi Vocal Stack ·
MIDI Chord Mode · Major Triad Chord · Wide Unison Doubles

Factory presets are built into the plug-in. They are exposed to the host as a VST3 program list
and through the preset menu. User presets are text `.hfp` files in
`%APPDATA%\HarmonyForge\Presets`. HarmonyForge writes files only to that folder. The preset menu
can save, load, delete, import and export them. You can also drag an `.hfp` file onto the editor.
Host presets (`.vstpreset`) and project recall use the plug-in's state chunk.

## Demo audio
`hf_make_demos` renders a demo set — solo leads, two HarmonyForge arrangements, a four-singer
quartet and a voice-type comparison — from a singing synthesizer written for this project
(`tools/VoiceSynth.h`). No recorded audio is bundled. See [docs/DEMOS.md](docs/DEMOS.md).

## Using it
See [docs/USER_GUIDE.md](docs/USER_GUIDE.md). It has quick recipes for a thirds stack, octave
doubles, MIDI chords, wide doubles and taming sibilance.

---

## Troubleshooting
* **Plug-in not found.** Make sure the whole `HarmonyForge.vst3` folder (not only the inner DLL)
  is in `C:\Program Files\Common Files\VST3\` or in the per-user folder, then rescan. Some hosts
  (FL Studio, Cakewalk) need the VST3 folder enabled in their plug-in paths.
* **Blacklisted after a crash during scanning.** Clear the host's blacklist (Reaper: *Options ▸
  Preferences ▸ Plug-ins ▸ VST ▸ Re-scan*; Ableton: *Preferences ▸ Plug-ins ▸ Rescan* while
  holding Alt; Cubase: *Plug-in Manager ▸ Blocklist ▸ Reactivate*) and rescan.
* **Harmonies are late / out of sync.** The plug-in reports its latency (24.6 / 51 / 101 ms by
  quality mode). Enable plug-in delay compensation in your host. For live monitoring, use
  **Fast**. Switching quality mode changes the latency, which the host picks up automatically
  (some hosts need playback stopped).
* **Wrong harmony notes in Diatonic mode.** Check the key readout. With *Auto Key*, the detection
  needs a few seconds of singing. Until it is confident, the manual Root/Scale is used. Turn
  *Auto Key* off to force a key.
* **Harmony warbles between notes.** Raise *Smooth* (tracker smoothing). For very low male
  voices, use Balanced or High: Fast tracks down to about 85 Hz.
* **Sibilance is harsh.** Lower the de-ess *Threshold* (try −30 dB) and set *De-ess* to where the
  "s" sits (5–8 kHz).
* **Pitch display and meters do not move.** They need audio running through the plug-in. A few
  hosts do not support the VST3 data-exchange path; the plug-in falls back to messages automatically.
* **Linux only:** reopening the editor in the same process can crash in VSTGUI's X11/cairo
  backend. This is an upstream issue and does not affect Windows. CI runs the editor tests on
  Windows.

## Changelog
See [CHANGELOG.md](CHANGELOG.md).

## License
See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt). The VST 3 SDK
(MIT) and VSTGUI (BSD-3-Clause) are the only third-party code in the binary.
