# Opens a file with sg-io's `open_file` example (dev-release) and reports its
# timings and the process's memory: once the file is open (working set and
# private bytes, sampled while it waits after opening), the peak while
# opening (Windows' peak working set at that moment), and the peak over the
# whole run, saving included. Then it saves a copy (`<name>.saved.xlsx`);
# `-Recalc` recalculates first.
# Make the test files first (see crates/sg-io/tests/big_files.rs).
# Usage: ./scripts/measure-open.ps1 D:\cargo-target\big-files\cells-1m.xlsx
param([Parameter(Mandatory)][string]$File, [switch]$Recalc)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

cargo build -p sg-io --profile dev-release --example open_file 2>&1 | Select-Object -Last 1
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
$exe = Join-Path $target 'dev-release\examples\open_file.exe'
$out = New-TemporaryFile
$arguments = @("`"$File`"")
if ($Recalc) { $arguments += '--recalc' }
$process = Start-Process -FilePath $exe -ArgumentList $arguments -NoNewWindow -PassThru -RedirectStandardOutput $out
$wsOpen = 0; $privateOpen = 0; $peakOpening = 0; $peak = 0
while (-not $process.HasExited) {
    try {
        $p = Get-Process -Id $process.Id
        $peak = [Math]::Max($peak, $p.PeakWorkingSet64)
        if ($privateOpen -eq 0 -and (Get-Content $out -Raw -ErrorAction SilentlyContinue) -match 'OPENED') {
            $peakOpening = $p.PeakWorkingSet64
            Start-Sleep -Milliseconds 500
            $p = Get-Process -Id $process.Id
            $wsOpen = $p.WorkingSet64; $privateOpen = $p.PrivateMemorySize64
        }
    } catch { }
    Start-Sleep -Milliseconds 50
}
Get-Content $out | Where-Object { $_ -ne 'OPENED' }
Remove-Item $out
'{0}: memory once open {1:N0} MB working set, {2:N0} MB private; peak while opening {3:N0} MB ({4:N2}x); peak overall {5:N0} MB' -f `
    (Split-Path $File -Leaf), ($wsOpen / 1MB), ($privateOpen / 1MB), ($peakOpening / 1MB),
    ($(if ($wsOpen) { $peakOpening / $wsOpen } else { 0 })), ($peak / 1MB)
