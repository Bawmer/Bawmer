"""Personal sample library: recursive scan, analysis, SQLite index, search, selection.

Original files are opened read-only and are never modified, moved or deleted.
"""
from __future__ import annotations

import json
import math
import os
import sqlite3
import threading
import time
from pathlib import Path
from typing import Callable, Iterable

import numpy as np

from ..audio.io import AUDIO_EXTS, read_audio
from .classify import CATEGORIES, classify
from .features import compute_features

SCHEMA = """
CREATE TABLE IF NOT EXISTS samples (
    id INTEGER PRIMARY KEY,
    path TEXT UNIQUE NOT NULL,
    root TEXT NOT NULL,
    pack TEXT NOT NULL,
    name TEXT NOT NULL,
    size INTEGER, mtime REAL,
    category TEXT, confidence REAL, class_source TEXT,
    duration REAL, sample_rate INTEGER, channels INTEGER,
    peak_db REAL, rms_db REAL, centroid REAL, low_ratio REAL, high_ratio REAL,
    transient REAL, decay REAL, bpm REAL, bpm_conf REAL, musical_key TEXT, key_conf REAL, tonalness REAL,
    vector TEXT,
    favorite INTEGER DEFAULT 0, excluded INTEGER DEFAULT 0,
    error TEXT, analysed_at REAL
);
CREATE INDEX IF NOT EXISTS idx_samples_cat ON samples(category);
CREATE INDEX IF NOT EXISTS idx_samples_pack ON samples(pack);
CREATE TABLE IF NOT EXISTS packs (name TEXT PRIMARY KEY, preferred INTEGER DEFAULT 0, excluded INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS roots (path TEXT PRIMARY KEY, added_at REAL);
"""

# Genre-specific preferences for drum one-shots (target centroid Hz, prefer low_ratio, max decay s).
_GENRE_PREFS = {
    "techno": {"kick": (220, 0.7, 0.45)}, "melodic techno": {"kick": (260, 0.65, 0.4)},
    "hardstyle": {"kick": (400, 0.55, 0.9)}, "afro house": {"kick": (300, 0.6, 0.35)},
    "house": {"kick": (300, 0.6, 0.35)}, "progressive house": {"kick": (300, 0.62, 0.35)},
    "trance": {"kick": (300, 0.62, 0.3)}, "drum and bass": {"kick": (350, 0.5, 0.25)},
    "hip-hop": {"kick": (250, 0.6, 0.5)}, "trap": {"kick": (200, 0.75, 0.9)},
}


