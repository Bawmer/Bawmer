"""TEST DOUBLES ONLY.

`FakeCubase` emulates the *documented behaviour of the BUB LEON MIDI Remote script* (ack + value feedback
with Cubase-style display strings) so the backend's closed-loop logic can be tested without Cubase.
It is never imported by the application and never used to produce user-facing results.
"""
from __future__ import annotations

import math
import threading

from bubleon.host import protocol


def fader_db(n: float) -> float:
    """A deliberately non-linear, monotonic fader law (unknown to the backend)."""
    if n <= 0:
        return float("-inf")
    return round(6.0 + 40 * math.log10(n) - 8 * (1 - n) ** 2, 2)


class FakeCubase:
    def __init__(self, titles: list[str], clamp_max_db: float | None = None, silent: bool = False):
        self.titles = titles
        self.on_message = None
        self.clamp_max_db = clamp_max_db       # simulate a host that refuses high values
        self.silent = silent                   # simulate a script that acks but never sends feedback
        self.values: dict[str, float] = {}
        self.commands: list[str] = []
        self.position_bar = 1
        self.marker_bars = [1]
        self.lock = threading.Lock()
        for i, _ in enumerate(titles):
            self.values[f"c.{i}.vol"] = 0.7
            self.values[f"c.{i}.pan"] = 0.5
            self.values[f"c.{i}.mute"] = 0.0
            self.values[f"c.{i}.solo"] = 0.0
        self.values["o.0.vol"] = 0.75
        self.values["t.play"] = 0.0
        self.values["t.cycle"] = 0.0

    # transport plumbing ---------------------------------------------------------------
    def open(self, on_message) -> None:
        self.on_message = on_message

    def close(self) -> None:
        self.on_message = None

    @property
    def description(self) -> str:
        return "fake"

    def _send(self, msg: dict) -> None:
        if self.on_message:
            self.on_message(protocol.encode(msg))

    def display(self, target: str, n: float) -> tuple[str, str]:
        if target.endswith(".vol"):
            db = fader_db(n)
            return ("-oo" if math.isinf(db) else f"{db:.2f}"), "dB"
        if target.endswith(".pan"):
            v = round((n - 0.5) * 200)
            return ("C" if v == 0 else f"L{-v}" if v < 0 else f"R{v}"), ""
        return ("On" if n > 0.5 else "Off"), ""

    def emit_value(self, target: str) -> None:
        n = self.values[target]
        d, u = self.display(target, n)
        self._send({"ev": "val", "t": target, "n": round(n, 6), "d": d, "u": u})

    def send(self, data: bytes) -> None:
        msg = protocol.decode(data)
        if msg is None:
            return
        op, mid = msg.get("op"), msg.get("id")
        if op == "ping":
            self._send({"ev": "hello", "script": "test", "channels": len(self.titles)})
            return
        if op == "dump":
            self._send({"ack": mid, "ok": True})
            self._send({"ev": "hello", "script": "test", "channels": len(self.titles)})
            for i, t in enumerate(self.titles):
                self._send({"ev": "title", "t": f"c.{i}", "s": t})
            self._send({"ev": "title", "t": "o.0", "s": "Stereo Out"})
            for k in list(self.values):
                self.emit_value(k)
            self._send({"ev": "pos", "s": f"{self.position_bar}. 1. 1.   0", "f": "Bars+Beats"})
            return
        if op == "set":
            t, v = msg["t"], float(msg["v"])
            if t not in self.values and not t.startswith("s."):
                self._send({"ack": mid, "ok": False, "err": f"unknown target {t}"})
                return
            if self.clamp_max_db is not None and t.endswith(".vol") and fader_db(v) > self.clamp_max_db:
                v = self.values.get(t, 0.7)            # host refuses: value unchanged
            self.values[t] = v
            self._send({"ack": mid, "ok": True})
            if not self.silent:
                self.emit_value(t)
            return
        if op == "trig":
            t = msg["t"]
            self._send({"ack": mid, "ok": True})
            if t == "t.play":
                self.values["t.play"] = 1.0
                self.emit_value("t.play")
            elif t == "t.stop":
                self.values["t.play"] = 0.0
                self.emit_value("t.play")
            elif t == "t.cycle":
                self.values["t.cycle"] = 1.0 - self.values["t.cycle"]
                self.emit_value("t.cycle")
            return
        if op == "cmd":
            self.commands.append(msg["t"])
            name = msg["t"].split("|", 1)[1]
            if name == "To Project Start":
                self.position_bar = 1
            elif name == "Locate Next Marker":
                later = [b for b in self.marker_bars if b > self.position_bar]
                if later:
                    self.position_bar = later[0]
            self._send({"ack": mid, "ok": True})
            self._send({"ev": "pos", "s": f"{self.position_bar}. 1. 1.   0", "f": "Bars+Beats"})
            return
        self._send({"ack": mid, "ok": False, "err": "unknown op"})
