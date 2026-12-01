"""MCP server exposing the BUB LEON tool registry to OpenAI Codex and Anthropic Claude Code.

Two transports, one state:
* Streamable HTTP at http://127.0.0.1:47800/mcp, served by the BUB LEON daemon (`bubleon serve`).
  Both Codex and Claude Code connect to this one endpoint, so they share the same project, sample
  index and Cubase connection. Requires `Authorization: Bearer <token>`.
* stdio (`bubleon mcp-stdio`): a thin proxy that forwards every tool call to the running daemon, for
  clients configured with a command instead of a URL. It never holds state of its own.
"""
from __future__ import annotations

import functools
import inspect
import time
import typing
from typing import Any

import anyio
from mcp.server.mcpserver import Context, MCPServer
from mcp.types import ToolAnnotations

from . import tools as T

INSTRUCTIONS = """BUB LEON connects you to Steinberg Cubase 16 and a local music-production engine.
Workflow: get_host_capabilities -> create_project / generate_full_song -> (user imports the MIDI file into
Cubase) -> verify_project -> apply_initial_mix -> mixer/transport edits -> export_mixdown/analyze_mix ->
apply_mix_corrections (only after the user approves, confirm=true).
Every result has a `status`. Only `verified` means Cubase confirmed the value. `indirect` means a file was
produced that the user imports. `unsupported` means Cubase offers no documented interface for that action:
tell the user and suggest the manual alternative included in the message. Never present unverified results
as done. Destructive actions need confirm=true after explicit user approval. Use dry_run to preview."""


def _client_name(ctx: Context | None) -> str:
    try:
        params = ctx.session.client_params  # type: ignore[union-attr]
        info = getattr(params, "client_info", None) or getattr(params, "clientInfo", None)
        return f"{info.name}/{info.version}"
    except Exception:  # noqa: BLE001 - client info is optional metadata
        return "mcp-client"


def _wrap(service, fn, remote: Any | None = None):
    name = fn.__name__
    hints = typing.get_type_hints(fn, include_extras=True)      # resolve string annotations of tools.py
    sig = inspect.signature(fn)
    sig = sig.replace(parameters=[p.replace(annotation=hints.get(p.name, p.annotation))
                                  for p in sig.parameters.values()])
    params = list(sig.parameters.values()) + [
        inspect.Parameter("ctx", inspect.Parameter.KEYWORD_ONLY, annotation=Context, default=None)]

    @functools.wraps(fn)
    async def wrapper(*args, ctx: Context | None = None, **kwargs):
        bound = sig.bind(*args, **kwargs)
        client = _client_name(ctx)
        if service is not None:
            service.clients[client] = {"last_tool": name, "last_seen": time.time()}
        call_args = {k: v for k, v in bound.arguments.items()}
        if remote is not None:
            return await remote(name, call_args, client)
        return await anyio.to_thread.run_sync(lambda: T.call_tool(service, name, call_args, client))

    wrapper.__signature__ = sig.replace(parameters=params)   # type: ignore[attr-defined]
    wrapper.__annotations__ = {**{k: v for k, v in hints.items() if k != "return"}, "ctx": Context,
                               "return": dict}
    del wrapper.__wrapped__                                   # schema comes from __signature__
    return wrapper


def build_server(service=None, remote=None) -> MCPServer:
    server = MCPServer(name="bubleon", title="BUB LEON – AI Plugin Producer", version="1.0.0",
                       instructions=INSTRUCTIONS)
    for fn in T.TOOLS:
        ro = fn.__name__ in T.READ_ONLY
        server.add_tool(_wrap(service, fn, remote), name=fn.__name__, description=inspect.getdoc(fn),
                        annotations=ToolAnnotations(readOnlyHint=ro, destructiveHint=fn.__name__ in (
                            "save_project", "undo_operation", "transport_record", "apply_mix_corrections"),
                            openWorldHint=False),
                        structured_output=False)
    return server


def run_stdio_proxy(base_url: str, token: str) -> None:
    """stdio MCP server whose tools forward to the daemon's REST endpoint."""
    import httpx

    async def remote(name: str, args: dict, client: str) -> dict:
        async with httpx.AsyncClient(timeout=T.TIMEOUTS.get(name, 60) + 10) as http:
            try:
                r = await http.post(f"{base_url}/api/tools/{name}", json=args,
                                    headers={"Authorization": f"Bearer {token}", "X-BubLeon-Client": client})
            except httpx.HTTPError as e:
                return {"status": "not_connected", "message": f"BUB LEON daemon not reachable at {base_url} ({e}). "
                        "Start it with `bubleon serve` or the desktop app."}
            if r.status_code == 401:
                return {"status": "error", "error_type": "auth", "message": "Token rejected by the daemon."}
            return r.json()

    build_server(None, remote).run("stdio")
