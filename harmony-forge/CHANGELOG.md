# Changelog

All notable changes to HarmonyForge. Versions follow [Semantic Versioning](https://semver.org).

## [1.0.0] — 2026-12-02
First release.

### Added
* **Formant-preserving TD-PSOLA harmony engine** with up to 4 voices. Pitch marks are
  phase-consistent (cross-correlation alignment). Unvoiced consonants pass through.
* **Pitch tracker:** YIN with PYIN-style voicing hysteresis, sub-harmonic continuity and median
  smoothing. Accuracy ≤ 6 cents from 70 Hz to 1 kHz.
* **Key detection** (Krumhansl–Kessler profiles) with a confidence readout and manual override.
  Scales: Major, Natural/Harmonic Minor, Dorian, Mixolydian, Pentatonic Major/Minor.
* Interval modes: **Semitone**, **Diatonic** (follows the key) and **Chord**, with 12 voicings.
  **MIDI** Chord Follow / Fixed Notes, channel selection and velocity sensitivity.
* Per-voice controls:
  * level, pan, mute, solo
  * octave, detune
  * formant shift (±4 st)
  * vibrato (rate / depth / follow)
  * delay (0–80 ms)
  * humanize, seeded per note and reproducible in bounces
* **Global controls:**
  * Humanize All, Tight mode, Ensemble
  * Tracker Smoothing
  * V1/V2 L/R split routing
  * Formant Preservation switch
* **Wet bus:** low cut, high cut, split-band de-esser, width (0–200 %), algorithmic reverb
  (amount, decay, pre-delay, tone).
* **Dry path:** high-pass filter and level. Dry/Wet balance, master trim, click-free
  latency-compensated bypass.
* **Quality modes:** Fast (24.6 ms), Balanced (51 ms) and High (101 ms). Latency is reported
  exactly to the host.
* **Editor:**
  * resizable code-drawn VSTGUI editor (720×480 to 1620×1080, fixed aspect ratio), HiDPI aware
  * pitch-contour display, meters, key readout, CPU/latency readout
  * preset browser, A/B compare, undo/redo, copy/paste between instances
  * type-in values, right-click reset, tooltips, keyboard control
* **Presets:** 11 factory presets (also exposed as a VST3 program list), user presets as `.hfp`
  files with import/export and drag-and-drop.
* **Tests and tools:** 93 DSP tests and 8 plug-in tests (GoogleTest/CTest). Tools: CPU benchmark,
  offline renderer, preset exporter, UI snapshot.
* **Build and release:** CI on Windows (MSVC 2022) and Linux with the Steinberg validator,
  pluginval at strictness 10, and ASan/UBSan. Inno Setup installer.
