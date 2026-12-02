"""Config at ~/.bubleon/config.toml. Missing keys fall back to defaults."""
from __future__ import annotations

import os
import tomllib
from dataclasses import dataclass, field, asdict
from pathlib import Path


def data_dir() -> Path:
    return Path(os.environ.get("BUBLEON_HOME", Path.home() / ".bubleon"))


@dataclass
class Config:
    host: str = "127.0.0.1"
    port: int = 9911
    udp_port: int = 9912              # blp-core listens (meters, panel buttons)
    udp_device_port: int = 9913       # BLP Capture / Panel listen
    capture_method: str = "auto"      # auto | m4l | fallback
    preroll_bars: float = 1.0
    autonomy: str = "plan"            # plan | auto
    plan_threshold: int = 3           # > this many changes requires a plan
    plan_guard_window_s: float = 30.0  # loose write calls within this window count toward the threshold
    ai_prefix: str = "BL·"
    ai_color: int = 0x00BFAE
    lease_timeout_s: float = 60.0
    request_timeout_s: float = 15.0
    preferred_plugins: list[str] = field(default_factory=list)
    splice_folder: str = ""
    target_profile: str = "streaming"
    guard: dict = field(default_factory=lambda: {
        "true_peak_ceiling_db": -1.0,
        "max_mono_fold_loss_db": 3.0,
        "min_correlation": 0.0,
        "max_lra_collapse": 0.40,
    })

    @property
    def dir(self) -> Path:
        return data_dir()

    def to_toml(self) -> str:
        lines = []
        nested = {}
        for k, v in asdict(self).items():
            if isinstance(v, dict):
                nested[k] = v
                continue
            lines.append(f"{k} = {_toml_value(v)}")
        for sect, d in nested.items():
            lines.append(f"\n[{sect}]")
            for k, v in d.items():
                lines.append(f"{k} = {_toml_value(v)}")
        return "\n".join(lines) + "\n"


def _toml_value(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return repr(v)
    if isinstance(v, list):
        return "[" + ", ".join(_toml_value(x) for x in v) + "]"
    s = str(v).replace("\\", "\\\\").replace('"', '\\"')
    return f'"{s}"'


def load(path: Path | None = None) -> Config:
    path = path or data_dir() / "config.toml"
    cfg = Config()
    if path.exists():
        with open(path, "rb") as f:
            raw = tomllib.load(f)
        for k, v in raw.items():
            if k == "guard" and isinstance(v, dict):
                cfg.guard.update(v)
            elif hasattr(cfg, k):
                setattr(cfg, k, v)
    if os.environ.get("BLP_PORT"):
        cfg.port = int(os.environ["BLP_PORT"])
    if cfg.autonomy not in ("plan", "auto"):
        cfg.autonomy = "plan"
    return cfg


def ensure_dirs(cfg: Config) -> None:
    for sub in ("journal", "cache", "models", "captures", "measurements", "references", "plans"):
        (cfg.dir / sub).mkdir(parents=True, exist_ok=True)
    cfg_path = cfg.dir / "config.toml"
    if not cfg_path.exists():
        cfg_path.write_text(cfg.to_toml(), encoding="utf-8")
