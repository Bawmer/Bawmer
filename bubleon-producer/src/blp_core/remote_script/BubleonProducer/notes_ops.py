"""Pure MIDI note transforms. Standard library only; shared by the Remote Script and tests.

A note is a dict: pitch, start_time (beats), duration (beats), velocity (1-127),
mute (bool), probability (0-1, optional).
"""
import random

SCALES = {
    "Major": [0, 2, 4, 5, 7, 9, 11],
    "Minor": [0, 2, 3, 5, 7, 8, 10],
    "Dorian": [0, 2, 3, 5, 7, 9, 10],
    "Mixolydian": [0, 2, 4, 5, 7, 9, 10],
    "Lydian": [0, 2, 4, 6, 7, 9, 11],
    "Phrygian": [0, 1, 3, 5, 7, 8, 10],
    "Locrian": [0, 1, 3, 5, 6, 8, 10],
    "Harmonic Minor": [0, 2, 3, 5, 7, 8, 11],
    "Harmonic Major": [0, 2, 4, 5, 7, 8, 11],
    "Melodic Minor": [0, 2, 3, 5, 7, 9, 11],
    "Phrygian Dominant": [0, 1, 4, 5, 7, 8, 10],
    "Dorian #4": [0, 2, 3, 6, 7, 9, 10],
    "Lydian Dominant": [0, 2, 4, 6, 7, 9, 10],
    "Lydian Augmented": [0, 2, 4, 6, 8, 9, 11],
    "Super Locrian": [0, 1, 3, 4, 6, 8, 10],
    "Major Pentatonic": [0, 2, 4, 7, 9],
    "Minor Pentatonic": [0, 3, 5, 7, 10],
    "Minor Blues": [0, 3, 5, 6, 7, 10],
    "Whole Tone": [0, 2, 4, 6, 8, 10],
    "Hungarian Minor": [0, 2, 3, 6, 7, 8, 11],
    "Hirajoshi": [0, 2, 3, 7, 8],
    "Chromatic": list(range(12)),
}

NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]

FIELDS = ("pitch", "start_time", "duration", "velocity", "mute", "probability")


def normalize(note):
    n = {
        "pitch": int(note["pitch"]),
        "start_time": float(note.get("start_time", note.get("start", 0.0))),
        "duration": float(note.get("duration", note.get("length", 0.25))),
        "velocity": float(note.get("velocity", 100)),
        "mute": bool(note.get("mute", False)),
        "probability": float(note.get("probability", 1.0)),
    }
    return clamp(n)


def clamp(n):
    n["pitch"] = max(0, min(127, int(round(n["pitch"]))))
    n["velocity"] = max(1.0, min(127.0, float(n["velocity"])))
    n["duration"] = max(1.0 / 128.0, float(n["duration"]))
    n["start_time"] = max(0.0, float(n["start_time"]))
    n["probability"] = max(0.0, min(1.0, float(n.get("probability", 1.0))))
    return n


def scale_pcs(root, scale_name):
    intervals = SCALES.get(scale_name, SCALES["Chromatic"])
    return sorted(((root + i) % 12) for i in intervals)


def snap_to_scale(pitch, root, scale_name, prefer_up=True):
    pcs = set(scale_pcs(root, scale_name))
    if pitch % 12 in pcs:
        return pitch
    for d in range(1, 7):
        cand = (pitch + d, pitch - d) if prefer_up else (pitch - d, pitch + d)
        for c in cand:
            if c % 12 in pcs:
                return c
    return pitch


def transpose_steps(pitch, steps, root, scale_name):
    """Move ``pitch`` by ``steps`` scale degrees (pitch is snapped to the scale first)."""
    p = snap_to_scale(pitch, root, scale_name)
    pcs = scale_pcs(root, scale_name)
    direction = 1 if steps > 0 else -1
    for _ in range(abs(int(steps))):
        p += direction
        while p % 12 not in pcs:
            p += direction
    return p


def op_quantize(notes, grid=0.25, strength=1.0, ends=False, **_):
    out = []
    for n in notes:
        n = dict(n)
        target = round(n["start_time"] / grid) * grid
        n["start_time"] += (target - n["start_time"]) * strength
        if ends:
            end = n["start_time"] + n["duration"]
            tend = max(grid, round(end / grid) * grid)
            n["duration"] = max(grid / 4.0, n["duration"] + (tend - end) * strength)
        out.append(clamp(n))
    return out


def op_humanize(notes, timing_ms=10.0, velocity=8.0, seed=0, tempo=120.0, **_):
    rng = random.Random(seed)
    beats_per_ms = tempo / 60000.0
    out = []
    for n in notes:
        n = dict(n)
        n["start_time"] += rng.uniform(-timing_ms, timing_ms) * beats_per_ms
        n["velocity"] += rng.uniform(-velocity, velocity)
        out.append(clamp(n))
    return out


