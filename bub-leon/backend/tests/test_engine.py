import pytest

from bubleon.engine import arrangement, genres, midi_gen, midifile, prompt_parser, theory


# ----------------------------------------------------------------------------- theory
@pytest.mark.parametrize("text,tonic,mode", [
    ("F minor", 5, "minor"), ("F#m", 6, "minor"), ("Bb major", 10, "major"), ("D dorian", 2, "dorian"),
    ("c# harmonic minor", 1, "harmonic_minor"), ("A", 9, "major"), ("eb min", 3, "minor"),
])
def test_parse_key(text, tonic, mode):
    k = theory.parse_key(text)
    assert (k.tonic, k.mode) == (tonic, mode)


def test_key_signatures():
    assert theory.parse_key("F minor").key_signature() == (-4, 1)
    assert theory.parse_key("A minor").key_signature() == (0, 1)
    assert theory.parse_key("D major").key_signature() == (2, 0)


def test_progression_and_chords_are_diatonic():
    key = theory.parse_key("F minor")
    for ch in theory.parse_progression("i-VI-III-VII i7 iv9 Vsus4"):
        assert all(pc in key.pitch_classes for pc in ch.pitch_classes(key))
    ch = theory.parse_progression("i")[0]
    assert ch.pitch_classes(key) == [5, 8, 0]          # F Ab C


def test_voice_leading_minimises_motion():
    key = theory.parse_key("C major")
    prog = theory.parse_progression("I-vi-IV-V")
    prev = None
    total = 0
    for ch in prog:
        v = theory.voice_chord(key, ch, 55, 76, prev)
        assert 55 <= min(v) and max(v) <= 76
        if prev:
            total += sum(abs(a - b) for a, b in zip(sorted(v), sorted(prev)))
        prev = v
    assert total <= 12      # smooth: well under one octave of total movement over 3 changes


# ----------------------------------------------------------------------------- midifile
def test_midifile_roundtrip():
    song = midifile.Song(128.0, (4, 4), (-4, 1),
                         [midifile.Track("Bass", 1, [midifile.Note(41, 0.5, 0.25, 100), midifile.Note(44, 1.0, 1.5, 90)],
                                         [midifile.CC(74, 0.0, 30), midifile.CC(74, 4.0, 120)],
                                         [midifile.PitchBend(1.0, 4096)])],
                         [midifile.Marker(0, "Intro"), midifile.Marker(64, "Drop 1")])
    data = midifile.write_song(song)
    assert data[:4] == b"MThd"
    back = midifile.read_song(data)
    assert back.bpm == pytest.approx(128.0, abs=0.01)
    assert back.key_signature == (-4, 1)
    assert [m.text for m in back.markers] == ["Intro", "Drop 1"]
    t = back.tracks[0]
    assert t.name == "Bass" and t.channel == 1
    assert [(n.pitch, n.start, n.length, n.velocity) for n in t.notes] == [(41, 0.5, 0.25, 100), (44, 1.0, 1.5, 90)]
    assert [(c.controller, c.time, c.value) for c in t.ccs] == [(74, 0.0, 30), (74, 4.0, 120)]
    assert t.bends[0].value == 4096


# ----------------------------------------------------------------------------- arrangement
@pytest.mark.parametrize("genre", sorted(genres.PROFILES))
def test_arrangement_fits_requested_length(genre):
    p = genres.PROFILES[genre]
    target = arrangement.bars_for_duration(p.default_minutes, p.default_bpm)
    arr = arrangement.build_arrangement(p, target, list(p.roles), seed=3)
    assert arr.total_bars == target
    pos = 0
    for s in arr.sections:                 # contiguous, no gaps / overlaps
        assert s.start_bar == pos and s.bars > 0
        pos = s.end_bar


def test_drop_occurrences_and_tension_gap():
    p = genres.PROFILES["melodic techno"]
    arr = arrangement.build_arrangement(p, 192, list(p.roles), seed=1)
    d1, d2 = arr.find("drop", 1), arr.find("drop", 2)
    assert d1 and d2 and d2.start_bar > d1.start_bar
    b = arr.find("build", 1)
    assert arr.level("drums", b.end_bar - 1) == 0.0       # drums drop out right before the drop
    assert arr.level("drums", d1.start_bar) > 0.9
    # The intro brings elements in progressively (not a static loop).
    intro = arr.sections[0]
    first = sum(arr.level(r, intro.start_bar) > 0 for r in arr.roles)
    last = sum(arr.level(r, intro.end_bar - 1) > 0 for r in arr.roles)
    assert last > first


