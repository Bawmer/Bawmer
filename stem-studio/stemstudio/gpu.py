from __future__ import annotations

import platform

import torch


def info() -> dict:
    """What the app shows in its GPU badge, including why CUDA is missing."""
    if torch.cuda.is_available():
        devices = []
        for i in range(torch.cuda.device_count()):
            p = torch.cuda.get_device_properties(i)
            free, total = torch.cuda.mem_get_info(i)
            devices.append({"id": f"cuda:{i}", "name": p.name, "total_gb": round(total / 2**30, 1),
                            "free_gb": round(free / 2**30, 1)})
        return {"cuda": True, "devices": devices, "torch": torch.__version__, "hint": None}
    if torch.version.cuda is None:
        hint = "This installation has the CPU build of PyTorch. Run the installer again to get the NVIDIA build."
    else:
        hint = "No usable NVIDIA GPU found. Update the NVIDIA driver, then restart the app."
    return {"cuda": False, "devices": [], "torch": torch.__version__, "cpu": platform.processor() or "CPU",
            "hint": hint}


def speed_up() -> None:
    if torch.cuda.is_available():
        torch.backends.cuda.matmul.allow_tf32 = True
        torch.backends.cudnn.benchmark = True
