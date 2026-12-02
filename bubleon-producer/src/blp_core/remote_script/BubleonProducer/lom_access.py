"""Guarded LOM escape hatch: lom.get / lom.set / lom.call.

Paths are dotted, with integer indexes for sequences, e.g.
``song.tracks.3.mixer_device.volume.value``. Only whitelisted roots are reachable,
private attributes are refused, and destructive methods are blocked. No exec/eval.
"""
from .lom_util import RpcError, safe
from .rpc import FORBIDDEN, NOT_FOUND, INVALID_PARAMS

ROOTS = ("song", "application")
BLOCKED_SUBSTR = ("delete", "freeze", "flatten", "consolidate", "crop", "remove_", "exec", "eval",
                  "__", "quit", "save", "export", "move_", "clear_")
SETTABLE_TYPES = (bool, int, float, str)


def _check_segment(seg):
    low = seg.lower()
    if seg.startswith("_"):
        raise RpcError(FORBIDDEN, "private attribute %r" % seg)
    for b in BLOCKED_SUBSTR:
        if b in low:
            raise RpcError(FORBIDDEN, "%r is blocked by the non-destructive policy" % seg)


def resolve(ctx, path):
    parts = [s for s in str(path).split(".") if s != ""]
    if not parts or parts[0] not in ROOTS:
        raise RpcError(FORBIDDEN, "path must start with one of %s" % (ROOTS,))
    obj = ctx.song if parts[0] == "song" else ctx.application
    for seg in parts[1:]:
        _check_segment(seg)
        if seg.lstrip("-").isdigit():
            seq = safe(lambda: list(obj))
            if seq is None:
                raise RpcError(NOT_FOUND, "%r is not indexable" % seg)
            i = int(seg)
            if not -len(seq) <= i < len(seq):
                raise RpcError(NOT_FOUND, "index %d out of range" % i)
            obj = seq[i]
        else:
            if not hasattr(obj, seg):
                raise RpcError(NOT_FOUND, "no attribute %r" % seg)
            obj = getattr(obj, seg)
    return obj, parts


def describe(value, depth=0):
    if isinstance(value, SETTABLE_TYPES) or value is None:
        return value
    if isinstance(value, (list, tuple)) and depth == 0:
        return [describe(v, 1) for v in value[:128]]
    seq = None
    if hasattr(value, "__len__") and not hasattr(value, "name"):
        seq = safe(lambda: list(value))
    if seq is not None and depth == 0:
        return {"type": "sequence", "len": len(seq), "items": [describe(v, 1) for v in seq[:64]]}
    info = {"type": type(value).__name__}
    for attr in ("name", "value", "class_name", "min", "max"):
        v = safe(lambda: getattr(value, attr))
        if isinstance(v, SETTABLE_TYPES):
            info[attr] = v
    if depth == 0:
        info["members"] = [m for m in dir(value) if not m.startswith("_")][:200]
    return info


def lom_get(ctx, p):
    obj, _ = resolve(ctx, p.get("path"))
    return {"path": p.get("path"), "value": describe(obj)}


def lom_set(ctx, p):
    path = str(p.get("path", ""))
    if "." not in path:
        raise RpcError(INVALID_PARAMS, "path must name an attribute")
    parent_path, attr = path.rsplit(".", 1)
    _check_segment(attr)
    parent, _ = resolve(ctx, parent_path)
    if not hasattr(parent, attr):
        raise RpcError(NOT_FOUND, "no attribute %r" % attr)
    value = p.get("value")
    if not isinstance(value, SETTABLE_TYPES):
        raise RpcError(INVALID_PARAMS, "value must be bool/int/float/str")
    old = safe(lambda: getattr(parent, attr))
    if callable(old):
        raise RpcError(FORBIDDEN, "%r is a method; use lom_call" % attr)
    setattr(parent, attr, value)
    return {"path": path, "old": describe(old, 1), "new": describe(getattr(parent, attr), 1),
            "diff": "set %s %r→%r" % (path, old, value)}


def lom_call(ctx, p):
    path = str(p.get("path", ""))
    fn, _ = resolve(ctx, path)
    if not callable(fn):
        raise RpcError(INVALID_PARAMS, "%r is not callable" % path)
    args = p.get("args") or []
    if not isinstance(args, list) or not all(isinstance(a, SETTABLE_TYPES) or a is None for a in args):
        raise RpcError(INVALID_PARAMS, "args must be a list of scalars")
    out = fn(*args)
    return {"path": path, "result": describe(out, 1), "diff": "call %s%r" % (path, tuple(args))}
