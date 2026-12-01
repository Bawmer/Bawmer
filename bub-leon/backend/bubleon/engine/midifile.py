"""Standard MIDI File (SMF) writer and reader — type 1, dependency-free.

Cubase imports SMF type 1 files with one MIDI/instrument track per SMF track, keeping track names,
tempo, time signature and (with the import option enabled) marker events.
"""
from __future__ import annotations

import struct
from dataclasses import dataclass, field

PPQ = 480


@dataclass
class Note:
    pitch: int
    start: float          # beats (quarter notes) from project start
    length: float         # beats
    velocity: int = 100

    def end(self) -> float:
        return self.start + self.length


@dataclass
class CC:
    controller: int
    time: float           # beats
    value: int


@dataclass
class PitchBend:
    time: float
    value: int            # -8192..8191


@dataclass
class Track:
    name: str
    channel: int = 0      # 0..15 (9 = GM drums)
    notes: list[Note] = field(default_factory=list)
    ccs: list[CC] = field(default_factory=list)
    bends: list[PitchBend] = field(default_factory=list)
    program: int | None = None


@dataclass
class Marker:
    time: float           # beats
    text: str


@dataclass
class Song:
    bpm: float
    time_signature: tuple[int, int] = (4, 4)
    key_signature: tuple[int, int] | None = None   # (sf, mi)
    tracks: list[Track] = field(default_factory=list)
    markers: list[Marker] = field(default_factory=list)
    tempo_changes: list[tuple[float, float]] = field(default_factory=list)  # (beat, bpm)


def _vlq(value: int) -> bytes:
    if value < 0:
        raise ValueError("negative delta")
    out = [value & 0x7F]
    value >>= 7
    while value:
        out.append((value & 0x7F) | 0x80)
        value >>= 7
    return bytes(reversed(out))


def _ticks(beats: float) -> int:
    return max(0, int(round(beats * PPQ)))


def _meta(t: int, data: bytes) -> bytes:
    return bytes([0xFF, t]) + _vlq(len(data)) + data


def _text(s: str) -> bytes:
    return s.encode("latin-1", errors="replace")


def _chunk(events: list[tuple[int, int, bytes]]) -> bytes:
    """events: (tick, order, raw-bytes). Order breaks ties: note-offs before note-ons."""
    events.sort(key=lambda e: (e[0], e[1]))
    body = bytearray()
    last = 0
    for tick, _, raw in events:
        body += _vlq(tick - last) + raw
        last = tick
    body += b"\x00" + _meta(0x2F, b"")
    return b"MTrk" + struct.pack(">I", len(body)) + bytes(body)


def _tempo_bytes(bpm: float) -> bytes:
    us = int(round(60_000_000 / bpm))
    return us.to_bytes(3, "big")


def write_song(song: Song) -> bytes:
    num, den = song.time_signature
    den_pow = {1: 0, 2: 1, 4: 2, 8: 3, 16: 4, 32: 5}[den]
    conductor: list[tuple[int, int, bytes]] = [
        (0, 0, _meta(0x03, b"BUB LEON Tempo")),
        (0, 1, _meta(0x51, _tempo_bytes(song.bpm))),
        (0, 2, _meta(0x58, bytes([num, den_pow, 24, 8]))),
    ]
    if song.key_signature:
        sf, mi = song.key_signature
        conductor.append((0, 3, _meta(0x59, struct.pack("bB", sf, mi))))
    for beat, bpm in song.tempo_changes:
        conductor.append((_ticks(beat), 4, _meta(0x51, _tempo_bytes(bpm))))
    for m in song.markers:
        conductor.append((_ticks(m.time), 5, _meta(0x06, _text(m.text))))
    chunks = [_chunk(conductor)]

    for tr in song.tracks:
        ch = tr.channel & 0x0F
        ev: list[tuple[int, int, bytes]] = [(0, 0, _meta(0x03, _text(tr.name)))]
        if tr.program is not None:
            ev.append((0, 1, bytes([0xC0 | ch, tr.program & 0x7F])))
        for c in tr.ccs:
            ev.append((_ticks(c.time), 2, bytes([0xB0 | ch, c.controller & 0x7F, max(0, min(127, c.value))])))
        for b in tr.bends:
            v = max(-8192, min(8191, b.value)) + 8192
            ev.append((_ticks(b.time), 2, bytes([0xE0 | ch, v & 0x7F, (v >> 7) & 0x7F])))
        for n in tr.notes:
            on, off = _ticks(n.start), _ticks(n.end())
            if off <= on:
                off = on + 1
            vel = max(1, min(127, int(n.velocity)))
            ev.append((on, 4, bytes([0x90 | ch, n.pitch & 0x7F, vel])))
            ev.append((off, 3, bytes([0x80 | ch, n.pitch & 0x7F, 0])))
        chunks.append(_chunk(ev))

    header = b"MThd" + struct.pack(">IHHH", 6, 1, len(chunks), PPQ)
    return header + b"".join(chunks)