class SampleLibrary:
    def __init__(self, db_path: str | Path):
        self.db_path = Path(db_path)
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._lock = threading.RLock()
        self._conn = sqlite3.connect(str(self.db_path), check_same_thread=False)
        self._conn.row_factory = sqlite3.Row
        self._conn.executescript(SCHEMA)
        self._conn.commit()

    # ---------------------------------------------------------------- scanning
    def roots(self) -> list[str]:
        with self._lock:
            return [r["path"] for r in self._conn.execute("SELECT path FROM roots ORDER BY path")]

    def add_root(self, root: str | Path) -> None:
        with self._lock:
            self._conn.execute("INSERT OR IGNORE INTO roots(path, added_at) VALUES (?, ?)", (str(root), time.time()))
            self._conn.commit()

    def scan(self, root: str | Path, progress: Callable[[int, int, str], None] | None = None,
             cancel: Callable[[], bool] | None = None, analyse: bool = True) -> dict:
        root = Path(root).resolve()
        if not root.is_dir():
            raise NotADirectoryError(str(root))
        self.add_root(root)
        files = [p for p in _walk(root) if p.suffix.lower() in AUDIO_EXTS]
        added = updated = skipped = failed = 0
        for i, path in enumerate(files):
            if cancel and cancel():
                break
            if progress:
                progress(i, len(files), path.name)
            st = path.stat()
            with self._lock:
                row = self._conn.execute("SELECT id, size, mtime FROM samples WHERE path=?", (str(path),)).fetchone()
            if row and row["size"] == st.st_size and abs((row["mtime"] or 0) - st.st_mtime) < 1e-3:
                skipped += 1
                continue
            rec = self._analyse_file(path, root, st, analyse)
            if rec.get("error"):
                failed += 1
            with self._lock:
                cols = ", ".join(rec)
                ph = ", ".join("?" for _ in rec)
                upd = ", ".join(f"{k}=excluded.{k}" for k in rec if k != "path")
                self._conn.execute(f"INSERT INTO samples ({cols}) VALUES ({ph}) ON CONFLICT(path) DO UPDATE SET {upd}",
                                   list(rec.values()))
                self._conn.execute("INSERT OR IGNORE INTO packs(name) VALUES (?)", (rec["pack"],))
                self._conn.commit()
            if row:
                updated += 1
            else:
                added += 1
        # Remove index entries (never files!) whose source no longer exists.
        removed = 0
        with self._lock:
            for r in self._conn.execute("SELECT id, path FROM samples WHERE root=?", (str(root),)).fetchall():
                if not os.path.exists(r["path"]):
                    self._conn.execute("DELETE FROM samples WHERE id=?", (r["id"],))
                    removed += 1
            self._conn.commit()
        return {"root": str(root), "files": len(files), "added": added, "updated": updated, "unchanged": skipped,
                "failed": failed, "removed_from_index": removed}

    def _analyse_file(self, path: Path, root: Path, st: os.stat_result, analyse: bool) -> dict:
        rel = path.relative_to(root)
        pack = rel.parts[0] if len(rel.parts) > 1 else root.name
        rec: dict = {"path": str(path), "root": str(root), "pack": pack, "name": path.name, "size": st.st_size,
                     "mtime": st.st_mtime, "analysed_at": time.time(), "error": None}
        feats = None
        if analyse:
            try:
                data, sr = read_audio(path, max_seconds=60)
                feats = compute_features(data, sr)
            except Exception as e:  # noqa: BLE001 - one bad file must not stop a scan
                rec["error"] = str(e)[:300]
        cat, conf, src = classify(path, feats, root)
        rec.update({"category": cat, "confidence": round(conf, 3), "class_source": src})
        if feats:
            rec.update({"duration": feats.duration_s, "sample_rate": feats.sample_rate, "channels": feats.channels,
                        "peak_db": feats.peak_db, "rms_db": feats.rms_db, "centroid": feats.centroid_hz,
                        "low_ratio": feats.low_ratio, "high_ratio": feats.high_ratio, "transient": feats.transient,
                        "decay": feats.decay_s, "bpm": feats.bpm, "bpm_conf": feats.bpm_confidence,
                        "musical_key": feats.key, "key_conf": feats.key_confidence, "tonalness": feats.tonalness,
                        "vector": json.dumps(feats.vector)})
        return rec

    # ---------------------------------------------------------------- queries
    def get(self, sample_id: int) -> dict | None:
        with self._lock:
            r = self._conn.execute("SELECT * FROM samples WHERE id=?", (sample_id,)).fetchone()
        return _row(r) if r else None

    def search(self, query: str = "", category: str | None = None, bpm: float | None = None,
               bpm_tolerance: float = 3.0, key: str | None = None, pack: str | None = None,
               favorites_only: bool = False, include_excluded: bool = False, limit: int = 50,
               offset: int = 0) -> list[dict]:
        sql, args = ["SELECT * FROM samples WHERE 1=1"], []
        if not include_excluded:
            sql.append("AND excluded=0 AND pack NOT IN (SELECT name FROM packs WHERE excluded=1)")
        if category:
            if category not in CATEGORIES:
                raise ValueError(f"unknown category {category!r}; valid: {', '.join(CATEGORIES)}")
            sql.append("AND category=?")
            args.append(category)
        if query:
            for word in query.lower().split():
                sql.append("AND (lower(name) LIKE ? OR lower(pack) LIKE ?)")
                args += [f"%{word}%", f"%{word}%"]
        if pack:
            sql.append("AND pack=?")
            args.append(pack)
        if favorites_only:
            sql.append("AND favorite=1")
        if bpm:
            sql.append("AND bpm IS NOT NULL AND (abs(bpm-?)<=? OR abs(bpm*2-?)<=? OR abs(bpm/2-?)<=?)")
            args += [bpm, bpm_tolerance] * 3
        if key:
            sql.append("AND musical_key=?")
            args.append(key)
        sql.append("ORDER BY favorite DESC, (pack IN (SELECT name FROM packs WHERE preferred=1)) DESC, "
                   "confidence DESC, name LIMIT ? OFFSET ?")
        args += [max(1, min(500, limit)), max(0, offset)]
        with self._lock:
            return [_row(r) for r in self._conn.execute(" ".join(sql), args)]

    def stats(self) -> dict:
        with self._lock:
            total = self._conn.execute("SELECT count(*) FROM samples").fetchone()[0]
            by_cat = {r[0]: r[1] for r in self._conn.execute(
                "SELECT category, count(*) FROM samples GROUP BY category ORDER BY 2 DESC")}
            packs = [dict(r) for r in self._conn.execute("SELECT * FROM packs ORDER BY name")]
        return {"total": total, "by_category": by_cat, "packs": packs, "roots": self.roots()}

    def set_flags(self, sample_id: int, favorite: bool | None = None, excluded: bool | None = None) -> dict:
        with self._lock:
            if favorite is not None:
                self._conn.execute("UPDATE samples SET favorite=? WHERE id=?", (int(favorite), sample_id))
            if excluded is not None:
                self._conn.execute("UPDATE samples SET excluded=? WHERE id=?", (int(excluded), sample_id))
            self._conn.commit()
        s = self.get(sample_id)
        if not s:
            raise KeyError(f"no sample {sample_id}")
        return s

    def set_pack(self, pack: str, preferred: bool | None = None, excluded: bool | None = None) -> None:
        with self._lock:
            self._conn.execute("INSERT OR IGNORE INTO packs(name) VALUES (?)", (pack,))
            if preferred is not None:
                self._conn.execute("UPDATE packs SET preferred=? WHERE name=?", (int(preferred), pack))
            if excluded is not None:
                self._conn.execute("UPDATE packs SET excluded=? WHERE name=?", (int(excluded), pack))
            self._conn.commit()

    def similar(self, sample_id: int, limit: int = 10, same_category: bool = True) -> list[dict]:
        base = self.get(sample_id)
        if not base or not base.get("vector"):
            return []
        v0 = np.array(base["vector"])
        cands = self.search(category=base["category"] if same_category else None, limit=500)
        scored = []
        for c in cands:
            if c["id"] == sample_id or not c.get("vector"):
                continue
            v = np.array(c["vector"])
            d = float(np.linalg.norm(v - v0) / math.sqrt(len(v)))
            scored.append((d, c))
        scored.sort(key=lambda t: t[0])
        return [dict(c, distance=round(d, 3)) for d, c in scored[:limit]]

    def pick(self, category: str, genre: str | None = None, descriptors: Iterable[str] = (),
             bpm: float | None = None, key: str | None = None, exclude_ids: Iterable[int] = (),
             seed: int = 0) -> dict | None:
        """Choose the best sample for a role, scored by genre preference and descriptors ("deeper", "punchy")."""
        cands = [c for c in self.search(category=category, bpm=bpm if category.endswith("loop") else None,
                                        limit=500) if c["id"] not in set(exclude_ids) and not c.get("error")]
        if not cands:
            return None
        prefs = _GENRE_PREFS.get((genre or "").lower(), {}).get(category)
        desc = {d.lower().strip(",.;") for d in descriptors}

        def score(c: dict) -> float:
            import math as _m
            s = 2.0 * (c.get("confidence") or 0) + (1.0 if c.get("favorite") else 0)
            cen = max(c.get("centroid") or 500, 20)
            genre_w = 0.4 if desc else 1.0   # explicit descriptors outrank genre defaults
            if prefs and c.get("centroid") is not None:
                tc, tl, td = prefs
                s -= abs(_m.log2(cen / tc)) * 0.8 * genre_w
                s += (c.get("low_ratio") or 0) * tl * genre_w
                if c.get("decay") is not None and c["decay"] > td:
                    s -= (c["decay"] - td) * 2 * genre_w
            if desc & {"deeper", "deep", "subby", "low", "lower"}:
                s += 2 * (c.get("low_ratio") or 0) - 1.5 * _m.log2(cen / 100)
            if desc & {"punchy", "punchier", "tight", "tighter", "snappy"}:
                s += 2 * (c.get("transient") or 0) - 2 * (c.get("decay") or 0.3)
            if desc & {"bright", "brighter", "crisp"}:
                s += 1.5 * _m.log2(cen / 1000)
            if desc & {"dark", "darker", "warm", "warmer"}:
                s -= 1.5 * _m.log2(cen / 1000)
            if desc & {"long", "longer", "boomy"}:
                s += min(1.5, c.get("decay") or 0)
            if key and c.get("musical_key") == key:
                s += 2
            # tiny deterministic jitter so equal candidates rotate with the seed
            s += ((hash((c["id"], seed)) % 1000) / 1000.0) * 0.05
            return s

        return max(cands, key=score)


def _walk(root: Path) -> Iterable[Path]:
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames[:] = [d for d in dirnames if not d.startswith(".")]
        for fn in filenames:
            if not fn.startswith("._"):
                yield Path(dirpath) / fn


def _row(r: sqlite3.Row) -> dict:
    d = dict(r)
    if d.get("vector"):
        d["vector"] = json.loads(d["vector"])
    d["favorite"] = bool(d.get("favorite"))
    d["excluded"] = bool(d.get("excluded"))
    return d
