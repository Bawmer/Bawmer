"""Dark theme (Fusion + palette + a little QSS)."""
from PySide6.QtGui import QColor, QPalette
from PySide6.QtWidgets import QApplication

BG = "#1e1f22"
PANEL = "#2b2d31"
RAISED = "#35373c"
TEXT = "#e3e5e8"
MUTED = "#9aa0a6"
ACCENT = "#ff7a1a"      # orange, Maschine-ish
OK = "#3fb950"
WARN = "#e3b341"
BAD = "#f85149"

QSS = f"""
QWidget {{ font-size: 10pt; }}
QMainWindow, QDialog {{ background: {BG}; }}
QGroupBox {{ border: 1px solid {RAISED}; border-radius: 6px; margin-top: 14px; padding-top: 6px; }}
QGroupBox::title {{ subcontrol-origin: margin; left: 10px; padding: 0 4px; color: {MUTED}; }}
QPushButton {{ background: {RAISED}; border: 1px solid #45474d; border-radius: 5px; padding: 6px 12px; }}
QPushButton:hover {{ border-color: {ACCENT}; }}
QPushButton:pressed {{ background: #44464c; }}
QPushButton#primary {{ background: {ACCENT}; color: #111; font-weight: 600; border: none; }}
QPushButton#primary:disabled {{ background: #6b4a33; color: #333; }}
QTreeWidget, QListWidget, QPlainTextEdit, QLineEdit, QComboBox {{
    background: {PANEL}; border: 1px solid {RAISED}; border-radius: 5px; selection-background-color: #4a3524; }}
QHeaderView::section {{ background: {RAISED}; border: none; padding: 4px 6px; color: {MUTED}; }}
QPlainTextEdit {{ font-family: Consolas, 'Cascadia Mono', monospace; font-size: 9pt; }}
QProgressBar {{ background: {PANEL}; border: 1px solid {RAISED}; border-radius: 4px; text-align: center; height: 14px; }}
QProgressBar::chunk {{ background: {ACCENT}; border-radius: 3px; }}
QSplitter::handle {{ background: {BG}; }}
#dropZone {{ border: 2px dashed #55585e; border-radius: 10px; background: {PANEL}; color: {MUTED}; font-size: 12pt; }}
#dropZone[hover="true"] {{ border-color: {ACCENT}; color: {TEXT}; }}
"""


def apply_dark(app: QApplication) -> None:
    app.setStyle("Fusion")
    p = QPalette()
    for role, col in [
        (QPalette.Window, BG), (QPalette.WindowText, TEXT), (QPalette.Base, PANEL),
        (QPalette.AlternateBase, RAISED), (QPalette.ToolTipBase, PANEL), (QPalette.ToolTipText, TEXT),
        (QPalette.Text, TEXT), (QPalette.Button, RAISED), (QPalette.ButtonText, TEXT),
        (QPalette.Highlight, ACCENT), (QPalette.HighlightedText, "#111111"),
        (QPalette.PlaceholderText, MUTED), (QPalette.Link, ACCENT),
    ]:
        p.setColor(role, QColor(col))
    p.setColor(QPalette.Disabled, QPalette.Text, QColor("#666"))
    p.setColor(QPalette.Disabled, QPalette.ButtonText, QColor("#666"))
    app.setPalette(p)
    app.setStyleSheet(QSS)