def op_transpose(notes, semitones=0, steps=None, scale_aware=False, root=0, scale_name="Major", **_):
    out = []
    for n in notes:
        n = dict(n)
        if steps is not None:
            n["pitch"] = transpose_steps(n["pitch"], int(steps), root, scale_name)
        else:
            p = n["pitch"] + int(semitones)
            if scale_aware:
                p = snap_to_scale(p, root, scale_name, prefer_up=semitones >= 0)
            n["pitch"] = p
        out.append(clamp(n))
    return out


def op_velocity(notes, mode="scale", amount=1.0, start=None, end=None, **_):
    """mode: set | add | scale | ramp (start→end across the clip) | compress (toward 'amount')."""
    if not notes:
        return []
    t0 = min(n["start_time"] for n in notes)
    t1 = max(n["start_time"] for n in notes)
    out = []
    for n in notes:
        n = dict(n)
        v = n["velocity"]
        if mode == "set":
            v = amount
        elif mode == "add":
            v = v + amount
        elif mode == "scale":
            v = v * amount
        elif mode == "ramp":
            a = 0.0 if t1 <= t0 else (n["start_time"] - t0) / (t1 - t0)
            s = 64.0 if start is None else start
            e = 127.0 if end is None else end
            v = s + (e - s) * a
        elif mode == "compress":
            v = amount + (v - amount) * 0.5
        n["velocity"] = v
        out.append(clamp(n))
    return out


def op_legato(notes, gap=0.0, **_):
    """Extend each note to the start of the next note (by onset), per the whole clip."""
    ordered = sorted(notes, key=lambda n: (n["start_time"], n["pitch"]))
    onsets = sorted(set(n["start_time"] for n in ordered))
    out = []
    for n in ordered:
        n = dict(n)
        later = [t for t in onsets if t > n["start_time"] + 1e-6]
        if later:
            n["duration"] = max(1.0 / 64.0, later[0] - n["start_time"] - gap)
        out.append(clamp(n))
    return out


def op_remove(notes, pitch=None, pitch_min=None, pitch_max=None, velocity_below=None,
              every_nth=None, start=None, end=None, **_):
    """Remove notes matching all given filters."""
    out = []
    idx = 0
    for n in sorted(notes, key=lambda x: x["start_time"]):
        match = True
        if pitch is not None and n["pitch"] != int(pitch):
            match = False
        if pitch_min is not None and n["pitch"] < pitch_min:
            match = False
        if pitch_max is not None and n["pitch"] > pitch_max:
            match = False
        if velocity_below is not None and n["velocity"] >= velocity_below:
            match = False
        if start is not None and n["start_time"] < start:
            match = False
        if end is not None and n["start_time"] >= end:
            match = False
        if every_nth:
            idx += 1
            if idx % int(every_nth) != 0:
                match = False
        if not match:
            out.append(dict(n))
    return out


def op_swing(notes, amount=0.55, grid=0.25, **_):
    """amount 0.5 = straight, 0.66 ≈ triplet. Delays every off-beat grid position."""
    out = []
    for n in notes:
        n = dict(n)
        pos = n["start_time"] / grid
        idx = int(round(pos))
        if abs(pos - idx) < 0.2 and idx % 2 == 1:
            pair_start = (idx - 1) * grid
            n["start_time"] = pair_start + 2 * grid * amount + (n["start_time"] - idx * grid)
        out.append(clamp(n))
    return out


def op_octave(notes, octaves=1, **_):
    return op_transpose(notes, semitones=12 * int(octaves))


OPS = {
    "quantize": op_quantize,
    "humanize": op_humanize,
    "transpose": op_transpose,
    "velocity": op_velocity,
    "legato": op_legato,
    "remove": op_remove,
    "swing": op_swing,
    "octave": op_octave,
}


def apply_ops(notes, ops, context=None):
    """Apply a list of ``{"op": name, ...args}``. ``context`` supplies root/scale/tempo."""
    context = context or {}
    notes = [normalize(n) for n in notes]
    for spec in ops:
        spec = dict(spec)
        name = spec.pop("op", None)
        fn = OPS.get(name)
        if fn is None:
            raise ValueError("unknown note op: %r (have: %s)" % (name, ", ".join(sorted(OPS))))
        args = dict(context)
        args.update(spec)
        notes = fn(notes, **args)
    return notes


def summarize(notes):
    if not notes:
        return {"count": 0}
    pitches = [n["pitch"] for n in notes]
    return {
        "count": len(notes),
        "pitch_range": [min(pitches), max(pitches)],
        "span_beats": round(max(n["start_time"] + n["duration"] for n in notes)
                            - min(n["start_time"] for n in notes), 3),
        "mean_velocity": round(sum(n["velocity"] for n in notes) / len(notes), 1),
    }