# --------------------------------------------------------------------------------- reader
def read_song(data: bytes) -> Song:
    if data[:4] != b"MThd":
        raise ValueError("not a MIDI file")
    _, fmt, ntrks, division = struct.unpack(">IHHH", data[4:14])
    if division & 0x8000:
        raise ValueError("SMPTE time division not supported")
    ppq = division
    pos = 14
    song = Song(bpm=120.0)
    tempo_seen = False
    for _ in range(ntrks):
        if data[pos:pos + 4] != b"MTrk":
            raise ValueError("corrupt track chunk")
        length = struct.unpack(">I", data[pos + 4:pos + 8])[0]
        body = data[pos + 8:pos + 8 + length]
        pos += 8 + length
        track = Track(name="")
        open_notes: dict[tuple[int, int], tuple[int, int]] = {}
        i, tick, status = 0, 0, 0
        while i < len(body):
            delta = 0
            while True:
                b = body[i]
                i += 1
                delta = (delta << 7) | (b & 0x7F)
                if not b & 0x80:
                    break
            tick += delta
            b = body[i]
            if b & 0x80:
                status = b
                i += 1
            beat = tick / ppq
            if status == 0xFF:
                mtype = body[i]
                i += 1
                ln = 0
                while True:
                    c = body[i]
                    i += 1
                    ln = (ln << 7) | (c & 0x7F)
                    if not c & 0x80:
                        break
                payload = body[i:i + ln]
                i += ln
                if mtype == 0x03:
                    track.name = payload.decode("latin-1")
                elif mtype == 0x51:
                    bpm = 60_000_000 / int.from_bytes(payload, "big")
                    if not tempo_seen:
                        song.bpm, tempo_seen = bpm, True
                    else:
                        song.tempo_changes.append((beat, bpm))
                elif mtype == 0x58:
                    song.time_signature = (payload[0], 2 ** payload[1])
                elif mtype == 0x59:
                    sf, mi = struct.unpack("bB", payload[:2])
                    song.key_signature = (sf, mi)
                elif mtype == 0x06:
                    song.markers.append(Marker(beat, payload.decode("latin-1")))
            elif status in (0xF0, 0xF7):
                ln = 0
                while True:
                    c = body[i]
                    i += 1
                    ln = (ln << 7) | (c & 0x7F)
                    if not c & 0x80:
                        break
                i += ln
            else:
                kind, ch = status & 0xF0, status & 0x0F
                track.channel = ch
                if kind in (0xC0, 0xD0):
                    d1 = body[i]
                    i += 1
                    if kind == 0xC0:
                        track.program = d1
                    continue
                d1, d2 = body[i], body[i + 1]
                i += 2
                if kind == 0x90 and d2 > 0:
                    open_notes[(ch, d1)] = (tick, d2)
                elif kind == 0x80 or (kind == 0x90 and d2 == 0):
                    st = open_notes.pop((ch, d1), None)
                    if st:
                        track.notes.append(Note(d1, st[0] / ppq, (tick - st[0]) / ppq, st[1]))
                elif kind == 0xB0:
                    track.ccs.append(CC(d1, beat, d2))
                elif kind == 0xE0:
                    track.bends.append(PitchBend(beat, ((d2 << 7) | d1) - 8192))
        if track.notes or track.ccs or track.bends or (track.name and track.name != "BUB LEON Tempo"):
            if track.name != "BUB LEON Tempo":
                song.tracks.append(track)
    del fmt
    return song
