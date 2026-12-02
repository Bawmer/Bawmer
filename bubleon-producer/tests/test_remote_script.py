import json

import pytest

from fake_live import FakeSong, FakeApplication, FakeDevice, FakeParam, make_live_module
from blp_core.remote_script.BubleonProducer import notes_ops, rpc
from blp_core.remote_script.BubleonProducer.dispatcher import Context, Dispatcher
from blp_core.remote_script.BubleonProducer.lease import Lease
from blp_core.remote_script.BubleonProducer.rpc import RpcError


@pytest.fixture
def env():
    song = FakeSong()
    ctx = Context(song, FakeApplication(), make_live_module())
    ctx.reprobe()
    return song, ctx, Dispatcher(ctx)


# ---------------------------------------------------------------- rpc / lease

def test_line_buffer_and_parse():
    buf = rpc.LineBuffer()
    lines = buf.feed(b'{"jsonrpc":"2.0","id":1,"method":"ping"}\n{"jsonrpc":"2.0",')
    assert len(lines) == 1
    assert buf.feed(b'"id":2,"method":"x","params":{"a":1}}\n') == [b'{"jsonrpc":"2.0","id":2,"method":"x","params":{"a":1}}']
    assert rpc.parse_request(lines[0]) == (1, "ping", {})
    with pytest.raises(RpcError):
        rpc.parse_request(b"not json")
    with pytest.raises(RpcError):
        rpc.parse_request(b'{"id":1,"method":"x"}')


def test_lease_single_writer_and_expiry():
    t = [0.0]
    lease = Lease(60, clock=lambda: t[0])
    assert lease.acquire("claude")
    assert not lease.can_write("codex")
    t[0] = 30
    assert lease.touch("claude")
    t[0] = 89
    assert not lease.can_write("codex")
    t[0] = 91  # 61 s idle
    assert lease.can_write("codex")
    assert lease.status("codex")["held_by_you"]


# ---------------------------------------------------------------- probe

def test_capability_probe(env):
    _, ctx, _ = env
    caps = ctx.caps
    assert caps["song.undo_grouping"] is True
    assert caps["clip.get_notes_extended"] is True
    assert caps["track.create_midi_clip"] is True
    assert caps["song.groove_pool"] is False  # not in the fake → reported missing, never assumed
    assert ctx.probe["splice"] == {"mode": "none"}


# ---------------------------------------------------------------- handlers

def test_hello_and_overview(env):
    song, ctx, d = env
    hs = d.handle("claude", "hello", {"client_name": "claude-code"})
    assert hs["live_version"] == "12.3.0" and hs["protocol"] == 1
    ov = d.handle("claude", "song.overview", {"depth": 2})
    assert [t["name"] for t in ov["tracks"]] == ["Drums", "Bass", "Vox"]
    assert ov["returns"] == ["A-Reverb", "B-Delay"]


def test_every_write_is_one_undo_step(env):
    song, ctx, d = env
    r = d.handle("claude", "track.create", {"type": "midi", "name": "Bass"})
    assert r["created"]["name"] == "BL·Bass" and r["undo_grouped"]
    assert len(song.undo_stack) == 1  # create + rename + color grouped
    t = song.tracks[-1]
    assert t.color == ctx.ai_color
    d.handle("claude", "clip.create", {"track": "BL·Bass", "slot": 0, "length": 8})
    notes = [{"pitch": 36 + i, "start_time": i * 0.5, "duration": 0.25, "velocity": 100} for i in range(8)]
    w = d.handle("claude", "clip.notes.write", {"track": "BL·Bass", "slot": 0, "notes": notes})
    assert w["before"]["count"] == 0 and w["after"]["count"] == 8
    assert len(song.undo_stack) == 3
    m = d.handle("claude", "clip.notes.modify", {"track": "BL·Bass", "slot": 0,
                                                 "ops": [{"op": "transpose", "semitones": 12}]})
    assert m["after"]["pitch_range"] == [48, 55]
    assert len(song.undo_stack) == 4
    d.handle("claude", "song.undo", {"n": 1})
    assert len(song.undo_stack) == 3


def test_lease_blocks_second_writer_but_allows_reads(env):
    song, ctx, d = env
    d.handle("claude", "track.create", {"type": "midi", "name": "X"})
    with pytest.raises(RpcError) as e:
        d.handle("codex", "track.create", {"type": "midi", "name": "Y"})
    assert e.value.code == rpc.LEASE_REQUIRED
    assert d.handle("codex", "song.overview", {})["tempo"] == 120.0
    d.handle("claude", "lease.release", {})
    assert d.handle("codex", "track.create", {"type": "audio", "name": "Y"})["created"]["name"] == "BL·Y"


def test_mixer_volume_db_and_sends(env):
    song, ctx, d = env
    r = d.handle("c", "mixer.set", {"track": "Bass", "volume_db": -6.0, "pan": -0.25, "sends": {"A": -12.0}})
    vol = [c for c in r["changes"] if c["param"] == "volume"][0]
    assert vol["old"] == "0.0 dB" and vol["new"] in ("-6.0 dB", "-5.9 dB", "-6.1 dB")
    assert song.tracks[1].mixer_device.panning.value == -0.25


