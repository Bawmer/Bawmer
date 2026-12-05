import datetime as dt
from pathlib import Path

from kitbridge.adg import read_adg
from kitbridge.batch import BatchRunner, format_name, safe_filename
from kitbridge.model import Kit, KitStatus
from kitbridge.settings import Settings
from conftest import fake_group, make_wav


def settings(tmp_path, template_path, **kw):
    s = Settings(output_dir=str(tmp_path / "out"), ni_library_paths=[], template_path=str(template_path))
    for k, v in kw.items():
        setattr(s, k, v)
    return s


def test_naming():
    k = Kit("My:Kit", Path("/x/Lib/My.mxgrp"), "mxgrp")
    now = dt.datetime(2026, 12, 5, 10, 30, 0)
    assert format_name("{kit}_{date}", k, now=now) == "My_Kit_2026-12-05"
    assert format_name("{source} - {kit} {n}", k, 7, now) == "Lib - My_Kit 007"
    assert format_name("{bogus}", k, now=now) == "My_Kit"
    assert safe_filename("CON") == "_CON" and safe_filename(" . ") == "Kit"


def test_batch_mixed_inputs(tmp_path, template_path):
    lib = tmp_path / "in"
    make_wav(lib / "GroupA" / "Samples" / "Kick.wav")
    make_wav(lib / "GroupA" / "Samples" / "Snare.wav")
    (lib / "GroupA" / "A.mxgrp").write_bytes(fake_group([r"Samples\Kick.wav", r"Samples\Snare.wav"]))
    (lib / "GroupB").mkdir()
    (lib / "GroupB" / "B.mgrp").write_bytes(fake_group([r"Samples\Kick.wav", r"Z:\x\Lost.wav"]))
    (lib / "Broken.mxgrp").write_bytes(b"\x00" * 100)
    logs = []
    r = BatchRunner(settings(tmp_path, template_path, collect_samples=True), logs.append)
    kits = r.load([lib])
    r.export_all(kits)
    by = {k.name: k for k in kits}
    assert by["A"].status == KitStatus.OK
    assert by["B"].status == KitStatus.MISSING          # its Samples folder does not exist
    assert by["Broken"].status == KitStatus.FAILED
    out = tmp_path / "out"
    assert (out / "A.adg").is_file() and (out / "A" / "Samples" / "Kick.wav").is_file()
    assert (out / "B_missing.txt").read_text().count("NOT FOUND") == 2
    assert any("Done: 1 OK, 1 with missing samples, 1 failed." in l for l in logs)
    assert len(read_adg(out / "A.adg").findall(".//DrumBranch")) == 2


def test_plain_folder_batch_and_name_collision(tmp_path, template_path):
    for d in ("x/Drums", "y/Drums"):
        make_wav(tmp_path / d / "Kick.wav")
    r = BatchRunner(settings(tmp_path, template_path, collect_samples=False))
    kits = r.export_all(r.load([tmp_path / "x", tmp_path / "y"]))
    assert sorted(k.output.name for k in kits) == ["Drums (2).adg", "Drums.adg"]


def test_missing_template_fails_kits_not_crash(tmp_path, monkeypatch):
    import kitbridge.adg as adg
    import kitbridge.batch as batch
    make_wav(tmp_path / "k" / "Kick.wav")

    def no_template(_configured):
        raise adg.TemplateError("template_drumrack.adg not found")

    monkeypatch.setattr(batch, "find_template", no_template)
    r = BatchRunner(Settings(output_dir=str(tmp_path / "out"), ni_library_paths=[]))
    kits = r.export_all(r.load([tmp_path / "k"]))
    assert kits[0].status == KitStatus.FAILED and "template" in kits[0].error
