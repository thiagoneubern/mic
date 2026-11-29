# Gera o instalador dist\mic-setup-<versao>.exe.
#
# Requisitos:
#   - Rust, Build Tools do Visual Studio e CMake (os mesmos de "cargo build")
#   - cargo-about:   cargo install cargo-about --locked --features cli
#   - Inno Setup 7:  winget install --id JRSoftware.InnoSetup.7 -e
#   - Pacote oficial do VB-CABLE em vendor\ (ex.: vendor\VBCABLE_Driver_Pack46.zip),
#     baixado de https://vb-audio.com/Cable/
#
# Uso, na pasta do projeto:
#   powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

# Versao: a do Cargo.toml.
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
Write-Host "Versao: $version"

$iscc = @("$env:ProgramFiles\Inno Setup 7\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 7 nao encontrado. Instale com: winget install --id JRSoftware.InnoSetup.7 -e' }

$vbZip = Get-ChildItem vendor -Filter 'VBCABLE_Driver_Pack*.zip' -ErrorAction SilentlyContinue |
    Sort-Object Name -Descending | Select-Object -First 1
if (-not $vbZip) { throw 'Coloque o pacote oficial do VB-CABLE (VBCABLE_Driver_Pack*.zip) na pasta vendor\' }

$dist = Join-Path $root 'dist'
$app = Join-Path $dist 'app'
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Force "$app\licenses", "$app\vbcable" | Out-Null

Write-Host 'Compilando...'
cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'Falha na compilacao.' }
Copy-Item target\release\micapp.exe, target\release\mic.exe $app
Copy-Item LICENSE "$app\LICENSE.txt"

Write-Host 'Gerando licencas de terceiros...'
cargo about generate about.hbs -o "$app\THIRD-PARTY-LICENSES.html"
if ($LASTEXITCODE -ne 0) { throw 'Falha no cargo-about.' }
# A licenca do Slint nao e SPDX e nao entra no HTML: vai como arquivo proprio.
$slint = (cargo metadata --format-version 1 | ConvertFrom-Json).packages |
    Where-Object { $_.name -eq 'slint' } | Select-Object -First 1
$slintLicense = Join-Path (Split-Path $slint.manifest_path) 'LICENSES\LicenseRef-Slint-Royalty-free-2.0.md'
Copy-Item $slintLicense "$app\licenses\Slint-Royalty-free-2.0.md"

Write-Host "Extraindo $($vbZip.Name)..."
Expand-Archive $vbZip.FullName "$app\vbcable" -Force
$vbSetup = Join-Path $app 'vbcable\VBCABLE_Setup_x64.exe'
$sig = Get-AuthenticodeSignature $vbSetup
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Burel|VB-Audio') {
    throw "Assinatura inesperada no VBCABLE_Setup_x64.exe: $($sig.Status) / $($sig.SignerCertificate.Subject)"
}
Write-Host "VB-CABLE assinado por: $($sig.SignerCertificate.Subject)"

Write-Host 'Gerando instalador...'
& $iscc /Q "/DAppVersion=$version" installer\mic.iss
if ($LASTEXITCODE -ne 0) { throw 'Falha no Inno Setup.' }

$setup = Join-Path $dist "mic-setup-$version.exe"
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
"$hash  mic-setup-$version.exe" | Out-File -Encoding ascii (Join-Path $dist "mic-setup-$version.exe.sha256")
Write-Host ''
Write-Host "Pronto: $setup"
Write-Host "SHA-256: $hash"
