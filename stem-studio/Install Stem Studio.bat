@echo off
rem /setup: started by the setup program, stay open only to show an error. /silent: never wait.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
set code=%errorlevel%
if "%~1"=="" pause
if "%~1"=="/setup" if not "%code%"=="0" pause
exit /b %code%
