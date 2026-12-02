"""TCP JSON-RPC client for the Remote Script running inside Live."""
from __future__ import annotations

import itertools
import json
import socket
import threading
from typing import Any


class LiveError(Exception):
    def __init__(self, code: int, message: str, data: Any = None):
        super().__init__(message)
        self.code = code
        self.message = message
        self.data = data

    def to_dict(self) -> dict:
        d = {"error": self.message, "code": self.code}
        if self.data is not None:
            d["data"] = self.data
        return d


class NotConnected(LiveError):
    def __init__(self, message: str):
        super().__init__(-1, message)


LEASE_REQUIRED = -32001
CAPABILITY_MISSING = -32002


class LiveClient:
    def __init__(self, host: str = "127.0.0.1", port: int = 9911, client_id: str = "blp",
                 client_name: str | None = None, timeout: float = 15.0, hello_extra: dict | None = None):
        self.host, self.port = host, port
        self.client_id = client_id
        self.client_name = client_name or client_id
        self.timeout = timeout
        self.hello_extra = hello_extra or {}
        self._sock: socket.socket | None = None
        self._buf = b""
        self._ids = itertools.count(1)
        self._lock = threading.Lock()
        self.handshake: dict | None = None

    # ------------------------------------------------------------ connection
    def connect(self) -> dict:
        self.close()
        try:
            s = socket.create_connection((self.host, self.port), timeout=3.0)
        except OSError as e:
            raise NotConnected(
                f"Cannot reach the BubleonProducer Remote Script on {self.host}:{self.port} ({e}). "
                "Is Live open with Control Surface = BubleonProducer? Run `bubleon-producer doctor`.")
        s.settimeout(self.timeout)
        self._sock = s
        self._buf = b""
        self.handshake = self._call_raw("hello", {"client_name": self.client_name, **self.hello_extra})
        return self.handshake

    def close(self) -> None:
        if self._sock is not None:
            try:
                self._sock.close()
            except OSError:
                pass
        self._sock = None

    @property
    def connected(self) -> bool:
        return self._sock is not None

    # ------------------------------------------------------------ calls
    def call(self, method: str, params: dict | None = None) -> Any:
        with self._lock:
            if self._sock is None:
                self.connect()
            try:
                return self._call_raw(method, params or {})
            except (OSError, ConnectionError):
                # one reconnect attempt (Live restarted / script reloaded)
                self.connect()
                return self._call_raw(method, params or {})

    def _call_raw(self, method: str, params: dict) -> Any:
        assert self._sock is not None
        req_id = next(self._ids)
        payload = {"jsonrpc": "2.0", "id": req_id, "method": method,
                   "params": {**params, "client_id": self.client_id}}
        self._sock.sendall((json.dumps(payload) + "\n").encode("utf-8"))
        while True:
            line = self._readline()
            msg = json.loads(line)
            if msg.get("id") != req_id:
                continue  # stale response from a timed-out call
            if "error" in msg:
                e = msg["error"]
                raise LiveError(e.get("code", -32603), e.get("message", "error"), e.get("data"))
            return msg.get("result")

    def _readline(self) -> bytes:
        assert self._sock is not None
        while b"\n" not in self._buf:
            try:
                chunk = self._sock.recv(65536)
            except socket.timeout:
                raise LiveError(-32000, f"Live did not answer within {self.timeout}s "
                                "(is a modal dialog open in Live?)")
            if not chunk:
                self.close()
                raise ConnectionError("connection closed by Live")
            self._buf += chunk
        line, self._buf = self._buf.split(b"\n", 1)
        return line
