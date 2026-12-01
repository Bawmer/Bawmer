<#
.SYNOPSIS
  Reproducible Windows build of BUB LEON – AI Plugin Producer.
.DESCRIPTION
  1. Python backend (venv + tests)        2. Desktop UI (npm ci + vite build into the backend package)
  3. BUB LEON Link VST3 (CMake + JUCE)    4. Stage dist\ (embedded Python runtime, wheels, plugin, script)
  5. Optional: Inno Setup installer (-Installer, requires ISCC.exe on PATH or Chocolatey innosetup)
.EXAMPLE
  pwsh ./scripts/build.ps1 -Installer
#>
param([switch]$Installer, [switch]$SkipTests, [string]$PythonVersion = "3.12.8")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root "dist"
$stage = Join-Path $dist "stage"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null

Write-Host "== 1/5 Backend" -ForegroundColor Magenta
Push-Location (Join-Path $root "backend")
python -m venv .venv
& .\.venv\Scripts\python.exe -m pip install --upgrade pip
& .\.venv\Scripts\python.exe -m pip install -e ".[dev,cubase]"
if (-not $SkipTests) { & .\.venv\Scripts\python.exe -m pytest -q; if ($LASTEXITCODE) { throw "backend tests failed" } }
Pop-Location

Write-Host "== 2/5 Desktop UI" -ForegroundColor Magenta
Push-Location (Join-Path $root "desktop")
npm ci; if ($LASTEXITCODE) { throw "npm ci failed" }
npm run build; if ($LASTEXITCODE) { throw "UI build failed" }
Pop-Location
# ship the MIDI Remote script inside the package for `bubleon install-midi-remote`
$data = Join-Path $root "backend\bubleon\data"
New-Item -ItemType Directory -Force $data | Out-Null
Copy-Item (Join-Path $root "cubase\midi-remote\BubLeon\Bridge\BubLeon_Bridge.js") $data -Force

Write-Host "== 3/5 VST3 plugin" -ForegroundColor Magenta
Push-Location (Join-Path $root "plugin")
cmake -B build -G "Visual Studio 17 2022" -A x64
cmake --build build --config Release --parallel
if (-not $SkipTests) { ctest --test-dir build -C Release --output-on-failure; if ($LASTEXITCODE) { throw "meter tests failed" } }
Pop-Location

Write-Host "== 4/5 Stage" -ForegroundColor Magenta
# Embedded CPython (python.org "embeddable package") + wheels: no system Python needed on the target.
$pyZip = Join-Path $dist "python-embed.zip"
if (-not (Test-Path $pyZip)) {
  Invoke-WebRequest "https://www.python.org/ftp/python/$PythonVersion/python-$PythonVersion-embed-amd64.zip" -OutFile $pyZip
}
Expand-Archive $pyZip -DestinationPath (Join-Path $stage "python") -Force
$pth = Get-ChildItem (Join-Path $stage "python") -Filter "python*._pth" | Select-Object -First 1
(Get-Content $pth.FullName) -replace '^#import site', 'import site' | Set-Content $pth.FullName
Add-Content $pth.FullName "Lib\site-packages"
Push-Location (Join-Path $root "backend")
& .\.venv\Scripts\python.exe -m pip wheel . --wheel-dir (Join-Path $dist "wheels")
& .\.venv\Scripts\python.exe -m pip install --no-deps --target (Join-Path $stage "python\Lib\site-packages") `
    (Get-ChildItem (Join-Path $dist "wheels") -Filter *.whl | ForEach-Object FullName)
& .\.venv\Scripts\python.exe -m pip install --target (Join-Path $stage "python\Lib\site-packages") `
    numpy scipy soundfile fastapi uvicorn websockets httpx pydantic "mcp>=2.3,<3" anyio python-rtmidi
Pop-Location
Copy-Item -Recurse (Join-Path $root "plugin\build\BubLeonLink_artefacts\Release\VST3\BUB LEON Link.vst3") (Join-Path $stage "BUB LEON Link.vst3")
Copy-Item -Recurse (Join-Path $root "cubase\midi-remote\BubLeon") (Join-Path $stage "MIDI Remote\BubLeon")
Copy-Item (Join-Path $root "installer\BUB LEON.cmd") $stage
Copy-Item (Join-Path $root "installer\bubleon-cli.cmd") $stage
Copy-Item (Join-Path $root "README.md"), (Join-Path $root "CAPABILITIES.md") $stage
Copy-Item -Recurse (Join-Path $root "docs") (Join-Path $stage "docs")

if ($Installer) {
  Write-Host "== 5/5 Installer" -ForegroundColor Magenta
  $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
  if (-not $iscc) { choco install innosetup -y --no-progress | Out-Null; $iscc = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" }
  & $iscc (Join-Path $root "installer\BubLeon.iss") "/DStageDir=$stage" "/O$dist"
  if ($LASTEXITCODE) { throw "installer build failed" }
}
Write-Host "Done. Output in $dist" -ForegroundColor Cyan
