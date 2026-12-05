# KitBridge

Converts Native Instruments Maschine drum kits into Ableton Live Drum Racks (`.adg`).
It's a Windows 11 desktop app (PySide6) and also has a CLI.

**Inputs:** Maschine 2 groups (`.mxgrp`), Maschine 1 groups (`.mgrp`), sounds (`.mxsnd`) and
plain sample folders (`.wav .aif .aiff .flac`). You can drop single files or whole folders.
Folders are scanned recursively.

**Output:** one `.adg` per kit. Pad 1 (bottom-left) lands on C1 (MIDI 36) and pad 16 on D#2
(MIDI 51). Pads keep their positions. When the source has choke, tune, volume or pan values,
they're applied. With **Collect samples** on, the samples are copied to `<Kit>/Samples/` next to
the `.adg`, and the preset refers to them with relative paths.

---

## Install (Windows 10/11 x64)

Download **`release/KitBridge-Setup-1.0.0-win-x64.exe`** and run it. It installs for your user
(no admin prompt; "all users" is offered), adds Start-menu entries **KitBridge** and
**KitBridge template folder**, an optional desktop icon, and an uninstaller.
Then put your `template_drumrack.adg` (see below) in the template folder
(`%APPDATA%\KitBridge\templates`).

## 1. Make the template in Ableton Live 12 (once)

KitBridge never writes the Ableton schema itself. It clones a rack that Live saved, so you need
to make that rack once:

1. On a new MIDI track, drag in an empty **Drum Rack**.
2. Drag any short one-shot sample onto pad **C1**. Live creates a **Simpler** on that pad.
   Leave Warp off (the default for one-shots).
   *A sample has to be loaded. KitBridge clones its sample reference.*
