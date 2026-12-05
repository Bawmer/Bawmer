from pathlib import Path

from kitbridge.model import pad_to_note, note_name
from kitbridge.parser import (discover, keyword_category, parse_maschine_file,
                              parse_sample_folder, apply_pad_order)
from kitbridge.resolver import Resolver
from conftest import fake_group, make_wav

import pytest


def test_pad_to_note_mapping():
    assert [pad_to_note(i) for i in range(16)] == list(range(36, 52))
    assert note_name(36) == "C1" and note_name(51) == "D#2"
    with pytest.raises(ValueError):
        pad_to_note(16)


def test_parse_group_resolves_absolute_relative_and_library(tmp_path):
    kitdir = tmp_path / "Groups"
    a = make_wav(tmp_path / "abs" / "Kick.wav")
    make_wav(kitdir / "Samples" / "Snare.wav")
    lib = tmp_path / "NI"
    make_wav(lib / "Maschine Library" / "Samples" / "Drums" / "Hat.wav")
    paths = [str(a), r"Samples\Snare.wav", r"X:\Gone\Library\Samples\Drums\Hat.wav", r"X:\nowhere\Missing.wav"]
    grp = kitdir / "MyKit.mxgrp"
    grp.write_bytes(fake_group(paths))
    kit = parse_maschine_file(grp, Resolver([lib]))
    assert kit.name == "MyKit" and kit.source_type == "mxgrp"
    assert [p.name for p in kit.pads] == ["Kick", "Snare", "Hat", "Missing"]
    assert [p.index for p in kit.pads] == [0, 1, 2, 3]
    assert kit.pads[0].resolved == a
    assert kit.pads[1].resolved == kitdir / "Samples" / "Snare.wav"
    assert kit.pads[2].resolved == lib / "Maschine Library" / "Samples" / "Drums" / "Hat.wav"
    assert kit.pads[3].missing
    assert "Missing" in kit.missing_report()


def test_params_are_picked_up(tmp_path):
    grp = tmp_path / "P.mxgrp"
    grp.write_bytes(fake_group([r"C:\a\Hat C.wav", r"C:\a\Hat O.wav"],
                               params={0: 'choke="1" tune="2"', 1: 'choke="1" pan="50"'}))
    kit = parse_maschine_file(grp, Resolver([]))
    assert kit.pads[0].choke == 1 and kit.pads[0].tune == 2
    assert kit.pads[1].choke == 1 and kit.pads[1].pan == 0.5


def test_more_than_16_is_truncated_with_warning(tmp_path):
    grp = tmp_path / "Big.mgrp"
    grp.write_bytes(fake_group([rf"C:\a\s{i}.wav" for i in range(20)]))
    kit = parse_maschine_file(grp, Resolver([]))
    assert len(kit.pads) == 16 and kit.warnings


def test_garbage_file_does_not_crash(tmp_path):
    grp = tmp_path / "Bad.mxgrp"
    grp.write_bytes(bytes(range(256)) * 50)
    kit = parse_maschine_file(grp, Resolver([]))
    assert kit.pads == [] and kit.warnings


def test_keyword_categories():
    assert keyword_category("BD Deep 01") == 0
    assert keyword_category("Snare Tight") == 1
    assert keyword_category("Clap Big") == 2
    assert keyword_category("HH Closed") == 3
    assert keyword_category("Hat Open 2") == 4
    assert keyword_category("Perc Wood") == 6
    assert keyword_category("zzz") == 9


def test_sample_folder_keyword_sort_and_split(tmp_path):
    for n in ["Snare 1", "Kick 2", "Kick 10", "Open Hat", "Closed Hat", "Clap", "Perc"]:
        make_wav(tmp_path / "Kit" / f"{n}.wav")
    [kit] = parse_sample_folder(tmp_path / "Kit", sort="keyword")
    assert [p.name for p in kit.pads] == ["Kick 2", "Kick 10", "Snare 1", "Clap", "Closed Hat", "Open Hat", "Perc"]
    [kit] = parse_sample_folder(tmp_path / "Kit", sort="name")
    assert kit.pads[0].name == "Clap"
    apply_pad_order(kit, "alphabetical")
    for i in range(20):
        make_wav(tmp_path / "Many" / f"s{i}.wav")
    kits = parse_sample_folder(tmp_path / "Many")
    assert [len(k.pads) for k in kits] == [16, 4] and kits[1].name == "Many 2"


def test_discover(tmp_path):
    (tmp_path / "lib" / "Kit A").mkdir(parents=True)
    (tmp_path / "lib" / "Kit A" / "A.mxgrp").write_bytes(b"x")
    make_wav(tmp_path / "lib" / "Kit A" / "Samples" / "k.wav")
    (tmp_path / "lib" / "deep" / "B.mxsnd").parent.mkdir(parents=True)
    (tmp_path / "lib" / "deep" / "B.mxsnd").write_bytes(b"x")
    jobs = discover([tmp_path / "lib"])
    assert [(k, p.name) for k, p in jobs] == [("maschine", "B.mxsnd"), ("maschine", "A.mxgrp")]  # path order: deep < kit a
    make_wav(tmp_path / "plain" / "one" / "a.wav")
    make_wav(tmp_path / "plain" / "two" / "b.wav")
    jobs = discover([tmp_path / "plain"])
    assert [p.name for _k, p in jobs] == ["one", "two"]
