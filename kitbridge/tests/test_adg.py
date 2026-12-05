import gzip
from pathlib import Path

import pytest
from lxml import etree

from kitbridge.adg import (Template, TemplateError, ValidationError, build_adg_xml, gzip_bytes,
                           read_adg, regenerate_ids, validate_adg_xml, write_adg, plan_targets)
from kitbridge.model import Kit, Pad
from conftest import FIXTURE_XML, make_wav


def make_kit(tmp_path, n=16, missing=()):
    kit = Kit("Test Kit", tmp_path / "Test.mxgrp", "mxgrp")
    for i in range(n):
        f = make_wav(tmp_path / "src" / f"S{i:02d}.wav", frames=1000 + i)
        kit.pads.append(Pad(i, f"Sound {i}", str(f), None if i in missing else f))
    return kit


def branches(root):
    return root.findall(".//DrumGroupDevice/Branches/DrumBranch")


def test_template_loads_and_detects_inverted_notes(template_path):
    t = Template.load(template_path)
    assert t.inverted_notes is True
    plain = FIXTURE_XML.read_bytes().replace(b'ReceivingNote Value="92"', b'ReceivingNote Value="36"')
    assert Template.from_xml(plain).inverted_notes is False


def test_template_errors():
    with pytest.raises(TemplateError):
        Template.from_xml(b"<NotAbleton/>")
    with pytest.raises(TemplateError):
        Template.from_xml(b"<Ableton><GroupDevicePreset/></Ableton>")
    no_sample = FIXTURE_XML.read_bytes().replace(b"<FileRef>", b"<FileRefX>").replace(b"</FileRef>", b"</FileRefX>")
    with pytest.raises(TemplateError, match="no sample"):
        Template.from_xml(no_sample)


def test_16_pads_notes_names_paths(tmp_path, template_path):
    kit = make_kit(tmp_path)
    out = write_adg(kit, Template.load(template_path), tmp_path / "out" / "Test Kit.adg")
    root = read_adg(out)
    bs = branches(root)
    assert len(bs) == 16
    for i, b in enumerate(bs):
        assert int(b.find("BranchInfo/ReceivingNote").get("Value")) == 128 - (36 + i)
        assert b.find("Name/UserName").get("Value") == f"Sound {i}"
        fr = b.find(".//FileRef")
        assert fr.find("Path").get("Value").endswith(f"S{i:02d}.wav")
        assert fr.find("RelativePath").get("Value") == f"../src/S{i:02d}.wav"
        assert fr.find("RelativePathType").get("Value") == "3"
        assert int(fr.find("OriginalFileSize").get("Value")) == (tmp_path / "src" / f"S{i:02d}.wav").stat().st_size
        part = b.find(".//MultiSamplePart")
        assert part.find("SampleEnd").get("Value") == str(1000 + i)
        assert b.find(".//SampleRef/DefaultDuration").get("Value") == str(1000 + i)


def test_unique_ids_and_pointee_refs(tmp_path, template_path):
    kit = make_kit(tmp_path)
    root = read_adg(write_adg(kit, Template.load(template_path), tmp_path / "k.adg"))
    ids = [e.get("Id") for e in root.iter() if e.get("Id") is not None]
    assert len(ids) == len(set(ids))
    # each branch's MacroLink must point at that branch's own TransposeKey target
    for b in branches(root):
        ref = b.find(".//MacroLink/PointeeId").get("Value")
        assert b.find(".//TransposeKey/AutomationTarget").get("Id") == ref


def test_regenerate_ids_unit():
    root = etree.fromstring(b'<A Id="0"><B><DrumBranch Id="0"><X Id="5"/><PointeeId Value="5"/></DrumBranch>'
                            b'<DrumBranch Id="0"><X Id="5"/><PointeeId Value="5"/></DrumBranch></B><NextPointeeId Value="1"/></A>')
    nxt = regenerate_ids(root)
    ids = [e.get("Id") for e in root.iter() if e.get("Id") is not None]
    assert len(set(ids)) == len(ids) == 5 and nxt == 5
    for b in root.iter("DrumBranch"):
        assert b.find("PointeeId").get("Value") == b.find("X").get("Id")
    assert root.find("NextPointeeId").get("Value") == "5"