def test_device_param_display_and_bypass(env):
    song, ctx, d = env
    freq = FakeParam("1 Frequency A", 0.5, 0.0, 1.0, display=lambda v: "%.0f Hz" % (20 * (1000 ** v)))
    song.tracks[0].devices.append(FakeDevice("EQ Eight", [freq]))
    r = d.handle("c", "device.set_param", {"track": 0, "device": "EQ Eight", "param": "Frequency A",
                                           "display_value": "2.5 kHz"})
    assert abs(float(r["new"]["display"].split()[0]) - 2500) < 15
    b = d.handle("c", "device.bypass", {"track": 0, "device": "EQ Eight"})
    assert b["on"] is False and song.tracks[0].devices[0].parameters[0].value == 0.0


def test_unexposed_param_explains_configure(env):
    song, ctx, d = env
    song.tracks[0].devices.append(FakeDevice("Serum"))
    with pytest.raises(RpcError) as e:
        d.handle("c", "device.set_param", {"track": 0, "device": "Serum", "param": "Cutoff", "value": 0.4})
    assert "Configure" in e.value.message


def test_never_delete_user_material(env):
    song, ctx, d = env
    with pytest.raises(RpcError) as e:
        d.handle("c", "bl.delete", {"kind": "track", "track": "Drums"})
    assert e.value.code == rpc.FORBIDDEN
    d.handle("c", "track.create", {"type": "midi", "name": "Tmp"})
    assert d.handle("c", "bl.delete", {"kind": "track", "track": "BL·Tmp"})["deleted"] == "BL·Tmp"


def test_escape_hatch_guards(env):
    song, ctx, d = env
    assert d.handle("c", "lom.get", {"path": "song.tempo"})["value"] == 120.0
    d.handle("c", "lom.set", {"path": "song.tracks.0.mute", "value": True})
    assert song.tracks[0].mute is True
    for bad in ("song.delete_track", "song.tracks.0.__class__", "os.system", "song._mutate"):
        with pytest.raises(RpcError):
            d.handle("c", "lom.call", {"path": bad, "args": [0]})


def test_locator_envelope_arrangement(env):
    song, ctx, d = env
    d.handle("c", "locator.set", {"time": 64.0, "name": "Drop"})
    assert d.handle("c", "song.locators", {})["locators"] == [{"time": 64.0, "name": "Drop"}]
    d.handle("c", "clip.create", {"track": 0, "slot": 0, "length": 16, "name": "Loop"})
    d.handle("c", "arrangement.duplicate", {"track": 0, "slot": 0, "times": [0, 16, 32]})
    assert len(song.tracks[0].arrangement_clips) == 3
    r = d.handle("c", "clip.envelope.write", {"track": 0, "slot": 0, "param": "volume",
                                              "points": [[0, 0.2], [4, 1.0]]})
    assert r["param"] == "Track Volume"


def test_set_song_key(env):
    song, ctx, d = env
    d.handle("c", "song.set", {"tempo": 124, "root_note": 9, "scale_name": "Minor"})
    assert (song.tempo, song.root_note, song.scale_name) == (124.0, 9, "Minor")


def test_unknown_method(env):
    _, _, d = env
    with pytest.raises(RpcError) as e:
        d.handle("c", "nope", {})
    assert e.value.code == rpc.METHOD_NOT_FOUND


# ---------------------------------------------------------------- note ops

def test_scale_aware_transpose_and_swing():
    notes = [{"pitch": 60, "start_time": 0.0, "duration": 0.25, "velocity": 100},
             {"pitch": 64, "start_time": 0.25, "duration": 0.25, "velocity": 100}]
    up = notes_ops.apply_ops(notes, [{"op": "transpose", "steps": 1}], {"root": 0, "scale_name": "Major"})
    assert [n["pitch"] for n in up] == [62, 65]
    minor = notes_ops.apply_ops(notes, [{"op": "transpose", "semitones": 1, "scale_aware": True}],
                                {"root": 9, "scale_name": "Minor"})
    assert all(n["pitch"] % 12 in notes_ops.scale_pcs(9, "Minor") for n in minor)
    sw = notes_ops.apply_ops(notes, [{"op": "swing", "amount": 0.6, "grid": 0.25}])
    assert sw[0]["start_time"] == 0.0 and abs(sw[1]["start_time"] - 0.3) < 1e-9


def test_humanize_is_seeded():
    notes = [{"pitch": 60, "start_time": i * 0.25, "duration": 0.2, "velocity": 90} for i in range(16)]
    a = notes_ops.apply_ops(notes, [{"op": "humanize", "seed": 7}])
    b = notes_ops.apply_ops(notes, [{"op": "humanize", "seed": 7}])
    assert a == b and a != [notes_ops.normalize(n) for n in notes]


def test_rpc_result_is_json():
    out = rpc.result(1, {"a": (1, 2)})
    assert json.loads(out) == {"jsonrpc": "2.0", "id": 1, "result": {"a": [1, 2]}}
