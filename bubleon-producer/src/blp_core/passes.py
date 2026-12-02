"""Measured moves: capture → one change → recapture → compare → auto-guard."""
from __future__ import annotations

import time
from datetime import datetime
from typing import Any, Callable

from . import chains
from .live_client import LiveError
from .measure.compare import compare as compare_metrics

Progress = Callable[[float, str], None]


class MeasuredRunner:
    def __init__(self, producer, window: Any, profile: str, override_guard: bool = False):
        self.p = producer
        self.window = window
        self.profile = profile
        self.override_guard = override_guard
        self.records: list[dict] = []

    def capture(self, progress: Progress | None = None) -> dict:
        return self.p.capture_engine().capture(self.window, self.p.cfg.preroll_bars, progress)

    def run_move(self, move: dict, before: dict, progress: Progress | None = None) -> tuple[dict, dict]:
        """Apply ``move``; returns (record, current_capture)."""
        progress = progress or (lambda f, m="": None)
        try:
            res = self.p.call("batch", {"ops": move["ops"], "label": move["label"]})
        except LiveError as e:
            rec = {"label": move["label"], "why": move.get("why"), "ok": False, "error": e.message}
            self.p.journal.append("move", {"label": move["label"]}, ok=False, error=e.message,
                                  client=self.p.client_name)
            self.records.append(rec)
            return rec, before
        pending = [r for r in res.get("results", []) if (r.get("result") or {}).get("pending")]
        # Journal the move before recapturing: journal order must match Live's undo stack order.
        self.p.journal.append("move", {"label": move["label"], "kind": move.get("kind")},
                              {"diff": res.get("diff")}, undo_steps=1,
                              measurement_ids=[before["measurement_id"]], client=self.p.client_name)
        after = self.capture(lambda f, m="": progress(f, f"{move['label']}: {m}"))
        cmp = compare_metrics(before["metrics"], after["metrics"], self.profile, self.p.cfg.guard)
        rec = {"label": move["label"], "why": move.get("why"), "ok": True, "diff": res.get("diff"),
               "before_id": before["measurement_id"], "after_id": after["measurement_id"],
               "table": cmp["table"], "rows": cmp["rows"], "guard": cmp["guard"], "reverted": False,
               "kind": move.get("kind")}
        if pending:
            rec["note"] = "device load was asynchronous; parameters not applied"
        current = after
        if not cmp["guard"]["ok"] and not self.override_guard:
            rec["reverted"] = True
            rec["revert_method"] = self._revert(after, res)
            current = before  # state is back to `before`
        if rec["reverted"]:
            self.p.journal.append("auto_guard_revert", {"label": move["label"],
                                                        "violations": cmp["guard"]["violations"]},
                                  {"diff": f"reverted {move['label']}"},
                                  undo_steps=1,
                                  client=self.p.client_name)
        self.p.reports.add(rec)
        self.records.append(rec)
        return rec, current

    def _revert(self, after: dict, batch_result: dict) -> str:
        """Revert with the exact inverse batch (one undo step), never with song.undo: the user may
        have done something in Live during the real-time recapture, and undo would revert *that*."""
        inv = batch_result.get("inverse") or []
        if not inv:
            raise RuntimeError("move has no inverse; cannot auto-revert safely")
        self.p.call("batch", {"ops": inv, "label": "auto-guard revert"})
        return "inverse"


def _summary(rec: dict) -> dict:
    out = {k: rec.get(k) for k in ("label", "ok", "reverted", "why", "diff", "error", "note")}
    out["guard"] = (rec.get("guard") or {}).get("violations")
    out["table"] = rec.get("table")
    return {k: v for k, v in out.items() if v not in (None, [], "")}


def run_moves(producer, moves: list[dict], window: Any, profile: str, progress: Progress,
              override_guard: bool = False, before: dict | None = None,
              after_move: Callable[[MeasuredRunner, dict, dict, dict], list[dict]] | None = None) -> dict:
    """Run measured moves in order. ``after_move`` may return follow-up moves (e.g. limiter trim)."""
    runner = MeasuredRunner(producer, window, profile, override_guard)
    current = before or runner.capture(lambda f, m="": progress(0.05 * f, f"baseline: {m}"))
    first = current
    queue = list(moves)
    i = 0
    while queue:
        move = queue.pop(0)
        i += 1
        total = i + len(queue)
        base = 0.05 + 0.9 * (i - 1) / total
        rec, current = runner.run_move(move, current, lambda f, m="": progress(base + 0.9 / total * f, m))
        if after_move and rec.get("ok") and not rec.get("reverted"):
            queue.extend(after_move(runner, move, rec, current) or [])
    final = compare_metrics(first["metrics"], current["metrics"], profile, producer.cfg.guard)
    return {"moves": [_summary(r) for r in runner.records],
            "applied": sum(1 for r in runner.records if r.get("ok") and not r.get("reverted")),
            "reverted": sum(1 for r in runner.records if r.get("reverted")),
            "baseline_id": first["measurement_id"], "final_id": current["measurement_id"],
            "overall": final["table"], "guard": final["guard"],
            "revert_all": "revert_last(n=%d)" % sum(1 for r in runner.records if r.get("ok") and not r.get("reverted"))}


