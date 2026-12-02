"""JSON-RPC method table. Every function runs on Live's main thread.

Each handler takes (ctx, params) and returns a JSON-serializable dict.
Write handlers are registered with ``write=True``: the dispatcher checks the lease
and wraps the call in one undo step.
"""
from . import notes_ops
from .lom_util import (
    BL_PREFIX, RpcError, NOT_FOUND, INVALID_PARAMS, resolve_track, track_ref, resolve_device,
    resolve_param, resolve_clip, param_display, set_param, volume_db_to_value, note_to_dict,
    is_bl, bl_name, safe,
)
from .rpc import CAPABILITY_MISSING, FORBIDDEN

METHODS = {}


def method(name, write=False, needs=None):
    def deco(fn):
        METHODS[name] = {"fn": fn, "write": write, "needs": needs}
        return fn
    return deco


def track_key(song, t):
    """A stable address for a track usable in later calls (inverse ops)."""
    r = track_ref(song, t)
    if r["kind"] == "track":
        return r["index"]
    if r["kind"] == "return":
        return "return:%d" % r["index"]
    return "master"


def device_index(track, d):
    for i, x in enumerate(track.devices):
        if x == d:
            return i
    return None


def require(ctx, cap):
    if not ctx.caps.get(cap, False):
        raise RpcError(CAPABILITY_MISSING, "this Live version does not expose %s" % cap,
                       {"capability": cap})


# ======================================================================= read

def _track_summary(song, t, depth):
    info = {
        "name": t.name,
        "type": "midi" if safe(lambda: t.has_midi_input, False) else "audio",
        "mute": safe(lambda: t.mute, False),
        "solo": safe(lambda: t.solo, False),
        "ai": is_bl(t.name),
    }
    if depth >= 1:
        info["devices"] = [d.name for d in safe(lambda: list(t.devices), [])]
        info["volume"] = safe(lambda: param_display(t.mixer_device.volume))
        slots = safe(lambda: list(t.clip_slots), [])
        info["clips"] = [{"slot": i, "name": s.clip.name} for i, s in enumerate(slots) if s.has_clip]
        info["arrangement_clips"] = len(safe(lambda: list(t.arrangement_clips), []))
        info["group"] = safe(lambda: t.is_foldable, False)
    return info


@method("song.overview")
def song_overview(ctx, p):
    song = ctx.song
    depth = int(p.get("depth", 1))
    out = {
        "tempo": song.tempo,
        "signature": "%d/%d" % (song.signature_numerator, song.signature_denominator),
        "root_note": safe(lambda: song.root_note),
        "scale_name": safe(lambda: song.scale_name),
        "loop": {"start": song.loop_start, "length": song.loop_length},
        "is_playing": safe(lambda: song.is_playing, False),
        "song_time": safe(lambda: song.current_song_time),
        "scenes": len(list(song.scenes)),
        "tracks": [dict(index=i, **_track_summary(song, t, depth)) for i, t in enumerate(song.tracks)],
        "returns": [t.name for t in song.return_tracks],
        "master_devices": [d.name for d in song.master_track.devices],
    }
    if depth >= 2:
        out["locators"] = get_locators(ctx, {})["locators"]
    return out


@method("track.get")
def get_track(ctx, p):
    song = ctx.song
    t = resolve_track(song, p.get("track"))
    md = t.mixer_device
    out = track_ref(song, t)
    out.update(_track_summary(song, t, 1))
    out["mixer"] = {
        "volume": param_display(md.volume),
        "pan": param_display(md.panning),
        "sends": [{"name": s.name, "value": param_display(s)} for s in safe(lambda: list(md.sends), [])],
    }
    out["meter"] = {"left": safe(lambda: t.output_meter_left), "right": safe(lambda: t.output_meter_right)}
    out["arm"] = safe(lambda: t.arm)
    out["color"] = safe(lambda: t.color)
    out["arrangement"] = [
        {"index": i, "name": c.name, "start": c.start_time, "end": c.end_time}
        for i, c in enumerate(safe(lambda: list(t.arrangement_clips), []))
    ][:256]
    return out


