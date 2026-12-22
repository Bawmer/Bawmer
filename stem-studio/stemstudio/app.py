"""Desktop shell: a native window (WebView2 on Windows) around the local server."""
from __future__ import annotations

import logging
import socket
import threading
import time
import webbrowser
from pathlib import Path

import uvicorn

from .server import create_app, load_output

log = logging.getLogger(__name__)


def launch(port: int = 0, browser: bool = False, out: Path | None = None) -> int:
    from .__main__ import default_output

    sock = socket.socket()
    sock.bind(("127.0.0.1", port))
    url = f"http://127.0.0.1:{sock.getsockname()[1]}/"
    holder: dict = {}

    webview = None
    if not browser:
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
    print(f"Stem Studio is running at {url}", flush=True)

    if webview:
        try:
            holder["window"] = webview.create_window("Stem Studio", url, width=1440, height=900,
                                                     min_size=(980, 640), background_color="#17181b")
            webview.start()
        except Exception:
            log.exception("No app window available, using the browser")
            webview = None
    if not webview:
        webbrowser.open(url)
        try:
            while thread.is_alive():
                thread.join(1)
        except KeyboardInterrupt:
            pass
    # Let a running job notice the shutdown so it removes its unfinished folder.
    studio = app.state.studio
    for job in list(studio.jobs.values()):
        job.stop.set()
    deadline = time.monotonic() + 20
    while any(j.state == "running" for j in studio.jobs.values()) and time.monotonic() < deadline:
        time.sleep(0.1)
    server.should_exit = True
    return 0
