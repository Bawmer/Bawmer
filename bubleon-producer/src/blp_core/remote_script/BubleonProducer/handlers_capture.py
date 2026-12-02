"""Milestone 2 methods: batches (one logical change = one undo step), configured device
inserts with exact inverses, meters, and the no-Max capture fallback (BL·CAPTURE)."""
from .handlers import METHODS, NO_UNDO_WRAP, method, require, track_key, device_index, load_device, \
    _apply_ai_style, _browser_find
from .lom_util import (RpcError, NOT_FOUND, INVALID_PARAMS, resolve_track, resolve_device, resolve_param,
                       set_param, safe, is_bl, param_display)
from .rpc import FORBIDDEN, CAPABILITY_MISSING

CAPTURE_TRACK = u"BL·CAPTURE"
BATCH_EXCLUDED = {"batch", "song.undo", "song.redo", "bl.delete"}


# ============================================================== batch

@method("batch", write=True)
def batch(ctx, p):
    """Run several write methods as ONE undo step. Returns per-op results and the inverse batch."""
    ops = p.get("ops") or []
    if not isinstance(ops, list) or not ops:
        raise RpcError(INVALID_PARAMS, "ops[] required")
    results, inverse = [], []
    for i, op in enumerate(ops):
        m = op.get("method")
        entry = METHODS.get(m)
        if entry is None or not entry["write"] or m in BATCH_EXCLUDED or m.startswith("capture."):
            raise RpcError(FORBIDDEN, "op %d: %r is not allowed in a batch" % (i, m))
        r = entry["fn"](ctx, dict(op.get("params") or {}))
        results.append({"method": m, "diff": r.get("diff"), "result": {k: v for k, v in r.items()
                                                                       if k not in ("inverse",)}})
        inverse = list(r.get("inverse") or []) + inverse  # undo in reverse order
    label = p.get("label") or "%d ops" % len(ops)
    return {"label": label, "results": results, "inverse": inverse,
            "diff": "%s: %s" % (label, "; ".join(str(r["diff"]) for r in results))}


# ============================================================== devices

@method("device.insert_configured", write=True)
def insert_configured(ctx, p):
    """Insert a device at ``position`` (default end) and set ``params`` in the same undo step."""
    t = resolve_track(ctx.song, p.get("track"))
    before = list(t.devices)
    r = load_device(ctx, {"track": p.get("track"), "name": p.get("name"), "uri": p.get("uri"),
                          "position": p.get("position")})
    new = [d for d in t.devices if not any(d == b for b in before)]
    if not new:
        return {"track": t.name, "pending": True, "loaded": None, "note": r.get("note")}
    d = new[0]
    ctx.ai_devices.append(d)
    changes = []
    skipped = []
    for spec in p.get("params") or []:
        try:
            prm = resolve_param(d, spec["param"])
            c = set_param(prm, spec.get("value"), spec.get("display_value"))
        except RpcError:
            if spec.get("optional"):
                skipped.append(spec["param"])
                continue
            # leave nothing half-configured behind: remove our own insert, then report
            safe(lambda: t.delete_device(device_index(t, d)))
            ctx.ai_devices = [x for x in ctx.ai_devices if not x == d]
            raise
        changes.append("%s=%s" % (prm.name, c["new"]["display"]))
    idx = device_index(t, d)
    return {"track": t.name, "device": d.name, "index": idx, "params": changes, "skipped_params": skipped,
            "inverse": [{"method": "device.remove_inserted",
                         "params": {"track": track_key(ctx.song, t), "index": idx, "name": d.name}}],
            "diff": "+%s on %s [%s]" % (d.name, t.name, ", ".join(changes))}


@method("device.remove_inserted", write=True)
def remove_inserted(ctx, p):
    """Remove a device THIS script inserted in this Live session. User devices are refused."""
    t = resolve_track(ctx.song, p.get("track"))
    d = resolve_device(t, p.get("index"))
    if not any(d == x for x in ctx.ai_devices):
        raise RpcError(FORBIDDEN, "refusing to remove %r: not inserted by Bubleon Producer in this session "
                       "(bypass it instead)" % d.name)
    if p.get("name") and d.name != p["name"]:
        raise RpcError(NOT_FOUND, "device at %s is %r, expected %r" % (p["index"], d.name, p["name"]))
    t.delete_device(device_index(t, d))
    ctx.ai_devices = [x for x in ctx.ai_devices if not x == d]
    return {"track": t.name, "removed": d.name, "diff": "-%s on %s" % (d.name, t.name)}


@method("browser.find")
def browser_find(ctx, p):
    """Find a loadable browser item by name (e.g. a preferred plugin)."""
    roots = tuple(p.get("roots") or ("plugins", "audio_effects", "instruments"))
    item = _browser_find(ctx, name=p.get("name"), roots=roots, max_nodes=int(p.get("max_nodes", 4000)))
    if item is None:
        return {"found": False, "name": p.get("name")}
    return {"found": True, "name": item.name, "uri": safe(lambda: item.uri)}


