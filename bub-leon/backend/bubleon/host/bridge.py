"""MIDI Remote bridge: talks SysEx to the BUB LEON driver script running inside Cubase.

Transport: two virtual MIDI ports (loopMIDI on Windows):
  "BUB LEON Bridge In"  backend -> Cubase (the script's MIDI input)
  "BUB LEON Bridge Out" Cubase -> backend (the script's MIDI output)

The bridge keeps a mirror of every value Cubase reports. Nothing in the mirror is ever written by
the backend itself: values only change when Cubase sends feedback, so "confirmed" always means
"Cubase said so".
"""
from __future__ import annotations

import logging
import threading
import time
from dataclasses import dataclass, field
from typing import Callable, Protocol

from . import protocol

log = logging.getLogger("bubleon.bridge")


class MidiTransport(Protocol):
    def open(self, on_message: Callable[[bytes], None]) -> None: ...
    def send(self, data: bytes) -> None: ...
    def close(self) -> None: ...
    @property
    def description(self) -> str: ...


class RtMidiTransport:
    """python-rtmidi implementation (Windows: WinMM via loopMIDI ports)."""

    def __init__(self, in_name: str, out_name: str):
        self.in_name, self.out_name = in_name, out_name
        self._in = self._out = None

    @property
    def description(self) -> str:
        return f"rtmidi in='{self.in_name}' out='{self.out_name}'"

    @staticmethod
    def available_ports() -> dict:
        try:
            import rtmidi  # type: ignore
        except ImportError:
            return {"error": "python-rtmidi not installed (pip install python-rtmidi)", "inputs": [], "outputs": []}
        return {"inputs": rtmidi.MidiIn().get_ports(), "outputs": rtmidi.MidiOut().get_ports()}

    def open(self, on_message: Callable[[bytes], None]) -> None:
        try:
            import rtmidi  # type: ignore
        except ImportError as e:
            raise RuntimeError("python-rtmidi is not installed; install bubleon[cubase]") from e
        mi, mo = rtmidi.MidiIn(), rtmidi.MidiOut()

        def find(ports: list[str], name: str) -> int:
            for i, p in enumerate(ports):   # Windows appends ' 1' etc. to port names
                if p == name or p.startswith(name + " ") or p.startswith(name):
                    return i
            raise RuntimeError(f"MIDI port '{name}' not found. Available: {ports}. Create it in loopMIDI.")

        mi.open_port(find(mi.get_ports(), self.in_name))
        mo.open_port(find(mo.get_ports(), self.out_name))
        mi.ignore_types(sysex=False, timing=True, active_sense=True)
        mi.set_callback(lambda ev, _data=None: on_message(bytes(ev[0])))
        self._in, self._out = mi, mo

    def send(self, data: bytes) -> None:
        if not self._out:
            raise RuntimeError("MIDI output not open")
        self._out.send_message(list(data))

    def close(self) -> None:
        for p in (self._in, self._out):
            try:
                if p:
                    p.close_port()
            except Exception:  # noqa: BLE001
                pass
        self._in = self._out = None


@dataclass
class HostValue:
    normalized: float | None = None
    display: str | None = None
    units: str | None = None
    updated: float = 0.0


@dataclass
class HostMirror:
    channels: dict[int, dict] = field(default_factory=dict)     # bank index -> {"title":..., values}
    outputs: dict[int, dict] = field(default_factory=dict)
    values: dict[str, HostValue] = field(default_factory=dict)  # target -> value
    transport_position: str | None = None
    position_format: str | None = None
    script_version: str | None = None
    script_channels: int = 0
    last_heard: float = 0.0
    verified_targets: set[str] = field(default_factory=set)     # kinds proven by round trip on this host


class BridgeError(RuntimeError):
    pass


