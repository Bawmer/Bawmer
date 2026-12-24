"""Local HTTP API behind the app window. Listens on 127.0.0.1 only."""
from __future__ import annotations

import json
import logging
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
import soundfile as sf
from fastapi import FastAPI, File, Form, HTTPException, Request, Response, UploadFile
from fastapi.responses import FileResponse, JSONResponse
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel

from . import __version__, gpu, models, pipeline, stems

log = logging.getLogger(__name__)
STATIC = Path(__file__).parent / "static"
HEADER = "x-stem-studio"
PLUGIN_API = 1  # raised when the VST3 plugin and this server stop understanding each other


@dataclass
class Job:
    id: str
    title: str
    settings: pipeline.Settings
    source: Path
    owned: bool = True  # source is our temporary copy and is deleted afterwards
    state: str = "queued"  # queued, running, done, failed, cancelled
    progress: float = 0.0
    message: str = "Waiting"
    folder: Path | None = None
    stop: threading.Event = field(default_factory=threading.Event)

    def public(self) -> dict:
        return {"id": self.id, "title": self.title, "state": self.state, "progress": round(self.progress, 4),
                "message": self.message, "stems": len(self.settings.stems) if self.settings else None,
                "folder": str(self.folder) if self.folder else None}

    def discard_source(self) -> None:
        if self.owned:
            self.source.unlink(missing_ok=True)


class LocalFile(BaseModel):
    """A job from the VST3 plugin, which runs on this computer and can name the file directly."""
    path: str
    title: str
    settings: dict = {}


class Studio:
    """Runs jobs one after the other: two songs at once would only fight over GPU memory."""

    def __init__(self, out: Path):
        self.config_path = models.data_dir() / "config.json"
        self.out = out
        self.jobs: dict[str, Job] = {}
        self.lock = threading.Lock()
        self.queue: queue.Queue[Job] = queue.Queue()
        # One folder per process: the app and the plugin's engine may run at the same time.
        self.uploads = Path(tempfile.mkdtemp(prefix="stemstudio-"))
        self.restore()
        threading.Thread(target=self._work, daemon=True, name="separator").start()

    def restore(self) -> None:
        """Earlier sessions of the current output folder, oldest first."""
        found = []
        if self.out.is_dir():
            for file in self.out.glob("*/session.json"):
                try:
                    found.append((file.stat().st_mtime, file.parent, json.loads(file.read_text("utf-8"))["title"]))
                except (OSError, ValueError, KeyError, TypeError):
                    log.warning("Skipping unreadable session %s", file)
        known = {j.folder for j in self.jobs.values()}
        for _, folder, title in sorted(found, key=lambda f: f[0]):
            if folder not in known:
                job = Job(uuid.uuid4().hex, title, None, None, False, "done", 1.0, "Done", folder)
                self.jobs[job.id] = job

    def set_output(self, folder: Path) -> None:
        folder.mkdir(parents=True, exist_ok=True)
        probe = folder / f".write-test-{uuid.uuid4().hex}"
        probe.touch()
        probe.unlink()
        with self.lock:
            self.out = folder
            self.jobs = {k: j for k, j in self.jobs.items() if j.state != "done"}
            self.restore()
        self.config_path.parent.mkdir(parents=True, exist_ok=True)
        self.config_path.write_text(json.dumps({"output": str(folder)}), encoding="utf-8")

    def busy(self) -> bool:
        return any(j.state in ("queued", "running") for j in list(self.jobs.values()))

    def add(self, job: Job) -> None:
        with self.lock:
            self.jobs[job.id] = job
        self.queue.put(job)

    def _work(self) -> None:
        gpu.speed_up()
        while True:
            job = self.queue.get()
            if job.stop.is_set():
                job.discard_source()
                continue
            job.state = "running"

            def progress(f: float, message: str) -> None:
                job.progress, job.message = f, message

            try:
                session = pipeline.run(job.source, job.title, self.out, job.settings, progress, job.stop)
                job.folder = Path(session["folder"])
                job.progress, job.message, job.state = 1.0, "Done", "done"
            except pipeline.Cancelled:
                job.message, job.state = "Cancelled", "cancelled"
            except (ValueError, RuntimeError, OSError) as e:
                log.exception("Job failed")
                job.message, job.state = str(e) or type(e).__name__, "failed"
            except Exception as e:
                log.exception("Job failed")
                job.message, job.state = f"Unexpected error: {e}", "failed"
            finally:
                job.discard_source()