# ============================================================== meters / transport

@method("meters.get")
def meters_get(ctx, p):
    song = ctx.song

    def m(t):
        return [round(safe(lambda: t.output_meter_left, 0.0), 4), round(safe(lambda: t.output_meter_right, 0.0), 4)]

    return {"tracks": [{"index": i, "name": t.name, "lr": m(t)} for i, t in enumerate(song.tracks)
                       if t.name != CAPTURE_TRACK],
            "returns": [{"index": i, "name": t.name, "lr": m(t)} for i, t in enumerate(song.return_tracks)],
            "master": m(song.master_track)}


@method("song.time")
def song_time(ctx, p):
    s = ctx.song
    return {"time": s.current_song_time, "is_playing": safe(lambda: s.is_playing, False), "tempo": s.tempo,
            "song_length": safe(lambda: s.song_length), "signature": [s.signature_numerator, s.signature_denominator]}


# ============================================================== capture fallback

def _capture_track(song):
    for t in song.tracks:
        if t.name == CAPTURE_TRACK:
            return t
    return None


@method("capture.prepare", write=True)
def capture_prepare(ctx, p):
    """Ensure the BL·CAPTURE audio track: input Resampling, monitoring Off, armed, slot free."""
    require(ctx, "track.input_routing")
    song = ctx.song
    t = _capture_track(song)
    created = False
    if t is None:
        song.create_audio_track(-1)
        t = list(song.tracks)[-1]
        _apply_ai_style(ctx, t, "CAPTURE")
        created = True
    rt = None
    for r in t.available_input_routing_types:
        if str(safe(lambda: r.display_name, "")).lower().startswith("resampl"):
            rt = r
            break
    if rt is None:
        raise RpcError(CAPABILITY_MISSING, "no 'Resampling' input on this Live version")
    if safe(lambda: t.input_routing_type) != rt:
        t.input_routing_type = rt
    safe(lambda: setattr(t, "current_monitoring_state", 2))  # Off: no feedback into Main
    t.arm = True
    slots = list(t.clip_slots)
    slot = next((i for i, s in enumerate(slots) if not s.has_clip), None)
    if slot is None:
        raise RpcError(NOT_FOUND, "BL·CAPTURE has no free clip slot")
    return {"track": track_key(song, t), "slot": slot, "created": created,
            "diff": "+track BL·CAPTURE" if created else "BL·CAPTURE ready"}


@method("capture.start", write=True)
def capture_start(ctx, p):
    song = ctx.song
    t = _capture_track(song)
    if t is None:
        raise RpcError(NOT_FOUND, "run capture.prepare first")
    slot = list(t.clip_slots)[int(p.get("slot", 0))]
    if slot.has_clip:
        raise RpcError(FORBIDDEN, "capture slot is not empty")
    start = float(p["start_beat"])
    length = float(p["record_beats"])
    ctx.capture_state = {"song_time": song.current_song_time,
                         "quant": safe(lambda: song.clip_trigger_quantization)}
    safe(lambda: setattr(song, "clip_trigger_quantization", 0))  # none, restored in capture.stop
    if safe(lambda: song.is_playing, False):
        song.stop_playing()
    song.current_song_time = start
    song.start_playing()
    try:
        slot.fire(record_length=length)
        exact = True
    except TypeError:
        slot.fire()
        exact = False
    return {"recording": True, "start_beat": start, "record_beats": length, "auto_stop": exact}


@method("capture.stop", write=True)
def capture_stop(ctx, p):
    song = ctx.song
    t = _capture_track(song)
    song.stop_playing()
    st = getattr(ctx, "capture_state", None) or {}
    if st.get("quant") is not None:
        safe(lambda: setattr(song, "clip_trigger_quantization", st["quant"]))
    if st.get("song_time") is not None:
        song.current_song_time = st["song_time"]
    if t is None:
        raise RpcError(NOT_FOUND, "BL·CAPTURE track missing")
    slot = list(t.clip_slots)[int(p.get("slot", 0))]
    if not slot.has_clip:
        return {"pending": True}
    path = safe(lambda: slot.clip.file_path)
    return {"pending": not path, "file_path": path}


@method("capture.cleanup", write=True)
def capture_cleanup(ctx, p):
    """Delete the capture clip (our own object) and disarm BL·CAPTURE."""
    t = _capture_track(ctx.song)
    if t is None or not is_bl(t.name):
        return {"cleaned": False}
    slot = list(t.clip_slots)[int(p.get("slot", 0))]
    if slot.has_clip:
        slot.delete_clip()
    t.arm = False
    return {"cleaned": True, "diff": "BL·CAPTURE clip removed"}


NO_UNDO_WRAP.update({"capture.start", "capture.stop"})
