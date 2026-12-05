"""Write Ableton Live Drum Rack presets (.adg) from a Kit.

An .adg is gzipped XML. We never author the schema ourselves: we load a
template saved by Live (an empty Drum Rack with one Simpler on pad C1), clone
its DrumBranch once per pad and only change the values we need.
"""
from __future__ import annotations

import copy
import gzip
import os
import shutil
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

from lxml import etree

from .audio import probe
from .model import Kit, Pad

GZIP_MAGIC = b"\x1f\x8b"

# FileRef RelativePathType used for paths relative to the .adg file.
# 3 = relative to the document (what Live writes for collected files).
REL_TYPE_DOCUMENT = 3
REL_TYPE_NONE = 0

TEMPLATE_NAME = "template_drumrack.adg"


class TemplateError(Exception):
    pass


class ValidationError(Exception):
    pass


# ------------------------------------------------------------------ helpers

def gunzip_if_needed(data: bytes) -> bytes:
    return gzip.decompress(data) if data[:2] == GZIP_MAGIC else data


def find_template(configured: str = "") -> Path:
    """Configured path -> next to the exe -> bundled (PyInstaller) -> repo."""
    cands: list[Path] = []
    if configured:
        cands.append(Path(configured))
    from .settings import config_dir  # %APPDATA%\KitBridge\templates (always user-writable)
    cands.append(config_dir() / "templates" / TEMPLATE_NAME)
    if getattr(sys, "frozen", False):
        cands.append(Path(sys.executable).parent / "templates" / TEMPLATE_NAME)
        cands.append(Path(getattr(sys, "_MEIPASS", "")) / "templates" / TEMPLATE_NAME)
    here = Path(__file__).resolve()
    cands.append(here.parents[2] / "templates" / TEMPLATE_NAME)   # repo layout
    cands.append(Path.cwd() / "templates" / TEMPLATE_NAME)
    for c in cands:
        if c.is_file():
            return c
    raise TemplateError(
        f"{TEMPLATE_NAME} not found. Save an empty Drum Rack with one Simpler on pad C1 "
        "from Ableton Live 12 and put it in %APPDATA%\\KitBridge\\templates (Start menu: "
        "'KitBridge template folder'), next to KitBridge.exe in 'templates', or choose it in Settings. Looked in:\n  " + "\n  ".join(str(c) for c in cands))


def _set(el: etree._Element | None, value) -> bool:
    if el is None:
        return False
    if isinstance(value, bool):
        el.set("Value", "true" if value else "false")
    elif isinstance(value, float):
        el.set("Value", f"{value:.10g}")
    else:
        el.set("Value", str(value))
    return True


def _first(el: etree._Element, *xpaths: str):
    for xp in xpaths:
        r = el.find(xp)
        if r is not None:
            return r
    return None


def _live_path(p: Path) -> str:
    """Ableton writes absolute paths with forward slashes, also on Windows."""
    return str(p).replace("\\", "/")


def db_to_gain(db: float) -> float:
    return 10 ** (db / 20.0)


# ---------------------------------------------------------------- template

