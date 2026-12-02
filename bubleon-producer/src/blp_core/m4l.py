"""Generate the BLP Capture Max for Live audio effect (.maxpat source and .amxd device).

The patch is built in code so it stays reviewable and diffable:

  plugin~ 2 ──┬───────────────► plugout~ 2          (audio passes through untouched)
              ├──► sfrecord~ 2 (32-bit float WAV, opened/started/stopped over OSC)
              └──► peakamp~ / average~ rms / average~(L·R) ─► snapshot~ ─► /blp/meter → udpsend :9912

OSC in (udpreceive :9913):  /blp/capture/start <path>   /blp/capture/stop   /blp/ping
OSC out (udpsend :9912):    /blp/capture/started  /blp/capture/done  /blp/hello capture
                            /blp/meter peakL peakR rmsL rmsR mean(L·R)

The .amxd container (``ampf`` header + ``ptch`` chunk) is written best-effort. If Live
refuses the generated device: open ``BLP Capture.maxpat`` in Max → File ▸ Save As… →
choose "Max Audio Effect (.amxd)" — see m4l/README.md.
"""
from __future__ import annotations

import json
import struct
from pathlib import Path

IO = {  # maxclass/object -> (inlets, outlets, outlettypes)
    "plugin~": (1, 2, ["signal", "signal"]),
    "plugout~": (2, 0, []),
    "sfrecord~": (2, 1, ["float"]),
    "udpreceive": (1, 1, [""]),
    "udpsend": (1, 0, []),
    "route": (1, None, None),
    "t": (1, None, None),
    "prepend": (1, 1, [""]),
    "loadbang": (1, 1, ["bang"]),
    "peakamp~": (2, 1, ["float"]),
    "average~": (2, 1, ["signal"]),
    "*~": (2, 1, ["signal"]),
    "snapshot~": (2, 1, ["float"]),
    "pak": (None, 1, [""]),
}


class Patch:
    def __init__(self):
        self.boxes: list[dict] = []
        self.lines: list[dict] = []
        self._n = 0

    def obj(self, text: str, x: float, y: float, w: float = 120.0) -> str:
        self._n += 1
        bid = f"obj-{self._n}"
        head = text.split()[0]
        nin, nout, types = IO.get(head, (1, 1, [""]))
        args = text.split()[1:]
        if head == "route":
            nout, types = len(args) + 1, [""] * (len(args) + 1)
        elif head == "t":
            nout = len(args)
            types = ["bang" if a == "b" else "" for a in args]
        elif head == "pak":
            nin = len(args)
        box = {"id": bid, "maxclass": "newobj", "text": text, "numinlets": nin, "numoutlets": nout,
               "outlettype": types, "patching_rect": [x, y, w, 22.0]}
        self.boxes.append({"box": box})
        return bid

    def msg(self, text: str, x: float, y: float, w: float = 160.0) -> str:
        self._n += 1
        bid = f"obj-{self._n}"
        self.boxes.append({"box": {"id": bid, "maxclass": "message", "text": text, "numinlets": 2,
                                   "numoutlets": 1, "outlettype": [""], "patching_rect": [x, y, w, 22.0]}})
        return bid

    def comment(self, text: str, x: float, y: float, w: float = 220.0, presentation=None) -> str:
        self._n += 1
        bid = f"obj-{self._n}"
        box = {"id": bid, "maxclass": "comment", "text": text, "numinlets": 1, "numoutlets": 0,
               "patching_rect": [x, y, w, 20.0]}
        if presentation:
            box.update({"presentation": 1, "presentation_rect": presentation})
        self.boxes.append({"box": box})
        return bid

    def connect(self, src: str, outlet: int, dst: str, inlet: int = 0) -> None:
        self.lines.append({"patchline": {"source": [src, outlet], "destination": [dst, inlet]}})

    def to_dict(self, width: float = 180.0) -> dict:
        return {"patcher": {
            "fileversion": 1,
            "appversion": {"major": 8, "minor": 6, "revision": 0, "architecture": "x64", "modernui": 1},
            "classnamespace": "box",
            "rect": [80.0, 80.0, 1100.0, 720.0],
            "openinpresentation": 1,
            "default_fontsize": 10.0,
            "default_fontname": "Arial Bold",
            "gridsize": [8.0, 8.0],
            "devicewidth": width,
            "description": "Bubleon Producer master capture + meters",
            "boxes": self.boxes,
            "lines": self.lines,
            "dependency_cache": [],
            "autosave": 0,
        }}


