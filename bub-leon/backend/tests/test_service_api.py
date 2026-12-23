"""Service, REST API and MCP integration tests (acceptance scenarios that do not need Cubase)."""
import asyncio
import json
import socket
import threading
import time

import pytest
from fakes import FakeCubase

from bubleon import tools as T
from bubleon.engine.midifile import read_song
from bubleon.host.bridge import MidiRemoteBridge
from bubleon.host.cubase import CubaseAdapter

PROMPT = "Create a dark melodic techno track at 128 BPM in F minor using my personal drum samples"


def _grant_and_scan(service, folder):
    service.guard.grant(folder, "samples")
    return service.scan_sample_library(str(folder))


def test_acceptance_A_melodic_techno_with_personal_samples(service, sample_pack):
    scan = _grant_and_scan(service, sample_pack)
    assert scan["status"] == "verified" and scan["added"] == 7
    r = T.call_tool(service, "create_project", {"prompt": PROMPT, "seed": 42, "use_sample_library": True})
    assert r["status"] == "indirect", r
    p = r["project"]
    assert (p["bpm"], p["key"], p["genre"]) == (128.0, "F minor", "melodic techno")
    roles = {t["role"] for t in p["tracks"]}
    assert {"drums", "bass", "sub", "pad", "lead", "arp"} <= roles
    assert all(t["notes"] > 0 for t in p["tracks"])
    assert all(c["ok"] for c in r["verification"]), r["verification"]
    # personal samples were used and rendered to stems
    assert r["samples"]["assigned"]["kick"].startswith("TP_Kick")
    assert "kick" in r["samples"]["stems"]
    # the exported MIDI holds editable parts, tempo, key and section markers
    song = read_song(open(r["midi"]["full"], "rb").read())
    assert song.bpm == pytest.approx(128) and song.key_signature == (-4, 1)
    assert [m.text for m in song.markers][:2] == ["Intro", "Groove"]
    assert {t.name for t in song.tracks} >= {"Drums", "Bass", "Lead", "Pad"}
    assert r["host_verification"]["status"] == "not_connected"      # honest: no Cubase here


def test_acceptance_B_modify_bassline(service):
    service.create_project("melodic techno 128 bpm F minor", {"seed": 5})
    before = {r: [(n.pitch, n.start) for n in s.track.notes] for r, s in service.store.current.tracks.items()}
    vel_before = sum(n.velocity for n in service.store.current.tracks["bass"].track.notes)
    r = service.command("Make the bassline more aggressive.")
    assert r["tool"] == "regenerate_part" and r["status"] == "indirect", r
    after = service.store.current.tracks
    assert sum(n.velocity for n in after["bass"].track.notes) / len(after["bass"].track.notes) > \
        vel_before / len(before["bass"])
    for role, notes in before.items():          # only the bass changed
        if role != "bass":
            assert [(n.pitch, n.start) for n in after[role].track.notes] == notes, role
    assert service.store.current.spec.params["bass"]["aggressiveness"] == pytest.approx(0.7)


def test_extend_second_drop_and_undo(service):
    service.create_project("progressive house 128 bpm", {"seed": 9})
    total = service.store.current.arrangement.total_bars
    r = service.command("Extend the second drop by 16 bars.")
    if r["status"] == "error" or "result" in r and r["result"]["status"] == "error":
        pytest.fail(str(r))
    assert service.store.current.arrangement.total_bars == total + 16
    u = T.call_tool(service, "undo_operation", {"scope": "project"})
    assert u["status"] == "verified"
    assert service.store.current.arrangement.total_bars == total


def test_host_operations_without_cubase_are_not_faked(service):
    service.create_project("house 124", {"seed": 2})
    for name, args in [("set_track_volume", {"track": "Bass", "delta_db": -2}), ("transport_play", {}),
                       ("get_mixer_state", {}), ("mute_track", {"tracks": ["Pad"]}), ("export_mixdown", {})]:
        r = T.call_tool(service, name, args)
        assert r["status"] in ("not_connected",) or r["status"] == "partial" and all(
            x["status"] == "not_connected" for x in r["results"]), (name, r)
    assert T.call_tool(service, "add_insert_effect", {"track": "Bass", "effect": "Frequency"})["status"] == "unsupported"
    assert T.call_tool(service, "load_instrument", {"role": "bass"})["recommendation"]["instrument"] == "Retrologue"


