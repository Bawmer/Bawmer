from pathlib import Path

from bubleon.host.capabilities import MATRIX, to_markdown

ROOT = Path(__file__).resolve().parents[2]


def test_capabilities_md_matches_code():
    assert to_markdown() in (ROOT / "CAPABILITIES.md").read_text(encoding="utf-8")


def test_every_mcp_tool_has_a_capability_or_is_offline():
    from bubleon import tools
    host_tools = {"set_track_volume", "set_track_pan", "mute_track", "solo_track", "transport_play", "transport_stop",
                  "load_instrument", "select_preset", "add_insert_effect", "set_effect_parameter", "export_mixdown"}
    ops = {c.operation for c in MATRIX}
    assert host_tools <= ops | {t.__name__ for t in tools.TOOLS}
    assert all(c.status in ("native", "indirect", "plugin", "offline", "experimental", "unsupported") for c in MATRIX)
