"""`bubleon-producer` command line."""
from __future__ import annotations

import argparse
import importlib.util
import json
import sys

from . import __version__, install
from .config import load as load_config, ensure_dirs
from .live_client import LiveClient, LiveError

HOOKUP = """\
Claude Code:
  claude mcp add --scope user bubleon -- uvx bubleon-producer serve --client claude-code

Codex (~/.codex/config.toml):
  [mcp_servers.bubleon]
  command = "uvx"
  args = ["bubleon-producer", "serve", "--client", "codex"]
"""


def _ok(flag: bool) -> str:
    return "OK  " if flag else "FAIL"


def cmd_doctor(args) -> int:
    cfg = load_config()
    ensure_dirs(cfg)
    print(f"Bubleon Producer {__version__} · Python {sys.version.split()[0]}")
    print(f"  data dir: {cfg.dir}")
    print(f"  autonomy: {cfg.autonomy} (plan threshold {cfg.plan_threshold})")
    print("\nPython packages")
    for mod in ("mcp", "numpy", "scipy", "soundfile", "pyloudnorm", "librosa"):
        print(f"  [{_ok(importlib.util.find_spec(mod) is not None)}] {mod}")
    for mod, extra in (("demucs", "[stems]"), ("essentia", "[mir]")):
        found = importlib.util.find_spec(mod) is not None
        print(f"  [{'OK  ' if found else 'opt '}] {mod} {'' if found else '(install extra ' + extra + ')'}")

    print("\nRemote Script")
    dest = install.installed_path()
    print(f"  [{_ok(dest.exists())}] installed at {dest}")
    if dest.exists() and not install.is_current():
        print("  [WARN] installed copy is out of date → run `bubleon-producer install-script`")
    print("  Live → Settings → Link, Tempo & MIDI → Control Surface: BubleonProducer")
    dev = install.devices_dir() / "BLP Capture.amxd"
    print(f"  [{'OK  ' if dev.exists() else 'opt '}] BLP Capture device {dev if dev.exists() else '(install-script installs it)'}")
    for p in install.live_log_paths():
        print(f"  Live log: {p}")

    print("\nConnection")
    client = LiveClient(cfg.host, cfg.port, client_id="doctor", client_name="doctor", timeout=5)
    rc = 0
    try:
        hs = client.connect()
        caps = (hs.get("capabilities") or {}).get("caps", {})
        print(f"  [OK  ] connected to {cfg.host}:{cfg.port} · Live {hs.get('live_version')} · "
              f"Live Python {hs.get('python')} · script {hs.get('script_version')}")
        missing = sorted(k for k, v in caps.items() if not v)
        print(f"  [{_ok(caps.get('song.undo_grouping', False))}] undo grouping (begin/end_undo_step)")
        print(f"  capabilities: {sum(caps.values())} available, missing: {missing or 'none'}")
        splice = (hs.get("capabilities") or {}).get("splice", {})
        mode = splice.get("mode")
        if mode == "browser":
            print(f"  Splice: browser node ({splice.get('root')})")
        elif cfg.splice_folder:
            print(f"  Splice: local download folder {cfg.splice_folder}")
        else:
            print("  Splice: no browser node; set splice_folder in config.toml to index downloads")
        chain = client.call("device.chain", {"track": "master"}).get("devices", [])
        names = [d["name"] for d in chain]
        cap = [i for i, n in enumerate(names) if "blp capture" in n.lower()]
        if cap:
            last = cap[0] == len(names) - 1
            print(f"  capture: BLP Capture on Main ({'last — good' if last else 'NOT last: move it to the end'})")
        else:
            print("  capture: fallback (BL·CAPTURE resampling track) — add BLP Capture to Main for clean undo history")
        lease = client.call("lease.status")
        print(f"  lease: {'free' if lease.get('free') else 'held by ' + str(lease.get('holder'))}")
    except LiveError as e:
        rc = 1
        print(f"  [FAIL] {e.message}")
    finally:
        client.close()

    print("\nClient hookup\n" + HOOKUP)
    return rc


def cmd_install(args) -> int:
    dest = install.install()
    print(f"Installed Remote Script to {dest}")
    if not args.no_devices:
        cfg = load_config()
        for f in install.install_devices(cfg.udp_port, cfg.udp_device_port):
            print(f"Installed {f.name} to {f.parent}")
        print("Drop 'BLP Capture' LAST on the Main track (User Library › Presets › Audio Effects › "
              "Max Audio Effect › Bubleon). Live Standard without Max: capture uses a BL·CAPTURE track instead.")
    print("Restart Live (or re-select the control surface), then choose BubleonProducer in\n"
          "Settings → Link, Tempo & MIDI → Control Surface.")
    return 0


def cmd_build_m4l(args) -> int:
    from pathlib import Path
    from .m4l import write_devices
    cfg = load_config()
    for f in write_devices(Path(args.out), cfg.udp_port, cfg.udp_device_port):
        print(f"wrote {f}")
    return 0


def cmd_serve(args) -> int:
    from .server import serve
    serve(client=args.client)
    return 0


def cmd_debug(args) -> int:
    cfg = load_config()
    params = json.loads(args.params) if args.params else {}
    client = LiveClient(cfg.host, cfg.port, client_id=args.client_id, client_name=args.client_id)
    try:
        if args.method != "hello":
            client.connect()
            out = client.call(args.method, params)
        else:
            out = client.connect()
        print(json.dumps(out, indent=2, ensure_ascii=False))
        return 0
    except LiveError as e:
        print(json.dumps(e.to_dict(), indent=2), file=sys.stderr)
        return 1
    finally:
        client.close()


def cmd_index(args) -> int:
    print("Library indexing ships in milestone 3 (see docs/MILESTONES.md).")
    return 2


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="bubleon-producer", description="Bubleon Producer for Ableton Live")
    ap.add_argument("--version", action="version", version=__version__)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("serve", help="run the MCP server on stdio")
    s.add_argument("--client", default=None, help="client name shown in Live (claude-code, codex, …)")
    s.set_defaults(fn=cmd_serve)
    ins = sub.add_parser("install-script", help="copy the Remote Script (and M4L devices) into Live's User Library")
    ins.add_argument("--no-devices", action="store_true", help="skip the Max for Live devices")
    ins.set_defaults(fn=cmd_install)
    bm = sub.add_parser("build-m4l", help="generate the BLP Capture .maxpat/.amxd")
    bm.add_argument("--out", default="m4l")
    bm.set_defaults(fn=cmd_build_m4l)
    sub.add_parser("doctor", help="check installation and connection").set_defaults(fn=cmd_doctor)
    i = sub.add_parser("index", help="index sample libraries")
    i.add_argument("scope", nargs="?", default="all")
    i.set_defaults(fn=cmd_index)
    d = sub.add_parser("debug", help="developer tools")
    dsub = d.add_subparsers(dest="debug_cmd", required=True)
    ds = dsub.add_parser("send", help="send one JSON-RPC method to the Remote Script")
    ds.add_argument("method")
    ds.add_argument("params", nargs="?", default=None, help="JSON object")
    ds.add_argument("--client-id", default="debug")
    ds.set_defaults(fn=cmd_debug)
    args = ap.parse_args(argv)
    return args.fn(args)


if __name__ == "__main__":
    raise SystemExit(main())
