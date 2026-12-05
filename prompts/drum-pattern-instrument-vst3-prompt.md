# Build prompt: KITLOOM — drum pattern instrument VST3 (Windows x64)

You are a senior audio-DSP / JUCE engineer. Build a production-ready **VST3 instrument for Windows x64** called **KITLOOM**: a drum sampler with a built-in step sequencer, kit generation and loop-to-pattern conversion. It is an original product: own name, own UI, own samples and presets. Do not copy any existing plugin's branding, artwork, sample content, preset names or text.

## Tech stack
- C++20, **JUCE 8**, CMake (≥3.25), MSVC 2022, `x64`, `/MT` static runtime.
- Formats: **VST3 instrument** (required) and Standalone (for testing).
- Output buses: stereo main plus 16 optional stereo outs, one per pad. MIDI output so patterns can be dragged or sent to other tracks.
- Installer script (Inno Setup).
- GitHub Actions workflow on windows-latest that builds Release, runs the tests and **pluginval** at strictness 8, and uploads the `.vst3` and the installer.

## Sound engine
- **16 pads.** Each pad holds **up to 32 sample layers**.
  - Layers are chosen by velocity, or by round-robin or random selection.
  - Per layer: start, end, tune, gain and reverse.
- **Per-pad voice settings:**
  - pitch with pitch envelope
  - amp ADSR, or one-shot with a hold time
  - filter: SVF LP/HP/BP with envelope amount
  - choke groups (for example, open/closed hat)
  - polyphony 1–8
- **Per-pad channel strip:** gain, pan, transient shaper, saturation, 3-band EQ, compressor, and reverb/delay send levels.
  - The strip feeds either the main mix or the pad's own output bus.
- **Master section:** shared reverb, shared tempo-synced delay, bus compressor, and a limiter.
- **Synthesized kick engine**, usable on any pad: sine/triangle body with a pitch sweep, a click/transient layer, drive and decay. Sound from presets, with no samples needed.
- **Sample loading:**
  - WAV/AIFF/FLAC.
  - Samples stream from disk with a preload buffer. Files never load on the audio thread.
  - Resampling uses a windowed-sinc or 4-point Hermite interpolator.

## Sequencer
- Each pattern can be up to **16 bars**, with **any time signature per pattern** (for example 4/4, 7/8, 5/4).
- Grid divisions: 1/4–1/64, plus triplets.
- Each pad lane has its own length, which gives **polymeter**. The UI shows repeats of a shorter lane in a faded, "ghosted" style.
- **Per step:**
  - velocity
  - chance (0–100 %)
  - micro-timing (±50 % of a step)
  - ratchet (1–8)
  - flam
  - **conditional trig**, with at least 20 conditions, for example:
    - 1:2, 2:2, 1:4…4:4 (play on cycle x of y)
    - first, not-first
    - fill / not-fill
    - previous-trig-fired / previous-not-fired
    - neighbour-lane-fired
- **Global groove settings:** swing (applied to 8ths or 16ths), humanize amount for timing and velocity, and groove templates (8 original ones).
- **Pattern bank:** 16 patterns per kit. Switch them by clicking, by MIDI note or by an automatable parameter. Switches are quantized to the next bar or to the end of the pattern. Includes a song/chain mode.
- **Timing:** sample-accurate sync to the host `AudioPlayHead`. MIDI notes C1–D#2 also play the pads live.
- **Export:** drag the pattern out as a `.mid` file, or render a pad or the whole kit to WAV.

## Generation (offline-first)
- **Generate pattern:** a style-based generator with a seed.
  - Styles: House, Techno, Trap, Drum & Bass, Breakbeat, Afro, Dub, Lo-fi, plus a few more.
  - Controls: density, complexity and variation.
  - Lanes and steps can be locked so they survive regeneration.
  - Rerolls never need a network connection.
- **Generate kit:** for each pad role (kick, snare, hats, percussion, and so on), pick samples from the user's library.
  - The choice uses audio features computed locally: spectral centroid, attack time, length, pitch and loudness. Samples are matched to the role and to the genre profile.
  - The kick may come from the synthesized kick engine instead.
- **Text prompt:** an offline rule-based parser turns phrases like "dusty lo-fi kit, lazy swing, sparse hats" into genre, density, swing and timbre targets.
  - Add an `ILlmBackend` interface for an optional online assistant. It is off by default and asks for the user's own API key at runtime. Never ship keys in the binary.