class ReportStore:
    """Session log of measured moves for mix_report."""

    def __init__(self, producer):
        self.p = producer
        self.root = producer.cfg.dir / "reports"
        self.root.mkdir(parents=True, exist_ok=True)
        self.records: list[dict] = []

    def add(self, rec: dict) -> None:
        self.records.append({"time": datetime.now().strftime("%H:%M:%S"), **rec})

    def markdown(self) -> tuple[str, str]:
        set_name = self.p.journal.set_name
        lines = [f"# Mix report — {set_name}", f"_{datetime.now():%Y-%m-%d %H:%M}_  ·  profile "
                 f"`{self.p.cfg.target_profile}`", ""]
        if not self.records:
            lines.append("No measured changes yet.")
        applied = [r for r in self.records if r.get("ok") and not r.get("reverted")]
        lines.append(f"**{len(applied)} applied**, {sum(1 for r in self.records if r.get('reverted'))} auto-reverted, "
                     f"{sum(1 for r in self.records if not r.get('ok'))} failed.\n")
        for n, r in enumerate(self.records, 1):
            status = "reverted by auto-guard" if r.get("reverted") else ("applied" if r.get("ok") else "failed")
            lines.append(f"## {n}. {r['label']} — {status} ({r['time']})")
            if r.get("why"):
                lines.append(f"*Why:* {r['why']}  ")
            if r.get("diff"):
                lines.append(f"*Change:* {r['diff']}  ")
            if r.get("guard") and r["guard"].get("violations"):
                lines.append(f"*Guard:* {'; '.join(r['guard']['violations'])}  ")
            if r.get("error"):
                lines.append(f"*Error:* {r['error']}  ")
            if r.get("table"):
                lines += ["", "```", r["table"], "```"]
            lines.append("")
        text = "\n".join(lines)
        path = self.root / f"{set_name}_{datetime.now():%Y-%m-%d_%H%M%S}.md"
        path.write_text(text, encoding="utf-8")
        return text, str(path)


# ================================================================== pass entry points

def master_moves(producer, metrics: dict, profile: str, chain_pref: str, options: list[str]) -> tuple[list, dict]:
    chain = producer.call("device.chain", {"track": "master"})["devices"]
    capture_idx = next((d["index"] for d in chain if "blp capture" in d["name"].lower()), None)
    insert_at = capture_idx if capture_idx is not None else len(chain)
    preferred = []
    if chain_pref != "stock":
        for name in producer.cfg.preferred_plugins:
            try:
                preferred.append(producer.call("browser.find", {"name": name, "roots": ["plugins"]}))
            except LiveError:
                pass
    moves = chains.plan_master(metrics, profile, insert_at, chain_pref=chain_pref, preferred=preferred,
                               options=options)
    ctx = {"insert_at": insert_at, "user_devices": [d["name"] for d in chain if d["index"] < insert_at],
           "preferred_found": [p["name"] for p in preferred if p.get("found")]}
    return moves, ctx


def limiter_followup(profile: str):
    state = {"trims": 0}

    def after_move(runner, move, rec, current):
        if move.get("kind") not in ("limiter", "limiter_trim") or state["trims"] >= 2:
            return []
        params = move["ops"][0]["params"]
        if move.get("kind") == "limiter":
            gain = chains.parse_db(next(p["display_value"] for p in params["params"] if p["param"] == "Gain"))
        else:
            gain = move["value_db"]
        chain = runner.p.call("device.chain", {"track": "master"})["devices"]
        lim = [d for d in chain if d["name"].lower().startswith("limiter")]
        if not lim:
            return []
        new = chains.limiter_trim(current["metrics"], profile, gain)
        if new is None:
            return []
        state["trims"] += 1
        return [{"label": f"Limiter gain trim → {new:+.1f} dB", "kind": "limiter_trim",
                 "why": f"measured {current['metrics'].get('integrated_lufs')} LUFS; correcting toward target",
                 "ops": [{"method": "device.set_param",
                          "params": {"track": "master", "device": lim[-1]["index"], "param": "Gain",
                                     "display_value": f"{new} dB"}}],
                 "value_db": new}]

    return after_move
