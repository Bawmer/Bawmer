"""Bridge / adapter logic against the FakeCubase test double (see fakes.py)."""
import time

import pytest
from fakes import FakeCubase, fader_db

from bubleon.host import protocol
from bubleon.host.bridge import MidiRemoteBridge
from bubleon.host.cubase import CubaseAdapter


def _adapter(**kw):
    fake = FakeCubase(["Drums", "Bass", "Sub Bass", "Lead", "Atmosphere"], **kw)
    bridge = MidiRemoteBridge(fake)
    bridge.start()
    deadline = time.time() + 2
    while not bridge.online and time.time() < deadline:
        time.sleep(0.02)
    return CubaseAdapter(bridge, None), fake, bridge


def test_protocol_roundtrip_is_7bit():
    frame = protocol.encode({"id": 1, "op": "set", "t": "c.1.vol", "v": 0.5, "s": "Bäss"})
    assert frame[:5] == bytes([0xF0, 0x7D, 0x42, 0x4C, 0x01]) and frame[-1] == 0xF7
    assert all(b < 0x80 for b in frame[1:-1])
    assert protocol.decode(frame)["s"] == "Bäss"
    assert protocol.decode(bytes([0xF0, 0x43, 0x10, 0xF7])) is None     # someone else's SysEx
    with pytest.raises(protocol.ProtocolError):
        protocol.decode(bytes([0xF0, 0x7D, 0x42, 0x4C, 0x01]) + b"{bad" + bytes([0xF7]))


@pytest.mark.parametrize("text,value", [("-2.04", -2.04), ("+6.00", 6.0), ("-oo", float("-inf")), ("x", None)])
def test_parse_db(text, value):
    assert protocol.parse_db(text) == value


@pytest.mark.parametrize("text,value", [("C", 0), ("L25", -25), ("R100", 100), ("<C>", 0)])
def test_parse_pan(text, value):
    assert protocol.parse_pan(text) == value


def test_mixer_state_comes_from_host_feedback():
    ad, fake, bridge = _adapter()
    try:
        r = ad.get_mixer_state()
        assert r.status == "verified"
        names = [c["name"] for c in r.confirmed["channels"]]
        assert names == ["Drums", "Bass", "Sub Bass", "Lead", "Atmosphere"]
        assert r.confirmed["channels"][0]["volume_db"] == pytest.approx(fader_db(0.7), abs=0.01)
    finally:
        bridge.stop()


@pytest.mark.parametrize("target", [-2.0, -12.5, 3.0, -30.0])
def test_closed_loop_volume_is_verified_against_display(target):
    ad, fake, bridge = _adapter()
    try:
        r = ad.set_track_volume("bass", db=target)
        assert r.status == "verified", r
        assert r.confirmed["db"] == pytest.approx(target, abs=0.1)
        assert fader_db(fake.values["c.1.vol"]) == pytest.approx(target, abs=0.1)   # the host really moved
        assert "volume" in bridge.mirror.verified_targets
    finally:
        bridge.stop()


def test_relative_volume_change():
    ad, fake, bridge = _adapter()
    try:
        start = fader_db(fake.values["c.0.vol"])
        r = ad.set_track_volume("drums", delta_db=-2)
        assert r.status == "verified"
        assert fader_db(fake.values["c.0.vol"]) == pytest.approx(start - 2, abs=0.1)
    finally:
        bridge.stop()


def test_mismatch_is_reported_never_hidden():
    ad, fake, bridge = _adapter(clamp_max_db=0.0)
    try:
        r = ad.set_track_volume("lead", db=4.0)
        assert r.status == "mismatch"
        assert r.requested["db"] == 4.0 and r.confirmed["db"] < 4.0
    finally:
        bridge.stop()


def test_no_feedback_is_unverified():
    ad, fake, bridge = _adapter(silent=True)
    try:
        r = ad.set_track_pan("lead", -25)
        assert r.status == "unverified"
    finally:
        bridge.stop()


def test_pan_mute_solo_transport():
    ad, fake, bridge = _adapter()
    try:
        assert ad.set_track_pan("Sub", -25).status == "verified"
        assert fake.values["c.2.pan"] == pytest.approx(0.375, abs=0.01)
        m = ad.set_switch("mute_track", "mute", "atmosphere", True)
        assert m.status == "verified" and fake.values["c.4.mute"] == 1.0
        assert ad.transport_play().status == "verified" and fake.values["t.play"] == 1.0
        assert ad.transport_stop().status == "verified" and fake.values["t.play"] == 0.0
    finally:
        bridge.stop()


def test_unknown_channel_lists_real_names():
    ad, fake, bridge = _adapter()
    try:
        r = ad.set_track_volume("Vocals", db=-3)
        assert r.status == "error" and "Bass" in r.evidence["channels_reported_by_cubase"]
    finally:
        bridge.stop()


def test_seek_to_marker_verifies_position():
    ad, fake, bridge = _adapter()
    fake.marker_bars = [1, 33, 49, 65]
    try:
        r = ad.seek_to_marker(3, expected_bar=65)
        assert r.status == "verified" and r.confirmed["bar"] == 65
        r = ad.seek_to_marker(2, expected_bar=65)
        assert r.status == "mismatch"
    finally:
        bridge.stop()


def test_offline_adapter_never_simulates():
    ad = CubaseAdapter(None, None)
    for r in (ad.set_track_volume("kick", db=-2), ad.transport_play(), ad.get_mixer_state(),
              ad.set_switch("mute_track", "mute", "x", True)):
        assert r.status == "not_connected" and not r.ok
