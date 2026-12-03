@echo off
rem Stops the portable engine and undoes system changes (VPN routes, DNS filter, firewall rules).
setlocal
cd /d "%~dp0"
net session >nul 2>&1
if errorlevel 1 (
  powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
  exit /b
)
ssctl.exe --data-dir data vpn reset
ssctl.exe --data-dir data web reset
ssctl.exe --data-dir data firewall reset
taskkill /im SecureShield.exe /f >nul 2>&1
taskkill /im ssd.exe /f >nul 2>&1
echo SecureShield stopped. You can delete this folder.
pause
