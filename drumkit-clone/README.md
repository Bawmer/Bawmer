# Drumkit Clone

A VST3 instrument (plus AU on macOS and a standalone app). Drop a loop, a one-shot
or a whole song on it and it turns the audio into a kit: it finds every hit, groups
them by sound, isolates a one-shot of each group and lays them out on 16 pads,
ready to play from MIDI.

![Drumkit Clone](docs/screenshot.png)

## Installing on Windows

Run `DrumkitClone-<version>-Windows-x64-Setup.exe` (from the **Drumkit Clone
Installer (Windows x64)** artifact of the GitHub Actions build). It installs the
VST3 plug-in, AI drum model included, into `C:\Program Files\Common Files\VST3`,
plus an optional standalone app, and adds an uninstaller to *Apps & features*.
Then rescan plug-ins in your DAW.

The installer isn't code-signed yet, so Windows SmartScreen may say it "protected
your PC": click **More info -> Run anyway**.

## Using it

1. Add **Drumkit Clone** to an instrument track.
2. Drag an audio file onto the window (or **Load audio...**). WAV, AIFF, FLAC, OGG
   and MP3 work everywhere; the first 10 minutes of a file are analysed.
3. Play. Pad 1 is **C1** (MIDI note 36) and the pads go up chromatically to D#2,
   bottom-left to top-right like a drum machine. Click a pad to audition it.

| Control | What it does |
| --- | --- |
| AI isolation | **Auto** (default) pulls the drums out of full mixes with a neural network before finding hits, and skips it for material that is already just drums. **On** always isolates, **Off** never does. |
| Sensitivity | Higher finds quieter hits (ghost notes, soft hats). Lower ignores them. |
| Separation | Higher splits similar sounds onto more pads; lower merges them. |
| Re-analyze | Runs the same file again with the current two settings. |
| Gain / Tune / Pan | Per pad, automatable. Tune is ±24 semitones. |
| Master | Output level. |
| Export kit... | Writes every pad as a 24-bit WAV into a `<name> Kit` folder, plus a `MIDI` folder with the pattern. |
| Drag a pad out | Drops that pad's WAV straight into the DAW or a folder. |
| **Drag MIDI to DAW** | Drops the loop's pattern as MIDI, one track per drum (see below). |
| MIDI tag on a pad | Drags just that drum's MIDI part. |

## Editing a pad's sample

Double-click a pad (or select it and press **Edit sample**) to open the editor.

![Sample editor](docs/sample-editor.png)

| Control | What it does |
| --- | --- |
| Start / End bars | Drag to trim the sample (or type exact values in ms below). |
| Fade squares | Drag the top squares to set the fade-in and fade-out (equal-power curves). |
| Reverse | Plays the trimmed region backwards; the waveform flips so left is always what plays first. |
| Pitch | Shifts the pitch ±24 semitones and keeps the length (Tune, below the pads, repitches like a classic sampler and changes the length). |
| Stretch | Makes the sample 25-400 % as long and keeps the pitch. The first ~12 ms of the attack are kept as they are, so hits stay punchy. |
| Play / click the waveform | Auditions the pad. Each change also plays it once when you let go. |
| Replace... | Puts your own one-shot on the pad. Its hits and MIDI stay, so the pattern now plays your sound. |
| Reset | Back to the sample as it was found. |

Edits are non-destructive: the original is kept and saved with the project, and
Reset always brings it back. Exports and drag-outs use the edited sound.

You can also drop an audio file straight onto a pad to replace that pad's sound,
or onto an empty pad to add it - a kit can be built from your own one-shots
without analysing anything.

## Groove: swing, rolls and new grooves

Click **GROOVE** (above the pads) for a step sequencer over the kit. It starts with
the groove found in the loop (its first bar, or two), quantised to 16ths.

![Groove](docs/groove.png)

| Control | What it does |
| --- | --- |
| Steps | Click to add or remove a hit; drag up/down on a hit for its velocity. Right-click (or shift-click) a hit for a **roll**: x2, x3, x4 strokes within the step. Click a drum's name to hear it. |
| Swing | 50 % is straight, ~58 % a light shuffle, 66 % triplet swing, 75 % hard. Pushes every second 16th late. It is a plug-in parameter, so it can be automated, and it also swings the quantised **DRAG MIDI TO DAW** export. |
| Roll new groove | A new groove from this kit, built on the one in the loop: the kick on 1 and snare/clap on 2 and 4 stay, everything else is re-dealt with weights that suit each drum (busy hats, syncopated kicks, ghost notes, open hats on the off-beats, tom fills at the end). Click again for another take; **Original** brings back the loop's groove. |
| Variation | How far a new groove moves from the original (0 % = same). |
| Rolls | How many drum rolls a new groove gets: crescendo snare/tom rolls into the next loop, hi-hat ratchets, the odd kick double. |
| Length | 1 or 2 bars. |
| Preview | Plays the groove on its own, at the BPM box's tempo (or the DAW's). |
| Sync to DAW | Plays the groove whenever the DAW plays, locked to its bars and tempo. |
| Drag groove MIDI | Drops the groove - swing and rolls included - into the DAW, one MIDI track per drum (per the Notes / Files settings), exactly one or two bars long so it loops cleanly. |

The groove, swing and settings are saved with the project.