def test_extend_section_shifts_following():
    p = genres.PROFILES["trance"]
    arr = arrangement.build_arrangement(p, 224, list(p.roles), seed=1)
    i = [k for k, s in enumerate(arr.sections) if s.kind == "climax"][0]
    total = arr.total_bars
    arrangement.extend_section(arr, i, 16, seed=1)
    assert arr.total_bars == total + 16
    assert arr.sections[i + 1].start_bar == arr.sections[i].end_bar


# ----------------------------------------------------------------------------- generation
def _ctx(seed=11, genre="melodic techno", key="F minor", bpm=128, params=None):
    p = genres.PROFILES[genre]
    arr = arrangement.build_arrangement(p, arrangement.bars_for_duration(4, bpm), list(p.roles) + ["counter"], seed)
    return midi_gen.GenContext(theory.parse_key(key), bpm, arr, theory.parse_progression(p.progressions[0]), seed,
                               chord_bars=2, swing=p.swing, drum_style=p.drum_style, bass_style=p.bass_style,
                               lead_density=p.lead_density, params=params or {})


def _sig(tracks):
    return {r: [(n.pitch, n.start, n.length, n.velocity) for n in t.notes] for r, t in tracks.items()}


def test_generation_is_deterministic_and_seed_sensitive():
    a = _sig(midi_gen.generate_tracks(_ctx(11)))
    b = _sig(midi_gen.generate_tracks(_ctx(11)))
    c = _sig(midi_gen.generate_tracks(_ctx(12)))
    assert a == b
    assert a["lead"] != c["lead"]


def test_melodic_parts_stay_in_key_and_range():
    ctx = _ctx()
    tracks = midi_gen.generate_tracks(ctx)
    for role, t in tracks.items():
        if role in ("drums", "percussion", "fx"):
            continue
        assert t.notes, role
        lo, hi = midi_gen.ROLE_RANGES[role]
        for n in t.notes:
            assert ctx.key.contains(n.pitch), (role, n.pitch)
            assert lo - 12 <= n.pitch <= hi + 12, (role, n.pitch)
            assert n.length > 0


def test_no_overlapping_same_pitch_notes():
    for t in midi_gen.generate_tracks(_ctx()).values():
        by_pitch = {}
        for n in sorted(t.notes, key=lambda n: n.start):
            prev = by_pitch.get(n.pitch)
            if prev:
                assert prev.end() <= n.start + 1e-6, (t.name, n.pitch, prev.start, n.start)
            by_pitch[n.pitch] = n


def test_bass_avoids_kick_and_sub_sits_between_kicks():
    ctx = _ctx(params={"bass": {"humanize": 0}, "drums": {"humanize": 0}})
    tracks = midi_gen.generate_tracks(ctx)
    kicks = {round(n.start, 3) for n in tracks["drums"].notes if n.pitch == midi_gen.KICK}
    bass_on = {round(n.start, 3) for n in tracks["bass"].notes}
    assert not (kicks & bass_on), "rolling bass must not double the kick"
    for n in tracks["sub"].notes:
        assert round(n.start % 1, 3) == 0.5        # off-beat sub, ducking the kick in MIDI
        assert n.length < 0.5


def test_build_has_accelerating_snare_roll():
    ctx = _ctx(params={"drums": {"humanize": 0}})
    drums = midi_gen.gen_drums(ctx)[0]
    b = ctx.arrangement.find("build", 1)
    bpb = ctx.beats_per_bar
    first = [n for n in drums.notes if n.pitch == midi_gen.SNARE and b.start_bar * bpb <= n.start < (b.start_bar + 1) * bpb]
    last = [n for n in drums.notes if n.pitch == midi_gen.SNARE and (b.end_bar - 2) * bpb <= n.start < (b.end_bar - 1) * bpb]
    assert len(last) > 2 * len(first)
    assert max(n.velocity for n in last) > max(n.velocity for n in first)


