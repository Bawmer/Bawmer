"""Milestone 2: capture (both methods), measured moves + auto-guard, mix/master passes, report."""
import socket
import threading
import time

import numpy as np
import pytest

from fake_live import FakeSong, FakeApplication, FakeDevice, FakeCaptureDevice, make_live_module, make_device
from blp_core import chains, m4l, osc
from blp_core.config import Config
from blp_core.journal import Journal
from blp_core.producer import Producer
from blp_core.remote_script.BubleonProducer.dispatcher import Context, Dispatcher
from blp_core.remote_script.BubleonProducer.transport import TcpServer, Pump


def free_port(kind=socket.SOCK_DGRAM):
    s = socket.socket(socket.AF_INET, kind)
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


@pytest.fixture
def live(tmp_path, monkeypatch):
    monkeypatch.setenv("BUBLEON_HOME", str(tmp_path / "home"))
    song = FakeSong()
    song.tempo = 480.0          # 1 bar = 0.5 s keeps real-time captures short
    song.loop_start, song.loop_length = 0.0, 8.0
    song.record_dir = str(tmp_path)
    ctx = Context(song, FakeApplication(), make_live_module())
    ctx.reprobe()
    server = TcpServer("127.0.0.1", 0)
    server.start()
    pump = Pump(server, Dispatcher(ctx))
    stop = threading.Event()

    def tick():
        while not stop.is_set():
            pump.drain()
            time.sleep(0.002)

    threading.Thread(target=tick, daemon=True).start()
    yield song, server.port
    stop.set()
    server.stop()


def producer(port, autonomy="auto", **kw):
    cfg = Config(port=port, autonomy=autonomy, request_timeout_s=5, udp_port=free_port(),
                 udp_device_port=free_port(), **kw)
    return Producer(cfg, client_name="claude-code")


def wait(p, job, timeout=60):
    assert job.get("ok"), job
    deadline = time.time() + timeout
    while time.time() < deadline:
        j = p.jobs.get(job["job_id"])
        if j.status in ("done", "failed"):
            assert j.status == "done", (j.error, j.message)
            return j.result
        time.sleep(0.05)
    raise AssertionError("job timed out")


# ------------------------------------------------------------------ capture

def test_fallback_capture_cleans_up_and_journals_undo(live):
    song, port = live
    song.tracks[0].output_meter_left = 0.5
    p = producer(port)
    res = wait(p, p.capture("loop"))
    assert res["method"] == "fallback"
    m = res["metrics"]
    assert -30 < m["integrated_lufs"] < 0 and m["stereo"]["correlation"] > 0.8
    assert 0.9 < m["duration_s"] < 1.1                         # 8 beats @ 480 bpm, pre-roll discarded
    cap = next(t for t in song.tracks if t.name == "BL·CAPTURE")
    assert cap.arm is False and not any(s.has_clip for s in cap.clip_slots)
    assert cap.input_routing_type.display_name == "Resampling" and cap.current_monitoring_state == 2
    assert res["track_peaks_db"]["Drums"] == pytest.approx(-6.0, abs=0.1)
    entry = p.journal.tail()[-1]
    assert entry["tool"] == "capture" and entry["undo_steps"] == 3
    assert p.measure(capture_id=res["capture_id"])["measurement_id"] == res["measurement_id"]


def test_m4l_capture_leaves_undo_history_alone(live):
    song, port = live
    song.master_track.devices.append(FakeDevice("BLP Capture"))
    p = producer(port)
    dev = FakeCaptureDevice(song, p.cfg.udp_port, p.cfg.udp_device_port)
    try:
        p.capture_engine()
        time.sleep(0.2)  # meters start flowing
        before = len(song.undo_stack)
        res = wait(p, p.capture("loop"))
        assert res["method"] == "m4l"
        assert len(song.undo_stack) == before
        assert res["metrics"]["integrated_lufs"] > -30
        assert p.capture_engine().link.correlation() == pytest.approx(0.875, abs=0.01)
    finally:
        dev.close()


