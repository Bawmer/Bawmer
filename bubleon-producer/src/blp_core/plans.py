"""Plan-first workflow: multi-change requests become a reviewable plan before running."""
from __future__ import annotations

import json
import time
import uuid
from dataclasses import dataclass, field, asdict
from pathlib import Path


@dataclass
class PlanStep:
    tool: str                 # a write tool name, e.g. "create_track"
    args: dict
    description: str = ""


@dataclass
class Plan:
    id: str
    title: str
    steps: list[PlanStep]
    created: float = field(default_factory=time.time)
    status: str = "proposed"      # proposed | applied | partial | failed | discarded
    results: list[dict] = field(default_factory=list)
    meta: dict = field(default_factory=dict)

    @property
    def undo_count(self) -> int:
        return len(self.steps)

    def affected_tracks(self) -> list[str]:
        seen: list[str] = []
        for s in self.steps:
            for key in ("track", "name"):
                v = s.args.get(key)
                if key == "name" and s.tool != "create_track":
                    continue
                if v is not None and str(v) not in seen:
                    seen.append(str(v))
        return seen

    def summary(self) -> dict:
        return {
            "plan_id": self.id,
            "title": self.title,
            "status": self.status,
            "changes": [{"n": i + 1, "tool": s.tool, "what": s.description or _describe(s)}
                        for i, s in enumerate(self.steps)],
            "affected_tracks": self.affected_tracks(),
            "undo_count": self.undo_count,
            "next": f"Show this plan to the user. After they approve, call apply_plan(plan_id='{self.id}').",
        }


def _describe(s: PlanStep) -> str:
    keys = ", ".join(f"{k}={v!r}" for k, v in list(s.args.items())[:4])
    return f"{s.tool}({keys})"


class PlanStore:
    def __init__(self, root: Path):
        self.root = root
        self.root.mkdir(parents=True, exist_ok=True)
        self._mem: dict[str, Plan] = {}

    def create(self, title: str, steps: list[dict], meta: dict | None = None) -> Plan:
        plan = Plan(id="pl_" + uuid.uuid4().hex[:10], title=title,
                    steps=[PlanStep(tool=s["tool"], args=dict(s.get("args", {})),
                                    description=s.get("description", "")) for s in steps],
                    meta=meta or {})
        self.save(plan)
        return plan

    def save(self, plan: Plan) -> None:
        self._mem[plan.id] = plan
        (self.root / f"{plan.id}.json").write_text(json.dumps(asdict(plan), indent=1, default=str),
                                                   encoding="utf-8")

    def get(self, plan_id: str) -> Plan | None:
        if plan_id in self._mem:
            return self._mem[plan_id]
        p = self.root / f"{plan_id}.json"
        if not p.exists():
            return None
        raw = json.loads(p.read_text(encoding="utf-8"))
        raw["steps"] = [PlanStep(**s) for s in raw["steps"]]
        plan = Plan(**raw)
        self._mem[plan_id] = plan
        return plan


class WriteGate:
    """In ``plan`` autonomy, refuse a burst of loose writes larger than the threshold.

    Loose write calls inside ``window_s`` of each other count as one request. Writes
    executed from an approved plan bypass the gate.
    """

    def __init__(self, autonomy: str, threshold: int, window_s: float, clock=time.monotonic):
        self.autonomy = autonomy
        self.threshold = threshold
        self.window_s = window_s
        self.clock = clock
        self._count = 0
        self._last = -1e9

    def check(self) -> str | None:
        if self.autonomy != "plan":
            return None
        now = self.clock()
        if now - self._last > self.window_s:
            self._count = 0
        if self._count >= self.threshold:
            return (f"autonomy=plan: more than {self.threshold} changes in one request need a plan. "
                    "Call propose_plan(title, steps) with the remaining changes, show it to the user, "
                    "then apply_plan(plan_id) after approval.")
        return None

    def record(self) -> None:
        now = self.clock()
        if now - self._last > self.window_s:
            self._count = 0
        self._count += 1
        self._last = now

    def reset(self) -> None:
        self._count = 0
