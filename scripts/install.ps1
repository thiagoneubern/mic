# Builds and installs mic for the current user (no administrator rights needed).
# For a regular install, prefer the installer from the GitHub Releases.
#
#   - Programs:  %LOCALAPPDATA%\Programs\mic\micapp.exe and mic.exe
#   - Shortcut:  Start menu > "mic"
#   - Settings:  %APPDATA%\mic\mic.toml (created by the program itself)
#
# Usage, from the project folder:
#   powershell -ExecutionPolicy Bypass -File scripts\install.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dest = Join-Path $env:LOCALAPPDATA 'Programs\mic'

Write-Host 'Building (release)...'
cargo build --release --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }

# Close the installed copy, if it is running, so the executable can be replaced.
Get-Process micapp, mic -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path.StartsWith($dest, [StringComparison]::OrdinalIgnoreCase) } |
    Stop-Process -Force
Start-Sleep -Milliseconds 300

New-Item -ItemType Directory -Force $dest | Out-Null
foreach ($exe in 'micapp.exe', 'mic.exe') {
    Copy-Item (Join-Path $root "target\release\$exe") $dest -Force
}

# Move the old settings (from when they sat next to the executable) to %APPDATA%\mic.
$configDir = Join-Path $env:APPDATA 'mic'
$legacy = Join-Path $root 'target\release\mic.toml'
if (-not (Test-Path (Join-Path $configDir 'mic.toml')) -and (Test-Path $legacy)) {
    New-Item -ItemType Directory -Force $configDir | Out-Null
    Copy-Item $legacy $configDir
    Write-Host "Old settings copied to $configDir"
}

$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'mic.lnk'
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut($shortcut)
$link.TargetPath = Join-Path $dest 'micapp.exe'
$link.WorkingDirectory = $dest
$link.Description = 'PC client for WO Mic'
$link.Save()

Write-Host ''
Write-Host "Installed in: $dest"
Write-Host "Shortcut:     $shortcut"
Write-Host 'On the first connection, Windows Firewall will ask for permission (tick Private networks only).'