def test_window_resolution():
    from blp_core.capture import resolve_window
    info = {"signature": [4, 4], "song_length": 256.0}
    locs = [{"time": 0.0, "name": "Intro"}, {"time": 64.0, "name": "Drop"}, {"time": 128.0, "name": "Break"}]
    assert resolve_window("Drop", info, locs, {"start": 0, "length": 16}) == (64.0, 128.0, "section Drop")
    assert resolve_window({"start_bar": 17, "end_bar": 25}, info, locs, {})[:2] == (64.0, 96.0)
    assert resolve_window("full", info, locs, {})[:2] == (0.0, 256.0)
    with pytest.raises(ValueError):
        resolve_window({"section": "Chorus"}, info, locs, {})


# ------------------------------------------------------------------ measured moves + guard

@pytest.mark.parametrize("with_m4l", [False, True])
def test_auto_guard_reverts_clipping_change(live, with_m4l):
    song, port = live
    util = make_device("Utility")
    song.master_track.devices.append(util)
    dev = None
    if with_m4l:
        song.master_track.devices.append(FakeDevice("BLP Capture"))
    p = producer(port)
    if with_m4l:
        dev = FakeCaptureDevice(song, p.cfg.udp_port, p.cfg.udp_device_port)
        p.capture_engine()
        time.sleep(0.2)
    try:
        old = util.parameters[1].value
        res = wait(p, p.measured_change([{"tool": "set_device_param", "args": {
            "track": "master", "device": "Utility", "param": "Gain", "display_value": "18 dB"}}], "Utility +18 dB"))
        mv = res["moves"][0]
        assert mv["reverted"] and any("true peak" in v for v in mv["guard"])
        assert util.parameters[1].value == pytest.approx(old)
        assert res["applied"] == 0 and res["reverted"] == 1
        kinds = [e["tool"] for e in p.journal.tail(20)]
        assert "auto_guard_revert" in kinds
    finally:
        if dev:
            dev.close()


def test_measured_change_kept_when_guard_ok(live):
    song, port = live
    util = make_device("Utility")
    song.master_track.devices.append(util)
    p = producer(port)
    res = wait(p, p.measured_change([{"tool": "set_device_param", "args": {
        "track": "master", "device": "Utility", "param": "Gain", "display_value": "-3 dB"}}], "Utility -3 dB"))
    mv = res["moves"][0]
    assert not mv.get("reverted") and "Integrated LUFS" in mv["table"]
    assert util.parameters[1].str_for_value(util.parameters[1].value).startswith("-3")
    # revert_last walks back over the capture history the fallback added
    n_before = len(song.undo_stack)
    r = p.revert_last(1)
    assert r["ok"] and r["undo_steps"] >= 4 and len(song.undo_stack) == n_before - r["undo_steps"]


def test_writes_refused_while_measuring(live):
    song, port = live
    p = producer(port)
    job = p.capture("loop")
    time.sleep(0.1)
    r = p.write("create_scene", {"name": "x"})
    assert r.get("busy")
    wait(p, job)


# ------------------------------------------------------------------ passes

def test_master_pass_plan_then_apply(live):
    song, port = live
    song.mix_gain = 0.25  # quiet mix → limiter must add gain
    song.master_track.devices.append(make_device("Utility"))       # a user device stays first
    song.master_track.devices.append(FakeDevice("BLP Capture"))
    p = producer(port, autonomy="plan")
    dev = FakeCaptureDevice(song, p.cfg.udp_port, p.cfg.udp_device_port)
    try:
        p.capture_engine()
        time.sleep(0.2)
        plan = wait(p, p.master_pass("streaming"))
        assert plan["plan_id"] and any("Limiter" in c["what"] for c in plan["changes"])
        assert plan["chain_context"]["insert_at"] == 1
        assert p.apply_plan(plan["plan_id"])["needs_save"]
        res = wait(p, p.apply_plan(plan["plan_id"], user_saved=True), timeout=120)
        names = [d.name for d in song.master_track.devices]
        assert names[0] == "Utility" and names[-1] == "BLP Capture"       # user device first, capture last
        assert "Limiter" in names and names.index("Limiter") < names.index("BLP Capture")
        assert res["applied"] >= 2
        final = p.measurements.get(res["final_id"])["metrics"]
        assert final["true_peak_dbtp"] <= -0.9
        assert abs(final["integrated_lufs"] - (-14.0)) < 1.5
        rep = p.mix_report()
        assert "Limiter" in rep["markdown"] and rep["path"].endswith(".md")
    finally:
        dev.close()


