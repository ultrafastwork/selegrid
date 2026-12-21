# Publishes a release that installed copies update to: ./scripts/release.ps1 [-Notes notes.md] [-Draft]
#
# For the version in Cargo.toml (crates/sg-app/nsh.json must say the same), it
#   1. builds the installer and the app's folder (scripts/build-installer.ps1),
#   2. zips the folder as Selegrid-<version>-windows-x86_64.zip,
#   3. writes latest.json, signed with the update key (`nsh update-manifest`),
#      and a patch from the latest release's zip,
#   4. tags v<version> if needed and makes the GitHub release with the zip, the
#      manifest, its signature and the installer.
# Installed copies read releases/latest/download/latest.json, and take only a
# manifest signed with the key whose public half is in crates/sg-app/nsh.json
# ("updater"), which the app folder's nsh\assets\nsh-updater.json copies.
#
# The secret key stays off the repository: $env:SELEGRID_UPDATE_KEY, or
# %USERPROFILE%\.selegrid\keys\selegrid-updates.secret (`nsh keygen`). Lost, no
# installed copy takes an update again until it is reinstalled by hand.
#
# What changed: -Notes <file> (Markdown), else the commit subjects since the
# last tag. -Draft makes a draft release, which installed copies don't see.
param(
    [string]$Notes,
    [switch]$Draft
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$repo = 'ultrafastwork/selegrid'
Push-Location $root
try {
    $key = if ($env:SELEGRID_UPDATE_KEY) { $env:SELEGRID_UPDATE_KEY } else {
        Join-Path $env:USERPROFILE '.selegrid\keys\selegrid-updates.secret'
    }
    if (-not (Test-Path $key)) { throw "the update key isn't at $key" }
    if (git status --porcelain) { throw 'commit or stash the changes first' }
    git fetch origin --quiet
    if ((git rev-parse HEAD) -ne (git rev-parse '@{u}')) { throw 'push (or pull) first: the branch differs from origin' }

    $meta = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    $version = ($meta.packages | Where-Object name -eq 'sg-app').version
    $nshVersion = (Get-Content crates\sg-app\nsh.json -Raw | ConvertFrom-Json).version
    if ($nshVersion -ne $version) { throw "crates/sg-app/nsh.json says $nshVersion, Cargo.toml $version" }
    $tag = "v$version"
    gh release view $tag --repo $repo *> $null
    if (-not $LASTEXITCODE) { throw "release $tag is out already: raise the version first" }

    $built = & (Join-Path $PSScriptRoot 'build-installer.ps1') | Select-Object -Last 1
    $out = Join-Path $meta.target_directory "release-$version"
    if (Test-Path $out) { Remove-Item -Recurse -Force $out }
    New-Item -ItemType Directory $out | Out-Null

    # The zip holds the one folder, as NSH's updater wants it.
    $zip = Join-Path $out "Selegrid-$version-windows-x86_64.zip"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($built.App, $zip, [IO.Compression.CompressionLevel]::Optimal, $true)

    if (-not $Notes) {
        $last = git describe --tags --abbrev=0 2>$null
        $range = if ($last) { "$last..HEAD" } else { 'HEAD' }
        $lines = git log --no-merges --format='- %s' $range | Where-Object { $_ -notmatch '^- vbump' }
        $Notes = Join-Path $out 'notes.md'
        [IO.File]::WriteAllText($Notes, (($lines | Select-Object -First 40) -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
    }

    # A patch from the latest release's zip: copies on that version download it
    # instead of the whole zip (others, and any whose folder differs, get the zip).
    $previous = @()
    $last = gh release view --repo $repo --json tagName --jq .tagName 2>$null
    if ($LASTEXITCODE -eq 0 -and $last) {
        $from = Join-Path $out 'previous'
        gh release download $last --repo $repo --pattern '*-windows-x86_64.zip' --dir $from
        if ($LASTEXITCODE) { throw "could not download $last's zip to patch from" }
        $previous = @('--previous', (Get-ChildItem $from -Filter '*.zip' | Select-Object -First 1).FullName)
    }
    else { Write-Warning 'no earlier release: no patch' }

    nsh update-manifest --entry crates\sg-app --key $key --notes $Notes @previous `
        --base-url "https://github.com/$repo/releases/download/$tag" -o $out $zip
    if ($LASTEXITCODE) { throw 'nsh update-manifest failed' }
    $manifest = Join-Path $out 'latest.json'
    $signature = Join-Path $out 'latest.json.sig'
    foreach ($f in $manifest, $signature) { if (-not (Test-Path $f)) { throw "$f wasn't written" } }
    $patches = @(Get-ChildItem $out -Filter '*.patch' | ForEach-Object FullName)
    if ($previous -and -not $patches) { throw 'nsh update-manifest wrote no patch' }

    if (-not (git tag --list $tag)) {
        git tag -a $tag -m $tag
        if ($LASTEXITCODE) { throw "could not tag $tag" }
    }
    git push origin $tag
    if ($LASTEXITCODE) { throw "could not push $tag" }

    $assets = @($zip, $manifest, $signature, $built.Installer) + $patches
    $draftFlag = if ($Draft) { @('--draft') } else { @() }
    gh release create $tag @assets --repo $repo --title "Selegrid $version" --notes-file $Notes --verify-tag @draftFlag
    if ($LASTEXITCODE) { throw 'gh release create failed' }
    [pscustomobject]@{ Release = "https://github.com/$repo/releases/tag/$tag"; Assets = $assets }
}
finally { Pop-Location }
