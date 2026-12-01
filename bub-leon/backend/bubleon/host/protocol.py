"""SysEx framing between the backend and the BUB LEON MIDI Remote script.

Frame:  F0 7D 42 4C <ver> <ASCII JSON> F7
  7D      = non-commercial / development manufacturer ID (never shipped in hardware)
  42 4C   = 'B' 'L'
  ver     = protocol version (1)
JSON is serialised with ensure_ascii=True, so every payload byte is < 0x80 as SysEx requires.

Backend -> Cubase:  {"id": 12, "op": "set", "t": "c.3.vol", "v": 0.71}
                    {"id": 13, "op": "trig", "t": "t.play"}            (press + release)
                    {"id": 14, "op": "cmd", "t": "Transport|Locate Next Marker"}
                    {"id": 15, "op": "ping"} / {"id": 16, "op": "dump"} / {"id": 17, "op": "bank", "v": 1}
Cubase -> backend:  {"ack": 12, "ok": true} | {"ack": 12, "ok": false, "err": "..."}
                    {"ev": "val", "t": "c.3.vol", "n": 0.71, "d": "-2.04", "u": "dB"}
                    {"ev": "title", "t": "c.3", "s": "Bass"}
                    {"ev": "hello", "script": "1.0.0", "api": "midiremote_api_v1", "channels": 64}
                    {"ev": "pos", "s": "33. 1. 1.   0", "f": "Bars+Beats"}
"""
from __future__ import annotations

import json

HEADER = bytes([0xF0, 0x7D, 0x42, 0x4C, 0x01])
END = 0xF7
MAX_PAYLOAD = 2000


class ProtocolError(ValueError):
    pass


def encode(msg: dict) -> bytes:
    payload = json.dumps(msg, ensure_ascii=True, separators=(",", ":")).encode("ascii")
    if len(payload) > MAX_PAYLOAD:
        raise ProtocolError("message too large")
    if any(b >= 0x80 for b in payload):
        raise ProtocolError("non-7-bit byte in payload")
    return HEADER + payload + bytes([END])


def decode(data: bytes | list[int]) -> dict | None:
    """Return the decoded message, or None if this SysEx is not a BUB LEON frame."""
    b = bytes(data)
    if not b.startswith(HEADER[:4]):
        return None
    if len(b) < 6 or b[-1] != END:
        raise ProtocolError("truncated frame")
    if b[4] != HEADER[4]:
        raise ProtocolError(f"unsupported protocol version {b[4]}")
    try:
        msg = json.loads(b[5:-1].decode("ascii"))
    except (UnicodeDecodeError, json.JSONDecodeError) as e:
        raise ProtocolError(f"bad payload: {e}") from e
    if not isinstance(msg, dict):
        raise ProtocolError("payload is not an object")
    return msg


def parse_db(display: str | None) -> float | None:
    """Parse Cubase volume display text ('-2.04', '+6.00', '-oo', '-inf') into dB."""
    if display is None:
        return None
    s = display.strip().lower().replace("db", "").strip()
    if s in ("-oo", "-inf", "-∞", "oo", "−∞"):
        return float("-inf")
    try:
        return float(s.replace("−", "-"))
    except ValueError:
        return None


def parse_pan(display: str | None) -> float | None:
    """Parse Cubase pan display ('C', 'L25', 'R100', '<C>', '-25', '25') into -100..100."""
    if display is None:
        return None
    s = display.strip().upper().strip("<> ")
    if s in ("C", "CENTER", "0"):
        return 0.0
    try:
        if s.startswith("L"):
            return -float(s[1:])
        if s.startswith("R"):
            return float(s[1:])
        return float(s)
    except ValueError:
        return None


def parse_bar(position: str | None) -> int | None:
    """Bars+Beats display '33. 1. 1.   0' -> 33."""
    if not position:
        return None
    head = position.strip().split(".")[0].strip()
    return int(head) if head.lstrip("-").isdigit() else None
