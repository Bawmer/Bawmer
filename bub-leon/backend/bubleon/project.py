"""Project state manager: the editable production model, versioned on disk with undo."""
from __future__ import annotations

import json
import re
import shutil
import threading
import time
import uuid
from dataclasses import asdict, dataclass, field
from pathlib import Path

from .engine.arrangement import Arrangement
from .engine.midifile import CC, Marker, Note, PitchBend, Song, Track, write_song
from .engine.theory import parse_key

ROLE_COLORS = {"drums": "#FF3B6B", "percussion": "#FF7A59", "bass": "#8A2BE2", "sub": "#5B2BB5",
               "chords": "#00D1FF", "pad": "#3D7BFF", "stab": "#00E5B0", "pluck": "#6BFFB8", "arp": "#22E1FF",
               "lead": "#B44DFF", "counter": "#D58CFF", "fx": "#FFC857", "atmos": "#7C8AA5"}
# Initial gain staging (fader dB) — the kick/drum bus is the 0 dB reference; leaves master headroom.
DEFAULT_MIX = {"drums": (-6.0, 0), "percussion": (-14.0, 0), "bass": (-10.0, 0), "sub": (-12.0, 0),
               "chords": (-16.0, 0), "pad": (-20.0, 0), "stab": (-16.0, 10), "pluck": (-17.0, 15),
               "arp": (-19.0, -20), "lead": (-13.0, 0), "counter": (-18.0, -15), "fx": (-20.0, 0),
               "atmos": (-22.0, 0)}
MAX_UNDO = 50


def slugify(s: str) -> str:
    s = re.sub(r"[^A-Za-z0-9]+", "_", s).strip("_")
    return s[:48] or "project"


@dataclass
class ProjectSpec:
    name: str
    genre: str
    bpm: float
    key: str
    time_signature: tuple[int, int] = (4, 4)
    minutes: float = 5.0
    seed: int = 1
    mode: str = "detailed"
    moods: list[str] = field(default_factory=list)
    progression: str = "i-VI-III-VII"
    chord_bars: int = 2
    drum_style: str = "four_on_floor"
    bass_style: str = "rolling"
    swing: float = 0.0
    lead_density: float = 0.55
    roles: list[str] = field(default_factory=list)
    params: dict[str, dict] = field(default_factory=dict)       # per-role generator parameters
    role_seeds: dict[str, int] = field(default_factory=dict)    # per-role reseed offsets
    use_sample_library: bool = False
    prompt: str = ""


@dataclass
class TrackState:
    role: str
    track: Track
    color: str
    instrument: dict = field(default_factory=dict)
    mix: dict = field(default_factory=dict)       # intended {"volume_db":..,"pan":..}
    muted: bool = False


@dataclass
class Project:
    id: str
    spec: ProjectSpec
    arrangement: Arrangement
    tracks: dict[str, TrackState]
    samples: dict[str, dict] = field(default_factory=dict)   # category -> sample record (+ stem path)
    version: int = 1
    created: float = field(default_factory=time.time)
    exports: list[dict] = field(default_factory=list)
    notes: list[str] = field(default_factory=list)
    markers: list[dict] = field(default_factory=list)        # user markers {"bar": 1-based, "name": str}

    # ------------------------------------------------------------ serialisation
    def to_dict(self) -> dict:
        def tr(t: Track) -> dict:
            return {"name": t.name, "channel": t.channel, "program": t.program,
                    "notes": [[n.pitch, round(n.start, 5), round(n.length, 5), n.velocity] for n in t.notes],
                    "ccs": [[c.controller, round(c.time, 5), c.value] for c in t.ccs],
                    "bends": [[b.time, b.value] for b in t.bends]}
        return {
            "format": "bubleon.project/1", "id": self.id, "version": self.version, "created": self.created,
            "spec": asdict(self.spec), "arrangement": self.arrangement.to_dict(),
            "tracks": {r: {"role": s.role, "color": s.color, "instrument": s.instrument, "mix": s.mix,
                           "muted": s.muted, "track": tr(s.track)} for r, s in self.tracks.items()},
            "samples": self.samples, "exports": self.exports, "notes": self.notes, "markers": self.markers,
        }

    @staticmethod
    def from_dict(d: dict) -> "Project":
        spec = d["spec"]
        spec["time_signature"] = tuple(spec.get("time_signature", (4, 4)))
        tracks = {}
        for r, s in d["tracks"].items():
            t = s["track"]
            track = Track(t["name"], t.get("channel", 0), [Note(*n) for n in t["notes"]],
                          [CC(*c) for c in t["ccs"]], [PitchBend(*b) for b in t.get("bends", [])], t.get("program"))
            tracks[r] = TrackState(s["role"], track, s["color"], s.get("instrument", {}), s.get("mix", {}),
                                   s.get("muted", False))
        return Project(d["id"], ProjectSpec(**spec), Arrangement.from_dict(d["arrangement"]), tracks,
                       d.get("samples", {}), d.get("version", 1), d.get("created", time.time()),
                       d.get("exports", []), d.get("notes", []), d.get("markers", []))

    def summary(self) -> dict:
        a = self.arrangement
        return {
            "id": self.id, "name": self.spec.name, "version": self.version, "genre": self.spec.genre,
            "bpm": self.spec.bpm, "key": self.spec.key, "time_signature": list(self.spec.time_signature),
            "seed": self.spec.seed, "total_bars": a.total_bars,
            "duration_s": round(a.total_bars * a.beats_per_bar * 60 / self.spec.bpm, 1),
            "sections": [{"name": s.name, "kind": s.kind, "start_bar": s.start_bar + 1, "bars": s.bars,
                          "energy": s.energy, "color": s.color} for s in a.sections],
            "tracks": [{"role": r, "name": s.track.name, "notes": len(s.track.notes), "cc_events": len(s.track.ccs),
                        "color": s.color, "instrument": s.instrument, "mix": s.mix, "muted": s.muted}
                       for r, s in self.tracks.items()],
            "samples": {k: {"name": v.get("name"), "pack": v.get("pack"), "stem": v.get("stem")}
                        for k, v in self.samples.items()},
            "exports": self.exports[-5:],
        }

    def to_song(self) -> Song:
        key = parse_key(self.spec.key)
        bpb = self.arrangement.beats_per_bar
        markers = [Marker(s.start_bar * bpb, s.name) for s in self.arrangement.sections]
        markers += [Marker((m["bar"] - 1) * bpb, m["name"]) for m in self.markers]
        markers.sort(key=lambda m: m.time)
        return Song(self.spec.bpm, tuple(self.spec.time_signature), key.key_signature(),
                    [s.track for s in self.tracks.values()], markers)


