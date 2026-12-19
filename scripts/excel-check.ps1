# Opens .xlsx files in the installed Excel (hidden, through COM) and reports
# whether each opens without repairs, with what Excel sees in it: sheets,
# pictures and charts, comments, data validation, AutoFilter, tables.
# A file Excel has to repair fails to open here (repairs are refused).
# Usage: ./scripts/excel-check.ps1 file1.xlsx [file2.xlsx ...]
param([Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Files)
$ErrorActionPreference = 'Stop'

$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
$failed = 0
try {
    foreach ($file in $Files) {
        $path = (Resolve-Path $file).Path
        # A repair writes a log (errorNNN.xml) to the temp folder.
        $before = @(Get-ChildItem $env:TEMP -Filter 'error*.xml' -ErrorAction SilentlyContinue | ForEach-Object FullName)
        try {
            # UpdateLinks 0, ReadOnly.
            $wb = $excel.Workbooks.Open($path, 0, $true)
        } catch {
            Write-Host "FAIL $file : Excel could not open it ($($_.Exception.Message))" -ForegroundColor Red
            $failed++
            continue
        }
        $logs = @(Get-ChildItem $env:TEMP -Filter 'error*.xml' -ErrorAction SilentlyContinue |
            Where-Object { $before -notcontains $_.FullName })
        if ($logs.Count -gt 0) {
            Write-Host "FAIL $file : Excel repaired it:" -ForegroundColor Red
            $logs | ForEach-Object { Get-Content $_.FullName -Raw | Write-Host }
            $failed++
        } else {
            Write-Host "OK   $file" -ForegroundColor Green
        }
        foreach ($ws in $wb.Worksheets) {
            $validation = 0
            try { $validation = $ws.Cells.SpecialCells(-4174).Count } catch { }
            $filter = if ($ws.AutoFilterMode) { 'yes' } else { 'no' }
            Write-Host ("     {0}: used {1}, shapes {2}, charts {3}, comments {4}, validated cells {5}, AutoFilter {6}, tables {7}, tab color {8}, orientation {9}" -f `
                $ws.Name, $ws.UsedRange.Address(), $ws.Shapes.Count, $ws.ChartObjects().Count, $ws.Comments.Count,
                $validation, $filter, $ws.ListObjects.Count, $ws.Tab.Color, $ws.PageSetup.Orientation)
        }
        $wb.Close($false)
    }
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    [GC]::Collect()
}
if ($failed -gt 0) { exit 1 }
