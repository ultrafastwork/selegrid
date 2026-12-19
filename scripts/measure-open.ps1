# Opens a file with fs-io's `open_file` example (dev-release) and reports its
# timings and the process's memory once the file is open (working set and
# private bytes, sampled while it waits after opening), then lets it
# recalculate and save a copy.
# Make the test files first (see crates/fs-io/tests/big_files.rs).
# Usage: ./scripts/measure-open.ps1 D:\cargo-target\big-files\cells-1m.xlsx
param([Parameter(Mandatory)][string]$File)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

cargo build -p fs-io --profile dev-release --example open_file 2>&1 | Select-Object -Last 1
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
$exe = Join-Path $target 'dev-release\examples\open_file.exe'
$out = New-TemporaryFile
$process = Start-Process -FilePath $exe -ArgumentList "`"$File`"" -NoNewWindow -PassThru -RedirectStandardOutput $out
$peakOpen = 0; $privateOpen = 0; $peak = 0
while (-not $process.HasExited) {
    try {
        $p = Get-Process -Id $process.Id
        $peak = [Math]::Max($peak, $p.WorkingSet64)
        if ((Get-Content $out -Raw -ErrorAction SilentlyContinue) -match 'OPENED' -and $privateOpen -eq 0) {
            Start-Sleep -Milliseconds 500
            $p = Get-Process -Id $process.Id
            $peakOpen = $p.WorkingSet64; $privateOpen = $p.PrivateMemorySize64
        }
    } catch { }
    Start-Sleep -Milliseconds 100
}
Get-Content $out | Where-Object { $_ -ne 'OPENED' }
Remove-Item $out
'{0}: memory once open {1:N0} MB working set, {2:N0} MB private; peak {3:N0} MB' -f `
    (Split-Path $File -Leaf), ($peakOpen / 1MB), ($privateOpen / 1MB), ($peak / 1MB)
