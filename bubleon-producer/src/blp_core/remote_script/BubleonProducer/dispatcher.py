"""Request dispatch: lease enforcement, undo grouping, capability gating.

Pure Python, no Live import, so it is unit-testable with a fake LOM.
"""
import sys
import time
import traceback

from . import handlers, handlers_capture, lom_access, notes_ops, lom_util, capabilities
from .lease import Lease
from .rpc import (RpcError, METHOD_NOT_FOUND, INTERNAL_ERROR, LEASE_REQUIRED, PROTOCOL_VERSION)

SCRIPT_VERSION = "0.2.0"
DEFAULT_AI_COLOR = 0x00BFAE


class Context(object):
    def __init__(self, song, application, live, log=None):
        self.song = song
        self.application = application
        self.live = live
        self.log = log or (lambda msg: None)
        self.caps = {}
        self.probe = {}
        self.ai_color = DEFAULT_AI_COLOR
        self.lease = Lease(60.0)
        self.clients = {}
        self.ai_devices = []
        self.capture_state = None

    def reprobe(self):
        self.probe = capabilities.probe(self.live, self.song, self.application)
        self.caps = self.probe["caps"]
        return self.probe


class Dispatcher(object):
    def __init__(self, ctx, on_status=None):
        self.ctx = ctx
        self.on_status = on_status or (lambda msg: None)
        self.builtins = {
            "hello": self._hello,
            "ping": lambda cid, p: {"pong": True, "t": time.time()},
            "capabilities": lambda cid, p: self.ctx.probe,
            "lease.acquire": self._lease_acquire,
            "lease.release": self._lease_release,
            "lease.status": lambda cid, p: self.ctx.lease.status(cid),
            "reload": self._reload,
            "methods": lambda cid, p: {"methods": sorted(list(handlers.METHODS) + ["lom.get", "lom.set", "lom.call"])},
        }

    # --------------------------------------------------------------- builtins
    def _hello(self, cid, p):
        name = p.get("client_name") or cid
        self.ctx.clients[cid] = name
        if p.get("ai_color") is not None:
            self.ctx.ai_color = int(p["ai_color"])
        if p.get("lease_timeout_s"):
            self.ctx.lease.idle_timeout = float(p["lease_timeout_s"])
        self.on_status("Bubleon Producer: connected (client: %s)" % name)
        app = self.ctx.application
        live_version = None
        try:
            live_version = "%d.%d.%d" % (app.get_major_version(), app.get_minor_version(), app.get_bugfix_version())
        except Exception:
            pass
        return {
            "protocol": PROTOCOL_VERSION,
            "script_version": SCRIPT_VERSION,
            "python": sys.version.split()[0],
            "live_version": live_version,
            "capabilities": self.ctx.probe,
            "lease": self.ctx.lease.status(cid),
            "set_name": lom_util.safe(lambda: self.ctx.song.name) or lom_util.safe(
                lambda: self.ctx.application.get_document().name) or None,
        }

    def _lease_acquire(self, cid, p):
        ok = self.ctx.lease.acquire(cid, self.ctx.clients.get(cid))
        st = self.ctx.lease.status(cid)
        st["acquired"] = ok
        return st

    def _lease_release(self, cid, p):
        ok = self.ctx.lease.release(cid)
        st = self.ctx.lease.status(cid)
        st["released"] = ok
        return st

    def _reload(self, cid, p):
        import importlib
        for mod in (notes_ops, lom_util, lom_access, handlers, handlers_capture):
            importlib.reload(mod)
        self.ctx.reprobe()
        return {"reloaded": True, "methods": len(handlers.METHODS)}

    # --------------------------------------------------------------- dispatch
    def lookup(self, method):
        if method in self.builtins:
            return {"builtin": self.builtins[method], "write": False}
        if method == "lom.get":
            return {"fn": lambda ctx, p: lom_access.lom_get(ctx, p), "write": False}
        if method == "lom.set":
            return {"fn": lambda ctx, p: lom_access.lom_set(ctx, p), "write": True}
        if method == "lom.call":
            return {"fn": lambda ctx, p: lom_access.lom_call(ctx, p), "write": True}
        return handlers.METHODS.get(method)

    def handle(self, cid, method, params):
        entry = self.lookup(method)
        if entry is None:
            raise RpcError(METHOD_NOT_FOUND, "unknown method %r" % method)
        if "builtin" in entry:
            return entry["builtin"](cid, params)
        lease = self.ctx.lease
        if entry["write"]:
            if not lease.can_write(cid):
                st = lease.status(cid)
                raise RpcError(LEASE_REQUIRED, "read-only: %s holds the write lease (expires after "
                               "%ds idle)" % (st["holder"], int(lease.idle_timeout)), st)
        else:
            lease.touch(cid)
        try:
            if entry["write"] and method not in handlers.NO_UNDO_WRAP:
                with lom_util.UndoStep(self.ctx.song, self.ctx.caps.get("song.undo_grouping", False)) as u:
                    out = entry["fn"](self.ctx, params)
                if isinstance(out, dict):
                    out["undo_grouped"] = u.grouped
                return out
            return entry["fn"](self.ctx, params)
        except RpcError:
            raise
        except Exception as e:
            self.ctx.log("error in %s: %s" % (method, traceback.format_exc()))
            raise RpcError(INTERNAL_ERROR, "%s: %s" % (type(e).__name__, e))