def test_validation_and_confirmation_errors(service):
    r = T.call_tool(service, "set_track_volume", {"track": "x", "db": 99})
    assert r["status"] == "error" and r["error_type"] == "validation"
    r = T.call_tool(service, "set_tempo", {"bpm": "fast"})
    assert r["error_type"] == "validation"
    r = T.call_tool(service, "nonexistent", {})
    assert r["error_type"] == "unknown_tool"
    service.create_project("techno", {"seed": 1})
    r = T.call_tool(service, "save_project", {"save_in_cubase": True})
    assert r["error_type"] == "confirmation_required"
    r = T.call_tool(service, "analyze_mix", {"path": "/etc/passwd"})
    assert r["error_type"] == "permission_denied"


def test_acceptance_C_D_with_bridge(service):
    """C/D logic end-to-end through service + bridge, against the FakeCubase test double."""
    service.create_project("melodic techno 128 F minor", {"seed": 3})
    p = service.store.current
    names = [s.track.name for s in p.tracks.values()]
    fake = FakeCubase(names)
    fake.marker_bars = [s.start_bar + 1 for s in p.arrangement.sections]
    bridge = MidiRemoteBridge(fake)
    bridge.start()
    service.host = CubaseAdapter(bridge, None)
    try:
        deadline = time.time() + 2
        while not bridge.online and time.time() < deadline:
            time.sleep(0.02)
        assert T.call_tool(service, "verify_project", {})["status"] == "verified"
        r = service.command("Lower the drums by 2 dB.")
        assert r["status"] == "verified", r
        mix = T.call_tool(service, "get_mixer_state", {})
        drums = next(c for c in mix["confirmed"]["channels"] if c["name"] == "Drums")
        assert drums["volume_db"] == pytest.approx(r["result"]["confirmed"]["db"], abs=0.01)
        init = T.call_tool(service, "apply_initial_mix", {})
        assert init["status"] == "verified", init
        assert service.command("Play the second drop.")["status"] == "verified"
        d2 = p.arrangement.find("drop", 2)
        assert fake.position_bar == d2.start_bar + 1 and fake.values["t.play"] == 1.0
        assert service.command("Stop playback.")["status"] == "verified"
        loc = service.set_locators(d2.start_bar + 1, d2.end_bar + 1)
        assert loc["status"] == "verified" and fake.values["t.cycle"] == 1.0
        assert "Transport|Set Left Locator" in fake.commands
        assert service.set_locators(34, 50)["status"] == "unsupported"
    finally:
        bridge.stop()


def test_acceptance_E_mixdown_analysis_report(service):
    r = service.create_project("progressive house 128", {"seed": 4}, render_preview_audio=True)
    out = T.call_tool(service, "analyze_mix", {"path": r["preview"]})
    assert out["status"] == "verified", out
    rep = out["report"]
    assert -40 < rep["integrated_lufs"] < 0 and rep["true_peak_dbtp"] <= 0.5
    assert set(rep["band_energy_pct"]) == {"sub", "bass", "low_mid", "mid", "upper_mid", "presence", "high"}
    assert rep["reference_name"] == "progressive house profile"
    assert all(f.endswith((".json", ".md")) for f in rep["report_files"])


def test_acceptance_G_save_and_reopen(service, home):
    from bubleon.service import BubLeonService
    service.create_project("afro house 122", {"seed": 8})
    T.call_tool(service, "save_project", {})
    snap = {r: [(n.pitch, n.start, n.length, n.velocity) for n in s.track.notes]
            for r, s in service.store.current.tracks.items()}
    reopened = BubLeonService(home, enable_bridge=False, enable_plugin_link=False)   # fresh process state
    assert reopened.store.current is not None
    again = {r: [(n.pitch, n.start, n.length, n.velocity) for n in s.track.notes]
             for r, s in reopened.store.current.tracks.items()}
    assert again == snap
    assert reopened.store.current.spec.genre == service.store.current.spec.genre


