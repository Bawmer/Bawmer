"""Command line: `bubleon serve | mcp-stdio | generate | analyze | scan | grant | install-midi-remote |
mcp-config | capabilities | doctor`."""
from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
from pathlib import Path

from .security import Config, default_home, load_or_create_token

REPO_ROOT = Path(__file__).resolve().parents[2]


def _print(obj) -> None:
    print(json.dumps(obj, indent=2, default=str))


def cmd_serve(a) -> None:
    import uvicorn

    from .api import create_app
    from .service import BubLeonService
    svc = BubLeonService(Path(a.home) if a.home else None, enable_bridge=not a.no_bridge)
    host = svc.config.get("host")
    port = a.port or int(svc.config.get("port"))
    svc.served_port = port
    print(f"BUB LEON daemon on http://{host}:{port}  (MCP: http://{host}:{port}/mcp)")
    print(f"Token file: {svc.home / 'api_token'}")
    if svc.bridge_error:
        print(f"Cubase bridge: offline — {svc.bridge_error}")
    uvicorn.run(create_app(svc), host=host, port=port, log_level="warning")


def cmd_mcp_stdio(a) -> None:
    from .mcp_server import run_stdio_proxy
    cfg = Config(Path(a.home) if a.home else None)
    token = load_or_create_token(cfg.home)
    run_stdio_proxy(a.url or f"http://127.0.0.1:{cfg.get('port')}", token)


def _service(a):
    from .service import BubLeonService
    return BubLeonService(Path(a.home) if a.home else None, enable_bridge=False, enable_plugin_link=False)


def cmd_generate(a) -> None:
    svc = _service(a)
    o = {k: v for k, v in dict(bpm=a.bpm, key=a.key, genre=a.genre, minutes=a.minutes, seed=a.seed,
                               mode=a.mode).items() if v is not None}
    r = svc.create_project(a.prompt, o, render_preview_audio=a.preview)
    _print({k: r[k] for k in ("status", "message", "folder", "midi", "preview", "report")} |
           {"sections": [f"{s['start_bar']}: {s['name']} ({s['bars']})" for s in r["project"]["sections"]]})


def cmd_analyze(a) -> None:
    svc = _service(a)
    folder = str(Path(a.file).resolve().parent)
    roots = svc.config.get("allowed_read_roots")
    if folder not in roots:   # CLI use = explicit user action on this file's folder
        svc.config.set("allowed_read_roots", roots + [folder])
    r = svc.analyze_mix(a.file, a.genre, a.reference)
    rep = r["report"]
    rep.pop("spectrum", None)
    rep.pop("short_term_curve", None)
    _print(rep)


def cmd_grant(a) -> None:
    from .security import PathGuard
    p = PathGuard(Config(Path(a.home) if a.home else None)).grant(a.folder, a.kind)
    print(f"granted ({a.kind}): {p}")


def cmd_scan(a) -> None:
    svc = _service(a)
    svc.guard.grant(a.folder, "samples")
    r = svc.library.scan(Path(a.folder), progress=lambda i, n, name: print(f"\r[{i + 1}/{n}] {name[:60]:60}",
                                                                           end="", file=sys.stderr))
    print(file=sys.stderr)
    _print(r | {"stats": svc.library.stats()["by_category"]})


def midi_remote_target() -> Path:
    docs = Path(os.environ.get("USERPROFILE", Path.home())) / "Documents"
    return docs / "Steinberg" / "Cubase" / "MIDI Remote" / "Driver Scripts" / "Local" / "BubLeon" / "Bridge"


def cmd_install_midi_remote(a) -> None:
    src = REPO_ROOT / "cubase" / "midi-remote" / "BubLeon" / "Bridge" / "BubLeon_Bridge.js"
    if not src.exists():
        src = Path(__file__).parent / "data" / "BubLeon_Bridge.js"
    dest = Path(a.dest) if a.dest else midi_remote_target()
    dest.mkdir(parents=True, exist_ok=True)
    target = dest / src.name
    if target.exists() and not a.force:
        print(f"{target} exists; use --force to replace it (a .bak copy is kept).")
        return
    if target.exists():
        shutil.copy2(target, target.with_suffix(".js.bak"))
    shutil.copy2(src, target)
    print(f"Installed {target}\nIn Cubase: Studio > MIDI Remote Manager > Reload Scripts, then add the "
          "'BubLeon Bridge' surface (ports: 'BUB LEON Bridge In' / 'BUB LEON Bridge Out').")