class MidiRemoteBridge:
    HEARTBEAT_S = 1.0
    ONLINE_WINDOW_S = 3.5

    def __init__(self, transport: MidiTransport):
        self.transport = transport
        self.mirror = HostMirror()
        self._cv = threading.Condition()
        self._acks: dict[int, dict] = {}
        self._next_id = 1
        self._open = False
        self._hb: threading.Thread | None = None
        self.on_event: Callable[[dict], None] | None = None
        self.last_error: str | None = None

    # -------------------------------------------------------------- lifecycle
    def start(self) -> None:
        if self._open:
            return
        self.transport.open(self._on_midi)
        self._open = True
        self._hb = threading.Thread(target=self._heartbeat, name="bubleon-bridge-hb", daemon=True)
        self._hb.start()
        try:
            self.request({"op": "dump"}, timeout=1.5)
        except BridgeError:
            pass  # Cubase may not be running yet; heartbeat keeps trying

    def stop(self) -> None:
        self._open = False
        self.transport.close()

    @property
    def online(self) -> bool:
        return self._open and (time.time() - self.mirror.last_heard) < self.ONLINE_WINDOW_S

    def _heartbeat(self) -> None:
        was_online = False
        while self._open:
            try:
                self.transport.send(protocol.encode({"id": 0, "op": "ping"}))
            except Exception as e:  # noqa: BLE001
                self.last_error = str(e)
            now_online = self.online
            if now_online and not was_online:
                try:
                    self.transport.send(protocol.encode({"id": 0, "op": "dump"}))
                except Exception:  # noqa: BLE001
                    pass
            was_online = now_online
            time.sleep(self.HEARTBEAT_S)

    # -------------------------------------------------------------- receive
    def _on_midi(self, data: bytes) -> None:
        if not data or data[0] != 0xF0:
            return
        try:
            msg = protocol.decode(data)
        except protocol.ProtocolError as e:
            self.last_error = str(e)
            return
        if msg is None:
            return
        self.handle(msg)

    def handle(self, msg: dict) -> None:
        now = time.time()
        with self._cv:
            self.mirror.last_heard = now
            if "ack" in msg:
                self._acks[int(msg["ack"])] = msg
            ev = msg.get("ev")
            if ev == "val":
                t = str(msg.get("t"))
                hv = self.mirror.values.setdefault(t, HostValue())
                if "n" in msg:
                    hv.normalized = float(msg["n"])
                if "d" in msg:
                    hv.display = str(msg["d"])
                if "u" in msg:
                    hv.units = str(msg["u"])
                hv.updated = now
                self._apply_channel_value(t, hv)
            elif ev == "title":
                kind, idx = self._split_channel(str(msg.get("t")))
                if kind is not None:
                    table = self.mirror.channels if kind == "c" else self.mirror.outputs
                    title = str(msg.get("s") or "")
                    if title:
                        table.setdefault(idx, {})["title"] = title
                    else:
                        table.pop(idx, None)   # empty bank slot
            elif ev == "hello":
                self.mirror.script_version = str(msg.get("script"))
                self.mirror.script_channels = int(msg.get("channels") or 0)
            elif ev == "pos":
                self.mirror.transport_position = msg.get("s")
                self.mirror.position_format = msg.get("f")
            self._cv.notify_all()
        if self.on_event:
            try:
                self.on_event(msg)
            except Exception:  # noqa: BLE001
                log.exception("bridge event listener failed")

    @staticmethod
    def _split_channel(target: str) -> tuple[str | None, int]:
        parts = target.split(".")
        if len(parts) >= 2 and parts[0] in ("c", "o") and parts[1].isdigit():
            return parts[0], int(parts[1])
        return None, -1

    def _apply_channel_value(self, target: str, hv: HostValue) -> None:
        kind, idx = self._split_channel(target)
        if kind is None:
            return
        parts = target.split(".")
        if len(parts) < 3:
            return
        table = self.mirror.channels if kind == "c" else self.mirror.outputs
        ch = table.setdefault(idx, {})
        ch[parts[2]] = {"n": hv.normalized, "d": hv.display, "u": hv.units, "t": hv.updated}

    # -------------------------------------------------------------- send
    def request(self, msg: dict, timeout: float = 1.0) -> dict:
        if not self._open:
            raise BridgeError("bridge not started")
        with self._cv:
            mid = self._next_id
            self._next_id += 1
        msg = {"id": mid, **msg}
        self.transport.send(protocol.encode(msg))
        deadline = time.time() + timeout
        with self._cv:
            while mid not in self._acks:
                left = deadline - time.time()
                if left <= 0:
                    raise BridgeError(f"no acknowledgement from Cubase for {msg.get('op')} {msg.get('t', '')} "
                                      f"within {timeout:.1f}s (is the BUB LEON MIDI Remote script active?)")
                self._cv.wait(left)
            ack = self._acks.pop(mid)
        if not ack.get("ok", False):
            raise BridgeError(ack.get("err") or "Cubase script rejected the command")
        return ack

    def wait_value(self, target: str, since: float, timeout: float = 1.0,
                   predicate: Callable[[HostValue], bool] | None = None) -> HostValue | None:
        """Wait for Cubase to report `target` after time `since` (optionally matching predicate)."""
        deadline = time.time() + timeout
        with self._cv:
            while True:
                hv = self.mirror.values.get(target)
                if hv and hv.updated >= since and (predicate is None or predicate(hv)):
                    return hv
                left = deadline - time.time()
                if left <= 0:
                    return None
                self._cv.wait(left)

    def value(self, target: str) -> HostValue | None:
        with self._cv:
            return self.mirror.values.get(target)

    def channel_index(self, name: str) -> int | None:
        """Find a mixer channel by title (case-insensitive; exact match first, then prefix, then contains)."""
        n = name.strip().lower()
        with self._cv:
            items = [(i, (c.get("title") or "").lower()) for i, c in self.mirror.channels.items() if c.get("title")]
        for pred in (lambda t: t == n, lambda t: t.startswith(n), lambda t: n in t,
                     lambda t: n.rstrip("s") in t):
            hits = [i for i, t in items if pred(t)]
            if hits:
                return min(hits)
        return None

    def snapshot(self) -> dict:
        with self._cv:
            return {
                "online": self.online, "script_version": self.mirror.script_version,
                "channels": {i: dict(c) for i, c in sorted(self.mirror.channels.items())},
                "outputs": {i: dict(c) for i, c in sorted(self.mirror.outputs.items())},
                "transport": {k.split(".", 1)[1]: (v.normalized, v.display) for k, v in self.mirror.values.items()
                              if k.startswith("t.")},
                "position": self.mirror.transport_position, "verified": sorted(self.mirror.verified_targets),
                "last_heard_s_ago": round(time.time() - self.mirror.last_heard, 2) if self.mirror.last_heard else None,
            }
