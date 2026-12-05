# PyInstaller spec for KitBridge.exe (single file, windowed).
#   pyinstaller --noconfirm --clean kitbridge.spec
from pathlib import Path

ROOT = Path(SPECPATH)
datas = [(str(ROOT / "assets"), "assets")]
tpl = ROOT / "templates" / "template_drumrack.adg"
if tpl.is_file():           # optional: bake your Live template into the exe
    datas.append((str(tpl), "templates"))

# Qt modules KitBridge never uses: keeps the exe ~60 MB instead of ~200 MB.
EXCLUDES = [
    "PySide6.QtWebEngineCore", "PySide6.QtWebEngineWidgets", "PySide6.QtWebEngineQuick",
    "PySide6.QtWebChannel", "PySide6.QtWebSockets", "PySide6.QtQml", "PySide6.QtQuick",
    "PySide6.QtQuickWidgets", "PySide6.Qt3DCore", "PySide6.Qt3DRender", "PySide6.QtCharts",
    "PySide6.QtDataVisualization", "PySide6.QtPdf", "PySide6.QtPdfWidgets", "PySide6.QtSql",
    "PySide6.QtTest", "PySide6.QtBluetooth", "PySide6.QtPositioning", "PySide6.QtLocation",
    "PySide6.QtSensors", "PySide6.QtSerialPort", "PySide6.QtDesigner", "PySide6.QtHelp",
    "tkinter", "unittest", "pytest",
]

a = Analysis(
    [str(ROOT / "src" / "kitbridge" / "__main__.py")],
    pathex=[str(ROOT / "src")],
    datas=datas,
    hiddenimports=["kitbridge.gui.app", "kitbridge.cli", "PySide6.QtMultimedia", "soundfile"],
    excludes=EXCLUDES,
    noarchive=False,
)
pyz = PYZ(a.pure)
exe = EXE(
    pyz, a.scripts, a.binaries, a.datas, [],
    name="KitBridge",
    icon=str(ROOT / "assets" / "kitbridge.ico"),
    console=False,
    upx=False,
    version=None,
)
