"""Batch conversion: inputs -> kits -> .adg files, one failure never stops the rest."""
from __future__ import annotations

import datetime as _dt
import re
import traceback
from pathlib import Path
from typing import Callable

from .adg import Template, TemplateError, find_template, write_adg
from .audio import probe
from .model import Kit, KitStatus
from .parser import discover, load_job
from .resolver import Resolver
from .settings import Settings

_ILLEGAL = re.compile(r'[<>:"/\\|?*\x00-\x1f]')
_RESERVED = {"CON", "PRN", "AUX", "NUL", *(f"COM{i}" for i in range(1, 10)), *(f"LPT{i}" for i in range(1, 10))}


def safe_filename(name: str) -> str:
    name = _ILLEGAL.sub("_", name).strip().rstrip(".")
    if not name:
        name = "Kit"
    if name.upper() in _RESERVED:
        name = f"_{name}"
    return name[:150]


def format_name(pattern: str, kit: Kit, index: int = 1, now: _dt.datetime | None = None) -> str:
    now = now or _dt.datetime.now()
    values = {
        "kit": kit.name,
        "date": now.strftime("%Y-%m-%d"),
        "time": now.strftime("%H%M%S"),
        "source": kit.source.parent.name if kit.source_type != "folder" else kit.source.name,
        "type": kit.source_type,
        "n": f"{index:03d}",
    }
    try:
        out = (pattern or "{kit}").format(**values)
    except (KeyError, IndexError, ValueError):
        out = kit.name
    return safe_filename(out)


Log = Callable[[str], None]


class BatchRunner:
    def __init__(self, settings: Settings, log: Log | None = None):
        self.settings = settings
        self.log: Log = log or (lambda _m: None)
        self.resolver = Resolver(settings.ni_library_paths)
        self._template: Template | None = None

    # ------------------------------------------------------------ loading
    def load(self, inputs: list[Path]) -> list[Kit]:
        kits: list[Kit] = []
        jobs = discover(inputs)
        if not jobs:
            self.log("Nothing to convert: no Maschine files or audio folders found.")
        for kind, path in jobs:
            try:
                new = load_job(kind, path, self.resolver, self.settings.folder_sort, self.settings.pad_order)
            except Exception as e:  # noqa: BLE001 - keep going on any bad file
                k = Kit(path.stem, path, kind)
                k.status, k.error = KitStatus.FAILED, f"parse error: {e}"
                self.log(f"[FAILED] {path}: {e}")
                kits.append(k)
                continue
            for k in new:
                self.check_samples(k)
                miss = len(k.missing_pads)
                self.log(f"Loaded {k.name}: {len(k.pads)} pads" + (f", {miss} missing" if miss else ""))
                kits.append(k)
        return kits

    def check_samples(self, kit: Kit) -> None:
        for p in kit.pads:
            if p.resolved is None:
                continue
            info = probe(p.resolved)
            if not info.ok:
                kit.warnings.append(f"{p.name}: unreadable audio ({info.error})")

    # ------------------------------------------------------------ export
    def template(self) -> Template:
        if self._template is None:
            path = find_template(self.settings.template_path)
            self._template = Template.load(path)
            self.log(f"Template: {path}")
            for w in self._template.warnings:
                self.log(f"  ! {w}")
        return self._template

    def output_path(self, kit: Kit, index: int, taken: set[str]) -> Path:
        base = format_name(self.settings.naming_pattern, kit, index)
        name, n = base, 2
        while name.lower() in taken:
            name = f"{base} ({n})"
            n += 1
        taken.add(name.lower())
        return Path(self.settings.output_dir) / f"{name}.adg"

    def export_one(self, kit: Kit, index: int = 1, taken: set[str] | None = None) -> Kit:
        taken = taken if taken is not None else set()
        if kit.status == KitStatus.FAILED and not kit.pads:
            return kit
        try:
            if not kit.pads:
                raise ValueError("no samples found for this kit")
            template = self.template()
            out = self.output_path(kit, index, taken)
            write_adg(kit, template, out, collect=self.settings.collect_samples, kit_folder=out.stem)
            kit.output = out
            kit.status = KitStatus.MISSING if kit.missing_pads else KitStatus.OK
            kit.error = None
            report = out.with_name(out.stem + "_missing.txt")
            if kit.missing_pads and self.settings.write_report:
                report.write_text(kit.missing_report(), encoding="utf-8")
                self.log(f"[MISSING] {kit.name}: {len(kit.missing_pads)} sample(s) not found -> {report.name}")
            elif report.exists():
                report.unlink()
            if kit.status == KitStatus.OK:
                self.log(f"[OK] {kit.name} -> {out}")
        except TemplateError as e:
            kit.status, kit.error = KitStatus.FAILED, str(e)
            self.log(f"[FAILED] {kit.name}: {e}")
        except Exception as e:  # noqa: BLE001
            kit.status, kit.error = KitStatus.FAILED, str(e)
            self.log(f"[FAILED] {kit.name}: {e}")
            self.log(traceback.format_exc().rstrip())
        return kit

    def export_all(self, kits: list[Kit], progress: Callable[[int, int, Kit], None] | None = None,
                   cancelled: Callable[[], bool] | None = None) -> list[Kit]:
        taken: set[str] = set()
        for i, kit in enumerate(kits, 1):
            if cancelled and cancelled():
                self.log("Cancelled.")
                break
            self.export_one(kit, i, taken)
            if progress:
                progress(i, len(kits), kit)
        ok = sum(k.status == KitStatus.OK for k in kits)
        miss = sum(k.status == KitStatus.MISSING for k in kits)
        bad = sum(k.status == KitStatus.FAILED for k in kits)
        self.log(f"Done: {ok} OK, {miss} with missing samples, {bad} failed.")
        return kits
