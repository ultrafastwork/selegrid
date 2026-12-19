# Compares two workbooks as the installed Excel sees them (hidden, COM): for
# every sheet, each cell's formula (or constant) and its value. Use it on an
# original and the copy FastSpreadsheet saved: they should match.
# Reads both sheets a block of rows at a time, so big files fit in memory
# (11.3M cells: about 10 minutes).
# Usage: ./scripts/excel-compare.ps1 original.xlsx saved.xlsx [-Max 20]
param(
    [Parameter(Mandatory)][string]$Original,
    [Parameter(Mandatory)][string]$Saved,
    [int]$Max = 20,
    [int]$RowsPerBlock = 20000
)
$ErrorActionPreference = 'Stop'

# A range's property as a 1-based 2-D array (Excel gives a plain value for one cell).
function Get-Grid($range, [string]$property) {
    $value = $range.$property
    if ($value -is [array]) { return , $value }
    $grid = [Array]::CreateInstance([object], [int[]]@(1, 1), [int[]]@(1, 1))
    $grid[1, 1] = $value
    return , $grid
}

# What a cell is, for comparing: formula (or constant) and value; $null when empty.
function Get-Cell($formulas, $values, [int]$r, [int]$c) {
    $f = $formulas[$r, $c]
    if ($null -eq $f -or "$f" -eq '') { return $null }
    $v = $values[$r, $c]
    if ($v -is [double]) { $v = [math]::Round($v, 9) }
    return "$f`t$v"
}

$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
$differences = 0
try {
    $a = $excel.Workbooks.Open((Resolve-Path $Original).Path, 0, $true)
    $b = $excel.Workbooks.Open((Resolve-Path $Saved).Path, 0, $true)
    $namesA = @($a.Worksheets | ForEach-Object { $_.Name })
    $namesB = @($b.Worksheets | ForEach-Object { $_.Name })
    if (($namesA -join '|') -ne ($namesB -join '|')) {
        Write-Host "sheets differ: $($namesA -join ', ') / $($namesB -join ', ')" -ForegroundColor Red
        $differences++
    }
    foreach ($name in $namesA) {
        if ($namesB -notcontains $name) { continue }
        $wa = $a.Worksheets.Item($name); $wb = $b.Worksheets.Item($name)
        $ua = $wa.UsedRange; $ub = $wb.UsedRange
        # Both used ranges, together.
        $top = [math]::Min($ua.Row, $ub.Row)
        $left = [math]::Min($ua.Column, $ub.Column)
        $bottom = [math]::Max($ua.Row + $ua.Rows.Count - 1, $ub.Row + $ub.Rows.Count - 1)
        $right = [math]::Max($ua.Column + $ua.Columns.Count - 1, $ub.Column + $ub.Columns.Count - 1)
        $cells = 0; $shown = 0; $before = $differences
        for ($from = $top; $from -le $bottom; $from += $RowsPerBlock) {
            $to = [math]::Min($from + $RowsPerBlock - 1, $bottom)
            $ra = $wa.Range($wa.Cells($from, $left), $wa.Cells($to, $right))
            $rb = $wb.Range($wb.Cells($from, $left), $wb.Cells($to, $right))
            $fa = Get-Grid $ra 'Formula'; $va = Get-Grid $ra 'Value2'
            $fb = Get-Grid $rb 'Formula'; $vb = Get-Grid $rb 'Value2'
            $rows = $fa.GetLength(0); $columns = $fa.GetLength(1)
            for ($r = 1; $r -le $rows; $r++) {
                for ($c = 1; $c -le $columns; $c++) {
                    $x = Get-Cell $fa $va $r $c
                    $y = Get-Cell $fb $vb $r $c
                    if ($null -ne $x) { $cells++ }
                    if ($x -ne $y) {
                        $differences++
                        if ($shown -lt $Max) {
                            Write-Host ("  {0}!R{1}C{2}: '{3}' -> '{4}'" -f $name, ($from + $r - 1), ($left + $c - 1),
                                ($x -replace "`t", ' = '), ($y -replace "`t", ' = '))
                            $shown++
                        }
                    }
                }
            }
        }
        $found = $differences - $before
        Write-Host ("{0}: {1} cells, {2}" -f $name, $cells, $(if ($found) { "$found differences" } else { 'same' }))
    }
    $a.Close($false); $b.Close($false)
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}
if ($differences -gt 0) {
    Write-Host "DIFFERENT: $differences cells" -ForegroundColor Red
    exit 1
}
Write-Host 'SAME' -ForegroundColor Green
exit 0