@method("clip.notes.get")
def get_clip_notes(ctx, p):
    require(ctx, "clip.get_notes_extended")
    t = resolve_track(ctx.song, p.get("track"))
    clip = resolve_clip(ctx.song, t, p.get("slot"), p.get("arr_index"))
    if not clip.is_midi_clip:
        raise RpcError(INVALID_PARAMS, "clip is not a MIDI clip")
    notes = [note_to_dict(n) for n in clip.get_notes_extended(0, 128, -16384.0, 1e6)]
    notes.sort(key=lambda n: (n["start_time"], n["pitch"]))
    limit = int(p.get("limit", 2000))
    return {
        "clip": clip.name,
        "length": clip.length,
        "loop": {"start": clip.loop_start, "end": clip.loop_end, "looping": clip.looping},
        "summary": notes_ops.summarize(notes),
        "notes": notes[:limit],
        "truncated": len(notes) > limit,
    }


@method("device.chain")
def get_device_chain(ctx, p):
    t = resolve_track(ctx.song, p.get("track"))

    def dev(d, depth=0):
        info = {
            "name": d.name,
            "class_name": safe(lambda: d.class_name),
            "type": safe(lambda: int(d.type)),
            "on": safe(lambda: bool(d.parameters[0].value)),
            "params": len(safe(lambda: list(d.parameters), [])),
        }
        if depth < 2 and safe(lambda: d.can_have_chains, False):
            info["chains"] = [
                {"name": c.name, "devices": [dev(x, depth + 1) for x in c.devices]}
                for c in d.chains
            ]
        return info

    return {"track": t.name, "devices": [dict(index=i, **dev(d)) for i, d in enumerate(t.devices)]}


@method("device.params")
def get_device_params(ctx, p):
    t = resolve_track(ctx.song, p.get("track"))
    d = resolve_device(t, p.get("device", 0))
    flt = str(p.get("filter") or "").lower()
    params = []
    for i, prm in enumerate(d.parameters):
        if flt and flt not in prm.name.lower():
            continue
        entry = {
            "index": i, "name": prm.name, "value": round(prm.value, 6),
            "display": param_display(prm), "min": prm.min, "max": prm.max,
            "quantized": bool(prm.is_quantized),
        }
        if prm.is_quantized:
            entry["items"] = list(safe(lambda: prm.value_items, []) or [])[:32]
        params.append(entry)
    return {"track": t.name, "device": d.name, "class_name": safe(lambda: d.class_name), "params": params[:256]}


@method("song.locators")
def get_locators(ctx, p):
    cues = safe(lambda: list(ctx.song.cue_points), [])
    return {"locators": sorted(({"time": c.time, "name": c.name} for c in cues), key=lambda c: c["time"])}


@method("song.selection")
def get_selection(ctx, p):
    view = ctx.song.view
    out = {}
    st = safe(lambda: view.selected_track)
    if st is not None:
        out["track"] = track_ref(ctx.song, st)
    sc = safe(lambda: view.selected_scene)
    if sc is not None:
        scenes = list(ctx.song.scenes)
        out["scene"] = {"index": scenes.index(sc) if sc in scenes else None, "name": sc.name}
    hs = safe(lambda: view.highlighted_clip_slot)
    if hs is not None and safe(lambda: hs.has_clip, False):
        out["clip"] = {"name": hs.clip.name, "is_midi": hs.clip.is_midi_clip}
    dc = safe(lambda: view.detail_clip)
    if dc is not None:
        out["detail_clip"] = {"name": dc.name, "is_midi": dc.is_midi_clip,
                              "arrangement": safe(lambda: dc.is_arrangement_clip, False)}
    sd = safe(lambda: st.view.selected_device) if st is not None else None
    if sd is not None:
        out["device"] = sd.name
    return out