def test_tool_schemas_are_strict():
    sch = {s["name"]: s for s in T.schemas()}
    required = ["get_host_capabilities", "get_project_state", "create_project", "create_track", "generate_midi",
                "import_midi", "import_audio", "scan_sample_library", "search_samples", "analyze_sample", "set_tempo",
                "set_time_signature", "create_marker", "create_arrangement", "load_instrument", "select_preset",
                "get_mixer_state", "set_track_volume", "set_track_pan", "mute_track", "solo_track",
                "add_insert_effect", "set_effect_parameter", "create_automation", "set_locators", "transport_play",
                "transport_stop", "transport_seek", "export_mixdown", "analyze_mix", "apply_mix_corrections",
                "save_project", "undo_operation"]
    assert not [n for n in required if n not in sch]
    vol = sch["set_track_volume"]["inputSchema"]
    assert vol["additionalProperties"] is False and vol["required"] == ["track"]
    assert vol["properties"]["db"]["anyOf"][0]["maximum"] == 6


# ---------------------------------------------------------------------------- REST + MCP
def _free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def test_rest_api_auth_and_tools(service):
    from fastapi.testclient import TestClient

    from bubleon.api import create_app
    with TestClient(create_app(service)) as c:
        assert c.get("/api/health").json()["status"] == "ok"
        assert c.get("/api/status").status_code == 401
        h = {"Authorization": f"Bearer {service.token}"}
        assert c.get("/api/status", headers=h).status_code == 200
        r = c.post("/api/tools/plan_production", json={"prompt": "hardstyle 150"}, headers=h).json()
        assert r["status"] == "dry_run" and r["spec"]["bpm"] == 150
        assert c.get("/api/status", headers={**h, "host": "evil.example"}).status_code == 403
        caps = c.get("/api/capabilities", headers=h).json()
        assert any(x["operation"] == "load_instrument" and x["status"] == "unsupported" for x in caps["capabilities"])


def test_acceptance_F_two_mcp_clients_share_one_server(service):
    """Codex and Claude Code connect to the same streamable-HTTP MCP endpoint and see the same state."""
    import httpx2
    import uvicorn
    from mcp.client.session import ClientSession
    from mcp.client.streamable_http import streamable_http_client
    from mcp.types import Implementation

    from bubleon.api import create_app
    port = _free_port()
    server = uvicorn.Server(uvicorn.Config(create_app(service), host="127.0.0.1", port=port, log_level="error"))
    th = threading.Thread(target=server.run, daemon=True)
    th.start()
    deadline = time.time() + 10
    while not server.started and time.time() < deadline:
        time.sleep(0.05)
    url = f"http://127.0.0.1:{port}/mcp"

    async def session(name, fn):
        async with httpx2.AsyncClient(headers={"Authorization": f"Bearer {service.token}"}, timeout=120) as hc:
            async with streamable_http_client(url, http_client=hc) as streams:
                read, write = streams[0], streams[1]
                async with ClientSession(read, write, client_info=Implementation(name=name, version="test")) as s:
                    await s.initialize()
                    return await fn(s)

    async def codex(s):
        tools = await s.list_tools()
        assert len(tools.tools) >= 40
        r = await s.call_tool("create_project", {"prompt": "melodic techno 124 bpm in A minor", "seed": 77})
        return r

    async def claude(s):
        return await s.call_tool("get_project_state", {})

    async def unauthorised():
        async with httpx2.AsyncClient(timeout=10) as hc:
            resp = await hc.post(url, json={"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
            return resp.status_code

    try:
        r1 = asyncio.run(session("codex-mcp-client", codex))
        assert not r1.is_error, r1.content[0].text[:500]
        r2 = asyncio.run(session("claude-code", claude))
        project = json.loads(r2.content[0].text)["project"]
        assert (project["genre"], project["key"], project["seed"]) == ("melodic techno", "A minor", 77)
        assert any(k.startswith("codex-mcp-client") for k in service.clients)
        assert any(k.startswith("claude-code") for k in service.clients)
        assert asyncio.run(unauthorised()) == 401
    finally:
        server.should_exit = True
        th.join(timeout=5)


def test_websocket_requires_token_and_streams_ticks(service):
    from fastapi.testclient import TestClient
    from starlette.websockets import WebSocketDisconnect

    from bubleon.api import create_app
    with TestClient(create_app(service)) as c:
        with c.websocket_connect(f"/ws?token={service.token}") as ws:
            tick = ws.receive_json()
            assert tick["type"] == "tick" and tick["midi_remote"] is False and tick["meters"] is None
        with pytest.raises(WebSocketDisconnect):
            with c.websocket_connect("/ws?token=wrong") as ws:
                ws.receive_json()
