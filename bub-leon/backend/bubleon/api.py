"""BUB LEON daemon: REST + WebSocket API for the Desktop Control Center and the shared MCP endpoint."""
from __future__ import annotations

import asyncio
import contextlib
import hmac
import json
import math
import mimetypes
from pathlib import Path

from fastapi import FastAPI, HTTPException, Request, WebSocket, WebSocketDisconnect
from fastapi.responses import FileResponse, JSONResponse, Response
from starlette.middleware.base import BaseHTTPMiddleware

from . import tools as T
from .host import capabilities as caps
from .mcp_server import build_server
from .service import BubLeonService

UI_DIR = Path(__file__).parent / "ui"


def _jsonable(o):
    if isinstance(o, float) and (math.isinf(o) or math.isnan(o)):
        return None
    if isinstance(o, dict):
        return {str(k): _jsonable(v) for k, v in o.items()}
    if isinstance(o, (list, tuple)):
        return [_jsonable(v) for v in o]
    return o


class SafeJSON(JSONResponse):
    def render(self, content) -> bytes:
        return json.dumps(_jsonable(content), default=str).encode()


def create_app(service: BubLeonService) -> FastAPI:
    T.bind(service)
    mcp = build_server(service)
    mcp_app = mcp.streamable_http_app(streamable_http_path="/mcp", host="127.0.0.1")

    @contextlib.asynccontextmanager
    async def lifespan(app: FastAPI):
        async with mcp_app.router.lifespan_context(mcp_app):
            yield

    app = FastAPI(title="BUB LEON – AI Plugin Producer", version="1.0.0", lifespan=lifespan,
                  default_response_class=SafeJSON, docs_url=None, redoc_url=None)

    class Auth(BaseHTTPMiddleware):
        async def dispatch(self, request: Request, call_next):
            path = request.url.path
            needs = path.startswith("/api/") or path.startswith("/mcp")
            if needs and path not in ("/api/health",):
                header = request.headers.get("authorization", "")
                token = header[7:] if header.lower().startswith("bearer ") else request.query_params.get("token", "")
                if not hmac.compare_digest(token, service.token):
                    return SafeJSON({"status": "error", "error_type": "auth", "message": "missing or invalid token"},
                                    status_code=401)
            # DNS-rebinding defence: only localhost Host headers are accepted.
            host = (request.headers.get("host") or "").split(":")[0]
            if host not in ("127.0.0.1", "localhost", "testserver", service.config.get("host")):
                return SafeJSON({"status": "error", "message": "host not allowed"}, status_code=403)
            return await call_next(request)

    app.add_middleware(Auth)

    @app.get("/api/health")
    def health():
        return {"status": "ok", "version": "1.0.0"}

    @app.get("/api/status")
    def status():
        return service.status()

    @app.get("/api/capabilities")
    def capabilities():
        return service.host_capabilities()

    @app.get("/api/capabilities.md", response_class=Response)
    def capabilities_md():
        return Response(caps.to_markdown(), media_type="text/markdown")

    @app.get("/api/tools")
    def list_tools():
        return {"tools": T.schemas()}

    @app.post("/api/tools/{name}")
    async def call(name: str, request: Request):
        try:
            args = await request.json() if await request.body() else {}
        except json.JSONDecodeError:
            raise HTTPException(400, "body must be JSON")
        if not isinstance(args, dict):
            raise HTTPException(400, "body must be a JSON object")
        client = request.headers.get("x-bubleon-client", "desktop")
        if client != "desktop":
            service.clients[client] = {"last_tool": name, "last_seen": __import__("time").time()}
        return await asyncio.to_thread(T.call_tool, service, name, args, client)

    @app.post("/api/command")
    async def command(body: dict):
        return await asyncio.to_thread(service.command, str(body.get("text", ""))[:500], bool(body.get("dry_run")))

    @app.get("/api/projects")
    def projects():
        return {"projects": service.store.list_projects()}

    @app.post("/api/projects/open")
    def open_project(body: dict):
        folder = service.guard.check(body["folder"])
        return {"project": service.store.load(folder).summary()}

    @app.get("/api/project/notes")
    def project_notes():
        p = service.store.current
        if not p:
            return {"tracks": {}}
        return {"tracks": {r: {"name": s.track.name, "color": s.color,
                               "notes": [[n.pitch, round(n.start, 3), round(n.length, 3), n.velocity]
                                         for n in s.track.notes]} for r, s in p.tracks.items()},
                "activity": p.arrangement.activity, "beats_per_bar": p.arrangement.beats_per_bar}

    @app.get("/api/files")
    def get_file(path: str):
        """Serve a project/sample file for preview (read-only, allowlisted paths, audio/MIDI/text only)."""
        p = service.guard.check(path)
        if not p.is_file():
            raise HTTPException(404)
        mt = mimetypes.guess_type(p.name)[0] or "application/octet-stream"
        if not (mt.startswith("audio/") or p.suffix.lower() in (".mid", ".md", ".json", ".wav", ".aif", ".aiff",
                                                                  ".flac", ".mp3", ".ogg")):
            raise HTTPException(415)
        return FileResponse(p, media_type=mt)

    @app.get("/api/samples/{sample_id}/audio")
    def sample_audio(sample_id: int):
        rec = service.library.get(sample_id)
        if not rec:
            raise HTTPException(404)
        p = service.guard.check(rec["path"])
        return FileResponse(p, media_type=mimetypes.guess_type(p.name)[0] or "audio/wav")

    @app.get("/api/samples/stats")
    def sample_stats():
        return service.library.stats()

    @app.get("/api/settings")
    def get_settings():
        return {"settings": service.config.data, "home": str(service.home),
                "mcp_url": f"http://127.0.0.1:{getattr(service, 'served_port', None) or service.config.get('port')}/mcp",
                "token_file": str(service.home / "api_token"),
                "midi_ports": __import__("bubleon.host.bridge", fromlist=["x"]).RtMidiTransport.available_ports()}

    @app.post("/api/settings")
    def set_settings(body: dict):
        allowed = {"midi_in_port", "midi_out_port", "plugin_udp_port", "dry_run_default", "cubase_exe"}
        for k, v in body.items():
            if k not in allowed:
                raise HTTPException(400, f"setting {k} cannot be changed here")
            service.config.set(k, v)
        return {"settings": service.config.data, "note": "MIDI port changes apply after restart."}

    @app.post("/api/permissions/grant")
    def grant(body: dict):
        """User action from the desktop UI only (requires the local token); never exposed as an MCP tool."""
        p = service.guard.grant(body["folder"], body.get("kind", "samples"))
        return {"granted": str(p), "settings": service.config.data}

    @app.post("/api/permissions/revoke")
    def revoke(body: dict):
        key = {"samples": "sample_roots", "read": "allowed_read_roots"}[body.get("kind", "samples")]
        roots = [r for r in service.config.get(key) if r != body["folder"]]
        service.config.set(key, roots)
        return {"settings": service.config.data}

    @app.get("/api/log")
    def txlog(n: int = 200):
        return {"entries": service.txlog.tail(min(n, 2000)), "unfinished": service.txlog.unfinished()}

    @app.post("/api/backup")
    def backup():
        return {"backup": str(service.store.backup())}

    @app.websocket("/ws")
    async def ws(socket: WebSocket):
        if not hmac.compare_digest(socket.query_params.get("token", ""), service.token):
            await socket.close(code=4401)
            return
        await socket.accept()
        queue: asyncio.Queue = asyncio.Queue(maxsize=500)
        loop = asyncio.get_running_loop()

        def listener(ev: dict) -> None:
            with contextlib.suppress(asyncio.QueueFull, RuntimeError):
                loop.call_soon_threadsafe(queue.put_nowait, ev)

        service.listeners.append(listener)
        try:
            while True:
                try:
                    ev = await asyncio.wait_for(queue.get(), timeout=0.25)
                    await socket.send_text(json.dumps(_jsonable(ev), default=str))
                except asyncio.TimeoutError:
                    plugin = service.host.plugin.primary() if service.host.plugin else None
                    await socket.send_text(json.dumps(_jsonable({
                        "type": "tick", "midi_remote": service.host.connected, "meters": plugin,
                        "position": service.host.bridge.mirror.transport_position if service.host.bridge else None,
                        "clients": service.clients})))
        except (WebSocketDisconnect, RuntimeError):
            pass
        finally:
            service.listeners.remove(listener)

    # The MCP app's own route is "/mcp"; adopt its routes so the endpoint lives at exactly /mcp.
    for route in mcp_app.routes:
        app.router.routes.append(route)

    @app.get("/{path:path}")
    def ui(path: str):
        if not UI_DIR.exists():
            return SafeJSON({"status": "ok", "message": "UI not built. Run `npm run build` in desktop/."})
        f = (UI_DIR / path).resolve()
        if path and f.is_file() and f.is_relative_to(UI_DIR.resolve()):
            return FileResponse(f)
        # The token is injected for the same-origin UI only: other origins cannot read this response (no CORS
        # headers), DNS rebinding is blocked by the Host check, and framing is forbidden.
        html = (UI_DIR / "index.html").read_text(encoding="utf-8").replace("__BUBLEON_TOKEN__", service.token)
        return Response(html, media_type="text/html", headers={
            "X-Frame-Options": "DENY", "Cache-Control": "no-store",
            "Content-Security-Policy": "default-src 'self'; connect-src 'self' ws://127.0.0.1:* ws://localhost:*; "
                                       "img-src 'self' data:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; "
                                       "frame-ancestors 'none'"})

    return app
