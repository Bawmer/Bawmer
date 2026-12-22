# Lumen Master

Mastering workstation and AI stem splitter for Windows 10/11 x64. Everything runs on your computer: no
account, no upload, no per-song price. The only network access is the one-time download of an AI model.

![Mastering](docs/master.png)

![Stems](docs/stems.png)

## Install

Every push builds the installer on Windows: **GitHub → Actions → Lumen Master → latest run → Artifacts →
`Lumen-Master-Windows-x64`**. The installer is not signed, so SmartScreen asks once (*More info → Run anyway*).

Needs about 8 GB RAM for stem splitting. Mastering alone is light.

## Mastering

1. Drop one or more mixes on the window (WAV, AIFF, FLAC, MP3, M4A …).
2. Compare three masters: **Open** (−13 LUFS), **Modern** (−10) and **Impact** (−7.5). Keys `1` `2` `3`.
3. Press `A` to switch between original and master at the same sample. *Match level* removes the loudness
   difference, so you judge the sound and not the volume.
4. Refine with the knobs while it plays. Double-click a knob to reset it, hold `Shift` for fine steps.
5. **Match a reference…** moves the tone (and, if you want, the loudness) to a finished song.
6. **Export master**, or **Export all masters** for the whole list: WAV 16/24/32-bit, FLAC, AIFF, MP3 320.

*Keep the loop point seamless* is for loops and samples: same length to the sample, no click when repeating.

The mastering decisions come from measurements (BS.1770 loudness, spectrum, crest factor, stereo image), not
from a neural network. Neural networks are used for the stems only.

Chain: normalise → 20 Hz high-pass → corrective and macro EQ → dynamic de-harsh → 3-band glue → mono bass and
width → warmth and soft clip (2× oversampled) → look-ahead true-peak limiter. Preview and export run the same code.

## Stems

| Model | Stems | Download | Speed |
| --- | --- | --- | --- |
| Fast | drums, bass, vocals, other | 166 MB | about 0.6× song length on 4 cores |
| Studio | same, one specialist network per stem | 662 MB | about 4× Fast |
| Six stems | adds guitar and piano | 136 MB | like Fast |

- *Quality* repeats the split at shifted positions and averages the results.
- Mute, solo, level and pan each stem, then export files or press **Master this mix**.
- **Drag to DAW** drops a stem straight into Ableton Live or a folder.
- Together the stems equal the original: what the network cannot assign goes to *other*.
- The processor is the default. *Try the graphics card* uses DirectML, which is known to compute wrong stems with
  this network on some cards. The app therefore compares a test segment with the processor and falls back if it differs.

## Keys

`Space` play · `A` original/master · `1` `2` `3` version · `←` `→` 5 s · `Home` start · `Ctrl+O` add files ·
drag on the waveform to loop a section

## Develop

```bash
npm install
npm start
npm test                 # DSP and engine
npm run test:ui          # drives the real app (Playwright)
npm run dist             # Windows installer, run on Windows
```

`dsp/` mastering engine (no dependencies) · `engine/` files, models, separation · `electron/` shell · `ui/` window
