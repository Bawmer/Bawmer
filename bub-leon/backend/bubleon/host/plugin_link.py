"""UDP link to the BUB LEON Link VST3 plugin (localhost only).

Plugin -> backend (default port 47811):
  {"type":"meters","inst":"ab12","ver":"1.0.0","cmd":53122,"sr":48000,"m":-14.1,"s":-13.8,"i":-14.4,
   "lra":5.2,"tp":-1.3,"pk":-1.9,"corr":0.82,"bands":[..7 dB values..],"cap":{"on":false,"sec":0.0}}
  {"type":"capture","inst":"ab12","state":"stopped","file":"C:/.../captures/mix.wav","frames":123456}
Backend -> plugin (port announced in "cmd"):
  {"token":"<api token>","cmd":"capture_start","name":"mix_0001"} | {"token":..,"cmd":"capture_stop"}
  {"token":..,"cmd":"reset"}
The plugin only writes into its own capture folder (<BubLeon home>/captures) and verifies the token,
which it reads from the same home folder.
"""
from __future__ import annotations

import json
import socket
import threading
import time


class PluginLink:
    def __init__(self, token: str, port: int = 47811, host: str = "127.0.0.1"):
        self.token, self.port, self.host = token, port, host
        self.instances: dict[str, dict] = {}
        self.capture_events: list[dict] = []
        self._sock: socket.socket | None = None
        self._cv = threading.Condition()
        self._running = False

    def start(self) -> None:
        if self._running:
            return
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind((self.host, self.port))
        s.settimeout(0.5)
        self._sock = s
        self._running = True
        threading.Thread(target=self._loop, name="bubleon-plugin-link", daemon=True).start()

    def stop(self) -> None:
        self._running = False
        if self._sock:
            self._sock.close()

    def _loop(self) -> None:
        while self._running and self._sock:
            try:
                data, addr = self._sock.recvfrom(65535)
            except (socket.timeout, OSError):
                continue
            if addr[0] != "127.0.0.1":
                continue
            try:
                msg = json.loads(data.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                continue
            self.handle(msg)

    def handle(self, msg: dict) -> None:
        inst = str(msg.get("inst", "?"))
        with self._cv:
            if msg.get("type") == "meters":
                self.instances[inst] = {**msg, "received": time.time()}
            elif msg.get("type") == "capture":
                self.capture_events.append({**msg, "received": time.time()})
                self.capture_events = self.capture_events[-50:]
            self._cv.notify_all()

    def online_instances(self, window: float = 2.0) -> list[dict]:
        now = time.time()
        with self._cv:
            return [v for v in self.instances.values() if now - v["received"] < window]

    def primary(self) -> dict | None:
        inst = self.online_instances()
        return inst[0] if inst else None

    def send(self, cmd: str, inst: dict | None = None, **kw) -> None:
        inst = inst or self.primary()
        if not inst:
            raise RuntimeError("BUB LEON Link plugin not detected. Insert it on the Stereo Out and keep the project "
                               "open.")
        payload = json.dumps({"token": self.token, "cmd": cmd, **kw}).encode()
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.sendto(payload, ("127.0.0.1", int(inst["cmd"])))

    def wait_capture(self, state: str, since: float, timeout: float) -> dict | None:
        deadline = time.time() + timeout
        with self._cv:
            while True:
                for ev in reversed(self.capture_events):
                    if ev["received"] >= since and ev.get("state") == state:
                        return ev
                left = deadline - time.time()
                if left <= 0:
                    return None
                self._cv.wait(left)
