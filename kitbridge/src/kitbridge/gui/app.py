"""KitBridge main window."""
from __future__ import annotations

import sys
from pathlib import Path

from PySide6.QtCore import QThread, QUrl, Qt, Signal
from PySide6.QtGui import QColor, QDesktopServices, QIcon
from PySide6.QtWidgets import (QAbstractItemView, QApplication, QFileDialog, QHBoxLayout, QHeaderView, QLabel,
                               QMainWindow, QMessageBox, QPlainTextEdit, QProgressBar, QPushButton, QSplitter,
                               QTreeWidget, QTreeWidgetItem, QVBoxLayout, QWidget)

from .. import __version__
from ..batch import BatchRunner
from ..model import Kit, KitStatus
from ..settings import Settings
from . import theme
from .padgrid import PadGrid
from .settings_dialog import SettingsDialog

STATUS_COLORS = {KitStatus.OK: theme.OK, KitStatus.MISSING: theme.WARN,
                 KitStatus.FAILED: theme.BAD, KitStatus.PENDING: theme.MUTED}


# --------------------------------------------------------------- workers

class LoadWorker(QThread):
    log = Signal(str)
    loaded = Signal(list)

    def __init__(self, runner: BatchRunner, paths: list[Path]):
        super().__init__()
        self.runner, self.paths = runner, paths

    def run(self):
        self.runner.log = self.log.emit
        try:
            kits = self.runner.load(self.paths)
        except Exception as e:  # noqa: BLE001
            self.log.emit(f"[FAILED] loading: {e}")
            kits = []
        self.loaded.emit(kits)


class ExportWorker(QThread):
    log = Signal(str)
    progress = Signal(int, int, object)

    def __init__(self, runner: BatchRunner, kits: list[Kit]):
        super().__init__()
        self.runner, self.kits = runner, kits
        self._cancel = False

    def cancel(self):
        self._cancel = True

    def run(self):
        self.runner.log = self.log.emit
        self.runner.export_all(self.kits, lambda i, n, k: self.progress.emit(i, n, k), lambda: self._cancel)


# ------------------------------------------------------------- drop zone

class DropZone(QLabel):
    dropped = Signal(list)

    def __init__(self):
        super().__init__("Drop Maschine groups (.mxgrp .mgrp .mxsnd)\nor folders of samples here")
        self.setObjectName("dropZone")
        self.setAlignment(Qt.AlignCenter)
        self.setAcceptDrops(True)
        self.setMinimumHeight(90)

    def _hover(self, on: bool):
        self.setProperty("hover", "true" if on else "false")
        self.style().unpolish(self)
        self.style().polish(self)

    def dragEnterEvent(self, e):
        if e.mimeData().hasUrls():
            e.acceptProposedAction()
            self._hover(True)

    def dragLeaveEvent(self, e):
        self._hover(False)

    def dropEvent(self, e):
        self._hover(False)
        paths = [Path(u.toLocalFile()) for u in e.mimeData().urls() if u.isLocalFile()]
        if paths:
            self.dropped.emit(paths)


# ------------------------------------------------------------ main window