# ====================================================================== write

def _apply_ai_style(ctx, obj, name):
    obj.name = bl_name(name)
    try:
        obj.color = int(ctx.ai_color)
    except Exception:
        pass


@method("track.create", write=True)
def create_track(ctx, p):
    song = ctx.song
    kind = p.get("type", "midi")
    index = int(p.get("index", -1))
    n_before = len(list(song.tracks))
    if kind == "midi":
        require(ctx, "song.create_midi_track")
        song.create_midi_track(index)
    elif kind == "audio":
        require(ctx, "song.create_audio_track")
        song.create_audio_track(index)
    elif kind == "return":
        require(ctx, "song.create_return_track")
        song.create_return_track()
        t = list(song.return_tracks)[-1]
        _apply_ai_style(ctx, t, p.get("name", "Return"))
        return {"created": track_ref(song, t), "diff": "+return %s" % t.name}
    else:
        raise RpcError(INVALID_PARAMS, "type must be midi|audio|return")
    tracks = list(song.tracks)
    i = index if 0 <= index < len(tracks) else len(tracks) - 1
    if len(tracks) == n_before:
        raise RpcError(NOT_FOUND, "track was not created")
    t = tracks[i]
    _apply_ai_style(ctx, t, p.get("name", kind.upper()))
    return {"created": track_ref(song, t), "diff": "+track %s" % t.name}


@method("clip.create", write=True)
def create_clip(ctx, p):
    song = ctx.song
    t = resolve_track(song, p.get("track"))
    length = float(p.get("length", 4.0 * song.signature_numerator))
    name = p.get("name", "Clip")
    if p.get("slot") is not None:
        require(ctx, "clipslot.create_clip")
        slot = list(t.clip_slots)[int(p["slot"])]
        if slot.has_clip:
            raise RpcError(FORBIDDEN, "slot %s already has a clip; pick an empty slot" % p["slot"])
        slot.create_clip(length)
        clip = slot.clip
        where = {"slot": int(p["slot"])}
    elif p.get("time") is not None:
        require(ctx, "track.create_midi_clip")
        clip = t.create_midi_clip(float(p["time"]), length)
        where = {"time": float(p["time"])}
    else:
        raise RpcError(INVALID_PARAMS, "slot or time is required")
    _apply_ai_style(ctx, clip, name)
    return {"track": t.name, "clip": clip.name, "length": length, "where": where,
            "diff": "+clip %s on %s" % (clip.name, t.name)}


def _note_specs(ctx, notes):
    Live = ctx.live
    MNS = safe(lambda: Live.Clip.MidiNoteSpecification)
    specs = []
    for n in notes:
        if MNS is not None:
            specs.append(MNS(pitch=n["pitch"], start_time=n["start_time"], duration=n["duration"],
                             velocity=n["velocity"], mute=n["mute"],
                             probability=n.get("probability", 1.0)))
        else:
            specs.append(n)
    return tuple(specs)


def _replace_notes(ctx, clip, new_notes, start=None, span=None):
    require(ctx, "clip.remove_notes_extended")
    require(ctx, "clip.add_new_notes")
    if start is None:
        clip.remove_notes_extended(0, 128, -16384.0, 1e6)
    else:
        clip.remove_notes_extended(0, 128, float(start), float(span))
    if new_notes:
        clip.add_new_notes(_note_specs(ctx, new_notes))