@dataclass
class Template:
    tree: etree._ElementTree
    rack: etree._Element
    branches: etree._Element
    proto: etree._Element            # the DrumBranch we clone
    inverted_notes: bool             # ReceivingNote stored as 128 - note?
    source: Path | None = None
    warnings: list[str] = field(default_factory=list)

    @classmethod
    def load(cls, path: Path) -> "Template":
        path = Path(path)
        try:
            xml = gunzip_if_needed(path.read_bytes())
        except OSError as e:
            raise TemplateError(f"Cannot read template {path}: {e}") from e
        return cls.from_xml(xml, path)

    @classmethod
    def from_xml(cls, xml: bytes, source: Path | None = None) -> "Template":
        try:
            tree = etree.ElementTree(etree.fromstring(xml, etree.XMLParser(remove_blank_text=False,
                                                                           huge_tree=True)))
        except etree.XMLSyntaxError as e:
            raise TemplateError(f"Template is not valid XML: {e}") from e
        root = tree.getroot()
        if root.tag != "Ableton":
            raise TemplateError("Template root is not <Ableton>; is this an Ableton .adg?")
        rack = root.find(".//DrumGroupDevice")
        if rack is None:
            raise TemplateError("Template contains no Drum Rack (DrumGroupDevice).")
        branches = rack.find("Branches")
        protos = branches.findall("DrumBranch") if branches is not None else []
        if not protos:
            raise TemplateError("Template Drum Rack has no pad. Put one Simpler on pad C1 and save again.")
        proto = protos[0]
        warnings = []
        if len(protos) > 1:
            warnings.append(f"Template has {len(protos)} pads; only the first is used as prototype.")
        if proto.find(".//OriginalSimpler") is None:
            raise TemplateError("Template pad does not contain a Simpler.")
        if proto.find(".//MultiSamplePart/SampleRef/FileRef") is None:
            raise TemplateError(
                "Template Simpler has no sample loaded. Drop any short sample into the "
                "Simpler on pad C1 before saving the template.")
        rn = _receiving_note(proto)
        if rn is None:
            raise TemplateError("Template pad has no ReceivingNote.")
        raw = int(rn.get("Value"))
        # Live stores the pad's note inverted (C1 = 36 is saved as 92). Detect it.
        inverted = raw != 36
        if raw not in (36, 92):
            warnings.append(f"Template pad is not on C1 (ReceivingNote={raw}); assuming inverted notes.")
        t = cls(tree, rack, branches, proto, inverted, source, warnings)
        return t


def _receiving_note(branch: etree._Element):
    return _first(branch, "BranchInfo/ReceivingNote", "ZoneSettings/ReceivingNote", ".//ReceivingNote")


def _choke(branch: etree._Element):
    return _first(branch, "BranchInfo/ChokeGroup", "ZoneSettings/ChokeGroup", ".//ChokeGroup")


# ------------------------------------------------------------------ writer

@dataclass
class SampleTarget:
    """Where the pad's sample lives for the written preset."""
    absolute: Path
    relative: str | None     # relative to the .adg folder, forward slashes


def build_adg_xml(kit: Kit, template: Template, targets: dict[int, SampleTarget]) -> bytes:
    """Return the full XML (not gzipped) for the kit."""
    tree = copy.deepcopy(template.tree)
    root = tree.getroot()
    rack = root.find(".//DrumGroupDevice")
    branches = rack.find("Branches")
    proto = copy.deepcopy(branches.find("DrumBranch"))
    for b in list(branches):
        if b.tag == "DrumBranch":
            branches.remove(b)
    # insert after any non-branch children, preserving whitespace layout
    tail = proto.tail
    for pad in sorted(kit.pads, key=lambda p: p.index):
        b = copy.deepcopy(proto)
        b.tail = tail
        _fill_branch(b, pad, targets.get(pad.index), template.inverted_notes)
        branches.append(b)
    regenerate_ids(root)
    return etree.tostring(tree, xml_declaration=True, encoding="UTF-8")


