"""Desktop shell: a native window (WebView2 on Windows) around the local server."""
from __future__ import annotations

import json
import logging
import os
import shutil
import socket
import threading
import time
import webbrowser
from pathlib import Path

import uvicorn

from . import __version__, models
from .server import create_app, load_output

log = logging.getLogger(__name__)
IDLE_SECONDS = 600  # the plugin's engine leaves, and frees its memory, after this long unused


def _announce(port: int) -> Path:
    """Tell the VST3 plugin where this server listens."""
    file = models.data_dir() / "engine.json"
    file.parent.mkdir(parents=True, exist_ok=True)
    draft = file.with_name(f"engine-{os.getpid()}.tmp")
    draft.write_text(json.dumps({"port": port, "pid": os.getpid(), "version": __version__}), encoding="utf-8")
    draft.replace(file)
    return file


def _withdraw(file: Path) -> None:
    try:
        if json.loads(file.read_text("utf-8"))["pid"] == os.getpid():
            file.unlink()
    except (OSError, ValueError, KeyError, TypeError):
        pass  # already replaced by another instance


def _wait_until_idle(app, thread: threading.Thread) -> None:
    while thread.is_alive():
        thread.join(1)
        if app.state.studio.busy():
            app.state.last_request = time.monotonic()
        elif time.monotonic() - app.state.last_request > IDLE_SECONDS:
            return


def launch(port: int = 0, browser: bool = False, out: Path | None = None, engine: bool = False) -> int:
    """`engine`: no window at all, only the server for the VST3 plugin."""
    from .__main__ import default_output

    sock = socket.socket()
    sock.bind(("127.0.0.1", port))
    url = f"http://127.0.0.1:{sock.getsockname()[1]}/"
    holder: dict = {}

    webview = None
    if not browser and not engine:
        try:
            import webview
        except ImportError:
            log.warning("pywebview is not installed, using the browser")

    def pick(current: str) -> str | None:
        kind = webview.FileDialog.FOLDER if hasattr(webview, "FileDialog") else webview.FOLDER_DIALOG
        result = holder["window"].create_file_dialog(kind, directory=current)
        return result[0] if result else None

    app = create_app(out or load_output(default_output()), pick if webview else None)
    server = uvicorn.Server(uvicorn.Config(app, log_level="warning"))
    thread = threading.Thread(target=server.run, kwargs={"sockets": [sock]}, daemon=True)
    thread.start()
    while not server.started and thread.is_alive():
        time.sleep(0.05)
    announced = _announce(sock.getsockname()[1]) if thread.is_alive() else None
    print(f"Stem Studio is running at {url}", flush=True)

    if webview:
        try:
            if hasattr(webview, "settings"):
                webview.settings["ALLOW_DOWNLOADS"] = True  # the MIDI links; off by default
            holder["window"] = webview.create_window("Stem Studio", url, width=1440, height=900,
                                                     min_size=(980, 640), background_color="#17181b")
            webview.start()
        except Exception:
            log.exception("No app window available, using the browser")
            webview = None
    if engine:
        _wait_until_idle(app, thread)
    elif not webview:
        webbrowser.open(url)
        try:
            while thread.is_alive():
                thread.join(1)
        except KeyboardInterrupt:
            pass
    if announced:
        _withdraw(announced)  # first, so that the plugin does not send a new job to a closing app
    # Let a running job notice the shutdown so it removes its unfinished folder.
    studio = app.state.studio
    for job in list(studio.jobs.values()):
        job.stop.set()
    deadline = time.monotonic() + 20
    while any(j.state == "running" for j in studio.jobs.values()) and time.monotonic() < deadline:
        time.sleep(0.1)
    server.should_exit = True
    shutil.rmtree(studio.uploads, ignore_errors=True)
    return 0