@method("clip.notes.write", write=True)
def write_notes(ctx, p):
    require(ctx, "clip.get_notes_extended")
    t = resolve_track(ctx.song, p.get("track"))
    clip = resolve_clip(ctx.song, t, p.get("slot"), p.get("arr_index"))
    if not clip.is_midi_clip:
        raise RpcError(INVALID_PARAMS, "clip is not a MIDI clip")
    before = [note_to_dict(n) for n in clip.get_notes_extended(0, 128, -16384.0, 1e6)]
    notes = [notes_ops.normalize(n) for n in p.get("notes", [])]
    mode = p.get("mode", "add")
    if mode == "add":
        require(ctx, "clip.add_new_notes")
        if notes:
            clip.add_new_notes(_note_specs(ctx, notes))
    elif mode == "replace_range":
        rng = p.get("range") or {}
        start = float(rng.get("start", min([n["start_time"] for n in notes] or [0.0])))
        end = float(rng.get("end", clip.length))
        _replace_notes(ctx, clip, notes, start, end - start)
    else:
        raise RpcError(INVALID_PARAMS, "mode must be add|replace_range")
    after = [note_to_dict(n) for n in clip.get_notes_extended(0, 128, -16384.0, 1e6)]
    return {"clip": clip.name, "before": notes_ops.summarize(before), "after": notes_ops.summarize(after),
            "diff": "notes %d→%d on %s/%s" % (len(before), len(after), t.name, clip.name)}


@method("clip.notes.modify", write=True)
def modify_notes(ctx, p):
    require(ctx, "clip.get_notes_extended")
    song = ctx.song
    t = resolve_track(song, p.get("track"))
    clip = resolve_clip(song, t, p.get("slot"), p.get("arr_index"))
    if not clip.is_midi_clip:
        raise RpcError(INVALID_PARAMS, "clip is not a MIDI clip")
    before = [note_to_dict(n) for n in clip.get_notes_extended(0, 128, -16384.0, 1e6)]
    context = {"root": safe(lambda: song.root_note, 0) or 0,
               "scale_name": safe(lambda: song.scale_name, "Major") or "Major",
               "tempo": song.tempo}
    try:
        after = notes_ops.apply_ops(before, p.get("ops", []), context)
    except (ValueError, TypeError) as e:
        raise RpcError(INVALID_PARAMS, str(e))
    _replace_notes(ctx, clip, after)
    return {"clip": clip.name, "before": notes_ops.summarize(before), "after": notes_ops.summarize(after),
            "ops": [o.get("op") for o in p.get("ops", [])],
            "diff": "modify %s on %s/%s" % ([o.get("op") for o in p.get("ops", [])], t.name, clip.name)}


@method("arrangement.duplicate", write=True)
def duplicate_to_arrangement(ctx, p):
    require(ctx, "track.duplicate_clip_to_arrangement")
    t = resolve_track(ctx.song, p.get("track"))
    clip = resolve_clip(ctx.song, t, p.get("slot"), None)
    times = [float(x) for x in p.get("times", [])]
    if not times:
        raise RpcError(INVALID_PARAMS, "times[] (beats) is required")
    for tm in times:
        t.duplicate_clip_to_arrangement(clip, tm)
    return {"track": t.name, "clip": clip.name, "placed_at": times,
            "diff": "+%d arrangement clips on %s" % (len(times), t.name)}


