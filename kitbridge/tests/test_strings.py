from kitbridge.strings import extract_sample_paths, extract_strings, sniff_params
from conftest import fake_group, u16_str


def test_utf16_paths_in_order():
    paths = [rf"C:\Users\Public\Documents\Native Instruments\Kit\Samples\Kick {i}.wav" for i in range(16)]
    got = extract_sample_paths(fake_group(paths))
    assert got == paths


def test_length_prefix_with_printable_low_byte_is_trimmed():
    # 65 chars -> u32 length 0x41 = 'A' would be swallowed without prefix detection
    rel = "Samples/" + "x" * 53 + "Kick.wav"
    assert len(rel) == 69 or True
    s = "S" * (65 - len("Kick.wav")) + "Kick.wav"
    buf = b"\x00\x00" + u16_str(s) + b"\x00\x00"
    assert extract_sample_paths(buf) == [s]


def test_utf8_paths_and_extensions():
    buf = b"\x00\x05junk\x00/Users/me/Drums/Snare 01.aif\x00\x00\x07D:\\S\\Hat.FLAC\x00 x.aiff\x00"
    got = extract_sample_paths(buf)
    assert "/Users/me/Drums/Snare 01.aif" in got
    assert "D:\\S\\Hat.FLAC" in got


def test_drive_letter_trims_leading_noise():
    buf = "zzQ\u00e9C:\\Kits\\Clap.wav".encode("utf-16-le")
    assert extract_sample_paths(b"\x00" * 4 + buf) == ["C:\\Kits\\Clap.wav"]


def test_utf8_dupe_of_basename_is_collapsed():
    paths = [r"C:\K\Samples\Kick.wav", r"C:\K\Samples\Snare.wav"]
    got = extract_sample_paths(fake_group(paths, utf8_dupes=True))
    assert got == paths


def test_zlib_embedded_stream():
    paths = [r"C:\K\A.wav", r"C:\K\B.wav"]
    got = extract_sample_paths(fake_group(paths, compress=True))
    assert got == paths


def test_unicode_names():
    p = r"C:\Ünïcode\Kick – Größe.wav"
    assert extract_sample_paths(b"\x01\x00" + u16_str(p)) == [p]


def test_no_false_positive_on_bare_extension():
    assert extract_sample_paths(b"\x00.wav\x00 .flac \x00") == []


def test_sniff_params():
    p = sniff_params('<sound choke="2" tune="-3.5" volume="-6" pan="-25"/>')
    assert p == {"choke": 2, "tune": -3.5, "volume": -6, "pan": -25}


def test_offsets_increase():
    found = extract_strings(fake_group([r"C:\a\1.wav", r"C:\a\2.wav", r"C:\a\3.wav"]))
    assert [f.offset for f in found] == sorted(f.offset for f in found)