def _fill_branch(b: etree._Element, pad: Pad, target: SampleTarget | None, inverted: bool) -> None:
    note = pad.note
    _set(_receiving_note(b), 128 - note if inverted else note)
    # Name: chain name shown in the Drum Rack
    name = b.find("Name")
    if name is not None:
        _set(name.find("UserName"), pad.name)
        _set(name.find("EffectiveName"), pad.name)
    _set(_choke(b), pad.choke or 0)

    part = b.find(".//MultiSamplePart")
    _set(part.find("Name"), pad.name)
    fref = part.find("SampleRef/FileRef")
    sref = part.find("SampleRef")

    path = target.absolute if target else (pad.resolved or Path(pad.raw_path))
    _set(fref.find("Path"), _live_path(path))
    if target and target.relative:
        _set(fref.find("RelativePathType"), REL_TYPE_DOCUMENT)
        _set(fref.find("RelativePath"), target.relative)
    else:
        _set(fref.find("RelativePathType"), REL_TYPE_NONE)
        _set(fref.find("RelativePath"), "")
    _set(fref.find("Type"), 1)
    _set(fref.find("LivePackName"), "")
    _set(fref.find("LivePackId"), "")

    real = target.absolute if target else pad.resolved
    info = probe(real) if real is not None else None
    if real is not None and real.is_file():
        _set(fref.find("OriginalFileSize"), real.stat().st_size)
        _set(sref.find("LastModDate"), int(real.stat().st_mtime))
    else:
        _set(fref.find("OriginalFileSize"), 0)
    _set(fref.find("OriginalCrc"), 0)  # Ableton's CRC is proprietary; 0 = unknown
    if info and info.ok and info.frames > 0:
        _set(sref.find("DefaultDuration"), info.frames)
        _set(sref.find("DefaultSampleRate"), info.samplerate)
        _set(part.find("SampleStart"), 0)
        _set(part.find("SampleEnd"), info.frames)
        for loop in ("SustainLoop", "ReleaseLoop"):
            lp = part.find(loop)
            if lp is not None:
                _set(lp.find("Start"), 0)
                _set(lp.find("End"), info.frames)

    simpler = b.find(".//OriginalSimpler")
    # transpose (Simpler)
    if pad.tune is not None:
        semis = int(round(pad.tune))
        fine = (pad.tune - semis) * 100.0
        _set(_first(simpler, ".//Pitch/TransposeKey/Manual"), max(-48, min(48, semis)))
        _set(_first(simpler, ".//Pitch/TransposeFine/Manual"), float(round(fine, 3)))
    # volume / pan (pad chain mixer)
    mixer = _first(b, "MixerDevice", ".//MixerDevice")
    if mixer is not None:
        if pad.volume_db is not None:
            _set(_first(mixer, "Volume/Manual"), float(db_to_gain(max(-70.0, min(6.0, pad.volume_db)))))
        if pad.pan is not None:
            _set(_first(mixer, "Pan/Manual"), float(max(-1.0, min(1.0, pad.pan))))


# ---------------------------------------------------------------- Id regen

def _is_ref_tag(tag: str) -> bool:
    return tag.endswith("PointeeId") and tag != "NextPointeeId"


def regenerate_ids(root: etree._Element) -> int:
    """Give every Id attribute a unique value; keep PointeeId references working.

    Each DrumBranch is its own scope (its Ids were duplicated by cloning); refs
    inside a branch resolve to that branch first, then to the document.
    Returns the next free Id.
    """
    # Keep the branch proxies alive so lxml hands back the same objects.
    branch_list = list(root.iter("DrumBranch"))
    branch_ix = {id(b): i + 1 for i, b in enumerate(branch_list)}
    scopes: dict[int, dict[str, str]] = {}
    nxt = 0

    def scope_of(el) -> int:
        for anc in el.iterancestors("DrumBranch"):
            return branch_ix.get(id(anc), 0)
        return 0

    for el in root.iter():
        if not isinstance(el.tag, str):
            continue
        old = el.get("Id")
        if old is None:
            continue
        m = scopes.setdefault(scope_of(el), {})  # a DrumBranch's own Id belongs to the rack
        new = str(nxt)
        nxt += 1
        m.setdefault(old, new)
        el.set("Id", new)
    for el in root.iter():
        if not isinstance(el.tag, str) or not _is_ref_tag(el.tag):
            continue
        v = el.get("Value")
        local = scopes.get(scope_of(el), {})
        if v in local:
            el.set("Value", local[v])
        elif v in scopes.get(0, {}):
            el.set("Value", scopes[0][v])
    npi = root.find(".//NextPointeeId")
    if npi is not None:
        npi.set("Value", str(nxt))
    return nxt


# --------------------------------------------------------------- validation