@method("mixer.set", write=True)
def set_mixer(ctx, p):
    t = resolve_track(ctx.song, p.get("track"))
    md = t.mixer_device
    changes = []
    inv = {"track": track_key(ctx.song, t)}
    if p.get("volume_db") is not None:
        inv["volume_raw"] = md.volume.value
        old = param_display(md.volume)
        md.volume.value = volume_db_to_value(md.volume, float(p["volume_db"]))
        changes.append({"param": "volume", "old": old, "new": param_display(md.volume)})
    if p.get("volume_raw") is not None:
        old = param_display(md.volume)
        md.volume.value = float(p["volume_raw"])
        changes.append({"param": "volume", "old": old, "new": param_display(md.volume)})
    if p.get("pan") is not None:
        inv["pan"] = md.panning.value
        old = param_display(md.panning)
        md.panning.value = max(-1.0, min(1.0, float(p["pan"])))
        changes.append({"param": "pan", "old": old, "new": param_display(md.panning)})
    sends = p.get("sends") or {}
    send_list = list(md.sends)
    for key, val in sends.items():
        idx = ord(key.upper()) - ord("A") if isinstance(key, str) and key.isalpha() and len(key) == 1 else int(key)
        if not 0 <= idx < len(send_list):
            raise RpcError(NOT_FOUND, "send %s not found" % key)
        s = send_list[idx]
        inv.setdefault("sends_raw", {})[str(key)] = s.value
        r = set_param(s, display_value="%s dB" % val) if isinstance(val, (int, float)) and val <= 0 \
            else set_param(s, value=float(val))
        changes.append({"param": "send " + str(key), "old": r["old"]["display"], "new": r["new"]["display"]})
    for key, val in (p.get("sends_raw") or {}).items():
        idx = ord(key.upper()) - ord("A") if key.isalpha() else int(key)
        r = set_param(send_list[idx], value=float(val))
        changes.append({"param": "send " + str(key), "old": r["old"]["display"], "new": r["new"]["display"]})
    if p.get("mute") is not None:
        inv["mute"] = t.mute
        changes.append({"param": "mute", "old": t.mute, "new": bool(p["mute"])})
        t.mute = bool(p["mute"])
    return {"track": t.name, "changes": changes, "inverse": [{"method": "mixer.set", "params": inv}],
            "diff": "; ".join("%s %s→%s" % (c["param"], c["old"], c["new"]) for c in changes)}


@method("device.set_param", write=True)
def set_device_param(ctx, p):
    t = resolve_track(ctx.song, p.get("track"))
    d = resolve_device(t, p.get("device"))
    prm = resolve_param(d, p.get("param"))
    r = set_param(prm, p.get("value"), p.get("display_value"))
    r["inverse"] = [{"method": "device.set_param", "params": {
        "track": track_key(ctx.song, t), "device": device_index(t, d), "param": prm.name,
        "value": r["old"]["value"]}}]
    r.update({"track": t.name, "device": d.name,
              "diff": "%s/%s/%s %s→%s" % (t.name, d.name, prm.name, r["old"]["display"], r["new"]["display"])})
    return r


@method("device.bypass", write=True)
def bypass_device(ctx, p):
    t = resolve_track(ctx.song, p.get("track"))
    d = resolve_device(t, p.get("device"))
    on = bool(p.get("on", False))
    prm = d.parameters[0]  # Device On
    old = bool(prm.value)
    prm.value = 1.0 if on else 0.0
    return {"track": t.name, "device": d.name, "on": on,
            "inverse": [{"method": "device.bypass", "params": {
                "track": track_key(ctx.song, t), "device": device_index(t, d), "on": old}}],
            "diff": "%s/%s %s→%s" % (t.name, d.name, "on" if old else "off", "on" if on else "off")}


def _browser_find(ctx, name=None, uri=None, roots=("audio_effects", "instruments", "midi_effects",
                                                   "drums", "plugins", "sounds", "samples", "user_library"),
                  max_nodes=6000):
    browser = ctx.application.browser
    want = (name or "").lower()
    seen = 0
    stack = []
    for r in roots:
        node = safe(lambda: getattr(browser, r))
        if node is not None:
            stack.append(node)
    exact_fallback = None
    while stack and seen < max_nodes:
        item = stack.pop(0)
        seen += 1
        if uri and safe(lambda: item.uri) == uri:
            return item
        iname = safe(lambda: item.name, "") or ""
        if want and safe(lambda: item.is_loadable, False):
            base = iname.rsplit(".", 1)[0].lower()
            if base == want or iname.lower() == want:
                return item
            if exact_fallback is None and want in iname.lower():
                exact_fallback = item
        if safe(lambda: item.is_folder, False) or safe(lambda: list(item.children), []):
            stack.extend(safe(lambda: list(item.children), []))
    return exact_fallback


