# Build prompt: PULSEGRID — rhythmic multi-effect + step-sequencer VST3 (Windows x64)

You are a senior audio-DSP / JUCE engineer. Build a production-ready **VST3 plugin for Windows x64** called **PULSEGRID**: a host-synced rhythmic multi-effect where several step-sequencer lanes drive an effect chain to turn any audio into rhythmic patterns, stutters and moving textures. It is an original product: own name, own UI, own presets. Do not copy any existing plugin's branding, artwork, preset names or factory content.

## Tech stack
- C++20, **JUCE 8**, CMake (≥3.25), MSVC 2022, target `x64`, `/MT` static runtime.
- Formats: **VST3** (required), Standalone (for testing). Optional: CLAP via clap-juce-extensions.
- Output: `PULSEGRID.vst3` bundle installable to `C:\Program Files\Common Files\VST3\`.
- Inno Setup installer script plus a GitHub Actions workflow (windows-latest) that builds Release and uploads the `.vst3` and installer as artifacts.
- Run **pluginval** at strictness 8 in CI. The build fails if it fails.

## Signal flow (stereo in/out, plus an optional sidechain bus)
Input → **Gate/Volume** → **Filter** (SVF LP/HP/BP/Notch, 12/24 dB, drive) → **Stutter/Repeat** (buffer slicer: 1/4…1/64, reverse, pitch-down tape stop) → **Bitcrush/Decimate** → **Pan/Width** → **Delay send** (synced ping-pong, feedback, HP/LP in the loop) → **Reverb send** (algorithmic, size, damping, pre-delay) → **Mix** (dry/wet) → Output gain + soft-clip limiter.
- Users can drag effect blocks in the UI to reorder them.
- Every block has a bypass switch and an "always on / sequenced" switch.

## Sequencer engine (the core)
- **8 lanes**, each assignable to any parameter target (gate depth, cutoff, resonance, stutter on/rate, crush amount, pan, delay send, reverb send, mix, and so on).
- Per lane:
  - length 1–64 steps, which gives polymeter
  - rate 1/1…1/64, including triplet and dotted
  - swing 0–75 %
  - direction: forward, reverse, ping-pong, random
  - shuffle offset
- Per step:
  - value (0–1 or bipolar)
  - probability (0–100 %)
  - ratchet (1–8)
  - glide/slew time
  - curve shape between steps (step, linear, exponential, S-curve)
  - accent
- A global **envelope smoother** on gate steps (attack/release in ms) prevents clicks.
- **Sync**: sample-accurate from the host's `AudioPlayHead` (PPQ, BPM, transport). The plugin free-runs when the transport is stopped, if the user enables that.
- **Trigger modes**: host sync | MIDI note retrigger | sidechain transient retrigger (with threshold).
- **Pattern bank**: 16 patterns (A1–B8) per instance.
  - Switch patterns by clicking, with MIDI notes C1–D#2, or with an automatable parameter.
  - Switching is quantized to the next beat or bar.
- **Generate**: style-based randomizer with a seed.
  - Styles: Trance Gate, Half-Time, Glitch, Dub, Techno 16ths, Breakbeat, Ambient Swell.
  - Controls: density, variation and humanize amounts.
  - Can lock lanes and steps so they survive regeneration.
- **Text-to-pattern** (offline, no network): a rule-based parser maps short prompts such as "dubby half-time delay throws, sparse" to style, density, rate and targets.
  - Implement it behind an interface so an optional LLM backend can be added later.
  - The LLM backend is disabled by default, and no API keys go in the binary.

## Companion effect: PULSEGRID SHAPE
A second, lightweight VST3 built from the same CMake project.
- A single drawable volume/filter envelope with breakpoints, curve handles and snap to a grid.
- The envelope loops over 1/16 to 4 bars and can be retriggered by MIDI or the sidechain.

## UI
- Resizable vector UI (default 1100×700, 75–200 % scaling) that is high-DPI aware.
- Dark theme with one accent colour per lane.
- Layout:
  - **Top bar**: preset browser, pattern bank, Generate and Text-prompt field, undo/redo, A/B compare.
  - **Middle**: lane grid. Click or drag to paint values, right-click a step for its options, Alt-drag for fine edits. Each lane header has target, rate, length and direction.
  - **Bottom**: effect chain blocks with knobs, plus a live waveform/gain-reduction scope.
- A playhead per lane animates at 60 fps on a timer. Never repaint from the audio thread.

## Parameters, state and presets
- All user parameters are exposed through `AudioProcessorValueTreeState` with stable IDs, so automation stays compatible across versions.
- Full state (patterns, lane assignments, chain order, UI size) is serialized to XML with a version number and migration code.
- Preset format is JSON `.pgpreset` files under `%APPDATA%\PULSEGRID\Presets`, with categories and tags. Ship 40 original factory presets.
- 50-step undo/redo built on `UndoManager`.

## Real-time and quality requirements
- No allocation, locks, file I/O or logging on the audio thread. Pass data with lock-free FIFOs and atomics.
- Smooth every modulated parameter per sample with `SmoothedValue` or a one-pole filter. No zipper noise or clicks.
- Correct behaviour at 44.1–192 kHz and buffer sizes from 16 to 4096 samples, including buffer sizes that vary between calls.
- Report latency correctly if the limiter uses lookahead.
- Mono and stereo layouts must work. The sidechain bus is optional.
- Prevent denormals (`ScopedNoDenormals`).
- CPU target: under 3 % of one core at 48 kHz/128 samples on a modern CPU, with all blocks active.

## Tests
- Catch2 unit tests for:
  - step timing against PPQ (swing, triplets, polymeter wrap)
  - probability distribution with a fixed seed
  - pattern-switch quantization
  - state save/load round-trip and migration
  - silence in gives silence out
  - no NaN/Inf under randomized parameter fuzzing
- An offline render test that renders 8 bars at 120 BPM and compares the gate timing against expected sample positions (±1 sample).

## Deliverables
1. Full source tree:
   - `/Source/DSP`
   - `/Source/Sequencer`
   - `/Source/UI`
   - `/Source/State`
   - `/Shape`
   - `/Tests`
   - `/Presets`
   - `/Installer`
   - `.github/workflows/build-windows.yml`
2. `README.md` covering build steps (`cmake -B build -G "Visual Studio 17 2022" -A x64 && cmake --build build --config Release`), install steps and a parameter reference.
3. A short user manual in Markdown.

Work in this order: CMake skeleton + empty plugin that passes pluginval → sequencer engine + tests → DSP blocks → state/presets → UI → Shape plugin → installer/CI. After each stage, make sure everything compiles and the tests pass before moving on.