class ProjectStore:
    """<workspace>/<slug>/project.json + versions/ + midi/ + stems/ + reports/ ; nothing is overwritten."""

    def __init__(self, workspace: Path):
        self.workspace = Path(workspace)
        self.workspace.mkdir(parents=True, exist_ok=True)
        self._lock = threading.RLock()
        self.current: Project | None = None
        self.folder: Path | None = None

    def new_folder(self, name: str) -> Path:
        base = self.workspace / slugify(name)
        folder, k = base, 2
        while folder.exists():
            folder = Path(f"{base}_{k}")
            k += 1
        for sub in ("versions", "midi", "stems", "reports", "captures"):
            (folder / sub).mkdir(parents=True, exist_ok=True)
        return folder

    def attach(self, project: Project, folder: Path) -> None:
        with self._lock:
            self.current, self.folder = project, folder
            self._write_version()

    def _write_version(self) -> None:
        assert self.current and self.folder
        data = json.dumps(self.current.to_dict(), separators=(",", ":"))
        vpath = self.folder / "versions" / f"v{self.current.version:04d}.json"
        if not vpath.exists():
            vpath.write_text(data, encoding="utf-8")
        tmp = self.folder / "project.json.tmp"
        tmp.write_text(data, encoding="utf-8")
        tmp.replace(self.folder / "project.json")
        versions = sorted((self.folder / "versions").glob("v*.json"))
        for old in versions[:-MAX_UNDO]:
            old.unlink()

    def commit(self, note: str) -> int:
        """Persist the current in-memory state as a new version."""
        with self._lock:
            assert self.current
            self.current.version += 1
            self.current.notes.append(f"v{self.current.version}: {note}")
            self._write_version()
            return self.current.version

    def undo(self) -> Project:
        with self._lock:
            if not self.current or not self.folder:
                raise RuntimeError("no project loaded")
            versions = sorted((self.folder / "versions").glob("v*.json"))
            older = [v for v in versions if int(v.stem[1:]) < self.current.version]
            if not older:
                raise RuntimeError("nothing to undo")
            prev = Project.from_dict(json.loads(older[-1].read_text(encoding="utf-8")))
            # The undone state becomes the newest version (history is never destroyed).
            prev.version = self.current.version + 1
            prev.notes.append(f"v{prev.version}: undo to v{int(older[-1].stem[1:])}")
            self.current = prev
            self._write_version()
            return prev

    def load(self, folder: str | Path) -> Project:
        folder = Path(folder)
        data = json.loads((folder / "project.json").read_text(encoding="utf-8"))
        with self._lock:
            self.current, self.folder = Project.from_dict(data), folder
        return self.current

    def list_projects(self) -> list[dict]:
        out = []
        for pj in sorted(self.workspace.glob("*/project.json"), key=lambda p: p.stat().st_mtime, reverse=True):
            try:
                d = json.loads(pj.read_text(encoding="utf-8"))
                out.append({"folder": str(pj.parent), "name": d["spec"]["name"], "version": d.get("version"),
                            "genre": d["spec"]["genre"], "bpm": d["spec"]["bpm"], "key": d["spec"]["key"]})
            except (OSError, KeyError, json.JSONDecodeError):
                continue
        return out

    def export_midi(self, per_track: bool = True) -> dict:
        """Write <slug>_vNNNN.mid (+ per-track files). Never overwrites an existing file."""
        with self._lock:
            p, folder = self.current, self.folder
            assert p and folder
            stem = f"{slugify(p.spec.name)}_v{p.version:04d}"
            full = folder / "midi" / f"{stem}.mid"
            k = 2
            while full.exists():
                full = folder / "midi" / f"{stem}_{k}.mid"
                k += 1
            full.write_bytes(write_song(p.to_song()))
            files = {"full": str(full), "tracks": {}}
            if per_track:
                tdir = folder / "midi" / full.stem
                tdir.mkdir(exist_ok=True)
                for role, ts in p.tracks.items():
                    song = p.to_song()
                    song.tracks = [ts.track]
                    tf = tdir / f"{slugify(ts.track.name)}.mid"
                    tf.write_bytes(write_song(song))
                    files["tracks"][role] = str(tf)
            p.exports.append({"version": p.version, "midi": str(full), "time": time.time()})
            (folder / "project.json").write_text(json.dumps(p.to_dict(), separators=(",", ":")), encoding="utf-8")
            return files

    def backup(self) -> Path:
        with self._lock:
            assert self.folder
            dest = self.folder.parent / f"{self.folder.name}_backup_{time.strftime('%Y%m%d_%H%M%S')}"
            shutil.copytree(self.folder, dest)
            return dest


def new_project_id() -> str:
    return uuid.uuid4().hex[:12]
