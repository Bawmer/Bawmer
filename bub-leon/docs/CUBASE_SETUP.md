# Cubase 16 setup

## 1. Virtual MIDI ports (loopMIDI)
Install loopMIDI (Tobias Erichsen) and create exactly these two ports:

| Port | Direction |
|---|---|
| `BUB LEON Bridge In` | backend → Cubase (the script's MIDI input) |
| `BUB LEON Bridge Out` | Cubase → backend (the script's MIDI output) |

In Cubase › Studio › Studio Setup › MIDI Port Setup, untick **In 'All MIDI Inputs'** for both ports so bridge
SysEx never reaches your tracks.

## 2. MIDI Remote script
`bubleon install-midi-remote` copies `BubLeon_Bridge.js` to
`Documents\Steinberg\Cubase\MIDI Remote\Driver Scripts\Local\BubLeon\Bridge\`. Then Studio › MIDI Remote Manager ›
**Reload Scripts**. Cubase detects the port pair automatically; if not, add the surface *BubLeon – Bridge*
manually in the MIDI Remote tab and select the two ports. The backend shows *Cubase (MIDI Remote): connected*.

**Self-test:** in the desktop app open AI Mixer and move a fader. The badge must read **verified**; after the
first round trip `get_host_capabilities` marks volume as `verified_on_host`.

## 3. MIDI file import preferences (once)
Preferences › MIDI › MIDI File:
- ✔ **Import to Instrument Tracks** (otherwise Cubase creates MIDI tracks)
- ✔ **Import Markers** (section markers — needed for "play the second drop")
- ✔ Import Master Track Events (tempo / time signature)

## 4. Recommended template
Create a project template "BUB LEON" with Groove Agent SE, Retrologue, Padshop and HALion Sonic instrument tracks
named Drums, Percussion, Bass, Sub Bass, Chords, Pad, Stabs, Pluck, Arp, Lead, Counter Melody, FX, Atmosphere,
group channels (Drums, Music, FX) and the *BUB LEON Link* plugin on the Stereo Out. Importing a BUB LEON MIDI
file into it gives each part the right instrument immediately (MIDI Remote cannot load plugins).

## 5. BUB LEON Link plugin
Copy `BUB LEON Link.vst3` to `C:\Program Files\Common Files\VST3\`, rescan in Studio › VST Plug-in Manager,
insert it **last** on the Stereo Out (it is bit-transparent). It streams meters to the backend and records the
master bus when `export_mixdown` runs. Captures are written only to `%APPDATA%\BubLeon\captures\`.

## Mixer bank size
The script binds the first 64 channels of the MixConsole (audio, instrument, sampler, MIDI, group, FX). Hide
unused channels or reorder if your project has more.