def test_mix_pass_gain_staging(live):
    song, port = live
    song.tracks[0].output_meter_left = 0.95   # Drums ≈ −0.4 dBFS
    song.tracks[1].output_meter_left = 0.5    # Bass ≈ −6 dBFS (fine)
    p = producer(port, autonomy="plan")
    plan = wait(p, p.mix_pass())
    assert plan["changes"][0]["what"].startswith("Gain staging")
    assert "Drums" in plan["changes"][0]["what"] and "Bass peak" not in plan["changes"][0]["what"]


# ------------------------------------------------------------------ pure parts

def test_plan_master_contents():
    metrics = {"integrated_lufs": -20.0, "short_term_max_lufs": -16.0, "plr_db": 14.0,
               "bands_pct": {"sub": 36, "low": 40, "low_mid": 10, "mid": 8, "presence": 4, "air": 2},
               "stereo": {"low_end_mono": {"ok": False, "correlation": 0.4}}}
    moves = chains.plan_master(metrics, "streaming", insert_at=2)
    labels = [m["label"] for m in moves]
    assert labels[0].startswith("Master EQ") and "Glue Compressor" in labels and labels[-1] == "Utility bass mono"
    positions = [m["ops"][0]["params"]["position"] for m in moves]
    assert positions == list(range(2, 2 + len(moves)))
    lim = next(m for m in moves if m.get("kind") == "limiter")
    gain = next(x for x in lim["ops"][0]["params"]["params"] if x["param"] == "Gain")
    assert gain["display_value"] == "6.0 dB"
    eq = moves[0]["ops"][0]["params"]["params"]
    assert any(x["param"] == "2 Gain A" and x["display_value"].startswith("-") for x in eq)
    pref = chains.plan_master(metrics, "streaming", 0, preferred=[{"found": True, "name": "Bub Leon Finalizer",
                                                                    "uri": "u"}])
    assert any("Bub Leon Finalizer" in m["label"] for m in pref)
    assert chains.limiter_trim({"integrated_lufs": -15.2}, "streaming", 4.0) == 5.2
    assert chains.limiter_trim({"integrated_lufs": -14.2}, "streaming", 4.0) is None


def test_journal_revert_accounting(tmp_path):
    j = Journal(tmp_path)
    j.append("set_mixer", {}, {}, undo_steps=1)
    j.append("capture", {}, {}, undo_steps=3)
    j.append("move", {}, {}, undo_steps=1)
    j.append("capture", {}, {}, undo_steps=3)
    assert j.recent_undo_steps(1) == 4
    assert j.recent_undo_steps(2) == 8
    j.append("revert_last", {"n": 1}, {})
    # the move (and the capture after it) is already undone; next: set_mixer + the capture after it
    assert j.recent_undo_steps(1) == 4


def test_osc_roundtrip():
    data = osc.encode("/blp/meter", 0.5, 1, "C:/x y/z.wav")
    addr, args = osc.decode(data)
    assert addr == "/blp/meter" and args[0] == pytest.approx(0.5) and args[1:] == [1, "C:/x y/z.wav"]
    assert osc.decode(osc.encode("/blp/capture/stop")) == ("/blp/capture/stop", [])


def test_amxd_generation(tmp_path):
    files = m4l.write_devices(tmp_path)
    patch = m4l.read_amxd(files[1].read_bytes())
    boxes = {b["box"]["id"]: b["box"] for b in patch["patcher"]["boxes"]}
    texts = [b.get("text", "") for b in boxes.values()]
    assert "sfrecord~ 2" in texts and "udpreceive 9913" in texts and "udpsend 127.0.0.1 9912" in texts
    for line in patch["patcher"]["lines"]:
        src, so = line["patchline"]["source"]
        dst, di = line["patchline"]["destination"]
        assert so < boxes[src]["numoutlets"] and di < boxes[dst]["numinlets"]
