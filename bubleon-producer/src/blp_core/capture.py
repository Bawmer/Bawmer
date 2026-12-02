"""Real-time capture of the master output for measurement.

Live has no render API, so every measurement comes from a real-time recording of a
window. Two methods, chosen automatically:

* ``m4l``      — the BLP Capture device (last on Main) records via sfrecord~ when told
                 over OSC/UDP. Touches nothing in the set; no undo history.
* ``fallback`` — a ``BL·CAPTURE`` audio track (input: Resampling, monitoring Off) records
                 into its own clip slot; we copy the file and delete that clip (our own
                 object). Recording/deleting adds undo history, which the journal accounts for.

Both prepend a pre-roll (default 1 bar) that is discarded so reverbs/compressors settle.
"""
from __future__ import annotations

import json
import math
import shutil
import socket
import threading
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

import numpy as np

from . import osc
from .measure import measure_array

MAX_WINDOW_S = 600.0
DEVICE_NAME = "BLP Capture"


# ============================================================ OSC link to BLP Capture

@dataclass
class MeterState:
    peak: list = field(default_factory=lambda: [0.0, 0.0])
    rms: list = field(default_factory=lambda: [0.0, 0.0])
    mean_lr: float = 0.0
    t: float = 0.0


class M4LLink:
    """UDP listener for the BLP Capture/Panel devices (core listens on udp_port, device on device_port)."""

    def __init__(self, host: str = "127.0.0.1", udp_port: int = 9912, device_port: int = 9913):
        self.host, self.udp_port, self.device_port = host, udp_port, device_port
        self.meter = MeterState()
        self.last_seen = 0.0
        self.events: dict[str, float] = {}
        self.handlers: dict[str, Callable[[list], None]] = {}
        self._sock: socket.socket | None = None
        self._thread: threading.Thread | None = None
        self._stop = threading.Event()
        self.error: str | None = None

    def start(self) -> bool:
        if self._sock is not None:
            return True
        try:
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            s.bind((self.host, self.udp_port))
            s.settimeout(0.25)
        except OSError as e:
            self.error = f"UDP :{self.udp_port} unavailable ({e}); another blp-core may own it"
            return False
        self._sock = s
        self._thread = threading.Thread(target=self._loop, name="blp-osc", daemon=True)
        self._thread.start()
        return True

    def stop(self) -> None:
        self._stop.set()
        if self._sock:
            self._sock.close()
            self._sock = None

    def _loop(self) -> None:
        while not self._stop.is_set() and self._sock is not None:
            try:
                data, _ = self._sock.recvfrom(4096)
            except (socket.timeout, OSError):
                continue
            try:
                addr, args = osc.decode(data)
            except Exception:
                continue
            now = time.monotonic()
            self.last_seen = now
            self.events[addr] = now
            if addr == "/blp/meter" and len(args) >= 5:
                self.meter = MeterState([float(args[0]), float(args[1])], [float(args[2]), float(args[3])],
                                        float(args[4]), now)
            h = self.handlers.get(addr)
            if h:
                try:
                    h(args)
                except Exception:
                    pass

    def alive(self, within_s: float = 2.0) -> bool:
        return self._sock is not None and time.monotonic() - self.last_seen < within_s

    def send(self, address: str, *args) -> None:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.sendto(osc.encode(address, *args), (self.host, self.device_port))

    def wait_event(self, address: str, after: float, timeout: float) -> bool:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.events.get(address, 0.0) >= after:
                return True
            time.sleep(0.01)
        return False

    def correlation(self) -> float | None:
        m = self.meter
        den = m.rms[0] * m.rms[1]
        return m.mean_lr / den if den > 1e-9 else None


# ============================================================ windows

