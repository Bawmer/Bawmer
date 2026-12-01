@echo off
rem Starts the BUB LEON daemon (if not running) and opens the Desktop Control Center as an app window.
setlocal
set "APP=%~dp0"
set "PY=%APP%python\python.exe"
powershell -NoProfile -Command "try { Invoke-WebRequest -UseBasicParsing http://127.0.0.1:47800/api/health -TimeoutSec 1 | Out-Null; exit 0 } catch { exit 1 }"
if errorlevel 1 (
  start "BUB LEON daemon" /min "%PY%" -m bubleon serve
  timeout /t 3 /nobreak >nul
)
rem Edge (WebView2 runtime ships with Windows 10/11) in app mode gives a native-looking window.
start "" msedge --app=http://127.0.0.1:47800/ --window-size=1440,900
endlocal
