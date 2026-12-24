# Stem Studio

Drop in a finished mix, get up to **18 separate instrument tracks plus MIDI**, ready to
drag into your DAW. Runs entirely on your own computer, on your NVIDIA GPU.

![Session view](docs/session.png)

## Install (Windows)

1. Update your NVIDIA driver.
2. Download this repository and double-click **`Install Stem Studio.bat`** in the `stem-studio` folder.
3. Start **Stem Studio** from the desktop.

No administrator rights and no existing Python needed. The installer picks the CUDA build
that matches your driver. Plan for about 8 GB of disk space. Models are downloaded the first time a
stem is used (about 78 MB per instrument, 25 MB kept). Everything lives in
`%LOCALAPPDATA%\StemStudio`; to uninstall, delete that folder and the two shortcuts.

Linux: install [uv](https://docs.astral.sh/uv/), then run `./install.sh`.

## VST3 plugin (Windows)

Run `StemStudio-VST3-Setup`. It installs the plugin into `C:\Program Files\Common Files\VST3` and the separation
engine with the desktop app into your user account, so the steps above are not needed.

![Plugin](docs/plugin.png)

1. Put *Stem Studio* on the master or an audio track as an audio effect. It does not change the sound passing through.
2. Press **Record** and play the song; recording starts and stops with your DAW. Or drop an audio file into the window.
3. Press **Split**. The work runs outside the DAW on your GPU, so you can keep working.
4. Listen with Solo and Mute, then drag single stems, single MIDI parts or everything into your project.

A recording takes over the project tempo, so its MIDI lines up with your bars. The window shows the bar at which the
recording began; place the stems there. Recordings are kept in `Music\Stem Studio\Recordings`.
The engine starts by itself and closes after ten minutes without use. Its log is `%LOCALAPPDATA%\StemStudio\engine.log`.

The plugin uses JUCE 8 (AGPLv3 or commercial licence). Distributing it closed-source needs a JUCE licence.

## What you get

```
My Song/
  Audio/01 Lead Vocal.wav ... 18 Woodwinds.wav, 19 Residual.wav
  MIDI/00 All parts.mid, 00 Chords.mid, 03 Kick.mid, 04 Snare.mid, 09 Bass.mid ...
  My Song.rpp          REAPER project with everything laid out
```

- **Sample-aligned.** Every file starts at zero and has the exact length and sample rate of your
  mix. 24-bit WAV, 32-bit float WAV or 24-bit FLAC.
- **Nothing gets lost.** The *Residual* track holds whatever no stem claimed, so all tracks at
  0 dB sum back to your mix (to within one or two 24-bit steps). If a file would clip,
  *all* files get the same small trim, shown in the session header.
- **MIDI lines up with the audio** when your project runs at the BPM in the session header.

**Ableton Live:** set the project tempo to the shown BPM, select all files in `Audio`, hold Ctrl and
drop them into the empty area of Arrangement view (Ctrl puts each file on its own track). Turn *Warp*
off for the clips. Drop `00 All parts.mid` the same way; Live creates one MIDI track per part.

## Chords and key

Every split also finds the song's chords and key, from the complete mix, whichever stems you choose.

- The app and the plugin show them above the tracks, with the current chord highlighted. Click a chord to jump there.
- `MIDI/00 Chords.mid` has the chords as playable notes: bass note plus a close voicing around middle C. In the plugin,
  drag it from the *Chords* row.
- Chord names are also written as markers into `00 All parts.mid` and the REAPER project.
- Recognised: major, minor, 7, maj7, m7, 6, m6, mMaj7, dim, dim7, m7b5, aug, sus2, sus4, and inversions (C/E) when the
  bass stem is split with MIDI on. Changes are moved onto the beat when the song keeps a steady tempo.

Measured on 12 rendered songs with known chords (drums, bass, two chord instruments and a melody): root right 97 % of
the time, major/minor 97 %, seventh chords 88 %, key right in 9 of 12. The key rules were tuned on these same songs
and real recordings are harder, so expect lower
numbers there. Closely related keys (G minor and Bb major, for example) are the usual key mistake.
The recogniser is [BTC](https://github.com/jayg996/BTC-ISMIR19) (Park et al., ISMIR 2019, MIT licence).

## The stems

Choose any 18 of 54: lead and backing vocals, kick, snare, hi-hat, toms, cymbals, percussion, bass,
acoustic and electric guitar, piano, electric piano, organ, synth, strings, brass and woodwinds are the
*Full session* preset. Single orchestral instruments, mallets and plucked instruments are available too.

| Quality | Passes over each moment | Use |
| --- | --- | --- |
| Fast | 1 | checking a song |
| Studio | 2 | default |
| Max | 8 | final version, full 32-bit precision, at least 4x the time of Studio |

The number of stems hardly changes the processing time, because the expensive part of the network runs once.

## What to expect

Separation is an estimate, not the original multitrack. Measured on 20-30 s excerpts where the true stems are
known. SDR in dB, higher is better; "in the mix" is the score of doing nothing. MIDI is the note F1 score
(1.00 = every note right) on the *separated* audio.

| Part | SDR | In the mix | MIDI F1 | Test material |
| --- | --- | --- | --- | --- |
| Vocals (lead + backing) | 11.4 / 13.2 / 15.9 | -0.9 (first song) | | 3 released songs (MUSDB18 test set) |
| Drum kit | 8.5 / 2.1 / 7.5 | -6.5 (first song) | | same |
| Bass | 11.9 / 10.1 | -5.6 (first song) | | same, 2 songs with bass |
| Bass | 17.0 / 16.6 | -8.9 / -1.8 | 0.87 / 0.98 | 2 MIDI songs, soundfont (`tools/make_testsong.py`) |
| Kick | 5.3 / 9.4 | -18.2 / -9.0 | 0.96 / 1.00 | same |
| Snare | 4.3 | -19.5 | 0.92 | same |
| Hi-hat | 5.3 / 5.2 | -25.8 / -19.2 | 0.96 / 1.00 | same |
| Acoustic guitar | 6.5 | -10.5 | 0.75 | same |
| Electric guitar | 6.8 / 0.1 | 3.1 / -5.5 | 0.69 / 0.02 | same |
| Organ | 5.4 | -15.7 | 0.29 | same |
| Electric piano | 2.1 | -8.1 | 0.61 | same |
| Piano | -19.0 / -5.3 | -26.1 / -12.1 | 0.06 / 0.76 | same |

This is a small sample, and the model authors do not say which songs they trained on, so treat it as orientation.

- Vocals, bass, kick, snare and hi-hat are the strongest parts.
- Instruments with similar timbres get confused: piano and electric piano, strings and pads, acoustic and
  clean electric guitar. If two of them blur, choose the family stem (*Keys*, *Guitars*) instead.
- *Cymbals* is the kit minus kick, snare, hi-hat and toms. It also collects their separation errors.
- MIDI is a strong starting point for a part, not a finished score. Dense chords, organs and slow pads need the most correction.
- Stems that are only faint bleed are listed under *Not present in this song* and get no MIDI.

## Command line

```
stemstudio song.wav -o D:\Stems --preset "Band (12)" --quality max --bpm 128
stemstudio song.wav --stems lead-vocal,drums,bass --format wav32f
stemstudio --list
```

On Windows the command is `%LOCALAPPDATA%\StemStudio\env\Scripts\stemstudio.exe`.

## Troubleshooting

- **"Running on CPU"** in the title bar: the reason is shown next to it. After a driver update, run the installer again.
- **Not enough GPU memory:** the app already retries with smaller batches and shorter chunks. Close the DAW and browser if it still fails.
- **The window does not open:** see `%LOCALAPPDATA%\StemStudio\stemstudio.log`.

## Models and licences

| Part | Model | Licence |
| --- | --- | --- |
| Separation | [MVSep Mega 53](https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/tag/v1.0.21) (BS-RoFormer), [per-stem files](https://huggingface.co/noblebarkrr/BS-Roformer-MVSep-Mega-53-stems) | code MIT; the per-stem download page states no separate licence |
| Pitched MIDI | [Basic Pitch](https://github.com/spotify/basic-pitch), Spotify | Apache-2.0 |
| Piano MIDI | [Transkun v2](https://github.com/Yujia-Yan/Transkun) | MIT |
| Drum MIDI | own transient detector | |

Check the separation model's terms before commercial use. You also need the rights to the music you process.

## Development

```
EXTRAS='[dev]' ./install.sh && .venv/bin/python -m pytest
python tools/make_testsong.py song.mid out/    # exact ground truth, needs fluidsynth
```

`roformer.py` network, `separate.py` chunking and GPU memory, `pipeline.py` one job from mix to session,
`midi/` transcription, `server.py` local API (127.0.0.1 only), `static/` interface.
