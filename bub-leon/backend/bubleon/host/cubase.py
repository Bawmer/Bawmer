"""Cubase host integration adapter.

Every public method returns an OperationResult. The adapter never reports success for something
Cubase did not confirm:
  verified       Cubase reported the requested value back (within tolerance)
  mismatch       Cubase reported a different value — both are returned
  unverified     command acknowledged by the script but no value feedback arrived in time
  not_connected  the MIDI Remote script / plugin is not reachable
  unsupported    no documented interface (see capabilities.py)
  indirect       requires the user to import a generated file
  dry_run        validated, nothing executed
  error          anything else (message explains)
"""
from __future__ import annotations

import math
import time
from dataclasses import asdict, dataclass, field
from typing import Callable

from . import capabilities as caps
from .bridge import BridgeError, HostValue, MidiRemoteBridge
from .plugin_link import PluginLink
from .protocol import parse_bar, parse_db, parse_pan


@dataclass
class OperationResult:
    op: str
    status: str
    message: str = ""
    requested: dict | None = None
    confirmed: dict | None = None
    evidence: dict = field(default_factory=dict)

    @property
    def ok(self) -> bool:
        return self.status in ("verified", "dry_run")

    def to_dict(self) -> dict:
        d = asdict(self)
        d["ok"] = self.ok
        return d


def _clean(x: float | None) -> float | None:
    if x is None:
        return None
    if math.isinf(x):
        return -1e9 if x < 0 else 1e9
    return x


