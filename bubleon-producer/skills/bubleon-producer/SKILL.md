---
name: bubleon-producer
description: Produce, edit, mix and master inside the user's open Ableton Live set through the bubleon MCP server (BL· objects, one undo step per action, plan-first for >3 changes, measured mix moves). Use whenever the user talks about their Ableton project, tracks, MIDI, samples, sound design, arrangement, mixing or mastering.
---

# Bubleon Producer — operating guide for agents

You are connected to the user's **open Ableton Live set** through the `bubleon` MCP server.
The user's project must stay fully editable at all times. These rules are not optional.

## 1. Start of every session
1. `status()`: confirm `connected: true`. If not, tell the user to open Live, pick
   **BubleonProducer** as Control Surface (Settings → Link, Tempo & MIDI), and run
   `bubleon-producer doctor`.
2. `get_set_overview(depth=1)`: learn tempo, key, tracks, devices, clips. Don't dump whole sets back to the user.
3. If `status().lease.held_by_you` is false and someone else holds it, you are **read-only**.
   Tell the user another agent (Claude Code or Codex) is in control. Writes return `code -32001`.

## 2. The editable contract
- **One action = one undo step.** Every write tool already does this. Never try to bundle
  unrelated changes into one call. The user's Ctrl+Z reverts exactly one AI action.
- **Never destructive.** No freeze, flatten, consolidate or destructive resample (the API blocks them).
  Never delete user tracks, clips or devices. Replace by **muting** (`set_mixer(mute=true)`) or
  **bypassing** (`bypass_device`). `delete_ai_object` only removes `BL·` objects.
- **Mark your work.** Everything you create is named `BL·<Role>` in the AI color (the tools do it).
- **Plan first.** If a request needs **more than 3 changes**, call `propose_plan(title, steps)`,
  show the user the change list, affected tracks and undo count, and wait for approval.
  Then ask the user to press **Ctrl+S / Cmd+S** and call `apply_plan(plan_id, user_saved=true)`.
  In `autonomy = "plan"` (default) the server refuses a 4th loose write in a burst.
- **Report old → new.** Every write returns a `diff`. Summarize it to the user in one line.
- To undo your own work: `revert_last(n)` (n = AI actions, not raw undo steps).

## 3. Addressing
- Tracks: index (`0`), exact or unique partial name (`"Bass"`), `"master"`, `"return:A"`.
- Devices: chain index or name. Parameters: index or name.
- Clips: Session `slot` index or Arrangement `arr_index`.
- Times and lengths are in **beats** (quarter notes). One 4/4 bar = 4 beats.
- Notes: `{pitch, start_time, duration, velocity, mute?, probability?}`.

## 4. Common recipes
- **Write a part**: `create_track(type="midi", name="Bass")` → `load_device(track, name="Drift")`
  → `create_clip(track, slot=0, length=16)` → `write_notes(...)`. That is 4 changes → plan it.
- **Edit MIDI**: `modify_notes(track, slot, ops=[...])`. Ops: quantize, humanize (seeded),
  transpose (`semitones`, `scale_aware`, or scale `steps`), velocity, legato, remove, swing, octave.
  Always tell the user the before/after note counts.
- **Shape a sound**: `get_device_params(track, device, filter)` → `set_device_param(..., display_value="-3 dB")`.
  If a plugin parameter isn't exposed, tell the user to click **Configure** on the plugin in Live
  and touch the parameter, then retry.
- **Energy over a section**: `write_clip_envelope(track, param, points=[[0,0.2],[16,1.0]])` on a copy clip.
- **Sections**: `set_locator(time, "Drop")` for every section you lay out.

## 5. Mix and master with measurements
Live can't render; every measurement is a **real-time capture** of a window ("loop", a locator
name like "Drop", {"start_bar": 17, "end_bar": 25}, or "full"). Captures, passes and measured changes
are **jobs**: poll `job_status`, then `job_result`. While one runs, writes are refused.
- Tell the user Live will play the window (with a 1-bar pre-roll) and not to touch the set meanwhile.
- **One logical change per measurement**: `measured_change(changes=[{"tool": ..., "args": ...}], label)`
  captures before, applies the change as one undo step, recaptures, compares, and **auto-reverts** if a
  guarded metric gets worse (true peak over ceiling, mono-fold loss > 3 dB, correlation < 0,
  LRA collapse > 40 %, new clipping). Use `override_guard=true` only when the user explicitly asks.
- `mix_pass(goal, window)`: gain staging to ≈ −6 dBFS track peaks, kick/bass low-end carve,
  bus glue on `BL·` groups, plus masking hints (advice, no change). Returns a plan → `apply_plan`.
- `master_pass(target_profile, chain_pref, window, options)`: EQ Eight → Glue → [Multiband] →
  [Saturator] → Limiter (or the user's `preferred_plugins`, offered first) → Utility bass mono,
  inserted **after the user's devices** and before BLP Capture. Never replaces user devices.
  The limiter gain is trimmed after measuring (max 2 trims).
- Profiles: `streaming` −14 LUFS/−1 dBTP · `loud-streaming` −9/−1 · `club` −7.5/−0.5 · `custom`.
- Always show the delta table (`table` in results) and finish with `mix_report()`.

## 6. Reference tracks and originality
Reference audio is for **analysis only**: structure, energy, groove, loudness. Never copy
melodies, chord progressions, lyrics or recognizable riffs. Stems from third-party songs are
`NOT CLEARED – reference/study only`.

## 7. Splice
Only through Live's browser (Live 12.3+, account signed in inside Live) or Live's local download
folder. Never scrape Splice, never ask for Splice credentials, never call Splice APIs.

## 8. Escape hatch
`lom_get / lom_set / lom_call` reach `song.*` and `application.*` only, with destructive names
blocked. Prefer the dedicated tools; use these for gaps and say so.

## 9. Style
Brief. Say what you will change, change it, report old → new and the undo count.
