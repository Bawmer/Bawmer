@echo off
rem Build dist\KitBridge.exe  (Windows 11, Python 3.12 on PATH)
setlocal
cd /d "%~dp0"
if not exist .venv ( py -3.12 -m venv .venv || python -m venv .venv )
call .venv\Scripts\activate.bat
python -m pip install --upgrade pip
python -m pip install -r requirements-dev.txt || goto :fail
set PYTHONPATH=%~dp0src
python -m pytest -q || goto :fail
pyinstaller --noconfirm --clean kitbridge.spec || goto :fail
if not exist dist\templates mkdir dist\templates
if exist templates\template_drumrack.adg copy /y templates\template_drumrack.adg dist\templates\ >nul
echo.
echo Built: %~dp0dist\KitBridge.exe
echo Put template_drumrack.adg in dist\templates\ (next to the exe) if you have not yet.
exit /b 0
:fail
echo BUILD FAILED
exit /b 1