- **Loop to pattern:** drop in a drum loop (4/4 at minimum) and get back slices plus an editable pattern.
  1. Detect the tempo and the downbeat.
  2. Find hits with onset detection (spectral flux).
  3. Classify each hit as kick, snare or hat with a band-energy heuristic, or with a small classifier stored in the binary if one is available.
  4. Slice each hit, put each class on its own pad, and quantize the hits into steps with micro-timing kept.

## Sample browser
- Scans user folders into a local SQLite index of file paths plus their audio features.
- Search by name or tag, with an audition preview that is tempo-synced if the user wants.
- A 2D "similarity map" view: run a PCA or t-SNE projection of the features in a background thread and lay the samples out by similarity. Click a point to audition it, drag it onto a pad to load it.

## UI
- Resizable vector UI (default 1200×760, 75–200 % scaling) that is high-DPI aware and dark-themed.
- Layout:
  - **Top bar:** kit/preset browser, pattern bank, Generate, text-prompt field, undo/redo, tempo/meter display.
  - **Left:** 4×4 pad grid with drag-and-drop loading.
  - **Center:** step grid. Paint velocity by dragging. Right-click a step for chance, condition, micro-timing and ratchet. Shorter lanes show ghosted repeats.
  - **Bottom (tabbed):** pad editor (layers, envelopes, filter), channel strip, kick synth, master FX, browser.
- Tooltips on every control, with the strings in a localisation file. Ship English first, so more languages can be added later.
- Animate the playhead from a timer at 60 fps. Nothing on the audio thread touches the UI.

## State, presets, undo
- All user parameters are exposed through `AudioProcessorValueTreeState` with stable IDs.
- Full state (kit, patterns, mixer, UI) is saved as versioned XML with migration code. Samples are referenced by relative path or by hash, with a "collect samples" option.
- **Kits** are `.klkit` folders containing JSON plus samples.
- Ship 20 factory kits built from original, royalty-free or self-synthesised samples, plus 60 patterns.
- Full undo/redo built on `UndoManager` for every edit, including pattern edits.

## Real-time and quality requirements
- No allocation, locks, file I/O or logging on the audio thread. Pass data with lock-free FIFOs and atomics.
- Voice stealing and choke fades of about 5 ms, so there are no clicks. Every modulated parameter is smoothed.
- Correct at 44.1–192 kHz and buffer sizes from 16 to 4096 samples, including buffer sizes that vary between calls.
- Prevent denormals (`ScopedNoDenormals`). Report latency if any lookahead is used.
- CPU target: 16 pads playing with every strip active stays under 5 % of one core at 48 kHz/128 samples.

## Tests (Catch2)
- Step timing against host PPQ across meters, triplets, swing, micro-timing and polymeter wrap.
- Each conditional trig over N cycles, and the chance distribution with a fixed seed.
- Pattern-switch quantization and chain mode.
- Loop-to-pattern: synthetic test loops with known hit positions must be detected within ±5 ms and classified correctly at least 90 % of the time.
- State and kit save/load round-trip, and migration.
- No NaN/Inf under randomized parameter and MIDI fuzzing.
- Offline render: 8 bars at 120 BPM in 4/4 and 7/8, checked against expected onset sample positions (±1 sample).

## Deliverables
1. Source tree:
   - `/Source/Engine`
   - `/Source/Sequencer`
   - `/Source/Generate`
   - `/Source/Analysis`
   - `/Source/Browser`
   - `/Source/UI`
   - `/Source/State`
   - `/Tests`
   - `/Content`
   - `/Installer`
   - `.github/workflows/build-windows.yml`
2. `README.md` covering the build (`cmake -B build -G "Visual Studio 17 2022" -A x64 && cmake --build build --config Release`), installation to `C:\Program Files\Common Files\VST3\`, and a parameter reference.
3. A user manual in Markdown.

Work in this order:
1. CMake skeleton + silent instrument that passes pluginval
2. Sample engine + pads
3. Sequencer + tests
4. Channel strips / master FX / kick synth
5. State, kits, undo
6. UI
7. Pattern/kit generation
8. Sample browser + similarity map
9. Loop-to-pattern
10. Installer/CI

After each stage, make sure everything compiles and the tests pass before moving on.
