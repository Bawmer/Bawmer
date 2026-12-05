"""Persistent user settings (JSON in %APPDATA%\\KitBridge\\settings.json)."""
from __future__ import annotations

import json
import os
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path


def default_ni_library_paths() -> list[str]:
    paths: list[str] = []
    if sys.platform == "win32" or os.name == "nt":
        public = os.environ.get("PUBLIC", r"C:\Users\Public")
        home = os.environ.get("USERPROFILE", str(Path.home()))
        paths += [
            str(Path(public) / "Documents" / "Native Instruments"),
            str(Path(home) / "Documents" / "Native Instruments"),
            r"C:\Program Files\Native Instruments",
        ]
    else:  # macOS / Linux dev boxes
        paths += [
            "/Users/Shared/Native Instruments",
            str(Path.home() / "Documents" / "Native Instruments"),
        ]
    return paths


def config_dir() -> Path:
    base = os.environ.get("APPDATA")
    root = Path(base) if base else Path.home() / ".config"
    return root / "KitBridge"


def default_output_dir() -> str:
    return str(Path.home() / "Documents" / "KitBridge")


@dataclass
class Settings:
    output_dir: str = field(default_factory=default_output_dir)
    ni_library_paths: list[str] = field(default_factory=default_ni_library_paths)
    collect_samples: bool = True
    naming_pattern: str = "{kit}"
    pad_order: str = "maschine"          # "maschine" | "alphabetical"
    folder_sort: str = "keyword"         # "keyword" | "name"  (plain sample folders)
    template_path: str = ""              # empty = bundled templates/template_drumrack.adg
    write_report: bool = True

    @classmethod
    def load(cls, path: Path | None = None) -> "Settings":
        path = path or config_dir() / "settings.json"
        s = cls()
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return s
        for k, v in data.items():
            if hasattr(s, k) and isinstance(v, type(getattr(s, k))):
                setattr(s, k, v)
        return s

    def save(self, path: Path | None = None) -> None:
        path = path or config_dir() / "settings.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(asdict(self), indent=2), encoding="utf-8")
