# Measures clean and incremental build times, with the default MSVC linker and with rust-lld.
# Uses its own target folder, so the shared CARGO_TARGET_DIR (and other projects' builds) is untouched.
# Usage: ./scripts/build-times.ps1 [-Linkers link,lld] [-Profiles dev,dev-release]
param(
    [string[]]$Linkers = @('link', 'lld'),
    [string[]]$Profiles = @('dev', 'dev-release')
)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$shared = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
$timingDir = Join-Path $shared 'fast-spreadsheet-build-times'

function Measure-Cargo([string]$profileName) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    cargo build --workspace --profile $profileName --target-dir $timingDir --quiet
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($profileName)" }
    return [math]::Round($sw.Elapsed.TotalSeconds, 1)
}

function Update-Mtime([string]$path) {
    (Get-Item $path).LastWriteTime = Get-Date
}

$results = @()
foreach ($linker in $Linkers) {
    if ($linker -eq 'lld') {
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = 'rust-lld.exe'
    } else {
        Remove-Item Env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER -ErrorAction SilentlyContinue
    }
    foreach ($profileName in $Profiles) {
        if (Test-Path $timingDir) { Remove-Item -Recurse -Force $timingDir }
        $clean = Measure-Cargo $profileName
        Update-Mtime 'crates/fs-app/src/lib.rs'
        $appEdit = Measure-Cargo $profileName
        Update-Mtime 'crates/fs-calc/src/lib.rs'
        $calcEdit = Measure-Cargo $profileName
        $results += [pscustomobject]@{
            Linker              = $linker
            Profile             = $profileName
            'Clean (s)'         = $clean
            'Edit fs-app (s)'   = $appEdit
            'Edit fs-calc (s)'  = $calcEdit
        }
        Write-Host "$linker / $profileName : clean $clean s, fs-app edit $appEdit s, fs-calc edit $calcEdit s"
    }
}
Remove-Item Env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER -ErrorAction SilentlyContinue
if (Test-Path $timingDir) { Remove-Item -Recurse -Force $timingDir }
$results | Format-Table -AutoSize
