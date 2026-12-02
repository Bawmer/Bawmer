"""LOM helpers: object resolution, value conversion, undo grouping, serialization."""
import math
import re

from .rpc import RpcError, NOT_FOUND, INVALID_PARAMS

BL_PREFIX = u"BL·"  # "BL·"

_NUM_RE = re.compile(r"[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?")


# ---------------------------------------------------------------- resolution

def resolve_track(song, ref):
    """ref: int index | "master"/"main" | "return:<i|name>" | track name."""
    if ref is None:
        raise RpcError(INVALID_PARAMS, "track is required")
    if isinstance(ref, bool):
        raise RpcError(INVALID_PARAMS, "bad track ref")
    if isinstance(ref, int):
        tracks = list(song.tracks)
        if 0 <= ref < len(tracks):
            return tracks[ref]
        raise RpcError(NOT_FOUND, "track index %d out of range (0..%d)" % (ref, len(tracks) - 1))
    s = str(ref).strip()
    low = s.lower()
    if low in ("master", "main"):
        return song.master_track
    if low.startswith("return:") or low.startswith("r:"):
        key = s.split(":", 1)[1].strip()
        returns = list(song.return_tracks)
        if key.isdigit():
            i = int(key)
            if 0 <= i < len(returns):
                return returns[i]
        elif len(key) == 1 and key.isalpha():
            i = ord(key.upper()) - ord("A")
            if 0 <= i < len(returns):
                return returns[i]
        for t in returns:
            if t.name.lower() == key.lower() or t.name.lower().endswith("-" + key.lower()):
                return t
        raise RpcError(NOT_FOUND, "return track %r not found" % key)
    if s.lstrip("-").isdigit():
        return resolve_track(song, int(s))
    tracks = list(song.tracks)
    for t in tracks:
        if t.name == s:
            return t
    for t in tracks:
        if t.name.lower() == low:
            return t
    matches = [t for t in tracks if low in t.name.lower()]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        raise RpcError(NOT_FOUND, "track %r is ambiguous: %s" % (s, [t.name for t in matches]))
    raise RpcError(NOT_FOUND, "track %r not found" % s)


def track_ref(song, track):
    tracks = list(song.tracks)
    for i, t in enumerate(tracks):
        if t == track:
            return {"kind": "track", "index": i, "name": t.name}
    for i, t in enumerate(song.return_tracks):
        if t == track:
            return {"kind": "return", "index": i, "name": t.name}
    return {"kind": "master", "index": None, "name": track.name}


def resolve_device(track, ref):
    devices = list(track.devices)
    if isinstance(ref, int) or (isinstance(ref, str) and ref.isdigit()):
        i = int(ref)
        if 0 <= i < len(devices):
            return devices[i]
        raise RpcError(NOT_FOUND, "device index %d out of range on %r" % (i, track.name))
    low = str(ref).lower()
    for d in devices:
        if d.name.lower() == low:
            return d
    for d in devices:
        if low in d.name.lower() or low == str(getattr(d, "class_name", "")).lower():
            return d
    raise RpcError(NOT_FOUND, "device %r not found on %r (have: %s)"
                   % (ref, track.name, [d.name for d in devices]))


def resolve_param(device, ref):
    params = list(device.parameters)
    if isinstance(ref, int) or (isinstance(ref, str) and ref.isdigit()):
        i = int(ref)
        if 0 <= i < len(params):
            return params[i]
        raise RpcError(NOT_FOUND, "parameter index %d out of range" % i)
    low = str(ref).lower()
    for p in params:
        if p.name.lower() == low:
            return p
    matches = [p for p in params if low in p.name.lower()]
    if len(matches) == 1:
        return matches[0]
    raise RpcError(NOT_FOUND, "parameter %r not exposed on %r. For plugins, use the device's "
                   "'Configure' button in Live to expose it." % (ref, device.name),
                   {"available": [p.name for p in params][:64]})


def resolve_clip(song, track, slot=None, arr_index=None):
    if slot is not None:
        slots = list(track.clip_slots)
        if not 0 <= int(slot) < len(slots):
            raise RpcError(NOT_FOUND, "slot %s out of range" % slot)
        cs = slots[int(slot)]
        if not cs.has_clip:
            raise RpcError(NOT_FOUND, "slot %s on %r is empty" % (slot, track.name))
        return cs.clip
    if arr_index is not None:
        clips = list(getattr(track, "arrangement_clips", []))
        if not 0 <= int(arr_index) < len(clips):
            raise RpcError(NOT_FOUND, "arrangement clip %s out of range" % arr_index)
        return clips[int(arr_index)]
    raise RpcError(INVALID_PARAMS, "slot or arr_index is required")


