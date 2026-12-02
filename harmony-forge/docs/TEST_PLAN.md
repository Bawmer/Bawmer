# HarmonyForge — test plan and results

Status legend: ✅ passed · ⏳ not yet run (needs a Windows machine with the listed host) · ⚠ known limitation

## 1. Automated (run on every build / CI)

| Area | How | Windows x64, MSVC 2022 (CI) | Linux x64, GCC 13 |
|---|---|---|---|
| Steinberg VST3 validator | post-build step | ✅ 47 passed, 0 failed | ✅ 47 / 0 |
| Steinberg validator, extensive | `validator -e` | ✅ 537 passed, 0 failed | — |
| pluginval, strictness 10 | `--strictness-level 10 --validate-in-process` | ✅ SUCCESS, **including Editor and Editor Automation** | ✅ SUCCESS (`--skip-gui-tests`, see §3) |
| Unit tests (CTest) | `hf_dsp_tests` + `hf_plugin_tests` | ✅ 101 / 101 | ✅ 93 + 8 |
| AddressSanitizer + UBSan | DSP suite under `-fsanitize=address,undefined` | — | ✅ 93 / 93, no reports |
| Installer | Inno Setup `iscc` | ✅ built | — |
| Warnings | DSP tests `/W4 /WX` (MSVC), `-Wall -Wextra -Werror` (GCC); `-Wconversion -Wshadow` clean on the DSP | ✅ | ✅ |

Run: GitHub Actions workflow "HarmonyForge (vocal harmony VST3)", 2026-12-02, both jobs green.

### 1.1 What the unit tests cover (spec §11 mapping)

| Spec requirement | Tests |
|---|---|
| interval / degree mapping math | `MusicTheory.DiatonicIntervals` (major, natural/harmonic minor, dorian; ±steps, octaves) |
| scale snapping | `MusicTheory.ScaleSnapping`, `MusicTheory.ScaleTrackerHysteresis` |
| chord presets + MIDI mapping | `MusicTheory.ChordPresetsAndMidiMapping`, `Engine.MidiFixedNotesSetsAbsolutePitch`, `Engine.MidiModeWithoutNotesIsSilent` |
| parameter clamping / smoothing | `Params.NormalizeRoundTripAndClamping`, `Params.FormatAndParse`, `Dsp.SmootherConvergesWithoutSteps`, `Engine.BypassAndParameterJumpsAreClickFree` |
| stable parameter IDs | `Params.StableIds`, `Params.UniqueIdsAndValidRanges` |
| state serialisation round trip, thread-safe state | `ProcessorFixture.StateRoundTrip`, `ProcessorFixture.StateSetWhileProcessingIsHandedToAudioThread`, `ProcessorFixture.RejectsGarbageState`, `Controller.ParametersStateAndUndo` (component + controller state), `Presets.TextRoundTrip` |
| resampler correctness | `Dsp.FractionalDelayIsAccurate` (Hermite fractional delay used for voice offsets; error < 2e-3 at 1 kHz) |
| pitch tracking ±10 ct | `PitchTracker.TracksVocalRangeWithin10Cents` (70 Hz–1 kHz), `PitchTracker.FollowsOctaveJumpUp`, `PitchTracker.NoiseAndSilenceAreUnvoiced` |
| harmony tuning ±10 ct | `Intervals/EngineInterval.*`: 3 F0 × 7 intervals (−12…+12) × 3 quality modes = 63 cases |
| diatonic voices follow the key | `Engine.DiatonicThirdFollowsKey`, `Engine.AutoKeyDetectionDrivesDiatonicVoices`, `KeyDetector.FindsKeyOfMelody` |
| formant preservation / shift | `Engine.FormantsArePreserved`, `Engine.FormantShiftMovesEnvelope` |
| unvoiced consonants pass through | `Engine.UnvoicedConsonantsPassThroughVoices` (correlation > 0.9 with the delayed input) |
| exact latency, compensated bypass | `Engine.LatencyIsExactAndBypassIsDelayCompensated` (44.1/48/96 kHz × 3 modes, impulse lands exactly at the reported latency, budget per mode), `Engine.DryPathAlignedWithLatency` |
| determinism, offline = real time | `Engine.OutputIsDeterministic` (bit-identical twice, and with 256- vs 37-sample blocks) |
| all sample rates / block sizes | `Engine.AllSampleRatesAndBlockSizesStayFinite` (44.1–192 kHz × 32/8192), validator (22.05 kHz–1.2 MHz) |
| quality switching | `Engine.QualitySwitchChangesLatency` |
| VST3 surface | `ProcessorFixture.AcceptsMonoAndStereoBuses`, `…ProcessesAndAppliesParameterChangesAndPrograms`, `…Processes64BitAndZeroSampleFlush`, `Controller.UnitsAndProgramList` |
| undo/redo, A/B, presets, copy/paste | `Controller.ParametersStateAndUndo` |

