"""Native instrument discovery and role -> instrument/preset recommendations.

Discovery looks at the installed VST3 bundles (the standard VST3 folders) and Steinberg's content
folders. It reports what is *installed*; licence activation state is held by the Steinberg
Activation Manager and cannot be read by third-party software, so it is never claimed.
"""
from __future__ import annotations

import os
from pathlib import Path

NATIVE = {
    "HALion Sonic": ("HALion Sonic", "HALion Sonic SE"),
    "Groove Agent SE": ("Groove Agent SE", "Groove Agent"),
    "Retrologue": ("Retrologue",),
    "Padshop": ("Padshop",),
    "HALion": ("HALion 7", "HALion 6", "HALion"),
    "Backbone": ("Backbone",),
}

# role -> ordered instrument preferences with a MediaBay search hint and a GM program fallback.
ROLE_INSTRUMENTS: dict[str, list[tuple[str, str]]] = {
    "drums": [("Groove Agent SE", "Kit matching the genre (e.g. 'Techno', 'House', 'Hip-Hop' kits)")],
    "percussion": [("Groove Agent SE", "Percussion kit"), ("HALion Sonic", "Percussion > Ethnic")],
    "bass": [("Retrologue", "Bass > Synth Bass (punchy, mono)"), ("HALion Sonic", "Synth Bass")],
    "sub": [("Retrologue", "Bass > Sub / sine"), ("HALion Sonic", "Sub Bass")],
    "chords": [("HALion Sonic", "Synth Comp / Electric Piano"), ("Retrologue", "Poly synth")],
    "pad": [("Padshop", "Pad > Atmospheric / Evolving"), ("HALion Sonic", "Synth Pad")],
    "stab": [("Retrologue", "Synth Comp > Stab"), ("HALion Sonic", "Synth Comp")],
    "pluck": [("Retrologue", "Synth Lead > Pluck"), ("HALion Sonic", "Pluck")],
    "arp": [("Retrologue", "Sequence / Pluck"), ("Padshop", "Arp")],
    "lead": [("Retrologue", "Synth Lead (supersaw / analog)"), ("HALion Sonic", "Synth Lead")],
    "counter": [("HALion Sonic", "Synth Lead (soft) / Bell"), ("Retrologue", "Lead soft")],
    "fx": [("HALion Sonic", "Synth FX / Sweeps"), ("Padshop", "FX")],
    "atmos": [("Padshop", "Atmosphere / Texture"), ("HALion Sonic", "Pad Atmosphere")],
}
GM_PROGRAMS = {"bass": 38, "sub": 38, "chords": 4, "pad": 89, "stab": 81, "pluck": 84, "arp": 81, "lead": 81,
               "counter": 80, "fx": 98, "atmos": 95}


def vst3_dirs() -> list[Path]:
    dirs = []
    if os.name == "nt":
        for env in ("CommonProgramFiles", "CommonProgramW6432"):
            base = os.environ.get(env)
            if base:
                dirs.append(Path(base) / "VST3")
        local = os.environ.get("LOCALAPPDATA")
        if local:
            dirs.append(Path(local) / "Programs" / "Common" / "VST3")
    else:
        dirs += [Path.home() / ".vst3", Path("/usr/lib/vst3"), Path("/usr/local/lib/vst3"),
                 Path("/Library/Audio/Plug-Ins/VST3"), Path.home() / "Library/Audio/Plug-Ins/VST3"]
    seen, out = set(), []
    for d in dirs:
        if d.is_dir() and str(d) not in seen:
            seen.add(str(d))
            out.append(d)
    return out


def discover() -> dict:
    bundles: list[str] = []
    for d in vst3_dirs():
        for root, dirnames, _ in os.walk(d):
            for name in list(dirnames):
                if name.lower().endswith(".vst3"):
                    bundles.append(str(Path(root) / name))
                    dirnames.remove(name)
            if root.count(os.sep) - str(d).count(os.sep) > 3:
                dirnames[:] = []
    found = {}
    for native, needles in NATIVE.items():
        hit = next((b for b in bundles for n in needles if Path(b).stem.lower().startswith(n.lower())), None)
        found[native] = {"installed": bool(hit), "path": hit}
    return {
        "native": found,
        "other_vst3": sorted({Path(b).stem for b in bundles} - {Path(v["path"]).stem for v in found.values()
                                                                if v["path"]}),
        "searched": [str(d) for d in vst3_dirs()],
        "licence_note": "Installation detected from VST3 bundles; licence activation cannot be read.",
    }


def recommend(role: str, installed: dict | None = None) -> dict:
    prefs = ROLE_INSTRUMENTS.get(role, [("HALion Sonic", "")])
    native = (installed or {}).get("native", {})
    for inst, hint in prefs:
        if not native or native.get(inst, {}).get("installed"):
            return {"instrument": inst, "preset_hint": hint, "installed": bool(native.get(inst, {}).get("installed"))
                    if native else None, "gm_program": GM_PROGRAMS.get(role)}
    inst, hint = prefs[0]
    return {"instrument": inst, "preset_hint": hint, "installed": False, "gm_program": GM_PROGRAMS.get(role)}