def validate_adg_xml(xml: bytes, expected_pads: list[Pad], inverted: bool) -> None:
    """Re-parse generated XML and check the things that would break Live."""
    try:
        root = etree.fromstring(xml, etree.XMLParser(huge_tree=True))
    except etree.XMLSyntaxError as e:
        raise ValidationError(f"generated XML does not parse: {e}") from e
    if root.tag != "Ableton":
        raise ValidationError("root element is not <Ableton>")
    rack = root.find(".//DrumGroupDevice")
    if rack is None:
        raise ValidationError("no DrumGroupDevice")
    branches = rack.findall("Branches/DrumBranch")
    if len(branches) != len(expected_pads):
        raise ValidationError(f"expected {len(expected_pads)} pads, found {len(branches)}")
    ids = [el.get("Id") for el in root.iter() if isinstance(el.tag, str) and el.get("Id") is not None]
    if len(ids) != len(set(ids)):
        dup = sorted({i for i in ids if ids.count(i) > 1}, key=int)[:5]
        raise ValidationError(f"duplicate Id attributes: {dup}")
    notes = []
    for b, pad in zip(branches, sorted(expected_pads, key=lambda p: p.index)):
        rn = _receiving_note(b)
        n = int(rn.get("Value"))
        n = 128 - n if inverted else n
        if n != pad.note:
            raise ValidationError(f"pad {pad.name}: note {n} != {pad.note}")
        notes.append(n)
        fref = b.find(".//MultiSamplePart/SampleRef/FileRef")
        if fref is None or not (fref.find("Path").get("Value") or ""):
            raise ValidationError(f"pad {pad.name}: empty sample path")
    if len(notes) != len(set(notes)):
        raise ValidationError("two pads on the same note")


def gzip_bytes(xml: bytes) -> bytes:
    return gzip.compress(xml, compresslevel=9, mtime=0)


# -------------------------------------------------------------- collecting

def _same_file(a: Path, b: Path) -> bool:
    try:
        return a.stat().st_size == b.stat().st_size and a.read_bytes() == b.read_bytes()
    except OSError:
        return False


def plan_targets(kit: Kit, adg_path: Path, collect: bool, kit_folder: str) -> dict[int, SampleTarget]:
    """Decide final sample locations; copies files when collecting."""
    targets: dict[int, SampleTarget] = {}
    out_dir = adg_path.parent
    if collect:
        sdir = out_dir / kit_folder / "Samples"
        used: dict[str, Path] = {}
        for pad in kit.pads:
            if pad.resolved is None:
                continue
            name = pad.resolved.name
            stem, ext = os.path.splitext(name)
            n = 2
            while name.lower() in used and used[name.lower()] != pad.resolved:
                name = f"{stem} ({n}){ext}"
                n += 1
            used[name.lower()] = pad.resolved
            dst = sdir / name
            if not (dst.exists() and _same_file(pad.resolved, dst)):
                sdir.mkdir(parents=True, exist_ok=True)
                shutil.copy2(pad.resolved, dst)
            targets[pad.index] = SampleTarget(dst, f"{kit_folder}/Samples/{name}")
    else:
        for pad in kit.pads:
            if pad.resolved is None:
                continue
            try:
                rel = os.path.relpath(pad.resolved, out_dir).replace("\\", "/")
            except ValueError:      # different drive on Windows
                rel = None
            targets[pad.index] = SampleTarget(pad.resolved, rel)
    return targets


def write_adg(kit: Kit, template: Template, adg_path: Path, collect: bool = False,
              kit_folder: str | None = None) -> Path:
    """Build, validate and save the kit. Raises on failure; never leaves half files."""
    adg_path = Path(adg_path)
    if not kit.pads:
        raise ValidationError("kit has no pads")
    adg_path.parent.mkdir(parents=True, exist_ok=True)
    targets = plan_targets(kit, adg_path, collect, kit_folder or adg_path.stem)
    xml = build_adg_xml(kit, template, targets)
    validate_adg_xml(xml, kit.pads, template.inverted_notes)
    data = gzip_bytes(xml)
    if gzip.decompress(data) != xml:
        raise ValidationError("gzip round-trip mismatch")
    fd, tmp = tempfile.mkstemp(prefix=".kitbridge-", suffix=".adg", dir=adg_path.parent)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)
        os.replace(tmp, adg_path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise
    return adg_path


def read_adg(path: Path) -> etree._Element:
    return etree.fromstring(gunzip_if_needed(Path(path).read_bytes()), etree.XMLParser(huge_tree=True))


__all__ = ["Template", "TemplateError", "ValidationError", "write_adg", "build_adg_xml",
           "validate_adg_xml", "regenerate_ids", "find_template", "read_adg", "gzip_bytes",
           "db_to_gain"]
