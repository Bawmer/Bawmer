"""Command line: `python -m stemstudio` opens the app, `python -m stemstudio song.wav` runs a job."""
from __future__ import annotations

import argparse
import logging
import sys
from pathlib import Path

from . import __version__, stems


def _log_to_file(name: str) -> None:
    """The desktop shortcut runs pythonw.exe, which has no stdout or stderr at all."""
    if sys.stderr is None or sys.stdout is None:
        from .models import data_dir

        data_dir().mkdir(parents=True, exist_ok=True)
        try:  # keep the log of the run before: that is the one with the error
            (data_dir() / name).replace(data_dir() / f"{name}.old")
        except OSError:
            pass
        log = open(data_dir() / name, "w", encoding="utf-8", buffering=1)
        sys.stdout = sys.stdout or log
        sys.stderr = sys.stderr or log


def main() -> int:
    # the app and the plugin's engine can run side by side, so each has its own log
    _log_to_file("engine.log" if "--engine" in sys.argv else "stemstudio.log")
    ap = argparse.ArgumentParser(prog="stemstudio", description="Split a mix into up to 18 stems plus MIDI.")
    ap.add_argument("files", nargs="*", type=Path, help="audio files; without files the app window opens")
    ap.add_argument("-o", "--out", type=Path, default=None, help="output folder")
    ap.add_argument("--stems", help="comma-separated stem ids (see --list)")
    ap.add_argument("--preset", choices=list(stems.PRESETS), default="Full session (18)")
    ap.add_argument("--quality", choices=["fast", "studio", "max"], default="studio")
    ap.add_argument("--format", choices=["wav24", "wav32f", "flac24"], default="wav24")
    ap.add_argument("--no-midi", action="store_true")
    ap.add_argument("--bends", action="store_true", help="write pitch bends for vocals, bass and solo winds")
    ap.add_argument("--sensitivity", type=float, default=0.5, help="MIDI sensitivity 0-1")
    ap.add_argument("--bpm", type=float)
    ap.add_argument("--device", default="auto", help="auto, cuda, cuda:1, cpu")
    ap.add_argument("--list", action="store_true", help="list stem ids")
    ap.add_argument("--browser", action="store_true", help="use the browser instead of an app window")
    ap.add_argument("--engine", action="store_true", help="no window: serve the VST3 plugin, exit when unused")
    ap.add_argument("--port", type=int, default=0)
    ap.add_argument("--version", action="version", version=__version__)
    a = ap.parse_args()
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s: %(message)s")

    if a.list:
        for s in stems.STEMS.values():
            print(f"{s.id:18s}{s.label}")
        return 0
    if not a.files:
        from .app import launch

        return launch(port=a.port, browser=a.browser, out=a.out, engine=a.engine)

    from . import pipeline

    try:
        settings = pipeline.Settings(
            stems=a.stems.split(",") if a.stems else list(stems.PRESETS[a.preset]), quality=a.quality,
            format=a.format, midi=not a.no_midi, bends=a.bends, sensitivity=a.sensitivity, bpm=a.bpm,
            device=a.device)
    except ValueError as e:
        ap.error(str(e))
    failed = 0
    for path in a.files:
        def show(f: float, message: str) -> None:
            print(f"\r{path.name}: {f * 100:3.0f} %  {message:<40}", end="", file=sys.stderr, flush=True)

        try:
            result = pipeline.run(path, path.stem, a.out or default_output(), settings, show)
            print(f"\n{result['folder']}  ({result['elapsed']} s, {result['bpm']:g} BPM, {result['key'] or 'no key'})")
        except (ValueError, RuntimeError, OSError) as e:
            failed += 1
            print(f"\n{path.name}: {e}", file=sys.stderr)
    return 1 if failed else 0


def default_output() -> Path:
    music = Path.home() / "Music"
    return (music if music.is_dir() else Path.home()) / "Stem Studio"


if __name__ == "__main__":
    sys.exit(main())