## Loop to MIDI tracks

After a loop is analysed, hold **DRAG MIDI TO DAW** and drop it on your DAW's track
area. Each drum becomes its own MIDI track (Kick, Snare, Hat...), with the hits at
the times they happen in the loop and velocities that follow the original dynamics.

| Option | What it does |
| --- | --- |
| BPM | Tempo the notes are written at. It is detected from the loop (a loop cut to whole bars gets its exact tempo); correct it here if it is wrong, e.g. half or double. |
| Quantize | Off keeps the groove; 1/8, 1/16 or 1/32 snaps notes to the grid. |
| Notes | **Pads**: C1 upwards, so the tracks play Drumkit Clone's pads. **GM drums**: Kick 36, Snare 38, Clap 39, Closed hat 42, Open hat 46, Toms 45-50, Crash 49, to drive any drum plugin. |
| Files | **One per drum** drops several `.mid` files at once (Kick.mid, Snare.mid...) - most DAWs (Ableton Live, Cubase, Studio One, Reaper, Bitwig, Logic) create one track per file. **Multi-track** drops one Type 1 `.mid` with a named track per drum, for DAWs that split multi-track files themselves. |

To hear the drums from the Drumkit Clone pads, route each new MIDI track to this
instance (or put a Drumkit Clone on each track with the same kit loaded - the
kit is saved per instance). With **GM drums** any GM-mapped drum instrument works.

The coloured markers on the waveform show which pad each detected hit went to.
The kit is saved inside the DAW project, so a session reopens with its pads even
if the original file is gone.

## AI drum isolation

Dropping a whole song works best with **AI isolation** on (Auto turns it on by
itself for full mixes). Before looking for hits, a neural network separates the
drums from vocals, bass and other instruments; the kit is then built from the drums
alone, and **Export kit...** also saves the isolated `Drum stem.wav`.

The network is the drums model of [Spleeter](https://github.com/deezer/spleeter)'s
pretrained 4-stem separator (Deezer, MIT licence), run natively inside the plugin -
no ML runtime or internet connection. Its weights are `drums-unet.bin` (20 MB) in the
plugin's `Contents/Resources` folder, so keep the `.vst3` folder in one piece when
installing. A 3-minute song takes roughly 10-20 seconds on a 4-core machine.

Quality: it is a solid, older open model (around 6 dB SDR on drums in published
benchmarks) - kick, snare and hats come through cleanly in most mixes; expect some
bleed from bass and synths with sharp attacks, and less separation than today's
best commercial separators. Drum-only loops are left untouched in Auto mode.

## How it works

0. **Isolate** (songs) - the AI drum isolation above.
1. **Find hits** - spectral flux over mel bands with an adaptive threshold, then
   each onset is moved onto the actual start of the attack.
2. **Group by sound** - every hit gets a level-independent spectrum and decay
   shape, with whatever was already sounding before the hit subtracted, and the
   hits are clustered. The 16 groups with the most hits become pads.
3. **Isolate** - for each group the most typical hit with the most room to ring
   is cut out. Two things clean it up: anything that was sounding just before the
   hit is spectrally subtracted, and where the group has three or more hits, only
   what those hits have in common is kept - so a bass note or vocal that happened
   to sit under one hit is removed.
4. **Name and lay out** - a rough guess (Kick, Snare, Clap, Hat, Open Hat, Tom,
   Perc, Cymbal) orders the pads.

What to expect: loops and drum stems come out clean. In a dense full mix, sounds
that always land together (a kick with the same bass note every time) end up on
one pad, and pitched instruments with sharp attacks can claim pads of their own.
AI isolation (on by default for full mixes) removes most of that.

## Building

Needs CMake 3.22+ and a C++17 compiler. JUCE 8.0.4 is downloaded on first
configure (or pass `-DJUCE_PATH=/path/to/JUCE`).

```bash
cmake -S . -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build --config Release
```

The plugin lands in `build/DrumkitClone_artefacts/Release/VST3/Drumkit Clone.vst3`.
Copy it to your VST3 folder, or add `-DDKC_COPY_AFTER_BUILD=ON` to have the build
do that:

- Windows: `C:\Program Files\Common Files\VST3`
- macOS: `~/Library/Audio/Plug-Ins/VST3`
- Linux: `~/.vst3`

Linux also needs `libasound2-dev libx11-dev libxrandr-dev libxinerama-dev
libxcursor-dev libxext-dev libfreetype-dev libfontconfig1-dev`.

The repository's **Drumkit Clone** GitHub Actions workflow builds Windows, macOS
(universal) and Linux bundles and attaches them to each run as downloadable
artifacts. They are unsigned; on macOS run
`xattr -cr "Drumkit Clone.vst3"` after downloading.

`build/DrumkitCloneTests_artefacts/Release/DrumkitCloneTests` is a self-test that
synthesises drum material and checks hit detection, grouping, isolation, MIDI
playback and state save/restore.

JUCE is used under its AGPLv3 / commercial licence terms; VST is a trademark of
Steinberg Media Technologies GmbH. The drum model comes from Spleeter (MIT, Deezer);
see `Resources/THIRD_PARTY_NOTICES.txt`. `tools/export_spleeter_drums.py` rebuilds
`drums-unet.bin` from Spleeter's published checkpoint.
