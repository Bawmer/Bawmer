"""Settings dialog."""
from __future__ import annotations

from PySide6.QtWidgets import (QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFileDialog, QFormLayout,
                               QHBoxLayout, QLabel, QLineEdit, QListWidget, QPushButton, QVBoxLayout, QWidget)

from ..settings import Settings, default_ni_library_paths


class PathEdit(QWidget):
    def __init__(self, value: str, folder: bool = True, filt: str = ""):
        super().__init__()
        self.folder, self.filt = folder, filt
        lay = QHBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        self.edit = QLineEdit(value)
        btn = QPushButton("Browse…")
        btn.clicked.connect(self._browse)
        lay.addWidget(self.edit, 1)
        lay.addWidget(btn)

    def _browse(self):
        if self.folder:
            p = QFileDialog.getExistingDirectory(self, "Choose folder", self.edit.text())
        else:
            p, _ = QFileDialog.getOpenFileName(self, "Choose file", self.edit.text(), self.filt)
        if p:
            self.edit.setText(p)

    def text(self) -> str:
        return self.edit.text().strip()


class SettingsDialog(QDialog):
    def __init__(self, settings: Settings, parent=None):
        super().__init__(parent)
        self.setWindowTitle("KitBridge Settings")
        self.setMinimumWidth(620)
        self.s = settings
        form = QFormLayout()

        self.output = PathEdit(settings.output_dir)
        form.addRow("Output folder", self.output)

        self.libs = QListWidget()
        self.libs.addItems(settings.ni_library_paths)
        self.libs.setMaximumHeight(110)
        lib_btns = QHBoxLayout()
        for label, fn in (("Add…", self._add_lib), ("Remove", self._del_lib), ("Defaults", self._default_libs)):
            b = QPushButton(label)
            b.clicked.connect(fn)
            lib_btns.addWidget(b)
        lib_btns.addStretch()
        libbox = QVBoxLayout()
        libbox.addWidget(self.libs)
        libbox.addLayout(lib_btns)
        form.addRow("NI library folders", libbox)

        self.collect = QCheckBox("Copy samples into <Kit>/Samples next to the .adg (portable kit)")
        self.collect.setChecked(settings.collect_samples)
        form.addRow("Collect samples", self.collect)

        self.pattern = QLineEdit(settings.naming_pattern)
        form.addRow("Naming pattern", self.pattern)
        tokens = QLabel("Tokens: {kit} {date} {time} {source} {type} {n}   e.g. {kit}_{date}")
        tokens.setStyleSheet("color: #9aa0a6; font-size: 8pt;")
        form.addRow("", tokens)

        self.pad_order = QComboBox()
        self.pad_order.addItem("Maschine (pad order from the group)", "maschine")
        self.pad_order.addItem("Alphabetical (by sample name)", "alphabetical")
        self.pad_order.setCurrentIndex(max(0, self.pad_order.findData(settings.pad_order)))
        form.addRow("Pad order", self.pad_order)

        self.folder_sort = QComboBox()
        self.folder_sort.addItem("Keyword map (kick, snare, clap, hat, perc…)", "keyword")
        self.folder_sort.addItem("File name", "name")
        self.folder_sort.setCurrentIndex(max(0, self.folder_sort.findData(settings.folder_sort)))
        form.addRow("Sample folders", self.folder_sort)

        self.template = PathEdit(settings.template_path, folder=False, filt="Ableton Rack (*.adg)")
        self.template.edit.setPlaceholderText("default: templates\\template_drumrack.adg next to KitBridge.exe")
        form.addRow("Template", self.template)

        self.report = QCheckBox("Write <kit>_missing.txt when samples are missing")
        self.report.setChecked(settings.write_report)
        form.addRow("Report", self.report)

        bb = QDialogButtonBox(QDialogButtonBox.Save | QDialogButtonBox.Cancel)
        bb.accepted.connect(self.accept)
        bb.rejected.connect(self.reject)
        lay = QVBoxLayout(self)
        lay.addLayout(form)
        lay.addWidget(bb)

    def _add_lib(self):
        p = QFileDialog.getExistingDirectory(self, "Add NI library folder")
        if p:
            self.libs.addItem(p)

    def _del_lib(self):
        for it in self.libs.selectedItems():
            self.libs.takeItem(self.libs.row(it))

    def _default_libs(self):
        self.libs.clear()
        self.libs.addItems(default_ni_library_paths())

    def apply(self) -> Settings:
        s = self.s
        s.output_dir = self.output.text() or s.output_dir
        s.ni_library_paths = [self.libs.item(i).text() for i in range(self.libs.count())]
        s.collect_samples = self.collect.isChecked()
        s.naming_pattern = self.pattern.text().strip() or "{kit}"
        s.pad_order = self.pad_order.currentData()
        s.folder_sort = self.folder_sort.currentData()
        s.template_path = self.template.text()
        s.write_report = self.report.isChecked()
        return s
