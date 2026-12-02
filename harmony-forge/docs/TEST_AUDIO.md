# Test audio (description only — no audio files are bundled)

HarmonyForge ships no recorded vocals. For manual listening tests, prepare dry, unprocessed
mono vocal clips (24-bit WAV, 44.1 or 48 kHz, peaks around −6 dBFS, no reverb). Use one male
and one female singer for each clip:

| # | Clip | What it checks |
|---|---|---|
| 1 | **Sustained sung note**, 4–6 s, steady "ah" on a comfortable pitch | steady-state tuning (±10 ct), no metallic warble, formant naturalness |
| 2 | **Vibrato phrase**, 2–3 long notes with natural vibrato | vibrato follow / no wobble artefacts, *Vibrato Follow* 0 % vs 100 % |
| 3 | **Fast melodic run**, 8–16 notes, staccato and legato | note-change tracking, diatonic interval switching, *Smooth* setting |
| 4 | **Speech-like phrase**, spoken or rap line | intelligibility, voiced/unvoiced switching, no warble on gliding speech pitch |
| 5 | **Breaths and plosives**, phrase with audible breaths, "p/t/k" and "s/sh" | consonant pass-through, de-esser, no chirps or clicks at onsets |
| 6 | **Low male note** (E2–A2) and **high female note** (C5–A5) | tracking range per quality mode |

For automated tests and quick renders without recordings, `hf_render --test out.wav [preset]`
synthesises a sung-style C-major arpeggio with vibrato and noise "s" bursts. The unit tests
generate band-limited vowel signals (glottal harmonics shaped by three formant resonances) and
band-limited noise (`tests/TestSignals.h`).

Render a clip through any preset, offline, with latency compensation:
```
hf_render vocal.wav out.wav 3 2          # preset 3 (Gospel Stack), quality High
hf_render vocal.wav out.wav my.hfp 1     # a user preset file, Balanced
```
