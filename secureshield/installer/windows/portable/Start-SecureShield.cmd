@echo off
rem SecureShield portable: runs the protection engine (ssd) in console mode from
rem this folder, without installing a Windows service. Data stays in .\data.
setlocal
cd /d "%~dp0"
rem Real-time protection, firewall, VPN and the DNS filter need administrator rights.
net session >nul 2>&1
if errorlevel 1 (
  rem The path goes through an environment variable, never into the command
  rem text, so a folder name with quotes cannot change the command.
  set "SS_SELF=%~f0"
  powershell -NoProfile -Command "Start-Process -FilePath $env:SS_SELF -Verb RunAs"
  exit /b
)
if not exist data mkdir data
rem First start: activate the signed signatures (verified against the pinned key).
if not exist data\signatures (
  ssctl.exe --data-dir data sigdb install baseline.ssdb
)
tasklist /fi "imagename eq ssd.exe" | find /i "ssd.exe" >nul || start "SecureShield engine" /min ssd.exe run --data-dir data
rem Give the engine a moment to open its control channel, then open the dashboard.
timeout /t 2 /nobreak >nul
start "" SecureShield.exe
