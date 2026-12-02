# Builds the installer dist\mic-setup-<version>.exe (+ .sha256 and the Release notes).
# Runs both on a PC and on GitHub Actions (.github\workflows\release.yml).
#
# Requirements:
#   - Rust, Visual Studio Build Tools and CMake (the same as for "cargo build")
#   - cargo-about:  cargo install cargo-about --locked --features cli
#   - Inno Setup 7 or 6:  winget install --id JRSoftware.InnoSetup.7 -e
#
# The official VB-CABLE package is read from vendor\. If it is not there, it is downloaded from
# the VB-Audio website. Either way its SHA-256 must match the value pinned below.
#
# Usage, from the project folder:
#   powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

# VB-CABLE package bundled in the installer. When updating it, change the three values together.
$VbCableZip    = 'VBCABLE_Driver_Pack46.zip'
$VbCableUrl    = "https://download.vb-audio.com/Download_CABLE/$VbCableZip"
$VbCableSha256 = 'bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90'

# Version: the one in Cargo.toml.
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
Write-Host "Version: $version"

$iscc = @(
    "$env:ProgramFiles\Inno Setup 7\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup not found. Install it with: winget install --id JRSoftware.InnoSetup.7 -e' }
Write-Host "Inno Setup: $iscc"

# VB-CABLE: use the one in vendor\ or download it from the official site; always check the SHA-256.
New-Item -ItemType Directory -Force vendor | Out-Null
$vbZipPath = Join-Path $root "vendor\$VbCableZip"
if (-not (Test-Path $vbZipPath)) {
    Write-Host "Downloading $VbCableUrl ..."
    Invoke-WebRequest -Uri $VbCableUrl -OutFile $vbZipPath -UseBasicParsing
}
$vbHash = (Get-FileHash $vbZipPath -Algorithm SHA256).Hash.ToLower()
if ($vbHash -ne $VbCableSha256) {
    throw "Unexpected SHA-256 for $VbCableZip`: $vbHash (expected $VbCableSha256)"
}

$dist = Join-Path $root 'dist'
$app = Join-Path $dist 'app'
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Force "$app\licenses", "$app\vbcable" | Out-Null

Write-Host 'Building...'
cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
Copy-Item target\release\micapp.exe, target\release\mic.exe $app
Copy-Item LICENSE "$app\LICENSE.txt"

Write-Host 'Generating third-party licenses...'
cargo about generate about.hbs -o "$app\THIRD-PARTY-LICENSES.html"
if ($LASTEXITCODE -ne 0) { throw 'cargo-about failed.' }
# The Slint license is not SPDX and does not go into the HTML: it ships as its own file.
$slint = (cargo metadata --format-version 1 | ConvertFrom-Json).packages |
    Where-Object { $_.name -eq 'slint' } | Select-Object -First 1
$slintLicense = Join-Path (Split-Path $slint.manifest_path) 'LICENSES\LicenseRef-Slint-Royalty-free-2.0.md'
Copy-Item $slintLicense "$app\licenses\Slint-Royalty-free-2.0.md"

Write-Host "Extracting $VbCableZip..."
Expand-Archive $vbZipPath "$app\vbcable" -Force
$vbSetup = Join-Path $app 'vbcable\VBCABLE_Setup_x64.exe'
$sig = Get-AuthenticodeSignature $vbSetup
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Burel|VB-Audio') {
    throw "Unexpected signature on VBCABLE_Setup_x64.exe: $($sig.Status) / $($sig.SignerCertificate.Subject)"
}
Write-Host "VB-CABLE signed by: $($sig.SignerCertificate.Subject)"

Write-Host 'Building the installer...'
& $iscc /Q "/DAppVersion=$version" installer\mic.iss
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed.' }

$setupName = "mic-setup-$version.exe"
$setup = Join-Path $dist $setupName
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
"$hash  $setupName" | Out-File -Encoding ascii "$setup.sha256"

# Release notes from the template.
$notes = (Get-Content installer\release-notes.md -Raw -Encoding UTF8).
    Replace('{{VERSION}}', $version).Replace('{{SHA256}}', $hash)
[IO.File]::WriteAllText((Join-Path $dist 'release-notes.md'), $notes, (New-Object System.Text.UTF8Encoding $false))

Write-Host ''
Write-Host "Done: $setup"
Write-Host "SHA-256: $hash"
