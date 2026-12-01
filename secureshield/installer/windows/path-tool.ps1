# Adds or removes a directory from the machine PATH without expanding
# %VARIABLES% in existing entries (reads/writes the raw REG_EXPAND_SZ value).
param(
    [Parameter(Mandatory = $true)][ValidateSet('Add', 'Remove')][string]$Action,
    [Parameter(Mandatory = $true)][string]$Dir
)
$ErrorActionPreference = 'Stop'
$key = 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
$raw = (Get-Item $key).GetValue('Path', '', 'DoNotExpandEnvironmentNames')
$norm = $Dir.TrimEnd('\')
$parts = @($raw -split ';' | Where-Object { $_ -ne '' -and $_.TrimEnd('\') -ine $norm })
if ($Action -eq 'Add') { $parts += $norm }
Set-ItemProperty -Path $key -Name 'Path' -Value ($parts -join ';') -Type ExpandString
