# Compares data validation with the installed Excel (hidden, COM):
#   ./scripts/excel-valid.ps1 file.xlsx [more.xlsx ...]
# For each file: every validated cell must have the same rule and messages in
# our saved copy as in the original, and Excel and our engine must agree on
# whether what it holds fits.
param([Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Files)
$ErrorActionPreference = 'Stop'
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
cargo build -q -p sg-io --example valid_checks
if ($LASTEXITCODE) { exit 1 }
$out = Join-Path ([IO.Path]::GetTempPath()) "sg-excel-valid-$PID"
New-Item -ItemType Directory -Force $out | Out-Null

# The rule of each cell in `$cells`, and whether its content fits it.
function Read-Workbook($excel, $path, $cells) {
    $book = $excel.Workbooks.Open($path, 0, $true)
    $rules = @{}; $fits = @{}
    $parts = 'Type', 'AlertStyle', 'Operator', 'Formula1', 'Formula2', 'IgnoreBlank', 'InCellDropdown',
        'ShowInput', 'InputTitle', 'InputMessage', 'ShowError', 'ErrorTitle', 'ErrorMessage'
    foreach ($c in $cells) {
        $key = "$($c[0]) $($c[1]) $($c[2])"
        $v = $book.Worksheets.Item([int]$c[0]).Cells.Item([int]$c[1], [int]$c[2]).Validation
        $rules[$key] = @($parts | ForEach-Object { try { "$_=$($v.$_)" } catch { "$_=none" } }) -join '; '
        $fits[$key] = try { [string][bool]$v.Value } catch { 'none' }
    }
    # How many cells have a rule: none may come or go.
    $count = foreach ($ws in $book.Worksheets) {
        try { "$($ws.Name) $($ws.Cells.SpecialCells(-4174).Address($false, $false))" } catch { "$($ws.Name) none" }
    }
    $book.Close($false)
    @{ rules = $rules; fits = $fits; where = ($count -join '; ') }
}

$excel = New-Object -ComObject Excel.Application
$bad = 0
try {
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    foreach ($file in $Files) {
        $path = (Resolve-Path $file).Path
        $saved = Join-Path $out ((Split-Path $path -LeafBase) + '.saved.xlsx')
        $ours = & (Join-Path $target 'debug\examples\valid_checks.exe') $path $saved
        if ($LASTEXITCODE) { "FAIL $path"; $bad++; continue }
        $cells = @($ours | ForEach-Object { , ($_ -split "`t") })
        $a = Read-Workbook $excel $path $cells
        $b = Read-Workbook $excel $saved $cells
        $changed = @($a.rules.Keys | Where-Object { $a.rules[$_] -ne $b.rules[$_] })
        $off = @(foreach ($c in $cells) {
                $key = "$($c[0]) $($c[1]) $($c[2])"
                if ([string][bool]::Parse($c[3]) -ne $a.fits[$key]) {
                    "  sheet, row, column $key`: Excel $($a.fits[$key]), ours $($c[3]); $($a.rules[$key])"
                }
            })
        $moved = $a.where -ne $b.where
        $state = if ($changed.Count + $off.Count + [int]$moved) { $bad++; 'DIFF' } else { 'SAME' }
        "$state $(Split-Path $path -Leaf): $($cells.Count) cells; rules changed by saving $($changed.Count), cells judged differently $($off.Count)"
        if ($moved) { "  validated cells were $($a.where)"; "  and are now $($b.where)" }
        $changed | Select-Object -First 10 | ForEach-Object { "  $_ was $($a.rules[$_])"; "  $_ is  $($b.rules[$_])" }
        $off | Select-Object -First 25
    }
}
finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    Remove-Item -Recurse -Force $out -ErrorAction SilentlyContinue
}
exit [int]($bad -gt 0)
