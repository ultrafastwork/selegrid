# Compares two workbooks as the installed Excel sees them (hidden, COM): for
# every sheet, each cell's formula (or constant) and its value. Use it on an
# original and the copy FastSpreadsheet saved: they should match.
# Usage: ./scripts/excel-compare.ps1 original.xlsx saved.xlsx [-Max 20]
param(
    [Parameter(Mandatory)][string]$Original,
    [Parameter(Mandatory)][string]$Saved,
    [int]$Max = 20
)
$ErrorActionPreference = 'Stop'

function Read-Book($excel, $path) {
    $wb = $excel.Workbooks.Open((Resolve-Path $path).Path, 0, $true)
    $sheets = [ordered]@{}
    foreach ($ws in $wb.Worksheets) {
        $cells = @{}
        $used = $ws.UsedRange
        $formulas = $used.Formula
        $values = $used.Value2
        $top = $used.Row; $left = $used.Column
        if ($used.Count -eq 1) {
            $cells["R${top}C${left}"] = "$formulas`t$values"
        } else {
            for ($r = 1; $r -le $formulas.GetLength(0); $r++) {
                for ($c = 1; $c -le $formulas.GetLength(1); $c++) {
                    $f = $formulas[$r, $c]; $v = $values[$r, $c]
                    if ($null -eq $f -or "$f" -eq '') { continue }
                    if ($v -is [double]) { $v = [math]::Round($v, 9) }
                    $cells["R$($top + $r - 1)C$($left + $c - 1)"] = "$f`t$v"
                }
            }
        }
        $sheets[$ws.Name] = $cells
    }
    $wb.Close($false)
    return $sheets
}

$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
try {
    $a = Read-Book $excel $Original
    $b = Read-Book $excel $Saved
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}

$differences = 0
if (($a.Keys -join '|') -ne ($b.Keys -join '|')) {
    Write-Host "sheets differ: $($a.Keys -join ', ') / $($b.Keys -join ', ')" -ForegroundColor Red
    $differences++
}
foreach ($name in $a.Keys) {
    if (-not $b.Contains($name)) { continue }
    $x = $a[$name]; $y = $b[$name]
    $keys = @($x.Keys) + @($y.Keys) | Sort-Object -Unique
    $shown = 0
    foreach ($k in $keys) {
        if ($x[$k] -ne $y[$k]) {
            $differences++
            if ($shown -lt $Max) {
                Write-Host ("  {0}!{1}: '{2}' -> '{3}'" -f $name, $k, ($x[$k] -replace "`t", ' = '), ($y[$k] -replace "`t", ' = '))
                $shown++
            }
        }
    }
    Write-Host ("{0}: {1} cells, {2}" -f $name, $x.Count, $(if ($shown) { "$shown+ differences" } else { 'same' }))
}
if ($differences -gt 0) {
    Write-Host "DIFFERENT: $differences cells" -ForegroundColor Red
    exit 1
}
Write-Host 'SAME' -ForegroundColor Green
