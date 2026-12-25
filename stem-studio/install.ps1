# Installs Stem Studio for the current Windows user. No administrator rights needed.
# Everything goes to %LOCALAPPDATA%\StemStudio; delete that folder to uninstall.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$app = Join-Path $env:LOCALAPPDATA 'StemStudio'
$venv = Join-Path $app 'env'
$python = Join-Path $venv 'Scripts\python.exe'
New-Item -ItemType Directory -Force $app | Out-Null

# The plugin's background engine may still be loaded and would lock the files we replace.
Get-CimInstance Win32_Process -Filter "Name like 'python%'" | Where-Object { $_.CommandLine -like '*-m stemstudio*' } | ForEach-Object {
    if ($_.CommandLine -notlike '*--engine*') { throw 'Stem Studio is open. Close it, then run this installer again.' }
    Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
}
Remove-Item (Join-Path $app 'engine.json') -ErrorAction SilentlyContinue
Start-Sleep 1

function Run([string]$what, [scriptblock]$block) {
    Write-Host "`n$what" -ForegroundColor Cyan
    & $block
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)." }
}

$gpu = $null
if (Get-Command nvidia-smi -ErrorAction SilentlyContinue) {
    $gpu = & nvidia-smi --query-gpu=name,driver_version,memory.total --format=csv,noheader
}
if ($gpu) { Write-Host "NVIDIA GPU: $gpu" }
else { Write-Warning 'No NVIDIA driver found. Stem Studio will run on the CPU, which is far slower. Install the driver from nvidia.com and run this installer again.' }

# A private, recent copy of uv (Python package manager), so nothing on the system changes.
$uv = Join-Path $app 'uv\uv.exe'
if (-not (Test-Path $uv)) {
    Write-Host "`nDownloading the package manager" -ForegroundColor Cyan
    $env:UV_UNMANAGED_INSTALL = Join-Path $app 'uv'
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-RestMethod https://astral.sh/uv/install.ps1 | Invoke-Expression
}

Run 'Creating the Python environment' { & $uv venv --clear --python 3.12 $venv }
# "auto" selects the CUDA build that matches the installed driver.
Run 'Installing PyTorch (about 3 GB with CUDA)' { & $uv pip install --python $python --torch-backend auto torch }
# The setup program ships a ready-made package; a source checkout is built here.
$package = Get-ChildItem (Join-Path $PSScriptRoot '*.whl') -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
if (-not $package) { $package = $PSScriptRoot }
$versions = Join-Path $PSScriptRoot 'constraints.txt'
Run 'Installing Stem Studio' { & $uv pip install --python $python --torch-backend auto --constraint $versions $package }
Run 'Installing the piano model' { & $uv pip install --python $python --no-deps transkun==2.0.1 }

Run 'Checking the GPU' {
    & $python -c "import torch; ok = torch.cuda.is_available(); print('CUDA', torch.version.cuda, torch.cuda.get_device_name(0) if ok else '- not available, using CPU'); ok and torch.ones(8, device='cuda').sum().item()"
}

$icon = Join-Path $app 'icon.ico'
Copy-Item (Join-Path $PSScriptRoot 'icon.ico') $icon -Force
$shell = New-Object -ComObject WScript.Shell
foreach ($place in 'Desktop', 'Programs') {
    $link = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath($place)) 'Stem Studio.lnk'))
    $link.TargetPath = Join-Path $venv 'Scripts\pythonw.exe'
    $link.Arguments = '-m stemstudio'
    $link.WorkingDirectory = $app
    $link.IconLocation = $icon
    $link.Save()
}
Write-Host "`nDone. Start 'Stem Studio' from the desktop or the Start menu." -ForegroundColor Green