def cmd_mcp_config(a) -> None:
    cfg = Config(Path(a.home) if a.home else None)
    url = f"http://127.0.0.1:{cfg.get('port')}/mcp"
    token_file = cfg.home / "api_token"
    exe = Path(sys.executable)
    print("# --- OpenAI Codex (~/.codex/config.toml) — shared HTTP endpoint")
    print('[mcp_servers.bubleon]\nurl = "%s"\nbearer_token_env_var = "BUBLEON_TOKEN"\n' % url)
    print("# --- OpenAI Codex — stdio proxy alternative")
    print('[mcp_servers.bubleon]\ncommand = "%s"\nargs = ["-m", "bubleon", "mcp-stdio"]\n' % exe.as_posix())
    print("# --- Claude Code (HTTP, shared endpoint)")
    print(f'claude mcp add --transport http bubleon {url} --header "Authorization: Bearer $BUBLEON_TOKEN"\n')
    print("# --- Claude Code (stdio proxy)")
    print(f'claude mcp add bubleon -- "{exe}" -m bubleon mcp-stdio\n')
    print(f"# Token: set BUBLEON_TOKEN to the contents of {token_file}")


def cmd_capabilities(a) -> None:
    from .host.capabilities import to_markdown
    print(to_markdown())


def cmd_doctor(a) -> None:
    from .host.bridge import RtMidiTransport
    from .host.instruments import discover
    cfg = Config(Path(a.home) if a.home else None)
    ports = RtMidiTransport.available_ports()
    want = [cfg.get("midi_out_port"), cfg.get("midi_in_port")]
    checks = {
        "home": str(cfg.home), "python": sys.version.split()[0], "platform": sys.platform,
        "ffmpeg": shutil.which("ffmpeg"), "midi_ports": ports,
        "bridge_ports_present": {n: any(p.startswith(n) for p in ports.get("inputs", []) + ports.get("outputs", []))
                                 for n in want},
        "midi_remote_script_installed": (midi_remote_target() / "BubLeon_Bridge.js").exists(),
        "instruments": discover(),
    }
    _print(checks)


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(prog="bubleon", description="BUB LEON – AI Plugin Producer")
    ap.add_argument("--home", help=f"data folder (default {default_home()})")
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("serve", help="run the daemon (REST, WebSocket, MCP over HTTP)")
    s.add_argument("--port", type=int)
    s.add_argument("--no-bridge", action="store_true", help="do not open MIDI ports")
    s.set_defaults(fn=cmd_serve)
    s = sub.add_parser("mcp-stdio", help="stdio MCP proxy to the running daemon")
    s.add_argument("--url")
    s.set_defaults(fn=cmd_mcp_stdio)
    s = sub.add_parser("generate", help="generate a project offline")
    s.add_argument("prompt")
    for k, t in (("--bpm", float), ("--key", str), ("--genre", str), ("--minutes", float), ("--seed", int)):
        s.add_argument(k, type=t)
    s.add_argument("--mode", choices=["fast", "detailed"])
    s.add_argument("--preview", action="store_true")
    s.set_defaults(fn=cmd_generate)
    s = sub.add_parser("analyze", help="analyse an audio file")
    s.add_argument("file")
    s.add_argument("--genre")
    s.add_argument("--reference")
    s.set_defaults(fn=cmd_analyze)
    s = sub.add_parser("scan", help="grant + scan a sample folder")
    s.add_argument("folder")
    s.set_defaults(fn=cmd_scan)
    s = sub.add_parser("grant", help="grant folder access (samples|read)")
    s.add_argument("folder")
    s.add_argument("--kind", choices=["samples", "read"], default="samples")
    s.set_defaults(fn=cmd_grant)
    s = sub.add_parser("install-midi-remote", help="copy the Cubase MIDI Remote script")
    s.add_argument("--dest")
    s.add_argument("--force", action="store_true")
    s.set_defaults(fn=cmd_install_midi_remote)
    sub.add_parser("mcp-config", help="print Codex / Claude Code MCP configuration").set_defaults(fn=cmd_mcp_config)
    sub.add_parser("capabilities", help="print the capability matrix").set_defaults(fn=cmd_capabilities)
    sub.add_parser("doctor", help="environment diagnostics").set_defaults(fn=cmd_doctor)
    a = ap.parse_args(argv)
    a.fn(a)


if __name__ == "__main__":
    main()
