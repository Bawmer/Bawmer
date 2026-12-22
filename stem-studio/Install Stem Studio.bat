@echo off
rem /setup: started by the setup program, stay open only to show an error. /silent: never wait, write a log.
rem A module path inherited from PowerShell 7 breaks Windows PowerShell; empty means its own default.
set PSModulePath=
set run=powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
if "%~1"=="/silent" goto silent
%run%
set code=%errorlevel%
if "%~1"=="" pause
if "%~1"=="/setup" if not "%code%"=="0" pause
exit /b %code%
:silent
if not exist "%LOCALAPPDATA%\StemStudio" mkdir "%LOCALAPPDATA%\StemStudio"
%run% > "%LOCALAPPDATA%\StemStudio\install.log" 2>&1
exit /b %errorlevel%