def resolve_window(window: Any, info: dict, locators: list[dict], loop: dict) -> tuple[float, float, str]:
    """Return (start_beat, end_beat, label). window: 'loop' | 'full' | {'section': name} |
    {'start': beats, 'end': beats} | {'start_bar': n, 'end_bar': m} (1-based, end exclusive)."""
    num, den = info.get("signature", [4, 4])
    beats_per_bar = num * 4.0 / den
    if window in (None, "loop"):
        return float(loop["start"]), float(loop["start"]) + float(loop["length"]), "loop"
    if window == "full":
        end = info.get("song_length") or (locators[-1]["time"] + 16 * beats_per_bar if locators else None)
        if not end:
            raise ValueError("cannot determine song length; pass a section or start/end")
        return 0.0, float(end), "full song"
    if isinstance(window, str):
        window = {"section": window}
    if "section" in window:
        name = str(window["section"]).lower()
        locs = sorted(locators, key=lambda c: c["time"])
        for i, c in enumerate(locs):
            if c["name"].lower() == name:
                end = locs[i + 1]["time"] if i + 1 < len(locs) else info.get("song_length")
                if not end or end <= c["time"]:
                    end = c["time"] + 8 * beats_per_bar
                return float(c["time"]), float(end), f"section {c['name']}"
        raise ValueError(f"no locator named {window['section']!r}; have {[c['name'] for c in locs]}")
    if "start_bar" in window:
        s = (float(window["start_bar"]) - 1) * beats_per_bar
        e = (float(window["end_bar"]) - 1) * beats_per_bar
        return s, e, f"bars {window['start_bar']}–{window['end_bar']}"
    if "start" in window and "end" in window:
        return float(window["start"]), float(window["end"]), f"beats {window['start']}–{window['end']}"
    raise ValueError(f"bad window {window!r}")


def meter_db(v: float) -> float:
    return round(20 * math.log10(v), 1) if v > 1e-6 else -120.0


# ============================================================ engine

