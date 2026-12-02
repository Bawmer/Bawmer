"""Newline-delimited JSON-RPC 2.0 framing. Standard library only (runs inside Live)."""
import json

PROTOCOL_VERSION = 1

# JSON-RPC error codes (standard + application range)
PARSE_ERROR = -32700
INVALID_REQUEST = -32600
METHOD_NOT_FOUND = -32601
INVALID_PARAMS = -32602
INTERNAL_ERROR = -32603
LEASE_REQUIRED = -32001
CAPABILITY_MISSING = -32002
NOT_FOUND = -32003
FORBIDDEN = -32004


class RpcError(Exception):
    def __init__(self, code, message, data=None):
        Exception.__init__(self, message)
        self.code = code
        self.message = message
        self.data = data


class LineBuffer(object):
    """Accumulates bytes from a socket and yields complete lines."""

    MAX_LINE = 8 * 1024 * 1024

    def __init__(self):
        self._buf = b""

    def feed(self, data):
        self._buf += data
        if len(self._buf) > self.MAX_LINE and b"\n" not in self._buf:
            self._buf = b""
            raise RpcError(INVALID_REQUEST, "line too long")
        lines = []
        while True:
            idx = self._buf.find(b"\n")
            if idx < 0:
                break
            line, self._buf = self._buf[:idx], self._buf[idx + 1:]
            line = line.strip()
            if line:
                lines.append(line)
        return lines


def parse_request(line):
    """Return (id, method, params). Raises RpcError."""
    try:
        msg = json.loads(line.decode("utf-8") if isinstance(line, bytes) else line)
    except Exception:
        raise RpcError(PARSE_ERROR, "parse error")
    if not isinstance(msg, dict) or msg.get("jsonrpc") != "2.0":
        raise RpcError(INVALID_REQUEST, "not a JSON-RPC 2.0 object")
    method = msg.get("method")
    if not isinstance(method, str) or not method:
        raise RpcError(INVALID_REQUEST, "missing method")
    params = msg.get("params", {})
    if params is None:
        params = {}
    if not isinstance(params, dict):
        raise RpcError(INVALID_PARAMS, "params must be an object")
    return msg.get("id"), method, params


def _dump(obj):
    return (json.dumps(obj, separators=(",", ":"), default=_default) + "\n").encode("utf-8")


def _default(o):
    # LOM values that leak through (e.g. Live vectors) become lists/strings
    try:
        return list(o)
    except Exception:
        return str(o)


def result(req_id, value):
    return _dump({"jsonrpc": "2.0", "id": req_id, "result": value})


def error(req_id, code, message, data=None):
    err = {"code": code, "message": message}
    if data is not None:
        err["data"] = data
    return _dump({"jsonrpc": "2.0", "id": req_id, "error": err})


def request(req_id, method, params=None):
    return _dump({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}})