def load_output(default: Path) -> Path:
    try:
        return Path(json.loads((models.data_dir() / "config.json").read_text("utf-8"))["output"])
    except (OSError, ValueError, KeyError, TypeError):
        return default


def create_app(out: Path, pick_folder=None) -> FastAPI:
    app = FastAPI(title="Stem Studio", version=__version__, docs_url=None, redoc_url=None, openapi_url=None)
    studio = Studio(out)
    app.state.studio = studio
    app.state.last_request = time.monotonic()

    @app.middleware("http")
    async def local_only(request: Request, call_next):
        # The Host check defeats DNS rebinding; the custom header forces a CORS preflight, which
        # is never granted, so other websites open in a browser cannot start or cancel jobs.
        if request.url.hostname not in ("127.0.0.1", "localhost"):
            return JSONResponse({"detail": "Forbidden"}, 403)
        if request.method not in ("GET", "HEAD") and HEADER not in request.headers:
            return JSONResponse({"detail": "Forbidden"}, 403)
        app.state.last_request = time.monotonic()
        response = await call_next(request)
        response.headers["Cache-Control"] = "no-store"
        return response

    def find(job_id: str) -> Job:
        job = studio.jobs.get(job_id)
        if job is None:
            raise HTTPException(404, "This session no longer exists.")
        return job

    def session_of(job_id: str) -> tuple[Path, dict]:
        job = find(job_id)
        if job.state != "done":
            raise HTTPException(409, "This session is not finished.")
        try:
            return job.folder, json.loads((job.folder / "session.json").read_text("utf-8"))
        except (OSError, ValueError):
            raise HTTPException(410, "The session folder was moved or deleted.") from None

    @app.get("/api/info")
    def info() -> dict:
        return {
            "version": __version__, "plugin_api": PLUGIN_API, "gpu": gpu.info(), "max_stems": stems.MAX_STEMS, "presets": stems.PRESETS,
            "members": stems.MEMBERS, "output": str(studio.out), "can_pick_folder": pick_folder is not None,
            "stems": [{"id": s.id, "label": s.label, "group": s.group, "midi": s.midi is not None,
                       "color": pipeline.COLORS[s.group],
                       "ready": not models.missing(stems.required_heads([s.id]))} for s in stems.STEMS.values()],
        }

    @app.get("/api/jobs")
    def jobs() -> list[dict]:
        return [j.public() for j in reversed(list(studio.jobs.values()))]

    @app.post("/api/jobs", status_code=201)
    def create(file: UploadFile = File(...), settings: str = Form("{}")) -> dict:
        try:
            parsed = pipeline.Settings(**json.loads(settings))
        except (ValueError, TypeError) as e:
            raise HTTPException(422, str(e)) from None
        name = Path((file.filename or "Untitled").replace("\\", "/")).name
        job_id = uuid.uuid4().hex
        source = studio.uploads / (job_id + pipeline.safe_name(Path(name).suffix or ".wav"))
        try:
            with open(source, "wb") as f:
                shutil.copyfileobj(file.file, f, 1 << 20)
        except OSError as e:
            source.unlink(missing_ok=True)
            raise HTTPException(507, f"The file could not be stored: {e}") from None
        job = Job(job_id, Path(name).stem or "Untitled", parsed, source)
        studio.add(job)
        return job.public()

    @app.post("/api/jobs/local", status_code=201)
    def create_local(body: LocalFile) -> dict:
        try:
            parsed = pipeline.Settings(**body.settings)
        except (ValueError, TypeError) as e:
            raise HTTPException(422, str(e)) from None
        source = Path(body.path)
        if not source.is_absolute() or not source.is_file():
            raise HTTPException(404, "The audio file no longer exists.")
        job = Job(uuid.uuid4().hex, body.title or source.stem, parsed, source, owned=False)
        studio.add(job)
        return job.public()

    @app.delete("/api/jobs/{job_id}")
    def remove(job_id: str) -> dict:
        """Cancel an active job, or take a finished one off the list. Never deletes audio."""
        job = find(job_id)
        if job.state in ("queued", "running"):
            job.stop.set()
            if job.state == "queued":
                job.state, job.message = "cancelled", "Cancelled"
        else:
            with studio.lock:
                studio.jobs.pop(job_id, None)
        return {"ok": True}

    @app.get("/api/jobs/{job_id}/session")
    def session(job_id: str) -> dict:
        return session_of(job_id)[1]

    @app.get("/api/jobs/{job_id}/pcm")
    def pcm(job_id: str, start: int = 0, frames: int = 88200) -> Response:
        """All tracks of one time slice: int16, per track left block then right block."""
        folder, data = session_of(job_id)
        if start < 0 or not 0 < frames <= 480000:
            raise HTTPException(422, "Bad range")
        frames = max(0, min(frames, data["samples"] - start))
        out = np.zeros((len(data["tracks"]), 2, frames), np.int16)
        if frames:
            for i, track in enumerate(data["tracks"]):
                try:
                    with sf.SoundFile(folder / track["file"]) as f:
                        f.seek(start)
                        block = f.read(frames, dtype="float32", always_2d=True).T
                except (sf.LibsndfileError, OSError):
                    raise HTTPException(410, f"{track['label']} is missing from the session folder.") from None
                out[i, :, : block.shape[1]] = np.clip(block * 32767, -32768, 32767)
        return Response(out.tobytes(), media_type="application/octet-stream")

    @app.get("/api/jobs/{job_id}/file/{index}/{kind}")
    def download(job_id: str, index: int, kind: str) -> FileResponse:
        folder, data = session_of(job_id)
        tracks = data["tracks"]
        return send(folder, tracks[index].get({"audio": "file", "midi": "midi"}.get(kind, ""))
                    if 0 <= index < len(tracks) else None)

    @app.get("/api/jobs/{job_id}/chords")
    def download_chords(job_id: str) -> FileResponse:
        folder, data = session_of(job_id)
        return send(folder, data.get("chords_midi"))

    def send(folder: Path, relative: str | None) -> FileResponse:
        path = (folder / relative).resolve() if relative else None
        if path is None or not path.is_relative_to(folder.resolve()) or not path.is_file():
            raise HTTPException(404, "File not found")
        return FileResponse(path, filename=path.name)

    @app.post("/api/jobs/{job_id}/reveal")
    def reveal(job_id: str) -> dict:
        folder, _ = session_of(job_id)
        if sys.platform == "win32":
            os.startfile(folder)  # noqa: S606 - our own output folder
        else:
            opener = "open" if sys.platform == "darwin" else "xdg-open"
            try:
                subprocess.Popen([opener, str(folder)])
            except OSError:
                raise HTTPException(501, f"Open this folder yourself: {folder}") from None
        return {"ok": True}

    @app.post("/api/output")
    def output() -> dict:
        if pick_folder is None:
            raise HTTPException(501, "Start with --out to change the folder in browser mode.")
        chosen = pick_folder(str(studio.out))
        if chosen:
            try:
                studio.set_output(Path(chosen))
            except OSError:
                raise HTTPException(422, "Stem Studio cannot write to that folder.") from None
        return {"output": str(studio.out)}

    app.mount("/", StaticFiles(directory=STATIC, html=True))
    return app