@method("device.load", write=True)
def load_device(ctx, p):
    song = ctx.song
    t = resolve_track(song, p.get("track"))
    before = len(list(t.devices))
    position = p.get("position")
    name, uri = p.get("name"), p.get("uri")
    if ctx.caps.get("track.insert_device") and name and not uri:
        idx = before if position is None or int(position) < 0 else int(position)
        try:
            t.insert_device(name, idx)
        except Exception as e:
            raise RpcError(NOT_FOUND, "insert_device(%r) failed: %s" % (name, e))
    else:
        require(ctx, "browser.load_item")
        item = _browser_find(ctx, name=name, uri=uri)
        if item is None:
            raise RpcError(NOT_FOUND, "no loadable browser item for %r" % (uri or name))
        song.view.selected_track = t
        # Browser loads go after the selected device; select the device before 'position'.
        devs = list(t.devices)
        if position is not None and devs:
            target = max(0, min(len(devs) - 1, int(position) - 1))
            safe(lambda: song.view.select_device(devs[target]))
        elif devs:
            safe(lambda: song.view.select_device(devs[-1]))
        ctx.application.browser.load_item(item)
    after = list(t.devices)
    if len(after) <= before:
        return {"track": t.name, "loaded": None, "pending": True,
                "note": "load is asynchronous in Live; check get_device_chain"}
    new = [d.name for d in after][-1] if position is None else None
    return {"track": t.name, "loaded": new or name, "devices": [d.name for d in after],
            "diff": "+device %s on %s" % (new or name, t.name)}


@method("sample.load", write=True)
def load_sample(ctx, p):
    song = ctx.song
    t = resolve_track(song, p.get("track"))
    path = p.get("path")
    if not path:
        raise RpcError(INVALID_PARAMS, "path is required (uri loading via browser: device.load)")
    if p.get("slot") is not None:
        require(ctx, "clipslot.create_audio_clip")
        slot = list(t.clip_slots)[int(p["slot"])]
        if slot.has_clip:
            raise RpcError(FORBIDDEN, "slot already has a clip")
        slot.create_audio_clip(path)
        clip = slot.clip
    else:
        require(ctx, "track.create_audio_clip")
        clip = t.create_audio_clip(path, float(p.get("time", 0.0)))
    _apply_ai_style(ctx, clip, p.get("name") or path.replace("\\", "/").rsplit("/", 1)[-1].rsplit(".", 1)[0])
    return {"track": t.name, "clip": clip.name, "length": clip.length,
            "diff": "+audio clip %s on %s" % (clip.name, t.name)}


@method("clip.audio.set", write=True)
def set_clip_audio(ctx, p):
    t = resolve_track(ctx.song, p.get("track"))
    clip = resolve_clip(ctx.song, t, p.get("slot"), p.get("arr_index"))
    if not clip.is_audio_clip:
        raise RpcError(INVALID_PARAMS, "not an audio clip")
    changes = {}
    for key, attr in (("warp", "warping"), ("warp_mode", "warp_mode"), ("transpose", "pitch_coarse"),
                      ("fine", "pitch_fine"), ("gain", "gain")):
        if p.get(key) is not None:
            old = safe(lambda: getattr(clip, attr))
            val = p[key]
            if key == "warp":
                val = bool(val)
            elif key in ("transpose", "warp_mode"):
                val = int(val)
            else:
                val = float(val)
            setattr(clip, attr, val)
            changes[key] = {"old": old, "new": getattr(clip, attr)}
    return {"clip": clip.name, "changes": changes,
            "diff": "audio %s: %s" % (clip.name, ", ".join("%s %s→%s" % (k, v["old"], v["new"]) for k, v in changes.items()))}