3. Don't add other pads, effects or macro mappings.
4. Save the rack as a preset (the disk icon in the rack title bar) and name it `template_drumrack`.
5. Copy the `.adg` from your User Library (`Presets\Instruments\Drum Rack\`) to
   - `%APPDATA%\KitBridge\templates\template_drumrack.adg` (installed app; Start menu →
     *KitBridge template folder*), **or**
   - `kitbridge\templates\template_drumrack.adg` (source checkout or build), **and/or**
   - `templates\template_drumrack.adg` next to `KitBridge.exe`,
   - or point **Settings → Template** at it.

KitBridge reads the C1 pad from this template and works out how Live stores the note. Live 12
saves C1 as `ReceivingNote = 92` (that is, 128 − note). If the template is wrong (no Simpler,
no sample, not a Drum Rack), you get a clear error instead of a broken file.

## 2. Run from source

```bat
cd kitbridge
py -3.12 -m venv .venv
.venv\Scripts\activate
pip install -r requirements-dev.txt
set PYTHONPATH=%CD%\src
python -m kitbridge                  :: GUI
python -m kitbridge inspect <file-or-folder> [--raw]
python -m kitbridge convert <file-or-folder> -o out --collect [--pattern "{kit}_{date}"]
python -m pytest -q                  :: tests
```

## 3. How to test each step

| Step | What to run | What you should see |
|---|---|---|
| **Parser** | `python -m kitbridge inspect "C:\path\MyKit.mxgrp" --raw` | `--raw` lists every audio path found in the binary. Then you get the pad table: `A1 C1 Kick … <resolved path>`, with `MISSING (…)` where a file can't be found. |
| **.adg writer (one kit)** | `python -m kitbridge convert "C:\path\MyKit.mxgrp" -o C:\Temp\kb --collect` | `C:\Temp\kb\MyKit.adg` plus `MyKit\Samples\`. Drag the `.adg` into Live: the pads should be on C1… with the right names and samples. |
| **Batch** | `python -m kitbridge convert "C:\Users\Public\Documents\Native Instruments\Maschine 2 Library\Groups" -o C:\Temp\kb` | One line per kit (`[OK]`, `[MISSING]` or `[FAILED]`) and a `Done: x OK, y missing, z failed` summary. A broken file never stops the batch. Kits with missing samples also get a `<kit>_missing.txt`. |
| **GUI** | `python -m kitbridge` | Drop a folder in. Click a kit to see the 4×4 grid. Drag pads to move them, click a pad to hear it, then **Export all**. **Open output folder** opens the output folder. |
| **Packaging** | `build.bat`, then `dist\KitBridge.exe` | The same GUI as one exe. You can also drop files onto the exe icon. |

The unit tests (`python -m pytest -q`) cover string extraction (UTF-16LE/UTF-8, length prefixes,
zlib streams, unicode), pad→note mapping, unique XML Ids (and that `PointeeId` references still
point at the right target), the gzip round-trip, validation, collecting, batch mode, and a
headless GUI flow. They use a cut-down Live-shaped fixture template. Your real template is only
needed by the app.

## 4. Build the .exe

```bat
cd kitbridge
build.bat
```

This makes a venv, installs the requirements, runs the tests and then runs
`pyinstaller --noconfirm --clean kitbridge.spec`. The result is a single file,
`dist\KitBridge.exe`, with no console window. If `templates\template_drumrack.adg` exists at
build time, it's also baked into the exe. A `templates\` folder next to the exe always takes
priority, so you can swap the template without rebuilding.

If Inno Setup 6 is installed, `build.bat` also builds the installer
`dist\KitBridge-Setup-1.0.0-win-x64.exe` from `installer\kitbridge.iss`.

CI (`.github/workflows/kitbridge.yml`) builds the same exe and installer (and test-installs it) on Windows. Download it from the run's
**KitBridge-win-x64** artifact.

The exe is unsigned. If SmartScreen blocks it, choose **More info → Run anyway**.

## Settings

Settings are stored in `%APPDATA%\KitBridge\settings.json`.

| Setting | Meaning |
|---|---|
| Output folder | Where the `.adg` files go (default `Documents\KitBridge`) |
| NI library folders | Searched by file name when a stored path doesn't exist. The defaults are `C:\Users\Public\Documents\Native Instruments`, `%USERPROFILE%\Documents\Native Instruments` and `C:\Program Files\Native Instruments`. Add your own sample drives here. |
| Collect samples | Copies the samples into `<Kit>/Samples/` and uses relative paths, so the kit is portable |
| Naming pattern | Tokens are `{kit} {date} {time} {source} {type} {n}`, e.g. `{kit}_{date}` |
| Pad order | **Maschine** (group order) or **Alphabetical** |
| Sample folders | **Keyword map** (kick, snare, clap, closed hat, open hat, tom, perc, cymbal, fx) or **File name**. More than 16 samples are split into `Kit 1`, `Kit 2`, … |

## How it works

- **Parsing** (`strings.py`, `parser.py`): the Maschine formats are undocumented binary.
  KitBridge scans the raw bytes and any embedded zlib streams for UTF-16LE and UTF-8 strings that
  end in `.wav/.aif/.aiff/.flac`. NI length prefixes are used to cut off leading junk. The same
  sample stored more than once (full path plus file name) is merged. The order in the file
  becomes the pad order, and anything beyond 16 references is dropped with a warning.
- **Resolving** (`resolver.py`): KitBridge tries the absolute path first. Next it tries the path
  relative to the group file, including every suffix of the stored path and a `Samples\`
  sibling folder. Last, it searches the NI library folders by file name, preferring the match
  with the most matching parent folders.
- **Writing** (`adg.py`):
  - The template is unzipped and its DrumBranch is cloned once per pad.
  - These values are set on each pad: `ReceivingNote`, chain name, `ChokeGroup`, Simpler
    transpose/fine, chain mixer volume/pan, `FileRef` (`Path`, `RelativePath`,
    `RelativePathType`, `OriginalFileSize`), sample length and loop ends.
  - Every `Id` is renumbered so that no two are the same, while `PointeeId` references inside
    each pad still point at that pad's own targets.
  - The XML is re-parsed and validated (pad count, notes, unique Ids, sample paths), then
    gzipped. The gzip output is checked to decompress back to the same XML, and only then is the
    file saved, atomically.

## Known limits

- The parser is a heuristic. Choke, tune, volume and pan are only picked up when they're stored
  as readable text, which most binary Maschine files don't do. Otherwise you get Live's defaults
  (no choke, 0 st, 0 dB, center).
- A Maschine sound with several samples (zones or layers) uses its first sample.
- `OriginalCrc` is written as 0, because Ableton's checksum algorithm isn't public. Live still
  loads files by their path.
- Relative paths use `RelativePathType = 3` (relative to the document). Absolute paths are
  always written as well.
- Running the CLI from the windowed `KitBridge.exe` prints nothing. Use `python -m kitbridge`
  for CLI output.
