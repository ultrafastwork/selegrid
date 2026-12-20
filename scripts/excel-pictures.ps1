# Compares pictures with the installed Excel (hidden, COM):
#   ./scripts/excel-pictures.ps1 file.xlsx [more.xlsx ...]
# Each file is opened and saved by our code; then every picture (and chart
# and shape) must have the same name, placement, turn, place and size, to a
# pixel, in the original (Excel), the copy (Excel) and our own reading.
# A file Excel has to repair fails to open here.
#   -OursOnly: the files are ours already; only compare Excel with our reading.
param([Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Files, [switch]$OursOnly)
$ErrorActionPreference = 'Stop'
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
cargo build -q -p fs-io --example pictures
if ($LASTEXITCODE) { exit 1 }
$out = Join-Path ([IO.Path]::GetTempPath()) "fs-excel-pictures-$PID"
New-Item -ItemType Directory -Force $out | Out-Null

# Each object: sheet, name, placement, degrees, left, top, width, height (pt).
function Read-Workbook($excel, $path) {
    $book = $excel.Workbooks.Open($path, 0, $true)
    $n = 0
    foreach ($ws in $book.Worksheets) {
        $n++
        foreach ($s in $ws.Shapes) {
            # Notes and form controls live in another part of the file.
            if ($s.Type -in 4, 8) { continue }
            , @($n, $s.Name, $s.Placement, $s.Rotation, $s.Left, $s.Top, $s.Width, $s.Height)
        }
    }
    $book.Close($false)
}

# What differs between two lists, at most ten lines.
function Compare-Objects($a, $b, $names) {
    $a = @($a); $b = @($b)
    if ($a.Count -ne $b.Count) { "  $($names[0]) has $($a.Count) objects, $($names[1]) $($b.Count)" }
    $lines = 0
    for ($i = 0; $i -lt [Math]::Min($a.Count, $b.Count); $i++) {
        $x = $a[$i]; $y = $b[$i]
        $same = [int]$x[0] -eq [int]$y[0] -and $x[1] -ceq $y[1] -and [int]$x[2] -eq [int]$y[2]
        # A pixel is 0.75 pt, and Excel counts in floats: coarse far down.
        foreach ($k in 3..7) { $same = $same -and [Math]::Abs([double]$x[$k] - [double]$y[$k]) -le 0.8 }
        if (-not $same) {
            $lines++
            if ($lines -le 10) { "  $($names[0]): $($x -join ' | ')`n  $($names[1]): $($y -join ' | ')" }
        }
    }
    if ($lines -gt 10) { "  ... $lines objects differ" }
}

$excel = New-Object -ComObject Excel.Application
$bad = 0
try {
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    foreach ($file in $Files) {
        $path = (Resolve-Path $file).Path
        $saved = Join-Path $out ((Split-Path $path -LeafBase) + '.saved.xlsx')
        $ours = & (Join-Path $target 'debug\examples\pictures.exe') $path $saved
        if ($LASTEXITCODE) { "FAIL $path"; $bad++; continue }
        $mine = @($ours | Where-Object { $_ } | ForEach-Object { , ($_ -split "`t") })
        $diffs = @()
        $a = @(Read-Workbook $excel $path)
        $diffs += Compare-Objects $a $mine @('Excel', 'our reading')
        if (-not $OursOnly) {
            $b = @(Read-Workbook $excel $saved)
            $diffs += Compare-Objects $a $b @('original', 'saved copy')
        }
        $state = if ($diffs) { $bad++; 'DIFF' } else { 'SAME' }
        "$state $(Split-Path $path -Leaf): $($a.Count) objects"
        $diffs
    }
}
finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    Remove-Item -Recurse -Force $out -ErrorAction SilentlyContinue
}
exit [int]($bad -gt 0)