class MainWindow(QMainWindow):
    COLS = ["Kit", "Type", "Pads", "Missing", "Status", "Output"]

    def __init__(self, settings: Settings | None = None):
        super().__init__()
        self.settings = settings or Settings.load()
        self.kits: list[Kit] = []
        self.worker: QThread | None = None
        self._player = None
        self.setWindowTitle(f"KitBridge {__version__} — Maschine → Ableton Drum Rack")
        self.resize(1280, 820)
        self.setAcceptDrops(True)
        self._build()
        self.log(f"KitBridge {__version__} ready. Output: {self.settings.output_dir}")

    # layout
    def _build(self):
        central = QWidget()
        root = QVBoxLayout(central)

        bar = QHBoxLayout()
        self.btn_files = QPushButton("Add files…")
        self.btn_folder = QPushButton("Add folder…")
        self.btn_remove = QPushButton("Remove")
        self.btn_clear = QPushButton("Clear")
        self.btn_settings = QPushButton("Settings…")
        self.btn_open = QPushButton("Open output folder")
        self.btn_export_sel = QPushButton("Export selected")
        self.btn_export = QPushButton("Export all")
        self.btn_export.setObjectName("primary")
        for b in (self.btn_files, self.btn_folder, self.btn_remove, self.btn_clear):
            bar.addWidget(b)
        bar.addStretch()
        for b in (self.btn_settings, self.btn_open, self.btn_export_sel, self.btn_export):
            bar.addWidget(b)
        root.addLayout(bar)

        self.drop = DropZone()
        self.drop.dropped.connect(self.add_paths)
        root.addWidget(self.drop)

        split_v = QSplitter(Qt.Vertical)
        split_h = QSplitter(Qt.Horizontal)

        self.queue = QTreeWidget()
        self.queue.setHeaderLabels(self.COLS)
        self.queue.setRootIsDecorated(False)
        self.queue.setAlternatingRowColors(True)
        self.queue.setSelectionMode(QAbstractItemView.ExtendedSelection)
        h = self.queue.header()
        h.setSectionResizeMode(0, QHeaderView.Stretch)
        for i in (1, 2, 3, 4):
            h.setSectionResizeMode(i, QHeaderView.ResizeToContents)
        h.setSectionResizeMode(5, QHeaderView.Interactive)
        self.queue.itemSelectionChanged.connect(self._selection_changed)
        split_h.addWidget(self.queue)

        self.grid = PadGrid()
        self.grid.audition.connect(self.audition)
        self.grid.changed.connect(self._pads_edited)
        gw = QWidget()
        gl = QVBoxLayout(gw)
        gl.setContentsMargins(8, 0, 0, 0)
        gl.addWidget(self.grid)
        split_h.addWidget(gw)
        split_h.setSizes([620, 560])
        split_v.addWidget(split_h)

        logw = QWidget()
        ll = QVBoxLayout(logw)
        ll.setContentsMargins(0, 0, 0, 0)
        self.progress = QProgressBar()
        self.progress.setVisible(False)
        self.logview = QPlainTextEdit()
        self.logview.setReadOnly(True)
        self.logview.setMaximumBlockCount(5000)
        ll.addWidget(self.progress)
        ll.addWidget(self.logview)
        split_v.addWidget(logw)
        split_v.setSizes([560, 200])
        root.addWidget(split_v, 1)
        self.setCentralWidget(central)

        self.btn_files.clicked.connect(self._pick_files)
        self.btn_folder.clicked.connect(self._pick_folder)
        self.btn_remove.clicked.connect(self._remove_selected)
        self.btn_clear.clicked.connect(self._clear)
        self.btn_settings.clicked.connect(self._open_settings)
        self.btn_open.clicked.connect(self.open_output)
        self.btn_export.clicked.connect(lambda: self.export(self.kits))
        self.btn_export_sel.clicked.connect(lambda: self.export(self._selected_kits()))

    # window-wide drop
    def dragEnterEvent(self, e):
        if e.mimeData().hasUrls():
            e.acceptProposedAction()

    def dropEvent(self, e):
        self.add_paths([Path(u.toLocalFile()) for u in e.mimeData().urls() if u.isLocalFile()])

    # logging
    def log(self, msg: str):
        self.logview.appendPlainText(msg)

    # ---------------------------------------------------------- queue
    def _busy(self, on: bool):
        for b in (self.btn_files, self.btn_folder, self.btn_remove, self.btn_clear, self.btn_settings,
                  self.btn_export, self.btn_export_sel):
            b.setEnabled(not on)
        self.drop.setEnabled(not on)
        self.grid.setEnabled(not on)
        self.progress.setVisible(on)

    def add_paths(self, paths: list[Path]):
        if self.worker and self.worker.isRunning():
            self.log("Busy — wait for the current job to finish.")
            return
        self.log(f"Scanning {len(paths)} item(s)…")
        self._busy(True)
        self.progress.setRange(0, 0)
        runner = BatchRunner(self.settings)
        self.worker = LoadWorker(runner, paths)
        self.worker.log.connect(self.log)
        self.worker.loaded.connect(self._loaded)
        self.worker.finished.connect(lambda: self._busy(False))
        self.worker.start()

    def _loaded(self, kits: list[Kit]):
        for k in kits:
            self.kits.append(k)
            it = QTreeWidgetItem()
            it.setData(0, Qt.UserRole, k)
            self.queue.addTopLevelItem(it)
            self._update_item(it)
        if kits and not self.queue.selectedItems():
            self.queue.setCurrentItem(self.queue.topLevelItem(self.queue.topLevelItemCount() - len(kits)))

    def _item_for(self, kit: Kit) -> QTreeWidgetItem | None:
        for i in range(self.queue.topLevelItemCount()):
            it = self.queue.topLevelItem(i)
            if it.data(0, Qt.UserRole) is kit:
                return it
        return None

    def _update_item(self, it: QTreeWidgetItem):
        k: Kit = it.data(0, Qt.UserRole)
        miss = len(k.missing_pads)
        status = k.status.value if k.status != KitStatus.PENDING else ("missing samples" if miss else "ready")
        vals = [k.name, k.source_type, str(len(k.pads)), str(miss) if miss else "", status,
                str(k.output) if k.output else ""]
        for c, v in enumerate(vals):
            it.setText(c, v)
        color = STATUS_COLORS[k.status] if k.status != KitStatus.PENDING else (theme.WARN if miss else theme.MUTED)
        it.setForeground(4, QColor(color))
        tip = k.error or "\n".join(k.warnings) or str(k.source)
        for c in range(len(vals)):
            it.setToolTip(c, tip)

    def _selected_kits(self) -> list[Kit]:
        return [it.data(0, Qt.UserRole) for it in self.queue.selectedItems()]

    def _selection_changed(self):
        sel = self._selected_kits()
        self.grid.set_kit(sel[0] if sel else None)

    def _pads_edited(self):
        k = self.grid.kit
        if k is not None:
            if k.status != KitStatus.PENDING:
                k.status = KitStatus.PENDING     # edited after export: needs re-export
            it = self._item_for(k)
            if it:
                self._update_item(it)

    def _remove_selected(self):
        for it in self.queue.selectedItems():
            self.kits.remove(it.data(0, Qt.UserRole))
            self.queue.takeTopLevelItem(self.queue.indexOfTopLevelItem(it))
        self._selection_changed()

    def _clear(self):
        self.kits.clear()
        self.queue.clear()
        self.grid.set_kit(None)

    # ---------------------------------------------------------- actions
    def _pick_files(self):
        files, _ = QFileDialog.getOpenFileNames(
            self, "Add Maschine files", "",
            "Maschine (*.mxgrp *.mgrp *.mxsnd);;Audio (*.wav *.aif *.aiff *.flac);;All files (*)")
        if files:
            self.add_paths([Path(f) for f in files])

    def _pick_folder(self):
        d = QFileDialog.getExistingDirectory(self, "Add folder (scanned recursively)")
        if d:
            self.add_paths([Path(d)])

    def _open_settings(self):
        dlg = SettingsDialog(self.settings, self)
        if dlg.exec():
            dlg.apply()
            self.settings.save()
            self.log("Settings saved. (Pad order / library changes apply to kits added from now on.)")

    def export(self, kits: list[Kit]):
        if not kits:
            self.log("Nothing to export.")
            return
        if self.worker and self.worker.isRunning():
            return
        self._busy(True)
        self.progress.setRange(0, len(kits))
        self.progress.setValue(0)
        runner = BatchRunner(self.settings)
        self.worker = ExportWorker(runner, list(kits))
        self.worker.log.connect(self.log)
        self.worker.progress.connect(self._export_progress)
        self.worker.finished.connect(self._export_done)
        self.worker.start()

    def _export_progress(self, i: int, n: int, kit: Kit):
        self.progress.setValue(i)
        it = self._item_for(kit)
        if it:
            self._update_item(it)
        if self.grid.kit is kit:
            self.grid.set_kit(kit)

    def _export_done(self):
        self._busy(False)
        failed = [k for k in self.kits if k.status == KitStatus.FAILED and k.error and "template" in k.error.lower()]
        if failed:
            QMessageBox.warning(self, "Template missing", failed[0].error)

    def open_output(self):
        out = Path(self.settings.output_dir)
        out.mkdir(parents=True, exist_ok=True)
        QDesktopServices.openUrl(QUrl.fromLocalFile(str(out)))

    def audition(self, pad):
        if pad.resolved is None:
            self.log(f"Cannot play {pad.name}: sample missing ({pad.raw_path})")
            return
        try:
            if self._player is None:
                from PySide6.QtMultimedia import QAudioOutput, QMediaPlayer
                self._audio = QAudioOutput()
                self._audio.setVolume(0.9)
                self._player = QMediaPlayer()
                self._player.setAudioOutput(self._audio)
                self._player.errorOccurred.connect(lambda _e, s: self.log(f"Playback error: {s}"))
            self._player.stop()
            self._player.setSource(QUrl.fromLocalFile(str(pad.resolved)))
            self._player.play()
        except Exception as e:  # noqa: BLE001
            self.log(f"Playback unavailable: {e}")

    def closeEvent(self, e):
        if self.worker and self.worker.isRunning():
            if isinstance(self.worker, ExportWorker):
                self.worker.cancel()
            self.worker.wait(5000)
        super().closeEvent(e)


def resource_path(rel: str) -> Path:
    base = Path(getattr(sys, "_MEIPASS", Path(__file__).resolve().parents[3]))
    return base / rel


def main(argv: list[str] | None = None) -> int:
    if sys.platform == "win32":
        try:  # own taskbar icon/group instead of python.exe
            import ctypes
            ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("KitBridge.App")
        except Exception:  # noqa: BLE001
            pass
    app = QApplication(argv if argv is not None else sys.argv)
    app.setApplicationName("KitBridge")
    theme.apply_dark(app)
    icon = resource_path("assets/kitbridge.ico")
    if icon.is_file():
        app.setWindowIcon(QIcon(str(icon)))
    w = MainWindow()
    w.show()
    args = [Path(a) for a in (argv or sys.argv)[1:] if Path(a).exists()]
    if args:  # files dropped onto the .exe / "Open with"
        w.add_paths(args)
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
