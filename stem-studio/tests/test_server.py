import json
import threading
import time
from pathlib import Path

import httpx
import numpy as np
import pytest
import soundfile as sf
from fastapi.testclient import TestClient

from stemstudio.server import create_app

H = {"X-Stem-Studio": "1"}
SETTINGS = {"stems": ["bass", "synth"], "device": "cpu", "midi": True}


@pytest.fixture
def client(tmp_path, fake_models):
    return TestClient(create_app(tmp_path / "out"), base_url="http://127.0.0.1")


def submit(client, tmp_path, song, settings=SETTINGS):
    sf.write(tmp_path / "Tune.wav", song.T, 44100, subtype="FLOAT")
    with open(tmp_path / "Tune.wav", "rb") as f:
        return client.post("/api/jobs", files={"file": f}, data={"settings": json.dumps(settings)}, headers=H)


def wait(client, job_id):
    for _ in range(1200):
        job = next(j for j in client.get("/api/jobs").json() if j["id"] == job_id)
        if job["state"] not in ("queued", "running"):
            return job
        time.sleep(0.1)
    raise AssertionError("job did not finish")


def test_full_round_trip(client, tmp_path, song):
    r = submit(client, tmp_path, song)
    assert r.status_code == 201
    job = r.json()["id"]
    assert wait(client, job)["state"] == "done"
    session = client.get(f"/api/jobs/{job}/session").json()
    assert [t["id"] for t in session["tracks"]] == ["bass", "synth", "residual"]

    pcm = np.frombuffer(client.get(f"/api/jobs/{job}/pcm?start=1000&frames=5000").content, np.int16).reshape(3, 2, 5000)
    # preview slices of all tracks sum to the mix (bass and synth are 0.1 each here)
    assert np.abs(pcm.sum(axis=0) / 32767 - song[:, 1000:6000]).max() < 3e-4
    assert client.get(f"/api/jobs/{job}/pcm?start={song.shape[1] + 5}&frames=100").content == b""
    assert client.get(f"/api/jobs/{job}/file/0/audio").status_code == 200
    assert client.get(f"/api/jobs/{job}/file/99/audio").status_code == 404
    assert client.get(f"/api/jobs/{job}/file/0/other").status_code == 404
    assert client.get(f"/api/jobs/{job}/chords").status_code == (200 if session["chords_midi"] else 404)

    # a restarted app finds the session again
    again = TestClient(create_app(tmp_path / "out"), base_url="http://127.0.0.1")
    assert [j["title"] for j in again.get("/api/jobs").json()] == ["Tune"]
    # removing it from the list keeps the files
    client.delete(f"/api/jobs/{job}", headers=H)
    assert client.get("/api/jobs").json() == []
    assert (tmp_path / "out" / "Tune" / "session.json").exists()


def test_bad_audio_reports_a_failure(client):
    r = client.post("/api/jobs", files={"file": ("x.wav", b"nope")}, data={"settings": json.dumps(SETTINGS)}, headers=H)
    job = wait(client, r.json()["id"])
    assert job["state"] == "failed" and job["message"]


def test_other_websites_are_locked_out(client):
    assert client.post("/api/jobs", files={"file": b""}).status_code == 403
    assert client.get("/api/info", headers={"Host": "evil.example"}).status_code == 403


def test_bad_requests(client, tmp_path, song):
    assert submit(client, tmp_path, song, {"stems": ["drums", "kick"]}).status_code == 422
    assert submit(client, tmp_path, song, {"nonsense": 1}).status_code == 422
    assert client.get("/api/jobs/unknown/session").status_code == 404


def test_page_and_info(client):
    assert "Stem Studio" in client.get("/").text
    info = client.get("/api/info").json()
    assert info["max_stems"] == 18 and len(info["stems"]) == 54


def test_plugin_job_reads_the_file_in_place(client, tmp_path, song):
    source = tmp_path / "Recorded.wav"
    sf.write(source, song.T, 44100, subtype="FLOAT")
    body = {"path": str(source), "title": "Verse", "settings": {**SETTINGS, "bpm": 128}}
    assert client.post("/api/jobs/local", json=body).status_code == 403  # header missing
    r = client.post("/api/jobs/local", json=body, headers=H)
    assert r.status_code == 201
    job = wait(client, r.json()["id"])
    assert job["state"] == "done" and job["title"] == "Verse"
    assert json.loads((Path(job["folder"]) / "session.json").read_text("utf-8"))["bpm"] == 128
    assert source.exists()  # the user's recording is not ours to delete

    assert client.post("/api/jobs/local", json={**body, "path": "Recorded.wav"}, headers=H).status_code == 404
    assert client.post("/api/jobs/local", json={**body, "settings": {"x": 1}}, headers=H).status_code == 422


def test_engine_announces_itself_and_leaves_when_unused(tmp_path, fake_models, monkeypatch):
    from stemstudio import app, models

    monkeypatch.setattr(models, "data_dir", lambda: tmp_path / "home")
    monkeypatch.setattr(app, "IDLE_SECONDS", 3)
    runner = threading.Thread(target=app.launch, kwargs={"out": tmp_path / "out", "engine": True})
    runner.start()
    file = tmp_path / "home" / "engine.json"
    deadline = time.monotonic() + 20
    while not file.exists() and time.monotonic() < deadline:
        time.sleep(0.05)
    port = json.loads(file.read_text("utf-8"))["port"]
    assert httpx.get(f"http://127.0.0.1:{port}/api/info", trust_env=False).json()["plugin_api"] == 1
    runner.join(30)
    assert not runner.is_alive() and not file.exists()
