# HarmonyForge — user guide

Insert HarmonyForge on a track with a **dry, solo lead vocal** (no music, no reverb on the
input). The track can be mono or stereo; the output is stereo. The lead passes through
unchanged, and harmony voices are added around it.

## The editor at a glance
* **Top bar.** Preset browser (‹ › steps through factory presets; click the name for the full
  menu), Save, A/B compare (*Copy* copies the active slot to the other), Undo/Redo, Copy/Paste
  settings between instances, Quality, Bypass, and editor Size. You can also drag the window
  edge to resize.
* **Pitch display.** The white line is your lead. The coloured lines are V1–V4. The readout
  shows the current note and how many cents off it is.
* **Key / Harmony panel.**
  * *Auto Key* listens to your melody and shows the detected key with a confidence value.
    "Harmonies use" tells you which key the diatonic voices are following right now.
  * *Chord* is the voicing used by voices set to **Chord** mode.
  * *MIDI* turns on MIDI chord control.
  * *Smooth* sets how calmly harmonies change notes.
  * *Humanize* adds natural variation to all voices.
  * *Ensemble* adds slow chorus-like detune.
  * *Tight* turns all humanization off.
  * *Formant Lock* keeps voices natural; turn it off for chipmunk or monster effects.
* **Voice strips V1–V4.**
  * Enable, Mute (M), Solo (S).
  * Interval mode, interval, octave.
  * Detune, Formant (brighter or darker timbre), Pan, Vibrato rate/depth/follow, Delay (0–80 ms),
    Humanize.
  * Level fader with meter.
* **Wet bus / Mix.**
  * Dry HPF removes rumble from the lead.
  * Low/High Cut shape the harmony bus.
  * De-ess frequency and threshold tame sibilance.
  * Width, plus Reverb amount, decay, pre-delay and tone.
  * Dry/Wet balance, then the Dry, Wet and Master faders with meters.

**Controls:**
* Drag up and down (faders: left and right). Hold **Shift** for fine adjustment.
* **Double-click** to type a value.
* **Ctrl-click** (Cmd on Mac) or **right-click ▸ Reset** for the default.
* The mouse wheel and arrow keys also adjust a control.
* Hover over a control for its tooltip.

**Quality.**
* **Fast** (25 ms latency) is for monitoring while recording.
* **Balanced** (51 ms) is for general mixing.
* **High** (101 ms) gives the best low-voice tracking and is ideal when rendering.

Your DAW compensates the latency automatically.

---

## Five quick recipes

### 1. Thirds stack that follows the song
1. Load **Pop Upper Thirds**. V1 is set to a diatonic *3rd Above*, V2 to a *5th Above*.
2. Sing or play the vocal for a few seconds and watch *Detected* show the key (for example
   "D Major, 80 %"). If the song moves between keys, or detection is unsure, turn off *Auto Key*
   and set Root/Scale yourself.
3. For a lower stack, set V1 to *3rd Below* (or load **Rock Lower Thirds**).
4. Balance the voices 4–8 dB under the lead and pan them apart (±30–50).

### 2. Octave doubles for a big chorus
1. Load **Ballad Octave Doubles**: V1 is +12 st, V2 is −12 st, both about 9 dB down.
2. Keep *Formant Lock* on. Add **Formant −0.5** on the upper octave and **+0.4** on the lower
   one so they sound like real singers in those ranges, not sped-up or slowed-down copies.
3. Low-cut the wet bus around 120–150 Hz so the lower octave does not muddy the mix.

### 3. MIDI-controlled chords
1. Load **MIDI Chord Mode** and route a MIDI track to HarmonyForge's MIDI input. In most DAWs,
   set the MIDI track's output to the HarmonyForge instance.
2. Hold chords (for example C–E–G). In *Chord Follow*, each voice picks the nearest chord tone:
   V1 above the lead, V2 below, V3 the second above. With no notes held, the harmonies stay
   silent.
3. *Fixed Notes* mode makes V1–V4 sing exactly the 1st–4th held notes (lowest first), whatever
   the lead does.
4. Raise *Velocity* if you want playing dynamics to control harmony level.

### 4. Wide doubles
1. Load **Tight Pop Doubles x2** for a tight pop sound: two unison voices ±7 cents, delayed
   12/19 ms, panned hard left and right, *Tight* on.
2. For a looser, more human double, load **Wide Unison Doubles**, or turn *Tight* off and raise
   Humanize to 30–40 %.
3. *Width* above 100 % pushes the doubles further out. Check the result in mono.

### 5. Fixing sibilance
Pitch-shifted copies make "s" and "t" sounds stack up.
1. Lower the de-ess **Threshold** until the "s" sounds sit back. −28 to −34 dB is typical.
2. Sweep **De-ess** frequency between 5 and 8 kHz to find the harsh band.
3. Lower **High Cut** to 10–12 kHz for darker harmonies.
4. Consonants already reach the voices 3 dB quieter than the lead. If a stack is still busy,
   delay the voices slightly (5–15 ms) so they do not all hit together.

---

## Presets
* **Factory presets** are built in and also appear in your DAW's program list.
* **Save** stores the current sound as a user preset in `%APPDATA%\HarmonyForge\Presets`.
* The preset menu can load, delete, **import** and **export** `.hfp` files. You can also drag an
  `.hfp` file onto the editor.
* **Copy/Paste** (top bar) moves all settings between two HarmonyForge instances.
* A `*` after the preset name means the settings were changed after the preset was loaded.
