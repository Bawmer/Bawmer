"""Background job queue for long tasks (analysis, stems, captures)."""
from __future__ import annotations

import threading
import time
import traceback
import uuid
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from typing import Any, Callable


@dataclass
class Job:
    id: str
    kind: str
    status: str = "queued"     # queued | running | done | failed
    progress: float = 0.0
    message: str = ""
    result: Any = None
    error: str | None = None
    created: float = field(default_factory=time.time)
    finished: float | None = None

    def view(self, with_result: bool = False) -> dict:
        d = {"job_id": self.id, "kind": self.kind, "status": self.status,
             "progress": round(self.progress, 3), "message": self.message}
        if self.error:
            d["error"] = self.error
        if with_result and self.status == "done":
            d["result"] = self.result
        return d


class JobQueue:
    def __init__(self, workers: int = 2):
        self._pool = ThreadPoolExecutor(max_workers=workers, thread_name_prefix="blp-job")
        self._jobs: dict[str, Job] = {}
        self._lock = threading.Lock()

    def submit(self, kind: str, fn: Callable[[Callable[[float, str], None]], Any]) -> Job:
        job = Job(id="job_" + uuid.uuid4().hex[:10], kind=kind)
        with self._lock:
            self._jobs[job.id] = job

        def progress(p: float, msg: str = "") -> None:
            job.progress = max(0.0, min(1.0, p))
            if msg:
                job.message = msg

        def run() -> None:
            job.status = "running"
            try:
                job.result = fn(progress)
                job.status, job.progress = "done", 1.0
            except Exception as e:
                job.status = "failed"
                job.error = f"{type(e).__name__}: {e}"
                job.message = traceback.format_exc(limit=3)
            job.finished = time.time()

        self._pool.submit(run)
        return job

    def get(self, job_id: str) -> Job | None:
        return self._jobs.get(job_id)