def test_aggressiveness_changes_bass_character():
    soft = midi_gen.gen_bass(_ctx(params={"bass": {"aggressiveness": 0.1, "humanize": 0}}))[0]
    hard = midi_gen.gen_bass(_ctx(params={"bass": {"aggressiveness": 0.95, "humanize": 0}}))[0]
    avg = lambda t, f: sum(f(n) for n in t.notes) / len(t.notes)  # noqa: E731
    assert avg(hard, lambda n: n.velocity) > avg(soft, lambda n: n.velocity) + 15
    assert avg(hard, lambda n: n.length) < avg(soft, lambda n: n.length)


@pytest.mark.parametrize("genre", sorted(genres.PROFILES))
def test_every_genre_generates(genre):
    p = genres.PROFILES[genre]
    key = theory.parse_key(p.default_key)
    arr = arrangement.build_arrangement(p, arrangement.bars_for_duration(2, p.default_bpm), list(p.roles), 5)
    ctx = midi_gen.GenContext(key, p.default_bpm, arr, theory.parse_progression(p.progressions[0]), 5,
                              drum_style=p.drum_style, bass_style=p.bass_style, swing=p.swing)
    tracks = midi_gen.generate_tracks(ctx)
    assert set(tracks) == set(r for r in midi_gen.ROLE_ORDER if r in p.roles)
    assert sum(len(t.notes) for t in tracks.values()) > 100


def test_unknown_genre_is_not_refused():
    p = genres.generic_profile("neo-soul gqom fusion", 112)
    assert p.name == "neo-soul gqom fusion" and p.default_bpm == 112


# ----------------------------------------------------------------------------- parser
def test_parse_production_requests():
    r = prompt_parser.parse_production_request("Create a dark melodic techno track at 128 BPM in F minor.")
    assert (r.genre, r.bpm, r.key) == ("melodic techno", 128, "F minor") and "dark" in r.moods
    r = prompt_parser.parse_production_request("Build an Afro House arrangement using my personal sample library.")
    assert r.genre == "afro house" and r.use_sample_library
    r = prompt_parser.parse_production_request("Create a cinematic trance track at 138 BPM.")
    assert r.genre == "cinematic trance" and r.bpm == 138
    r = prompt_parser.parse_production_request("Produce a festival-ready progressive house track with emotional chords")
    assert r.genre == "progressive house" and "emotional" in r.moods


@pytest.mark.parametrize("text,tool,args", [
    ("Make the bassline more aggressive.", "regenerate_part", {"role": "bass", "adjust": {"aggressiveness": 0.3}}),
    ("Extend the second drop by 16 bars.", "edit_arrangement",
     {"action": "extend", "section": "drop", "occurrence": 2, "bars": 16}),
    ("Lower the kick by 2 dB.", "set_track_volume", {"track": "kick", "delta_db": -2.0}),
    ("Pan the percussion 25 percent left.", "set_track_pan", {"track": "percussion", "pan": -25}),
    ("Mute all atmospheric tracks.", "mute_track", {"tracks": ["atmospheric"], "state": True}),
    ("Solo the bass and kick.", "solo_track", {"tracks": ["bass", "kick"], "state": True}),
    ("Play the second drop.", "transport_play", {"section": "drop", "occurrence": 2}),
    ("Loop bars 33 to 49.", "set_locators", {"start_bar": 33, "end_bar": 50, "cycle": True}),
    ("Jump to the breakdown.", "transport_seek", {"section": "breakdown", "occurrence": 1}),
    ("Stop playback.", "transport_stop", {}),
    ("Play the song from the beginning.", "transport_play", {"from_bar": 1}),
    ("Replace the kick with a deeper, punchier sample.", "replace_sample",
     {"category": "kick", "descriptors": ["deeper,", "punchier"]}),
])
def test_parse_commands(text, tool, args):
    cmd = prompt_parser.parse_command(text)
    assert cmd is not None, text
    assert cmd.tool == tool
    assert cmd.args == args


def test_unknown_command_is_reported_not_guessed():
    assert prompt_parser.parse_command("make it sound like summer") is None
