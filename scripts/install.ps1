# Compila e instala o mic para o usuario atual (sem precisar de administrador).
#
#   - Programas:  %LOCALAPPDATA%\Programs\mic\micapp.exe e mic.exe
#   - Atalho:     menu Iniciar > "mic"
#   - Config:     %APPDATA%\mic\mic.toml (criada pelo proprio programa)
#
# Uso, na pasta do projeto:
#   powershell -ExecutionPolicy Bypass -File scripts\install.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dest = Join-Path $env:LOCALAPPDATA 'Programs\mic'

Write-Host 'Compilando (release)...'
cargo build --release --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'Falha na compilacao.' }

# Fecha a copia instalada, se estiver aberta, para poder substituir o executavel.
Get-Process micapp, mic -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path.StartsWith($dest, [StringComparison]::OrdinalIgnoreCase) } |
    Stop-Process -Force
Start-Sleep -Milliseconds 300

New-Item -ItemType Directory -Force $dest | Out-Null
foreach ($exe in 'micapp.exe', 'mic.exe') {
    Copy-Item (Join-Path $root "target\release\$exe") $dest -Force
}

# Leva a configuracao antiga (de quando ela ficava ao lado do executavel) para %APPDATA%\mic.
$configDir = Join-Path $env:APPDATA 'mic'
$legacy = Join-Path $root 'target\release\mic.toml'
if (-not (Test-Path (Join-Path $configDir 'mic.toml')) -and (Test-Path $legacy)) {
    New-Item -ItemType Directory -Force $configDir | Out-Null
    Copy-Item $legacy $configDir
    Write-Host "Configuracao antiga copiada para $configDir"
}

$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'mic.lnk'
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut($shortcut)
$link.TargetPath = Join-Path $dest 'micapp.exe'
$link.WorkingDirectory = $dest
$link.Description = 'Cliente de PC para o WO Mic'
$link.Save()

Write-Host ''
Write-Host "Instalado em: $dest"
Write-Host "Atalho:       $shortcut"
Write-Host 'Na primeira conexao, o Firewall do Windows vai pedir permissao (marque so Redes privadas).'
