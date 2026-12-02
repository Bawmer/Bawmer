"""Loudness target profiles and spectral balance target ranges."""

PROFILES = {
    "streaming": {"lufs": -14.0, "lufs_tol": 1.0, "true_peak": -1.0},
    "loud-streaming": {"lufs": -9.0, "lufs_tol": 1.0, "true_peak": -1.0},
    "club": {"lufs": -7.5, "lufs_tol": 0.5, "true_peak": -0.5},
}

# Percent of 20 Hz–20 kHz power per band for a balanced modern mix (broad, genre-neutral).
BAND_TARGETS = {
    "sub": (8.0, 20.0),
    "low": (22.0, 38.0),
    "low_mid": (16.0, 26.0),
    "mid": (12.0, 24.0),
    "presence": (4.0, 12.0),
    "air": (2.0, 9.0),
}


def resolve_profile(name: str, custom: dict | None = None) -> dict:
    if name == "custom":
        base = {"lufs": -12.0, "lufs_tol": 1.0, "true_peak": -1.0}
        base.update(custom or {})
        return base
    if name not in PROFILES:
        raise KeyError(f"unknown profile {name!r}; have {sorted(PROFILES)} or 'custom'")
    return dict(PROFILES[name])
