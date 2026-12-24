"""REAPER project with every stem and MIDI part on its own named, coloured track."""
from __future__ import annotations

from pathlib import Path


def _quote(text: str) -> str:
    return '"' + text.replace('"', "'").replace("\n", " ") + '"'


def write_project(path: Path, tracks: list[dict], bpm: float, sr: int, length: float,
                  markers: list[tuple[float, str]] = ()) -> None:
    """tracks: {name, file, color '#rrggbb', midi: bool, muted: bool}; files relative to the project."""
    lines = ['<REAPER_PROJECT 0.1 "7.0" 0', f"  TEMPO {bpm:.6f} 4 4", f"  SAMPLERATE {sr} 1 0"]
    lines += [f"  MARKER {i} {seconds:.9f} {_quote(text)} 0" for i, (seconds, text) in enumerate(markers, 1)]
    for t in tracks:
        r, g, b = (int(t["color"][i: i + 2], 16) for i in (1, 3, 5))
        color = (r | g << 8 | b << 16) | 0x1000000
        lines += [
            "  <TRACK", f"    NAME {_quote(t['name'])}", f"    PEAKCOL {color}",
            f"    MUTESOLO {int(t['muted'])} 0 0",
            "    <ITEM", "      POSITION 0", f"      LENGTH {length:.9f}", f"      NAME {_quote(t['name'])}",
            f"      <SOURCE {'MIDI' if t['midi'] else Path(t['file']).suffix[1:].upper().replace('WAV', 'WAVE')}",
            f"        FILE {_quote(t['file'])}", "      >", "    >", "  >",
        ]
    lines.append(">")
    path.write_text("\r\n".join(lines) + "\r\n", encoding="utf-8")
