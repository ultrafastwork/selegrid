# Builds the installer: ./scripts/build-installer.ps1
# An optimized build of the app (the `release` profile), packed by Inno Setup
# (`scoop install extras/inno-setup`) into <target>\installer. Signing is up
# to whoever has a certificate: without one Windows warns on other computers.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) { throw 'Inno Setup is not here: scoop install extras/inno-setup' }
Push-Location $root
try {
    $meta = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    $version = ($meta.packages | Where-Object name -eq 'fs-app').version
    cargo build --release -p fs-app
    if ($LASTEXITCODE) { throw 'the build failed' }
    $program = Join-Path $meta.target_directory 'release\fs-app.exe'
    $out = Join-Path $meta.target_directory 'installer'
    & $iscc /Qp "/DAppVersion=$version" "/DProgram=$program" "/DOutDir=$out" installer\FastSpreadsheet.iss
    if ($LASTEXITCODE) { throw 'Inno Setup failed' }
    Get-Item (Join-Path $out "FastSpreadsheet-$version-setup.exe") |
        Select-Object FullName, @{ n = 'MB'; e = { [Math]::Round($_.Length / 1MB, 1) } }
}
finally { Pop-Location }
