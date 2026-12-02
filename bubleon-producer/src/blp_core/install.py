"""Install the Remote Script into Live's User Library."""
from __future__ import annotations

import os
import platform
import shutil
from pathlib import Path

SCRIPT_NAME = "BubleonProducer"


def script_source() -> Path:
    return Path(__file__).parent / "remote_script" / SCRIPT_NAME


def user_library() -> Path:
    if os.environ.get("BLP_USER_LIBRARY"):
        return Path(os.environ["BLP_USER_LIBRARY"])
    home = Path.home()
    if platform.system() == "Windows":
        docs = Path(os.environ.get("USERPROFILE", home)) / "Documents"
        return docs / "Ableton" / "User Library"
    return home / "Music" / "Ableton" / "User Library"


def remote_scripts_dir() -> Path:
    return user_library() / "Remote Scripts"


def installed_path() -> Path:
    return remote_scripts_dir() / SCRIPT_NAME


def live_log_paths() -> list[Path]:
    if platform.system() == "Windows":
        base = Path(os.environ.get("APPDATA", Path.home() / "AppData" / "Roaming")) / "Ableton"
    else:
        base = Path.home() / "Library" / "Preferences" / "Ableton"
    if not base.exists():
        return []
    return sorted(base.glob("Live 12*/Preferences/Log.txt")) + sorted(base.glob("Live 12*/Log.txt"))


def install(dest: Path | None = None) -> Path:
    dest = dest or installed_path()
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists():
        shutil.rmtree(dest)
    shutil.copytree(script_source(), dest, ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
    return dest


def is_current(dest: Path | None = None) -> bool:
    dest = dest or installed_path()
    if not dest.exists():
        return False
    for src in script_source().glob("*.py"):
        other = dest / src.name
        if not other.exists() or other.read_bytes() != src.read_bytes():
            return False
    return True


def devices_dir() -> Path:
    return user_library() / "Presets" / "Audio Effects" / "Max Audio Effect" / "Bubleon"


def install_devices(core_port: int = 9912, device_port: int = 9913, dest: Path | None = None) -> list[Path]:
    from .m4l import write_devices
    return write_devices(dest or devices_dir(), core_port, device_port)