# ---------------------------------------------------------------- values

def parse_number(text):
    if text is None:
        return None
    t = str(text).strip().lower()
    if "-inf" in t:
        return -math.inf
    if t in ("inf", "+inf"):
        return math.inf
    m = _NUM_RE.search(t.replace(",", "."))
    if not m:
        return None
    v = float(m.group(0))
    if re.search(r"\d\s*k(hz)?\b", t):
        v *= 1000.0
    return v


def _squash(text):
    return re.sub(r"[^a-z0-9]", "", str(text).lower())


def param_display(p, value=None):
    try:
        return p.str_for_value(p.value if value is None else value)
    except Exception:
        return str(p.value if value is None else value)


def value_for_display(p, target, iterations=40):
    """Find the raw value whose display reads ``target`` (number or quantized item text).

    Uses ``value_items`` for quantized params, else bisection on ``str_for_value``
    (assumes the display is monotonic in the raw value, true for stock devices).
    """
    if getattr(p, "is_quantized", False):
        items = list(getattr(p, "value_items", []) or [])
        tl = str(target).strip().lower()
        for i, item in enumerate(items):
            if str(item).lower() == tl:
                return float(p.min + i)
        key = _squash(tl)
        partial = [i for i, item in enumerate(items) if key and key in _squash(item)]
        if partial and not tl.replace(".", "").lstrip("-").isdigit():
            return float(p.min + partial[0])
        num = parse_number(target)
        if num is not None and p.min <= num <= p.max:
            return float(round(num))
        raise RpcError(INVALID_PARAMS, "%r is not one of %s" % (target, items))
    goal = parse_number(target)
    if goal is None:
        raise RpcError(INVALID_PARAMS, "cannot parse display value %r" % (target,))
    lo, hi = float(p.min), float(p.max)
    vlo, vhi = parse_number(param_display(p, lo)), parse_number(param_display(p, hi))
    if vlo is None or vhi is None:
        raise RpcError(INVALID_PARAMS, "parameter %r has no numeric display" % p.name)
    increasing = vhi >= vlo
    if (increasing and goal <= vlo) or (not increasing and goal >= vlo):
        return lo
    if (increasing and goal >= vhi) or (not increasing and goal <= vhi):
        return hi
    for _ in range(iterations):
        mid = (lo + hi) / 2.0
        vm = parse_number(param_display(p, mid))
        if vm is None:
            break
        if (vm < goal) == increasing:
            lo = mid
        else:
            hi = mid
    return (lo + hi) / 2.0


def set_param(p, value=None, display_value=None):
    old = {"value": p.value, "display": param_display(p)}
    if display_value is not None:
        value = value_for_display(p, display_value)
    if value is None:
        raise RpcError(INVALID_PARAMS, "value or display_value required")
    value = max(float(p.min), min(float(p.max), float(value)))
    p.value = value
    return {"param": p.name, "old": old, "new": {"value": p.value, "display": param_display(p)}}


def volume_db_to_value(p, db):
    """Mixer volume: exact via display bisection; falls back to Live's curve."""
    try:
        return value_for_display(p, "%.3f dB" % db)
    except RpcError:
        # Approximation of Live's fader law (0.85 = 0 dB, 1.0 = +6 dB).
        if db <= -70:
            return 0.0
        return max(0.0, min(1.0, 0.85 * (10 ** (db / 40.0)) if db <= 0 else 0.85 + 0.15 * db / 6.0))


# ---------------------------------------------------------------- undo

class UndoStep(object):
    """Groups everything done inside into one Live undo step (when supported)."""

    def __init__(self, song, enabled):
        self.song = song
        self.enabled = enabled
        self.grouped = False

    def __enter__(self):
        if self.enabled:
            try:
                self.song.begin_undo_step()
                self.grouped = True
            except Exception:
                self.grouped = False
        return self

    def __exit__(self, exc_type, exc, tb):
        if self.grouped:
            try:
                self.song.end_undo_step()
            except Exception:
                pass
        return False


# ---------------------------------------------------------------- serialization

def note_to_dict(n):
    return {
        "pitch": int(n.pitch),
        "start_time": round(float(n.start_time), 5),
        "duration": round(float(n.duration), 5),
        "velocity": round(float(n.velocity), 2),
        "mute": bool(n.mute),
        "probability": round(float(getattr(n, "probability", 1.0)), 3),
    }


def is_bl(name):
    return str(name).startswith(BL_PREFIX)


def bl_name(name):
    name = str(name)
    return name if is_bl(name) else BL_PREFIX + name


def safe(fn, default=None):
    try:
        return fn()
    except Exception:
        return default