class CaptureEngine:
    def __init__(self, producer, link: M4LLink | None = None):
        self.p = producer
        self.cfg = producer.cfg
        self.root = self.cfg.dir / "captures"
        self.root.mkdir(parents=True, exist_ok=True)
        self.link = link or M4LLink(self.cfg.host, self.cfg.udp_port, getattr(self.cfg, "udp_device_port", 9913))
        self.link.start()

    # ------------------------------------------------------------ method selection
    def device_on_main(self) -> int | None:
        chain = self.p.call("device.chain", {"track": "master"})
        for d in chain.get("devices", []):
            if DEVICE_NAME.lower() in str(d.get("name", "")).lower():
                return d["index"]
        return None

    def method(self) -> tuple[str, str]:
        pref = getattr(self.cfg, "capture_method", "auto")
        dev = self.device_on_main()
        if pref in ("auto", "m4l") and dev is not None and self.link.alive():
            return "m4l", "BLP Capture on Main is streaming"
        if pref == "m4l":
            reason = "BLP Capture not on Main" if dev is None else (self.link.error or "BLP Capture is not sending meters")
            raise RuntimeError(f"capture_method=m4l but {reason}")
        reason = "no BLP Capture device on Main" if dev is None else (self.link.error or "BLP Capture silent")
        return "fallback", reason

    # ------------------------------------------------------------ capture
    def capture(self, window: Any = "loop", preroll_bars: float = 1.0,
                progress: Callable[[float, str], None] | None = None) -> dict:
        progress = progress or (lambda p, m="": None)
        info = self.p.call("song.time")
        ov = self.p.call("song.overview", {"depth": 0})
        locs = self.p.call("song.locators")["locators"]
        start, end, label = resolve_window(window, info, locs, ov["loop"])
        if end <= start:
            raise ValueError("empty window")
        num, den = info["signature"]
        beats_per_bar = num * 4.0 / den
        rec_start = max(0.0, start - preroll_bars * beats_per_bar)
        spb = 60.0 / float(info["tempo"])
        duration_s = (end - start) * spb
        record_s = (end - rec_start) * spb
        if record_s > MAX_WINDOW_S:
            raise ValueError(f"window is {record_s:.0f}s; max {MAX_WINDOW_S:.0f}s per capture")

        method, why = self.method()
        cid = "c_" + time.strftime("%Y%m%d_%H%M%S") + "_" + uuid.uuid4().hex[:6]
        out_path = self.root / f"{cid}.wav"
        progress(0.02, f"capturing {label} ({record_s:.1f}s, {method})")

        if method == "m4l":
            offset_s, peaks, undo_steps = self._capture_m4l(out_path, rec_start, record_s, progress)
        else:
            offset_s, peaks, undo_steps = self._capture_fallback(out_path, rec_start, end - rec_start,
                                                                 record_s, progress)

        import soundfile as sf
        data, fs = sf.read(str(out_path), dtype="float64", always_2d=True)
        skip = offset_s + (start - rec_start) * spb
        a, b = int(round(skip * fs)), int(round((skip + duration_s) * fs))
        seg = data[a:min(b, data.shape[0])]
        if seg.shape[0] < 0.5 * duration_s * fs:
            raise RuntimeError(f"capture too short ({seg.shape[0] / fs:.2f}s of {duration_s:.2f}s)")
        metrics = measure_array(seg, fs)
        if np.max(np.abs(seg)) < 1e-6:
            metrics["warning"] = "silent capture — is anything playing in this window?"
        meta = {"capture_id": cid, "path": str(out_path), "window": {"start": start, "end": end, "label": label},
                "method": method, "method_reason": why, "preroll_s": round(skip, 3), "tempo": info["tempo"],
                "track_peaks_db": peaks, "undo_steps": undo_steps}
        mid = self.p.measurements.save(metrics, meta)
        meta["measurement_id"] = mid
        (self.root / f"{cid}.json").write_text(json.dumps(meta, indent=1), encoding="utf-8")
        self.p.journal.append("capture", {"window": label, "method": method}, {"diff": f"capture {label}"},
                              undo_steps=undo_steps, measurement_ids=[mid], client=self.p.client_name)
        progress(1.0, "measured")
        return {"capture_id": cid, "measurement_id": mid, "method": method, "window": meta["window"],
                "metrics": metrics, "track_peaks_db": peaks}

    def _poll_meters(self, seconds: float, progress, p0: float, p1: float) -> dict:
        peaks: dict[str, float] = {}
        t_end = time.monotonic() + seconds
        total = max(seconds, 1e-3)
        while True:
            now = time.monotonic()
            if now >= t_end:
                break
            try:
                m = self.p.call("meters.get")
                for tr in m["tracks"] + [{"name": "Main", "lr": m["master"]}]:
                    v = max(tr["lr"])
                    peaks[tr["name"]] = max(peaks.get(tr["name"], 0.0), v)
            except Exception:
                pass
            progress(p0 + (p1 - p0) * (1 - (t_end - now) / total), "recording")
            time.sleep(min(0.15, max(0.0, t_end - time.monotonic())))
        return {k: meter_db(v) for k, v in peaks.items()}

    def _capture_m4l(self, path: Path, rec_start: float, record_s: float, progress):
        t_send = time.monotonic()
        self.link.send("/blp/capture/start", path.as_posix())
        if not self.link.wait_event("/blp/capture/started", t_send, 2.0):
            raise RuntimeError("BLP Capture did not acknowledge start")
        t_rec = self.link.events["/blp/capture/started"]
        self.p.call("transport.play", {"time": rec_start})
        t_play = time.monotonic()
        offset = max(0.0, t_play - t_rec)
        peaks = self._poll_meters(record_s + 0.25, progress, 0.05, 0.85)
        t_stop = time.monotonic()
        self.link.send("/blp/capture/stop")
        self.p.call("transport.stop")
        self.link.wait_event("/blp/capture/done", t_stop, 3.0)
        _wait_file(path, 5.0)
        return offset, peaks, 0

    def _capture_fallback(self, path: Path, rec_start: float, record_beats: float, record_s: float, progress):
        prep = self.p.call("capture.prepare")
        slot = prep["slot"]
        steps = 1
        try:
            self.p.call("capture.start", {"slot": slot, "start_beat": rec_start, "record_beats": record_beats + 0.5})
            peaks = self._poll_meters(record_s + 0.3, progress, 0.05, 0.85)
            res = self.p.call("capture.stop", {"slot": slot})
            deadline = time.monotonic() + 5.0
            while res.get("pending") and time.monotonic() < deadline:
                time.sleep(0.2)
                res = self.p.call("capture.stop", {"slot": slot})
            if res.get("pending"):
                raise RuntimeError("Live did not finish writing the capture clip")
            src = Path(res["file_path"])
            _wait_file(src, 5.0)
            shutil.copy2(src, path)
            steps += 1  # the recording
        finally:
            r = self.p.call("capture.cleanup", {"slot": slot})
            if r.get("cleaned"):
                steps += 1
        return 0.0, peaks, steps


def _wait_file(path: Path, timeout: float) -> None:
    """Wait until the file exists and its size is stable (recorder flushed)."""
    deadline = time.monotonic() + timeout
    last = -1
    while time.monotonic() < deadline:
        if path.exists():
            size = path.stat().st_size
            if size > 44 and size == last:
                return
            last = size
        time.sleep(0.1)
    if not path.exists():
        raise RuntimeError(f"capture file not written: {path}")
