# Gera o instalador dist\mic-setup-<versao>.exe (+ .sha256 e notas da Release).
# Roda tanto no PC quanto no GitHub Actions (.github\workflows\release.yml).
#
# Requisitos:
#   - Rust, Build Tools do Visual Studio e CMake (os mesmos de "cargo build")
#   - cargo-about:  cargo install cargo-about --locked --features cli
#   - Inno Setup 7 ou 6:  winget install --id JRSoftware.InnoSetup.7 -e
#
# O pacote oficial do VB-CABLE e lido de vendor\. Se nao estiver la, e baixado do site da
# VB-Audio. Em ambos os casos o SHA-256 precisa bater com o valor fixado abaixo.
#
# Uso, na pasta do projeto:
#   powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

# Pacote do VB-CABLE incluido no instalador. Ao atualizar, troque os tres valores juntos.
$VbCableZip    = 'VBCABLE_Driver_Pack46.zip'
$VbCableUrl    = "https://download.vb-audio.com/Download_CABLE/$VbCableZip"
$VbCableSha256 = 'bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90'

# Versao: a do Cargo.toml.
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
Write-Host "Versao: $version"

$iscc = @(
    "$env:ProgramFiles\Inno Setup 7\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup nao encontrado. Instale com: winget install --id JRSoftware.InnoSetup.7 -e' }
Write-Host "Inno Setup: $iscc"

# VB-CABLE: usa o de vendor\ ou baixa do site oficial; sempre confere o SHA-256.
New-Item -ItemType Directory -Force vendor | Out-Null
$vbZipPath = Join-Path $root "vendor\$VbCableZip"
if (-not (Test-Path $vbZipPath)) {
    Write-Host "Baixando $VbCableUrl ..."
    Invoke-WebRequest -Uri $VbCableUrl -OutFile $vbZipPath -UseBasicParsing
}
$vbHash = (Get-FileHash $vbZipPath -Algorithm SHA256).Hash.ToLower()
if ($vbHash -ne $VbCableSha256) {
    throw "SHA-256 inesperado em $VbCableZip`: $vbHash (esperado $VbCableSha256)"
}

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

Write-Host "Extraindo $VbCableZip..."
Expand-Archive $vbZipPath "$app\vbcable" -Force
$vbSetup = Join-Path $app 'vbcable\VBCABLE_Setup_x64.exe'
$sig = Get-AuthenticodeSignature $vbSetup
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Burel|VB-Audio') {
    throw "Assinatura inesperada no VBCABLE_Setup_x64.exe: $($sig.Status) / $($sig.SignerCertificate.Subject)"
}
Write-Host "VB-CABLE assinado por: $($sig.SignerCertificate.Subject)"

Write-Host 'Gerando instalador...'
& $iscc /Q "/DAppVersion=$version" installer\mic.iss
if ($LASTEXITCODE -ne 0) { throw 'Falha no Inno Setup.' }

$setupName = "mic-setup-$version.exe"
$setup = Join-Path $dist $setupName
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
"$hash  $setupName" | Out-File -Encoding ascii "$setup.sha256"

# Notas da Release a partir do modelo.
$notes = (Get-Content installer\release-notes.md -Raw -Encoding UTF8).
    Replace('{{VERSION}}', $version).Replace('{{SHA256}}', $hash)
[IO.File]::WriteAllText((Join-Path $dist 'release-notes.md'), $notes, (New-Object System.Text.UTF8Encoding $false))

Write-Host ''
Write-Host "Pronto: $setup"
Write-Host "SHA-256: $hash"
