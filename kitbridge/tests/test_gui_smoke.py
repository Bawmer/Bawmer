"""Headless GUI smoke test: load -> preview -> reorder -> export."""
import os

import pytest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
QtWidgets = pytest.importorskip("PySide6.QtWidgets")

from kitbridge.adg import read_adg  # noqa: E402
from kitbridge.model import KitStatus  # noqa: E402
from kitbridge.settings import Settings  # noqa: E402
from conftest import fake_group, make_wav  # noqa: E402


@pytest.fixture(scope="module")
def qapp():
    app = QtWidgets.QApplication.instance() or QtWidgets.QApplication([])
    from kitbridge.gui.theme import apply_dark
    apply_dark(app)
    return app


def wait(app, worker):
    while worker.isRunning() or not worker.isFinished():
        app.processEvents()
        worker.wait(20)
    app.processEvents()


def test_window_flow(qapp, tmp_path, template_path):
    from kitbridge.gui.app import MainWindow
    make_wav(tmp_path / "in" / "Samples" / "Kick.wav")
    make_wav(tmp_path / "in" / "Samples" / "Snare.wav")
    (tmp_path / "in" / "Kit.mxgrp").write_bytes(fake_group([r"Samples\Kick.wav", r"Samples\Snare.wav"]))
    s = Settings(output_dir=str(tmp_path / "out"), ni_library_paths=[], template_path=str(template_path))
    w = MainWindow(s)
    w.show()
    w.add_paths([tmp_path / "in"])
    wait(qapp, w.worker)
    assert w.queue.topLevelItemCount() == 1
    kit = w.kits[0]
    assert w.grid.kit is kit
    assert w.grid.buttons[0].pad.name == "Kick"
    w.grid._moved(0, 5)                       # drag Kick from A1 to A6
    assert w.grid.buttons[0].pad is None and w.grid.buttons[5].pad.name == "Kick"
    w.export(w.kits)
    wait(qapp, w.worker)
    assert kit.status == KitStatus.OK
    root = read_adg(kit.output)
    names = [(b.find("Name/UserName").get("Value"), 128 - int(b.find("BranchInfo/ReceivingNote").get("Value")))
             for b in root.iter("DrumBranch")]
    assert names == [("Snare", 37), ("Kick", 41)]
    assert "Done: 1 OK" in w.logview.toPlainText()
    if os.environ.get("KITBRIDGE_SCREENSHOT"):
        w.resize(1280, 820)
        w.grab().save(os.environ["KITBRIDGE_SCREENSHOT"])
    w.close()