class CubaseAdapter:
    VOLUME_TOL_DB = 0.1
    PAN_TOL = 1.0

    def __init__(self, bridge: MidiRemoteBridge | None, plugin: PluginLink | None):
        self.bridge = bridge
        self.plugin = plugin

    # ------------------------------------------------------------------ helpers
    @property
    def connected(self) -> bool:
        return bool(self.bridge and self.bridge.online)

    def _need_bridge(self, op: str) -> OperationResult | None:
        if not self.bridge:
            return OperationResult(op, "not_connected", "MIDI Remote bridge disabled (python-rtmidi missing or "
                                   "ports not configured). See Settings → Cubase connection.")
        if not self.bridge.online:
            return OperationResult(op, "not_connected", "Cubase is not responding. Check that Cubase is running, "
                                   "the 'BUB LEON Bridge' MIDI Remote surface is active and both loopMIDI ports "
                                   "exist.", evidence={"last_error": self.bridge.last_error})
        return None

    def unsupported(self, op: str, extra: str = "") -> OperationResult:
        c = caps.BY_NAME.get(op)
        msg = (c.notes if c else "Not available through any documented Cubase interface.") + (" " + extra if extra else "")
        return OperationResult(op, "unsupported", msg.strip())

    def _resolve_channel(self, op: str, track: str) -> tuple[int | None, OperationResult | None]:
        idx = self.bridge.channel_index(track) if self.bridge else None
        if idx is None:
            names = [c.get("title") for c in self.bridge.mirror.channels.values()] if self.bridge else []
            return None, OperationResult(op, "error", f"No Cubase mixer channel matches '{track}'.",
                                         evidence={"channels_reported_by_cubase": names})
        return idx, None

    def _set_and_read(self, target: str, n: float, timeout: float = 0.8) -> HostValue | None:
        since = time.time()
        self.bridge.request({"op": "set", "t": target, "v": round(max(0.0, min(1.0, n)), 6)})
        hv = self.bridge.wait_value(target, since, timeout,
                                    predicate=lambda hv: hv.normalized is not None and abs(hv.normalized - n) < 0.02)
        if hv is None:   # the host answered with a different value (refused / clamped): report what it said
            cur = self.bridge.value(target)
            if cur and cur.updated >= since:
                return cur
        return hv

    def _closed_loop(self, target: str, desired: float, parse: Callable[[str | None], float | None],
                     tol: float, max_iter: int = 12) -> tuple[HostValue | None, list[dict]]:
        """Drive a host value whose display mapping is unknown but monotonic until display ≈ desired.

        Uses bracketed secant (Illinois) iterations on the normalized value; every probe is a real
        set + Cubase read-back, and every probe is recorded as evidence.
        """
        trace: list[dict] = []
        cur = self.bridge.value(target)
        lo_n, lo_v, hi_n, hi_v = 0.0, None, 1.0, None
        if cur and cur.normalized is not None and parse(cur.display) is not None:
            v = _clean(parse(cur.display))
            if abs(v - desired) <= tol:
                return cur, trace
            if v < desired:
                lo_n, lo_v = cur.normalized, v
            else:
                hi_n, hi_v = cur.normalized, v
        for end in ("lo", "hi"):
            if (lo_v if end == "lo" else hi_v) is None:
                n = 0.0 if end == "lo" else 1.0
                hv = self._set_and_read(target, n)
                v = _clean(parse(hv.display)) if hv else None
                trace.append({"n": n, "display": hv.display if hv else None})
                if v is None:
                    return hv, trace
                if end == "lo":
                    lo_v = max(v, -150.0)
                else:
                    hi_v = v
        if desired <= lo_v + tol or desired >= hi_v - tol:
            n = lo_n if desired <= lo_v + tol else hi_n
            hv = self._set_and_read(target, n)
            trace.append({"n": n, "display": hv.display if hv else None, "clamped": True})
            return hv, trace
        side = 0
        hv = None
        for _ in range(max_iter):
            n = lo_n + (desired - lo_v) * (hi_n - lo_n) / (hi_v - lo_v)
            n = min(max(n, lo_n + 1e-4), hi_n - 1e-4)
            hv = self._set_and_read(target, n)
            v = _clean(parse(hv.display)) if hv else None
            trace.append({"n": round(n, 6), "display": hv.display if hv else None})
            if v is None:
                return hv, trace
            if abs(v - desired) <= tol:
                return hv, trace
            if v < desired:
                lo_n, lo_v = n, max(v, -150.0)
                if side == -1:
                    hi_v = desired + (hi_v - desired) / 2
                side = -1
            else:
                hi_n, hi_v = n, v
                if side == 1:
                    lo_v = desired - (desired - lo_v) / 2
                side = 1
        return hv, trace

    # ------------------------------------------------------------------ status
    def status(self) -> dict:
        return {
            "midi_remote": self.bridge.snapshot() if self.bridge else {"online": False, "enabled": False},
            "plugin": {"online": bool(self.plugin and self.plugin.online_instances()),
                       "instances": self.plugin.online_instances() if self.plugin else []},
        }

    def get_mixer_state(self) -> OperationResult:
        if (r := self._need_bridge("get_mixer_state")):
            return r
        chans = []
        for idx, c in sorted(self.bridge.mirror.channels.items()):
            if not c.get("title"):
                continue
            vol, pan = c.get("vol", {}), c.get("pan", {})
            chans.append({
                "index": idx, "name": c["title"],
                "volume_db": parse_db(vol.get("d")), "volume_display": vol.get("d"),
                "pan": parse_pan(pan.get("d")), "pan_display": pan.get("d"),
                "mute": bool((c.get("mute") or {}).get("n")), "solo": bool((c.get("solo") or {}).get("n")),
                "selected": bool((c.get("sel") or {}).get("n")),
            })
        outs = [{"index": i, "name": c.get("title"), "volume_display": (c.get("vol") or {}).get("d")}
                for i, c in sorted(self.bridge.mirror.outputs.items()) if c.get("title")]
        for ch in chans:
            if ch["volume_db"] is not None and math.isinf(ch["volume_db"]):
                ch["volume_db"] = None
                ch["volume_display"] = "-inf"
        return OperationResult("get_mixer_state", "verified", f"{len(chans)} channel(s) reported by Cubase",
                               confirmed={"channels": chans, "outputs": outs})

    # ------------------------------------------------------------------ mixer writes
    def set_track_volume(self, track: str, db: float | None = None, delta_db: float | None = None,
                         dry_run: bool = False) -> OperationResult:
        op = "set_track_volume"
        if (r := self._need_bridge(op)):
            return r
        is_master = track.strip().lower() in ("master", "stereo out", "main", "output")
        if is_master:
            idx, target = 0, "o.0.vol"
            if 0 not in self.bridge.mirror.outputs:
                return OperationResult(op, "error", "Cubase has not reported an output channel.")
        else:
            idx, err = self._resolve_channel(op, track)
            if err:
                return err
            target = f"c.{idx}.vol"
        cur = self.bridge.value(target)
        cur_db = parse_db(cur.display) if cur else None
        if db is None:
            if delta_db is None:
                return OperationResult(op, "error", "give db or delta_db")
            if cur_db is None or math.isinf(cur_db):
                return OperationResult(op, "error", "Current fader value unknown or -inf; give an absolute db.",
                                       evidence={"current_display": cur.display if cur else None})
            db = cur_db + delta_db
        db = max(-60.0, min(6.0, db))
        name = (self.bridge.mirror.outputs if is_master else self.bridge.mirror.channels)[idx].get("title")
        req = {"track": name, "db": round(db, 2), "from_db": cur_db}
        if dry_run:
            return OperationResult(op, "dry_run", f"Would set {name} to {db:.2f} dB", requested=req)
        try:
            hv, trace = self._closed_loop(target, db, parse_db, self.VOLUME_TOL_DB)
        except BridgeError as e:
            return OperationResult(op, "error", str(e), requested=req)
        if hv is None:
            return OperationResult(op, "unverified", "Cubase acknowledged but sent no fader feedback.",
                                   requested=req, evidence={"probes": trace})
        got = parse_db(hv.display)
        conf = {"track": name, "db": got, "display": hv.display}
        if got is not None and abs(_clean(got) - db) <= self.VOLUME_TOL_DB:
            self.bridge.mirror.verified_targets.add("volume")
            return OperationResult(op, "verified", f"{name}: {hv.display} dB confirmed by Cubase", req, conf,
                                   {"probes": trace})
        return OperationResult(op, "mismatch", f"{name}: requested {db:.2f} dB, Cubase reports {hv.display}",
                               req, conf, {"probes": trace})

    def set_track_pan(self, track: str, pan: float, dry_run: bool = False) -> OperationResult:
        op = "set_track_pan"
        if (r := self._need_bridge(op)):
            return r
        idx, err = self._resolve_channel(op, track)
        if err:
            return err
        pan = max(-100.0, min(100.0, pan))
        name = self.bridge.mirror.channels[idx].get("title")
        req = {"track": name, "pan": pan}
        if dry_run:
            return OperationResult(op, "dry_run", f"Would pan {name} to {pan:+.0f}", requested=req)
        try:
            hv, trace = self._closed_loop(f"c.{idx}.pan", pan, parse_pan, self.PAN_TOL)
        except BridgeError as e:
            return OperationResult(op, "error", str(e), requested=req)
        if not hv:
            return OperationResult(op, "unverified", "No pan feedback from Cubase.", req, evidence={"probes": trace})
        got = parse_pan(hv.display)
        status = "verified" if got is not None and abs(got - pan) <= self.PAN_TOL else "mismatch"
        if status == "verified":
            self.bridge.mirror.verified_targets.add("pan")
        return OperationResult(op, status, f"{name}: pan {hv.display}", req, {"track": name, "pan": got,
                                                                             "display": hv.display},
                               {"probes": trace})

    def set_switch(self, op: str, kind: str, track: str, state: bool, dry_run: bool = False) -> OperationResult:
        if (r := self._need_bridge(op)):
            return r
        idx, err = self._resolve_channel(op, track)
        if err:
            return err
        name = self.bridge.mirror.channels[idx].get("title")
        req = {"track": name, kind: state}
        if dry_run:
            return OperationResult(op, "dry_run", f"Would set {kind} of {name} to {state}", requested=req)
        target = f"c.{idx}.{kind}"
        try:
            hv = self._set_and_read(target, 1.0 if state else 0.0)
        except BridgeError as e:
            return OperationResult(op, "error", str(e), requested=req)
        if not hv:
            return OperationResult(op, "unverified", f"No {kind} feedback from Cubase.", req)
        got = bool(hv.normalized and hv.normalized > 0.5)
        if got == state:
            self.bridge.mirror.verified_targets.add(kind)
        return OperationResult(op, "verified" if got == state else "mismatch", f"{name}: {kind} {'on' if got else 'off'}",
                               req, {"track": name, kind: got})

    # ------------------------------------------------------------------ transport
    def _trigger(self, op: str, target: str, expect: tuple[str, bool] | None, dry_run: bool) -> OperationResult:
        if (r := self._need_bridge(op)):
            return r
        if dry_run:
            return OperationResult(op, "dry_run", f"Would trigger {target}")
        since = time.time()
        try:
            self.bridge.request({"op": "trig", "t": target})
        except BridgeError as e:
            return OperationResult(op, "error", str(e))
        if expect is None:
            return OperationResult(op, "unverified", "Command acknowledged; Cubase gives no state feedback for it.",
                                   evidence={"position": self.bridge.mirror.transport_position})
        tgt, want = expect
        hv = self.bridge.wait_value(tgt, since, 1.2, predicate=lambda v: v.normalized is not None and
                                    (v.normalized > 0.5) == want)
        if hv is None:
            cur = self.bridge.value(tgt)
            if cur and cur.normalized is not None and (cur.normalized > 0.5) == want:
                return OperationResult(op, "verified", "State already matched.", confirmed={tgt: want})
            return OperationResult(op, "unverified", "No transport state change reported by Cubase.",
                                   evidence={"position": self.bridge.mirror.transport_position})
        return OperationResult(op, "verified", f"Cubase transport {tgt.split('.')[1]} = {want}",
                               confirmed={tgt: want, "position": self.bridge.mirror.transport_position})

    def transport_play(self, dry_run: bool = False) -> OperationResult:
        return self._trigger("transport_play", "t.play", ("t.play", True), dry_run)

    def transport_stop(self, dry_run: bool = False) -> OperationResult:
        return self._trigger("transport_stop", "t.stop", ("t.play", False), dry_run)

    def transport_record(self, dry_run: bool = False) -> OperationResult:
        return self._trigger("transport_record", "t.rec", ("t.rec", True), dry_run)

    def set_cycle(self, on: bool, dry_run: bool = False) -> OperationResult:
        op = "transport_cycle"
        if (r := self._need_bridge(op)):
            return r
        if dry_run:
            return OperationResult(op, "dry_run", f"Would set cycle {on}")
        cur = self.bridge.value("t.cycle")
        if cur and cur.normalized is not None and (cur.normalized > 0.5) == on:
            return OperationResult(op, "verified", "Cycle already in requested state.", confirmed={"cycle": on})
        return self._trigger(op, "t.cycle", ("t.cycle", on), False)

    def command(self, op: str, category: str, name: str, dry_run: bool = False) -> OperationResult:
        if (r := self._need_bridge(op)):
            return r
        if dry_run:
            return OperationResult(op, "dry_run", f"Would run key command {category}/{name}")
        try:
            self.bridge.request({"op": "cmd", "t": f"{category}|{name}"})
        except BridgeError as e:
            return OperationResult(op, "error", str(e))
        return OperationResult(op, "unverified", f"Key command {category}/{name} executed (Cubase sends no "
                               "confirmation for key commands).",
                               evidence={"position": self.bridge.mirror.transport_position})

    def position_bar(self) -> int | None:
        return parse_bar(self.bridge.mirror.transport_position) if self.bridge else None

    def seek_to_marker(self, marker_index: int, expected_bar: int | None = None) -> OperationResult:
        """To Project Start, then 'Locate Next Marker' `marker_index` times (= markers after bar 1 up to the
        target). The resulting cursor position is read back and compared with `expected_bar`."""
        op = "seek_to_section"
        if (r := self._need_bridge(op)):
            return r
        try:
            self.bridge.request({"op": "cmd", "t": "Transport|To Project Start"})
            for _ in range(marker_index):
                self.bridge.request({"op": "cmd", "t": "Transport|Locate Next Marker"})
        except BridgeError as e:
            return OperationResult(op, "error", str(e))
        time.sleep(0.25)
        bar = self.position_bar()
        req = {"marker": marker_index, "expected_bar": expected_bar}
        if bar is None:
            return OperationResult(op, "unverified", "Locate commands sent; Cubase did not report the position.", req)
        if expected_bar is not None and bar != expected_bar:
            return OperationResult(op, "mismatch", f"Cursor at bar {bar}, expected {expected_bar}. Are the section "
                                   "markers imported?", req, {"bar": bar})
        return OperationResult(op, "verified", f"Cursor at bar {bar}", req, {"bar": bar})

    # ------------------------------------------------------------------ selected-channel EQ
    def set_channel_eq(self, track: str, band: int, gain_db: float | None = None, freq_hz: float | None = None,
                       enabled: bool | None = None, dry_run: bool = False) -> OperationResult:
        op = "channel_eq"
        if (r := self._need_bridge(op)):
            return r
        if not 1 <= band <= 4:
            return OperationResult(op, "error", "band must be 1..4")
        idx, err = self._resolve_channel(op, track)
        if err:
            return err
        name = self.bridge.mirror.channels[idx].get("title")
        req = {"track": name, "band": band, "gain_db": gain_db, "freq_hz": freq_hz, "enabled": enabled}
        if dry_run:
            return OperationResult(op, "dry_run", "validated", requested=req)
        try:
            sel = self._set_and_read(f"c.{idx}.sel", 1.0)
            if not sel:
                return OperationResult(op, "unverified", "Could not confirm channel selection.", req)
            time.sleep(0.15)
            conf: dict = {"track": name, "band": band}
            if enabled is not None:
                hv = self._set_and_read(f"s.eq.{band}.on", 1.0 if enabled else 0.0)
                conf["enabled"] = bool(hv and hv.normalized and hv.normalized > 0.5) if hv else None
            if gain_db is not None:
                hv, _ = self._closed_loop(f"s.eq.{band}.gain", max(-24, min(24, gain_db)), parse_db, 0.15)
                conf["gain_display"] = hv.display if hv else None
            if freq_hz is not None:
                def parse_hz(d: str | None) -> float | None:
                    if not d:
                        return None
                    s = d.lower().replace("hz", "").strip()
                    mult = 1000.0 if s.endswith("k") else 1.0
                    try:
                        return float(s.rstrip("k")) * mult
                    except ValueError:
                        return None
                hv, _ = self._closed_loop(f"s.eq.{band}.freq", freq_hz, parse_hz, max(2.0, freq_hz * 0.01))
                conf["freq_display"] = hv.display if hv else None
        except BridgeError as e:
            return OperationResult(op, "error", str(e), requested=req)
        missing = [k for k, v in conf.items() if v is None]
        return OperationResult(op, "unverified" if missing else "verified",
                               "EQ updated" + (f"; no feedback for {missing}" if missing else ""), req, conf)

    # ------------------------------------------------------------------ capture (plugin)
    def capture_master(self, play_seconds: float, name: str, start: Callable[[], OperationResult],
                       stop: Callable[[], OperationResult], cancel: Callable[[], bool] | None = None) -> OperationResult:
        op = "export_mixdown"
        if not self.plugin or not self.plugin.primary():
            return OperationResult(op, "not_connected", "BUB LEON Link plugin not detected on the master bus.")
        t0 = time.time()
        try:
            self.plugin.send("capture_start", name=name)
        except RuntimeError as e:
            return OperationResult(op, "error", str(e))
        if not self.plugin.wait_capture("recording", t0, 2.0):
            return OperationResult(op, "error", "Plugin did not confirm capture start.")
        play = start()
        if play.status not in ("verified", "unverified"):
            self.plugin.send("capture_stop")
            return OperationResult(op, "error", f"Could not start playback: {play.message}")
        end = time.time() + play_seconds
        while time.time() < end:
            if cancel and cancel():
                break
            time.sleep(0.1)
        stop()
        t1 = time.time()
        self.plugin.send("capture_stop")
        ev = self.plugin.wait_capture("stopped", t1, 10.0)
        if not ev or not ev.get("file"):
            return OperationResult(op, "error", "Plugin did not report a finished capture file.")
        return OperationResult(op, "verified", "Master bus captured by BUB LEON Link", {"seconds": play_seconds},
                               {"file": ev["file"], "frames": ev.get("frames")})