def build_capture_patch(core_port: int = 9912, device_port: int = 9913) -> dict:
    p = Patch()
    p.comment("BLP Capture — keep LAST on Main", 10, 10, 260, presentation=[6.0, 6.0, 168.0, 20.0])
    p.comment(f"OSC in :{device_port} · out :{core_port}", 10, 30, 260, presentation=[6.0, 28.0, 168.0, 20.0])

    pin = p.obj("plugin~ 2", 20, 80)
    pout = p.obj("plugout~ 2", 20, 520)
    p.connect(pin, 0, pout, 0)
    p.connect(pin, 1, pout, 1)

    rec = p.obj("sfrecord~ 2", 260, 470)
    p.connect(pin, 0, rec, 0)
    p.connect(pin, 1, rec, 1)

    send = p.obj(f"udpsend 127.0.0.1 {core_port}", 560, 560, 170)
    recv = p.obj(f"udpreceive {device_port}", 560, 80, 130)
    route = p.obj("route /blp/capture/start /blp/capture/stop /blp/ping", 560, 120, 330)
    p.connect(recv, 0, route, 0)

    # start: open <path>  →  1  →  ack   (trigger fires right-to-left)
    t_start = p.obj("t b b l", 560, 170)
    p.connect(route, 0, t_start, 0)
    opn = p.obj("prepend open", 700, 220)
    p.connect(t_start, 2, opn, 0)
    p.connect(opn, 0, rec, 0)
    one = p.msg("1", 630, 260, 40)
    p.connect(t_start, 1, one, 0)
    p.connect(one, 0, rec, 0)
    started = p.msg("/blp/capture/started", 560, 300)
    p.connect(t_start, 0, started, 0)
    p.connect(started, 0, send, 0)

    # stop: 0 → ack
    t_stop = p.obj("t b b", 760, 170, 60)
    p.connect(route, 1, t_stop, 0)
    zero = p.msg("0", 800, 260, 40)
    p.connect(t_stop, 1, zero, 0)
    p.connect(zero, 0, rec, 0)
    done = p.msg("/blp/capture/done", 760, 340)
    p.connect(t_stop, 0, done, 0)
    p.connect(done, 0, send, 0)

    # init: 32-bit float files, announce ourselves (also answers /blp/ping)
    lb = p.obj("loadbang", 260, 80, 70)
    t_lb = p.obj("t b b", 260, 120, 60)
    p.connect(lb, 0, t_lb, 0)
    samp = p.msg("samptype float32", 300, 170)
    p.connect(t_lb, 1, samp, 0)
    p.connect(samp, 0, rec, 0)
    hello = p.msg("/blp/hello capture", 900, 300)
    p.connect(t_lb, 0, hello, 0)
    p.connect(route, 2, hello, 0)
    p.connect(hello, 0, send, 0)

    # meters every 100 ms: peak L/R, rms L/R, mean(L*R) → correlation in blp-core
    pkl, pkr = p.obj("peakamp~ 100", 20, 160), p.obj("peakamp~ 100", 140, 160)
    p.connect(pin, 0, pkl, 0)
    p.connect(pin, 1, pkr, 0)
    rl, rr = p.obj("average~ 4410 rms", 20, 220), p.obj("average~ 4410 rms", 140, 220)
    p.connect(pin, 0, rl, 0)
    p.connect(pin, 1, rr, 0)
    mul = p.obj("*~", 260, 220, 40)
    p.connect(pin, 0, mul, 0)
    p.connect(pin, 1, mul, 1)
    avg = p.obj("average~ 4410", 260, 260, 100)
    p.connect(mul, 0, avg, 0)
    snaps = [p.obj("snapshot~ 100", x, 300, 90) for x in (20, 140, 260)]
    p.connect(rl, 0, snaps[0], 0)
    p.connect(rr, 0, snaps[1], 0)
    p.connect(avg, 0, snaps[2], 0)
    pak = p.obj("pak f f f f f", 20, 360, 200)
    p.connect(pkl, 0, pak, 0)
    p.connect(pkr, 0, pak, 1)
    p.connect(snaps[0], 0, pak, 2)
    p.connect(snaps[1], 0, pak, 3)
    p.connect(snaps[2], 0, pak, 4)
    pre = p.obj("prepend /blp/meter", 20, 400, 130)
    p.connect(pak, 0, pre, 0)
    p.connect(pre, 0, send, 0)
    return p.to_dict()


def amxd_bytes(patch: dict, device_type: bytes = b"aaaa") -> bytes:
    """Wrap a patcher dict in the .amxd container (audio effect = b'aaaa')."""
    body = json.dumps(patch, indent=1).encode("utf-8") + b"\x00"
    return (b"ampf" + struct.pack("<I", 4) + device_type
            + b"meta" + struct.pack("<I", 4) + b"\x00\x00\x00\x00"
            + b"ptch" + struct.pack("<I", len(body)) + body)


def read_amxd(data: bytes) -> dict:
    """Parse our own .amxd (for tests and `doctor`)."""
    if data[:4] != b"ampf":
        raise ValueError("not an .amxd file")
    i = data.index(b"ptch")
    n = struct.unpack("<I", data[i + 4:i + 8])[0]
    return json.loads(data[i + 8:i + 8 + n].rstrip(b"\x00").decode("utf-8"))


def write_devices(out_dir: Path, core_port: int = 9912, device_port: int = 9913) -> list[Path]:
    out_dir.mkdir(parents=True, exist_ok=True)
    patch = build_capture_patch(core_port, device_port)
    maxpat = out_dir / "BLP Capture.maxpat"
    maxpat.write_text(json.dumps(patch, indent=1), encoding="utf-8")
    amxd = out_dir / "BLP Capture.amxd"
    amxd.write_bytes(amxd_bytes(patch))
    return [maxpat, amxd]
