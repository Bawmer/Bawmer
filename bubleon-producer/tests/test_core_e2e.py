"""End to end: Producer ↔ TCP ↔ Remote Script transport/dispatcher ↔ fake LOM."""
import asyncio
import threading
import time

import pytest

from fake_live import FakeSong, FakeApplication, make_live_module
from blp_core.config import Config
from blp_core.live_client import LiveClient
from blp_core.producer import Producer
from blp_core.remote_script.BubleonProducer.dispatcher import Context, Dispatcher
from blp_core.remote_script.BubleonProducer.transport import TcpServer, Pump


@pytest.fixture
def live(tmp_path, monkeypatch):
    monkeypatch.setenv("BUBLEON_HOME", str(tmp_path / "home"))
    song = FakeSong()
    ctx = Context(song, FakeApplication(), make_live_module())
    ctx.reprobe()
    server = TcpServer("127.0.0.1", 0)
    server.start()
    pump = Pump(server, Dispatcher(ctx))
    stop = threading.Event()

    def main_thread():  # stands in for Live's update_display tick
        while not stop.is_set():
            pump.drain()
            time.sleep(0.002)

    th = threading.Thread(target=main_thread, daemon=True)
    th.start()
    yield song, server.port
    stop.set()
    server.stop()


def make_producer(port, name, autonomy="plan"):
    cfg = Config(port=port, autonomy=autonomy, request_timeout_s=5)
    p = Producer(cfg, client_name=name)
    return p


def test_status_and_capabilities(live):
    song, port = live
    p = make_producer(port, "claude-code")
    st = p.status()
    assert st["connected"] and st["live_version"] == "12.3.0" and st["undo_grouping"]
    caps = p.capabilities()
    assert caps["tools"]["modify_notes"]["available"]


def test_write_journal_and_revert(live):
    song, port = live
    p = make_producer(port, "claude-code", autonomy="auto")
    r = p.write("create_track", {"type": "midi", "name": "Bass", "index": -1})
    assert r["ok"] and r["created"]["name"] == "BL·Bass"
    p.write("set_mixer", {"track": "BL·Bass", "volume_db": -3.0})
    entries = p.journal.tail()
    assert [e["tool"] for e in entries] == ["create_track", "set_mixer"]
    assert entries[0]["diff"].startswith("+track") and entries[0]["undo_grouped"]
    n_undo = len(song.undo_stack)
    rv = p.revert_last(1)
    assert rv["ok"] and len(song.undo_stack) == n_undo - 1


def test_plan_gate_forces_plan_for_more_than_three_changes(live):
    song, port = live
    p = make_producer(port, "claude-code", autonomy="plan")
    for i in range(3):
        assert p.write("create_scene", {"name": f"S{i}"})["ok"]
    blocked = p.write("create_scene", {"name": "S3"})
    assert blocked["needs_plan"] and not blocked["ok"]

    plan = p.propose_plan("Four tracks", [
        {"tool": "create_track", "args": {"type": "midi", "name": n}} for n in ("Kick", "Bass", "Chords", "Lead")])
    assert plan["undo_count"] == 4 and plan["affected_tracks"] == ["Kick", "Bass", "Chords", "Lead"]
    first = p.apply_plan(plan["plan_id"])
    assert first["needs_save"]
    done = p.apply_plan(plan["plan_id"], user_saved=True)
    assert done["ok"] and done["applied"] == 4
    assert [t.name for t in song.tracks][-4:] == ["BL·Kick", "BL·Bass", "BL·Chords", "BL·Lead"]


def test_two_clients_single_writer(live):
    song, port = live
    a = make_producer(port, "claude-code", autonomy="auto")
    b = make_producer(port, "codex", autonomy="auto")
    assert a.write("create_scene", {"name": "A"})["ok"]
    r = b.write("create_scene", {"name": "B"})
    assert not r["ok"] and r["code"] == -32001 and "read-only" in r["error"]
    assert b.read("song.overview")["tempo"] == 120.0
    a.read("lease.release")
    assert b.write("create_scene", {"name": "B"})["ok"]


def test_raw_client_reconnects(live):
    song, port = live
    c = LiveClient("127.0.0.1", port, client_id="x")
    c.connect()
    c.close()
    assert c.call("ping")["pong"] is True


def test_mcp_server_lists_tools(live):
    from blp_core.server import build_server
    song, port = live
    srv = build_server(make_producer(port, "claude-code"))
    tools = asyncio.run(srv.list_tools())
    names = {t.name for t in tools}
    for required in ("status", "get_set_overview", "write_notes", "modify_notes", "propose_plan",
                     "apply_plan", "measure", "compare", "revert_last", "lom_get"):
        assert required in names
