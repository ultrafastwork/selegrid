# Builds the installer: ./scripts/build-installer.ps1
# An optimized build of the app (the `release` profile), laid out as it is
# installed (scripts/app-folder.ps1) and packed by Inno Setup
# (`scoop install extras/inno-setup`) into <target>\installer. Signing is up
# to whoever has a certificate: without one Windows warns on other computers.
# Writes the installer's and the app folder's paths.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) { throw 'Inno Setup is not here: scoop install extras/inno-setup' }
Push-Location $root
try {
    $meta = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    $version = ($meta.packages | Where-Object name -eq 'sg-app').version
    cargo build --release -p sg-app
    if ($LASTEXITCODE) { throw 'the build failed' }
    $program = Join-Path $meta.target_directory 'release\sg-app.exe'
    $out = Join-Path $meta.target_directory 'installer'
    $app = & (Join-Path $PSScriptRoot 'app-folder.ps1') $program $version $out
    & $iscc /Qp "/DAppVersion=$version" "/DAppDir=$app" "/DOutDir=$out" installer\Selegrid.iss
    if ($LASTEXITCODE) { throw 'Inno Setup failed' }
    [pscustomobject]@{
        Installer = (Join-Path $out "Selegrid-$version-setup.exe")
        App       = $app
        Version   = $version
    }
}
finally { Pop-Location }
