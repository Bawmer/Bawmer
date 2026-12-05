"""4x4 Maschine-style pad grid: drag to reorder, click to audition."""
from __future__ import annotations

from PySide6.QtCore import QMimeData, QPoint, Qt, Signal
from PySide6.QtGui import QDrag
from PySide6.QtWidgets import QGridLayout, QLabel, QSizePolicy, QToolButton, QVBoxLayout, QWidget

from ..model import PAD_COUNT, Kit, Pad, note_name, pad_label
from . import theme

MIME = "application/x-kitbridge-pad"


class PadButton(QToolButton):
    clicked_pad = Signal(int)
    moved = Signal(int, int)  # from slot, to slot

    def __init__(self, slot: int):
        super().__init__()
        self.slot = slot
        self.pad: Pad | None = None
        self._press: QPoint | None = None
        self.setAcceptDrops(True)
        self.setMinimumSize(96, 72)
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Expanding)
        self.setToolButtonStyle(Qt.ToolButtonTextOnly)
        self.set_pad(None)

    def set_pad(self, pad: Pad | None, hover: bool = False) -> None:
        self.pad = pad
        head = f"{pad_label(self.slot)}  ·  {note_name(36 + self.slot)}"
        if pad is None:
            self.setText(f"{head}\n\n—")
            self.setToolTip("Empty pad")
            border, bg, fg = "#3a3c41", theme.PANEL, theme.MUTED
        else:
            name = pad.name if len(pad.name) <= 18 else pad.name[:17] + "…"
            extra = []
            if pad.choke:
                extra.append(f"choke {pad.choke}")
            if pad.tune:
                extra.append(f"{pad.tune:+g} st")
            self.setText(f"{head}\n{name}\n{'  '.join(extra)}")
            self.setToolTip(f"{pad.name}\n{pad.resolved or 'MISSING: ' + pad.raw_path}\n\nClick to play, drag to move")
            if pad.missing:
                border, bg, fg = theme.BAD, "#3a2326", theme.TEXT
            else:
                border, bg, fg = "#5a4030", "#3b2e25", theme.TEXT
        if hover:
            border = theme.ACCENT
        self.setStyleSheet(
            f"QToolButton {{ background: {bg}; color: {fg}; border: 2px solid {border}; border-radius: 8px;"
            f" padding: 4px; font-size: 9pt; }} QToolButton:hover {{ border-color: {theme.ACCENT}; }}")

    # click / drag
    def mousePressEvent(self, e):
        if e.button() == Qt.LeftButton:
            self._press = e.position().toPoint()
        super().mousePressEvent(e)

    def mouseMoveEvent(self, e):
        if self._press is None or self.pad is None:
            return
        if (e.position().toPoint() - self._press).manhattanLength() < 8:
            return
        self._press = None
        drag = QDrag(self)
        md = QMimeData()
        md.setData(MIME, str(self.slot).encode())
        drag.setMimeData(md)
        drag.setPixmap(self.grab().scaledToWidth(80))
        drag.exec(Qt.MoveAction)
        self.setDown(False)

    def mouseReleaseEvent(self, e):
        if self._press is not None and e.button() == Qt.LeftButton and self.pad is not None:
            self.clicked_pad.emit(self.slot)
        self._press = None
        super().mouseReleaseEvent(e)

    def dragEnterEvent(self, e):
        if e.mimeData().hasFormat(MIME):
            e.acceptProposedAction()
            self.set_pad(self.pad, hover=True)

    def dragLeaveEvent(self, e):
        self.set_pad(self.pad)

    def dropEvent(self, e):
        src = int(bytes(e.mimeData().data(MIME)).decode())
        self.set_pad(self.pad)
        if src != self.slot:
            self.moved.emit(src, self.slot)
        e.acceptProposedAction()


class PadGrid(QWidget):
    audition = Signal(object)     # Pad
    changed = Signal()            # pad layout edited

    def __init__(self):
        super().__init__()
        self.kit: Kit | None = None
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        self.title = QLabel("Select a kit to preview")
        self.title.setStyleSheet(f"color: {theme.MUTED}; font-size: 11pt;")
        lay.addWidget(self.title)
        grid = QGridLayout()
        grid.setSpacing(6)
        self.buttons: list[PadButton] = []
        for slot in range(PAD_COUNT):
            b = PadButton(slot)
            b.clicked_pad.connect(self._clicked)
            b.moved.connect(self._moved)
            row = 3 - slot // 4          # pad 1 bottom-left, like Maschine & Ableton
            grid.addWidget(b, row, slot % 4)
            self.buttons.append(b)
        lay.addLayout(grid, 1)
        hint = QLabel("Pad 1 = C1 (bottom-left). Drag pads to reorder · click to audition.")
        hint.setStyleSheet(f"color: {theme.MUTED}; font-size: 8pt;")
        lay.addWidget(hint)

    def set_kit(self, kit: Kit | None) -> None:
        self.kit = kit
        if kit is None:
            self.title.setText("Select a kit to preview")
        else:
            self.title.setText(f"{kit.name}   ({len(kit.pads)} pads, {len(kit.missing_pads)} missing)")
        self.refresh()

    def refresh(self) -> None:
        by_slot = {p.index: p for p in self.kit.pads} if self.kit else {}
        for b in self.buttons:
            b.set_pad(by_slot.get(b.slot))

    def _clicked(self, slot: int) -> None:
        if self.kit:
            for p in self.kit.pads:
                if p.index == slot:
                    self.audition.emit(p)

    def _moved(self, src: int, dst: int) -> None:
        if not self.kit:
            return
        a = next((p for p in self.kit.pads if p.index == src), None)
        b = next((p for p in self.kit.pads if p.index == dst), None)
        if a is None:
            return
        a.index = dst
        if b is not None:
            b.index = src
        self.kit.pads.sort(key=lambda p: p.index)
        self.refresh()
        self.changed.emit()