def test_choke_tune_volume_pan(tmp_path, template_path):
    kit = make_kit(tmp_path, n=2)
    kit.pads[0].choke, kit.pads[0].tune = 1, -2.25
    kit.pads[1].volume_db, kit.pads[1].pan = -6.0, 0.5
    root = read_adg(write_adg(kit, Template.load(template_path), tmp_path / "k.adg"))
    b0, b1 = branches(root)
    assert b0.find("BranchInfo/ChokeGroup").get("Value") == "1"
    assert b0.find(".//TransposeKey/Manual").get("Value") == "-2"
    assert float(b0.find(".//TransposeFine/Manual").get("Value")) == -25
    assert b1.find("BranchInfo/ChokeGroup").get("Value") == "0"
    assert float(b1.find("MixerDevice/Volume/Manual").get("Value")) == pytest.approx(0.501187, rel=1e-4)
    assert float(b1.find("MixerDevice/Pan/Manual").get("Value")) == 0.5
    assert b0.find("MixerDevice/Volume/Manual").get("Value") == "1"  # default untouched


def test_partial_kit_keeps_pad_positions(tmp_path, template_path):
    kit = make_kit(tmp_path, n=3)
    kit.pads[2].index = 9  # pad A10
    root = read_adg(write_adg(kit, Template.load(template_path), tmp_path / "k.adg"))
    notes = [128 - int(b.find("BranchInfo/ReceivingNote").get("Value")) for b in branches(root)]
    assert notes == [36, 37, 45]


def test_missing_sample_still_written(tmp_path, template_path):
    kit = make_kit(tmp_path, n=2, missing=(1,))
    kit.pads[1].raw_path = r"X:\gone\Snare.wav"
    root = read_adg(write_adg(kit, Template.load(template_path), tmp_path / "k.adg"))
    assert branches(root)[1].find(".//FileRef/Path").get("Value") == "X:/gone/Snare.wav"


def test_collect_samples_relative_and_portable(tmp_path, template_path):
    kit = make_kit(tmp_path, n=3)
    # two different files with the same name must not overwrite each other
    other = make_wav(tmp_path / "other" / "S00.wav", frames=77)
    kit.pads[2].resolved = other
    out = write_adg(kit, Template.load(template_path), tmp_path / "out" / "Test Kit.adg",
                    collect=True, kit_folder="Test Kit")
    sdir = tmp_path / "out" / "Test Kit" / "Samples"
    assert sorted(p.name for p in sdir.iterdir()) == ["S00 (2).wav", "S00.wav", "S01.wav"]
    rels = [b.find(".//FileRef/RelativePath").get("Value") for b in branches(read_adg(out))]
    assert rels == ["Test Kit/Samples/S00.wav", "Test Kit/Samples/S01.wav", "Test Kit/Samples/S00 (2).wav"]
    # second run is idempotent
    write_adg(kit, Template.load(template_path), out, collect=True, kit_folder="Test Kit")
    assert len(list(sdir.iterdir())) == 3


def test_gzip_round_trip(tmp_path, template_path):
    kit = make_kit(tmp_path, n=4)
    t = Template.load(template_path)
    targets = plan_targets(kit, tmp_path / "x.adg", False, "x")
    xml = build_adg_xml(kit, t, targets)
    gz = gzip_bytes(xml)
    assert gz[:2] == b"\x1f\x8b"
    assert gzip.decompress(gz) == xml
    out = write_adg(kit, t, tmp_path / "x.adg")
    assert gzip.decompress(out.read_bytes()) == xml
    assert etree.tostring(read_adg(out)) == etree.tostring(etree.fromstring(xml))


def test_validation_catches_problems(tmp_path, template_path):
    kit = make_kit(tmp_path, n=2)
    t = Template.load(template_path)
    xml = build_adg_xml(kit, t, plan_targets(kit, tmp_path / "x.adg", False, "x"))
    validate_adg_xml(xml, kit.pads, True)
    with pytest.raises(ValidationError, match="duplicate"):
        validate_adg_xml(xml.replace(b'Id="1"', b'Id="0"', 1), kit.pads, True)
    with pytest.raises(ValidationError, match="expected"):
        validate_adg_xml(xml, kit.pads[:1], True)
    with pytest.raises(ValidationError, match="parse"):
        validate_adg_xml(xml[:-20], kit.pads, True)


def test_template_not_modified_between_kits(tmp_path, template_path):
    t = Template.load(template_path)
    before = etree.tostring(t.tree)
    write_adg(make_kit(tmp_path, n=5), t, tmp_path / "a.adg")
    assert etree.tostring(t.tree) == before