@method("clip.envelope.write", write=True)
def write_clip_envelope(ctx, p):
    require(ctx, "clip.automation_envelope")
    song = ctx.song
    t = resolve_track(song, p.get("track"))
    clip = resolve_clip(song, t, p.get("slot"), p.get("arr_index"))
    target = p.get("param")
    if p.get("device") in (None, "mixer"):
        md = t.mixer_device
        lk = str(target).lower()
        prm = {"volume": md.volume, "pan": md.panning}.get(lk)
        if prm is None and lk.startswith("send"):
            prm = list(md.sends)[ord(lk[-1].upper()) - ord("A")]
        if prm is None:
            raise RpcError(NOT_FOUND, "mixer param %r (volume|pan|send A..)" % target)
    else:
        prm = resolve_param(resolve_device(t, p["device"]), target)
    env = clip.automation_envelope(prm)
    if env is None:
        require(ctx, "clip.create_automation_envelope")
        env = clip.create_automation_envelope(prm)
    if env is None:
        raise RpcError(CAPABILITY_MISSING, "Live refused an envelope for %s on this clip" % prm.name)
    pts = sorted((float(a), float(b)) for a, b in p.get("points", []))
    if not pts:
        raise RpcError(INVALID_PARAMS, "points [[beat, value], ...] required")
    step = float(p.get("resolution", 0.25))
    norm = bool(p.get("normalized", True))  # values 0..1 mapped to min..max

    def raw(v):
        return prm.min + (prm.max - prm.min) * v if norm else v

    for (t0, v0), (t1, v1) in zip(pts, pts[1:]):
        tt = t0
        while tt < t1 - 1e-9:
            a = (tt - t0) / (t1 - t0) if t1 > t0 else 0.0
            env.insert_step(tt, step, raw(v0 + (v1 - v0) * a))
            tt += step
    env.insert_step(pts[-1][0], step, raw(pts[-1][1]))
    return {"clip": clip.name, "param": prm.name, "points": len(pts),
            "diff": "envelope %s on %s/%s (%d pts)" % (prm.name, t.name, clip.name, len(pts))}


@method("locator.set", write=True)
def set_locator(ctx, p):
    require(ctx, "song.set_or_delete_cue")
    song = ctx.song
    time = float(p["time"])
    name = p.get("name") or "Section"
    existing = [c for c in song.cue_points if abs(c.time - time) < 1e-6]
    if existing:
        c = existing[0]
    else:
        old_pos = song.current_song_time
        song.current_song_time = time
        song.set_or_delete_cue()
        song.current_song_time = old_pos
        c = next((c for c in song.cue_points if abs(c.time - time) < 1e-6), None)
        if c is None:
            raise RpcError(NOT_FOUND, "locator was not created")
    c.name = name
    return {"time": time, "name": name, "diff": "locator %s @ %s" % (name, time)}


@method("song.set", write=True)
def set_song(ctx, p):
    song = ctx.song
    changes = {}
    if p.get("tempo") is not None:
        changes["tempo"] = [song.tempo, float(p["tempo"])]
        song.tempo = float(p["tempo"])
    if p.get("root_note") is not None:
        require(ctx, "song.root_note")
        changes["root_note"] = [song.root_note, int(p["root_note"]) % 12]
        song.root_note = int(p["root_note"]) % 12
    if p.get("scale_name") is not None:
        require(ctx, "song.scale_name")
        changes["scale_name"] = [song.scale_name, p["scale_name"]]
        song.scale_name = str(p["scale_name"])
    loop = p.get("loop") or {}
    if loop.get("start") is not None:
        changes["loop_start"] = [song.loop_start, float(loop["start"])]
        song.loop_start = float(loop["start"])
    if loop.get("length") is not None:
        changes["loop_length"] = [song.loop_length, float(loop["length"])]
        song.loop_length = float(loop["length"])
    inv = {k: a for k, (a, b) in changes.items() if k in ("tempo", "root_note", "scale_name")}
    loop_inv = {k[5:]: a for k, (a, b) in changes.items() if k.startswith("loop_")}
    if loop_inv:
        inv["loop"] = loop_inv
    return {"changes": changes, "inverse": [{"method": "song.set", "params": inv}],
            "diff": ", ".join("%s %s→%s" % (k, a, b) for k, (a, b) in changes.items())}


