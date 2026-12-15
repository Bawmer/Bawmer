# Demo audio

Everything here is generated — no recorded audio is bundled or used. The singing comes from
`tools/VoiceSynth.h`, a source-filter singing synthesizer written for this project, and some of
it is then processed by the HarmonyForge engine itself.

```
cmake --build build --config Release --target hf_make_demos
build/bin/Release/hf_make_demos <output-dir> [sample-rate]
```

The phrase is an original lyric, "Carry me home, the morning is near", in D major at 76 bpm.

| File | What it is |
|---|---|
| `01_solo_female_dry.wav` | The alto lead on its own, dry. This is the input the plug-in sees. |
| `02_solo_male_dry.wav` | The same line a baritone, an octave down, dry. |
| `03_forge_pop_thirds_female.wav` | HarmonyForge "Pop Upper Thirds" on the alto lead: diatonic 3rd and 5th above, with the two voices given different formant shifts so they read as two singers. |
| `04_forge_gospel_stack_male.wav` | HarmonyForge "Gospel Stack" on the baritone lead: three harmony voices, each with its own formant shift and humanisation. |
| `05_quartet_four_singers.wav` | Not the plug-in. Four parts, each sung by a *separately synthesized* voice (alto, darker alto, tenor, bass), panned and mixed with a little reverb. |
| `06_voice_characters.wav` | The same opening line in five voice types in turn — bass, baritone, tenor, alto, soprano — to hear the vocal-tract difference on its own. |

## How the voices differ

A voice is not just a pitch. Each synthesized singer has its own vocal-tract length (which
scales every formant), its own glottal shape (the LF parameter `Rd`, running from a pressed,
bright voice to a lax, breathy one), its own breath level, and its own vibrato rate and depth.
Formant tuning — raising F1 to meet the fundamental on high notes — is switched on for the
female voices, as singers actually do.

Measured on the sustained vowel in `06_voice_characters.wav`, F1 rises from 259 Hz on the bass
to 590 Hz on the soprano for the same vowel, and the upper formants move with it. That is a
real timbral difference, not a transposition.

## What was verified

These were checked by measurement, not by ear:

* **Pitch** — every note is within 13 cents of the score (vibrato accounts for most of that).
* **Harmony** — on the lead note A4 the strongest added partials are C#5 and E5, the diatonic
  third and fifth above in D major, about 36 dB above the nearest non-chord tones; on G4 they
  are B4 and D5. The plug-in is picking the right notes from a synthesized voice.
* **Vibrato** — 5.9–6.2 Hz at roughly ±21 cents, inside the natural range for a singer.
* **Spectrum** — the sung vowel falls about 14 dB/octave between 1 and 8 kHz, near the 6–12
  dB/octave that real sung vowels show, with the singer's-formant bump visible near 2.5 kHz.
* **Technical** — no clicks, no DC offset, peaks at −2 dBFS, nothing non-finite.

## Limitations

This is a synthesizer, not a singer. It has no consonant cluster model, no breath noise between
phrases, and no phrase-level expression beyond the scripted dynamics, so it reads as a good
synthetic voice rather than a recorded one. For final listening tests on the plug-in, use real
vocal recordings as described in [TEST_AUDIO.md](TEST_AUDIO.md).
