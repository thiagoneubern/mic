# Remove o mic instalado por scripts\install.ps1. A configuracao em %APPDATA%\mic e mantida.
#
# Uso:
#   powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1

$ErrorActionPreference = 'Stop'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\mic'

Get-Process micapp, mic -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path.StartsWith($dest, [StringComparison]::OrdinalIgnoreCase) } |
    Stop-Process -Force
Start-Sleep -Milliseconds 300

Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'mic.lnk') -ErrorAction SilentlyContinue
Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue

Write-Host 'Removido. A configuracao continua em' (Join-Path $env:APPDATA 'mic')
Write-Host 'As regras do Firewall do Windows precisam ser removidas por um administrador:'
Write-Host '  Get-NetFirewallRule -DisplayName micapp | Remove-NetFirewallRule'