@method("object.rename_color", write=True)
def rename_color(ctx, p):
    song = ctx.song
    target = p.get("target") or {}
    kind = target.get("kind", "track")
    if kind == "track":
        obj = resolve_track(song, target.get("track"))
    elif kind == "clip":
        obj = resolve_clip(song, resolve_track(song, target.get("track")), target.get("slot"), target.get("arr_index"))
    elif kind == "scene":
        obj = list(song.scenes)[int(target.get("index"))]
    else:
        raise RpcError(INVALID_PARAMS, "target.kind must be track|clip|scene")
    old = {"name": obj.name, "color": safe(lambda: obj.color)}
    if p.get("name") is not None:
        obj.name = str(p["name"])
    if p.get("color") is not None:
        obj.color = int(p["color"])
    return {"old": old, "new": {"name": obj.name, "color": safe(lambda: obj.color)},
            "diff": "rename %s→%s" % (old["name"], obj.name)}


@method("scene.create", write=True)
def create_scene(ctx, p):
    require(ctx, "song.create_scene")
    song = ctx.song
    idx = int(p.get("index", -1))
    song.create_scene(idx)
    scenes = list(song.scenes)
    sc = scenes[idx if 0 <= idx < len(scenes) else -1]
    _apply_ai_style(ctx, sc, p.get("name", "Scene"))
    return {"index": scenes.index(sc), "name": sc.name, "diff": "+scene %s" % sc.name}


@method("bl.delete", write=True)
def delete_bl_object(ctx, p):
    """Delete an AI-created (``BL·``) track or clip. User objects are never deleted here."""
    song = ctx.song
    kind = p.get("kind", "clip")
    t = resolve_track(song, p.get("track"))
    if kind == "track":
        if not is_bl(t.name):
            raise RpcError(FORBIDDEN, "refusing to delete user track %r (mute it instead)" % t.name)
        idx = list(song.tracks).index(t)
        name = t.name
        song.delete_track(idx)
        return {"deleted": name, "diff": "-track %s" % name}
    clip = resolve_clip(song, t, p.get("slot"), p.get("arr_index"))
    if not is_bl(clip.name):
        raise RpcError(FORBIDDEN, "refusing to delete user clip %r (mute it instead)" % clip.name)
    name = clip.name
    if p.get("slot") is not None:
        list(t.clip_slots)[int(p["slot"])].delete_clip()
    else:
        t.delete_clip(clip)
    return {"deleted": name, "diff": "-clip %s" % name}


@method("transport.play")
def transport_play(ctx, p):
    if p.get("time") is not None:
        ctx.song.current_song_time = float(p["time"])
    ctx.song.start_playing()
    return {"playing": True}


@method("transport.stop")
def transport_stop(ctx, p):
    ctx.song.stop_playing()
    return {"playing": False}


# ============================================================ undo / history

@method("song.undo", write=True)
def song_undo(ctx, p):
    """Undo ``n`` steps. Not itself wrapped in an undo step (the dispatcher skips it)."""
    require(ctx, "song.undo")
    n = max(1, int(p.get("n", 1)))
    done = 0
    for _ in range(n):
        if not safe(lambda: ctx.song.can_undo, True):
            break
        ctx.song.undo()
        done += 1
    return {"undone": done}


@method("song.redo", write=True)
def song_redo(ctx, p):
    require(ctx, "song.redo")
    n = max(1, int(p.get("n", 1)))
    done = 0
    for _ in range(n):
        if not safe(lambda: ctx.song.can_redo, True):
            break
        ctx.song.redo()
        done += 1
    return {"redone": done}


NO_UNDO_WRAP = {"song.undo", "song.redo"}

__all__ = ["METHODS", "NO_UNDO_WRAP", "BL_PREFIX"]
