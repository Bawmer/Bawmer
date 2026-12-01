import hashlib
import os

import pytest

from bubleon.samples.library import SampleLibrary
from bubleon.security import Config, PathGuard, PermissionDenied, TransactionLog, load_or_create_token


def _hashes(root):
    return {p: hashlib.sha256(p.read_bytes()).hexdigest() for p in root.rglob("*.wav")}


def test_scan_classify_search_and_originals_untouched(tmp_path, sample_pack):
    before = _hashes(sample_pack)
    mtimes = {p: p.stat().st_mtime for p in before}
    lib = SampleLibrary(tmp_path / "lib.sqlite")
    r = lib.scan(sample_pack)
    assert r["files"] == 7 and r["added"] == 7 and r["failed"] == 0
    cats = {s["name"]: s["category"] for s in lib.search(limit=50)}
    assert cats["TP_Kick_Deep_01.wav"] == "kick"
    assert cats["TP_ClosedHat_01.wav"] == "closed_hat"
    assert cats["TP_Clap_01.wav"] == "clap"
    assert cats["TP_Drum_Loop_128.wav"] == "drum_loop"
    assert cats["mystery_001.wav"] == "kick"                   # classified from audio features alone
    loop = lib.search(category="drum_loop")[0]
    assert loop["bpm"] == pytest.approx(128, abs=1.5)
    assert lib.search(category="drum_loop", bpm=64)            # half-time match
    assert lib.search(query="punchy")[0]["name"] == "TP_Kick_Punchy_02.wav"
    # Rescan: nothing changed -> nothing re-analysed
    r2 = lib.scan(sample_pack)
    assert r2["unchanged"] == 7 and r2["added"] == 0
    assert _hashes(sample_pack) == before
    assert {p: p.stat().st_mtime for p in before} == mtimes


def test_pick_respects_descriptors_favourites_and_exclusions(tmp_path, sample_pack):
    lib = SampleLibrary(tmp_path / "lib.sqlite")
    lib.scan(sample_pack)
    deep = lib.pick("kick", genre="techno", descriptors=["deeper"])
    tight = lib.pick("kick", genre="techno", descriptors=["punchy", "tight"])
    assert deep["name"] == "TP_Kick_Deep_01.wav"
    assert tight["name"] in ("TP_Kick_Tight_03.wav", "TP_Kick_Punchy_02.wav")
    lib.set_flags(deep["id"], excluded=True)
    assert lib.pick("kick", descriptors=["deeper"])["id"] != deep["id"]
    similar = lib.similar(tight["id"])
    assert similar and all(s["category"] == "kick" for s in similar)


def test_path_guard_restricts_access(home, tmp_path):
    cfg = Config(home)
    guard = PathGuard(cfg)
    inside = cfg.workspace / "x" / "a.wav"
    assert guard.check(inside, write=True) == inside.resolve()
    outside = tmp_path / "elsewhere" / "secret.wav"
    with pytest.raises(PermissionDenied):
        guard.check(outside)
    with pytest.raises(PermissionDenied):
        guard.check(cfg.workspace / ".." / ".." / "etc" / "passwd")
    (tmp_path / "elsewhere").mkdir()
    guard.grant(tmp_path / "elsewhere", "samples")
    assert guard.check(outside) == outside.resolve()
    with pytest.raises(PermissionDenied):          # sample folders are read-only
        guard.check(outside, write=True)


def test_token_is_private_and_stable(home):
    home.mkdir(parents=True)
    t1 = load_or_create_token(home)
    assert len(t1) >= 32 and load_or_create_token(home) == t1
    if os.name != "nt":
        assert oct((home / "api_token").stat().st_mode & 0o777) == "0o600"


def test_transaction_log_detects_unfinished(home):
    home.mkdir(parents=True)
    log = TransactionLog(home)
    log.write(op_id="a", op="x", phase="start")
    log.write(op_id="a", op="x", phase="done")
    log.write(op_id="b", op="y", phase="start")
    assert [e["op_id"] for e in log.unfinished()] == ["b"]