### 1.2 Measured figures
* **Harmony tuning:** worst case 4.6 cents (330 Hz source, −5 st). Typical error is ≤ 2 cents.
* **Latency (48 kHz):** Fast 1180 samples (24.6 ms), Balanced 2450 (51.0 ms), High 4850 (101.0 ms).
* **CPU** (`hf_bench`, 4 voices with humanize and vibrato, Windows CI VM, MSVC Release):

| % of one core | Fast | Balanced | High |
|---|---|---|---|
| 44.1 kHz, 512 | 1.92 | 2.21 | 2.79 |
| 48 kHz, 512 | 2.05 | 2.45 | 3.11 |
| 48 kHz, 32 | 2.05 | 2.45 | 3.13 |
| 96 kHz, 512 | 3.95 | 4.51 | 5.15 |

  The High target (≤ 6 % at 48 kHz/512) is met with margin. Fast is at the ~2 % target on the
  CI VM; a desktop i5 is typically faster than these shared VMs. Block size makes almost no
  difference because processing is per-sample with control-rate updates.
* **Memory:** all allocation happens in `setupProcessing`. Buffers are fixed-size rings, so
  memory does not grow over time. ASan reports no leaks.

## 2. Manual matrix (Windows 10 21H2 and Windows 11, x64)

These steps need the target hosts and are not run in CI. Record results in this table.

| Check | Reaper | Cubase/Nuendo | FL Studio | Ableton Live | Studio One | Bitwig | Cakewalk |
|---|---|---|---|---|---|---|---|
| Scans, loads (mono + stereo track), no blacklist | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Editor opens, resizes (drag + Size menu), HiDPI 100/150/200 % | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Automate V1 Level + Diatonic Interval, playback follows | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Save project, reopen: all settings + preset name restored | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Host preset save/load (.vstpreset / host format) | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Program list (factory presets) visible / selectable | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Latency compensated (lead aligned with dry duplicate track) | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Quality switch during stop: host re-reads latency | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Offline bounce 44.1 / 48 / 96 kHz = real-time render (null test) | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Bypass toggling while playing: no click | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| MIDI chord follow from a MIDI track | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Pitch display + meters animate | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ |
| Male and female test vocals (TEST_AUDIO.md clips 1–6) sound natural | ⏳ | — | — | — | — | — | — |
| 2-hour playback loop: no dropouts, stable memory (Task Manager / VS Diagnostic Tools) | ⏳ | — | — | — | — | — | — |
| Open/close editor 50×, switch presets 100×: no handle/memory growth | ⏳ | — | — | — | — | — | — |

Cross-DAW render comparison: bounce the same clip with the same preset in each host. Because
humanisation is seeded per preset and note, and restarts when the transport starts, the renders
should null against each other, given identical start positions and sample rates.

## 3. Known limitations found during testing
* ⚠ **Linux only:** pluginval's "Editor Automation" reopens the editor in the same process, which
  trips an upstream cairo assertion in VSTGUI's X11 backend (the xcb connection is re-created). The
  first editor test passes. Windows is unaffected, and CI runs the GUI tests there.
* ⚠ The data-exchange path depends on the host's support for VST3 DataExchange. The SDK falls back
  to messages, so the display works in all hosts that deliver `IConnectionPoint` messages.
