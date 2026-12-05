"""Command line: inspect Maschine files and convert kits without the GUI.

    python -m kitbridge.cli inspect  <file-or-folder> ...
    python -m kitbridge.cli convert  <file-or-folder> ... [-o OUT] [--collect] [--template T]
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

from .model import note_name, pad_label
from .parser import discover, load_job
from .resolver import Resolver
from .settings import Settings
from .strings import extract_strings


def _print_kit(kit) -> None:
    print(f"\n== {kit.name}  [{kit.source_type}]  {kit.source}")
    for p in kit.pads:
        flags = []
        if p.choke:
            flags.append(f"choke={p.choke}")
        if p.tune is not None:
            flags.append(f"tune={p.tune:+g}")
        if p.volume_db is not None:
            flags.append(f"vol={p.volume_db:g}dB")
        if p.pan is not None:
            flags.append(f"pan={p.pan:+.2f}")
        where = str(p.resolved) if p.resolved else f"MISSING ({p.raw_path})"
        print(f"  {pad_label(p.index):>4} {note_name(p.note):>4}  {p.name:<28} {' '.join(flags):<20} {where}")
    for w in kit.warnings:
        print(f"  ! {w}")


def cmd_inspect(args, settings: Settings) -> int:
    resolver = Resolver(settings.ni_library_paths + args.lib)
    for inp in args.inputs:
        p = Path(inp)
        if args.raw and p.is_file():
            print(f"\n-- raw strings in {p}")
            for f in extract_strings(p.read_bytes()):
                print(f"  @{f.offset:<8} s{f.stream} {f.encoding:<8} {f.text}")
    for kind, path in discover([Path(i) for i in args.inputs]):
        for kit in load_job(kind, path, resolver, settings.folder_sort, settings.pad_order):
            _print_kit(kit)
    return 0


def cmd_convert(args, settings: Settings) -> int:
    from .batch import BatchRunner  # imported lazily: step 2+

    if args.output:
        settings.output_dir = args.output
    if args.collect is not None:
        settings.collect_samples = args.collect
    if args.template:
        settings.template_path = args.template
    if args.pattern:
        settings.naming_pattern = args.pattern
    settings.ni_library_paths += args.lib
    runner = BatchRunner(settings, log=print)
    kits = runner.load([Path(i) for i in args.inputs])
    runner.export_all(kits)
    bad = [k for k in kits if k.status.value == "failed"]
    return 1 if bad else 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="kitbridge", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    pi = sub.add_parser("inspect", help="show the pads found in Maschine files / sample folders")
    pi.add_argument("inputs", nargs="+")
    pi.add_argument("--raw", action="store_true", help="also dump every audio string found")
    pi.add_argument("--lib", action="append", default=[], help="extra NI library folder")
    pc = sub.add_parser("convert", help="write .adg Drum Racks")
    pc.add_argument("inputs", nargs="+")
    pc.add_argument("-o", "--output")
    pc.add_argument("--template")
    pc.add_argument("--pattern", help="naming pattern, e.g. {kit}_{date}")
    pc.add_argument("--lib", action="append", default=[])
    g = pc.add_mutually_exclusive_group()
    g.add_argument("--collect", dest="collect", action="store_true", default=None)
    g.add_argument("--no-collect", dest="collect", action="store_false")
    args = ap.parse_args(argv)
    settings = Settings.load()
    return {"inspect": cmd_inspect, "convert": cmd_convert}[args.cmd](args, settings)


if __name__ == "__main__":
    sys.exit(main())
