# Example production commands

Codex / Claude Code understand free-form language and call the tools below with structured arguments. The desktop
command box understands the same commands through the built-in deterministic grammar (`interpret_command`).

| You say | Tool call | Result status |
|---|---|---|
| Create a dark melodic techno track at 128 BPM in F minor. | `create_project {prompt, genre:"melodic techno", bpm:128, key:"F minor"}` | `indirect` (import the .mid) |
| Produce a festival-ready progressive house track with emotional chords and a powerful drop. | `generate_full_song {prompt, genre:"progressive house"}` → `get_job` | job → `indirect` |
| Build an Afro House arrangement using my personal sample library. | `create_project {genre:"afro house", use_sample_library:true}` | `indirect` + rendered stems |
| Create a cinematic trance track at 138 BPM. | `create_project {genre:"cinematic trance", bpm:138}` | `indirect` |
| Make the bassline more aggressive. | `regenerate_part {role:"bass", adjust:{aggressiveness:0.3}}` | `indirect` (only Bass changes) |
| Extend the second drop by 16 bars. | `edit_arrangement {section:"drop", occurrence:2, bars:16}` | `indirect` |
| Replace the kick with a deeper, punchier sample. | `replace_sample {category:"kick", descriptors:["deeper","punchier"]}` | `indirect` (new stem) |
| Mix and analyze the entire project. | `export_mixdown {}` (plugin capture) → report | `verified` / `not_connected` |
| Lower the kick by 2 dB. | `set_track_volume {track:"kick", delta_db:-2}` | `verified` with Cubase's displayed dB |
| Pan the percussion 25 percent left. | `set_track_pan {track:"percussion", pan:-25}` | `verified` |
| Mute all atmospheric tracks. | `mute_track {tracks:["atmospheric"]}` (role words expand to project tracks) | `verified` |
| Solo the bass and kick. | `solo_track {tracks:["bass","kick"]}` | `verified` |
| Reduce the lead reverb. | `set_send_level`-style change needs an existing send; v1.0: `set_channel_eq` / advisory | `unsupported` for inserting/adjusting plugin reverbs |
| Balance the drums against the bass. | `get_mixer_state` → `set_track_volume` (×n) | `verified` per fader |
| Create more headroom on the master. | `set_track_volume {track:"master", delta_db:-3}` | `verified` |
| Make the mix wider without weakening mono compatibility. | `analyze_mix` → advisory recommendations (width tools are plugins) | `unsupported` as an automatic action |
| Play the second drop. | `transport_play {section:"drop", occurrence:2}` | `verified` (position read back first) |
| Loop bars 33 to 49. | `set_locators {start_bar:33, end_bar:50}` | works when bars are section/marker starts; else `unsupported` |
| Jump to the breakdown. | `transport_seek {section:"breakdown"}` | `verified` |
| Stop playback. | `transport_stop {}` | `verified` |
| Play the song from the beginning. | `transport_play {from_bar:1}` | `verified` |

## CLI
```bash
bubleon generate "uplifting trance 138 bpm, 6 minutes" --seed 42 --preview
bubleon scan "D:\Samples"
bubleon analyze "D:\Mixdowns\track.wav" --genre techno --reference "D:\Refs\ref.wav"
bubleon capabilities
bubleon doctor
```
