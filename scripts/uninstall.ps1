# Removes the mic installed by scripts\install.ps1. The settings in %APPDATA%\mic are kept.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1

$ErrorActionPreference = 'Stop'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\mic'

Get-Process micapp, mic -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path.StartsWith($dest, [StringComparison]::OrdinalIgnoreCase) } |
    Stop-Process -Force
Start-Sleep -Milliseconds 300

Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'mic.lnk') -ErrorAction SilentlyContinue
Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue

Write-Host 'Removed. The settings are still in' (Join-Path $env:APPDATA 'mic')
Write-Host 'The Windows Firewall rules must be removed by an administrator:'
Write-Host '  Get-NetFirewallRule -DisplayName micapp | Remove-NetFirewallRule'
