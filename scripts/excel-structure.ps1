# Makes the same structure edits in the installed Excel (hidden, COM) and in
# FastSpreadsheet (crates/sg-core/examples/structure_edits.rs), then checks
# that Excel opens ours without repairs and compares the two cell by cell
# (excel-compare.ps1). The original is only read.
# Usage: ./scripts/excel-structure.ps1 original.xlsx out-folder edit [edit ...]
#   edits as structure_edits takes them: 'insert-rows|Sheet1|5|2',
#   'insert-cells|Sheet1|B4:C5|down' (or right), 'delete-cells|Sheet1|B4:C5|up'
#   (or left), 'delete-cols|Data|3|1', 'add-sheet|1', 'delete-sheet|Old', 'rename|A|B',
#   'move|Data|0', 'hide-rows|Sheet1|4|6', 'sort|Sheet1|A2:F90|B,D-[|case]',
#   'filter|Sheet1|A1:F90|2|>=5&<9' (or '=a*', 'values:a;b', 'top:10', 'above')
# Filtered sheets are also compared by which rows Excel shows of each file,
# sorted ones by where their pictures, shapes and charts are.
param(
    [Parameter(Mandatory)][string]$Original,
    [Parameter(Mandatory)][string]$OutFolder,
    [Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Edits
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $OutFolder | Out-Null
$source = (Resolve-Path $Original).Path
$name = [IO.Path]::GetFileNameWithoutExtension($source)
$byExcel = Join-Path (Resolve-Path $OutFolder).Path "$name.excel.xlsx"
$byUs = Join-Path (Resolve-Path $OutFolder).Path "$name.ours.xlsx"

$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
try {
    $wb = $excel.Workbooks.Open($source, 0, $true)
    foreach ($edit in $Edits) {
        $p = $edit.Split('|')
        switch ($p[0]) {
            'insert-rows' { $ws = $wb.Worksheets.Item($p[1]); $a = [int]$p[2]; $b = $a + [int]$p[3] - 1; [void]$ws.Rows("${a}:${b}").Insert() }
            'delete-rows' { $ws = $wb.Worksheets.Item($p[1]); $a = [int]$p[2]; $b = $a + [int]$p[3] - 1; [void]$ws.Rows("${a}:${b}").Delete() }
            'insert-cols' { $ws = $wb.Worksheets.Item($p[1]); $a = [int]$p[2]; $b = $a + [int]$p[3] - 1; [void]$ws.Range($ws.Columns($a), $ws.Columns($b)).Insert() }
            'delete-cols' { $ws = $wb.Worksheets.Item($p[1]); $a = [int]$p[2]; $b = $a + [int]$p[3] - 1; [void]$ws.Range($ws.Columns($a), $ws.Columns($b)).Delete() }
            'insert-cells' { [void]$wb.Worksheets.Item($p[1]).Range($p[2]).Insert($(if ($p[3] -eq 'down') { -4121 } else { -4161 })) }
            'delete-cells' { [void]$wb.Worksheets.Item($p[1]).Range($p[2]).Delete($(if ($p[3] -eq 'up') { -4162 } else { -4159 })) }
            'hide-rows' { $ws = $wb.Worksheets.Item($p[1]); $ws.Rows("$($p[2]):$($p[3])").Hidden = $true }
            'hide-cols' { $ws = $wb.Worksheets.Item($p[1]); $ws.Range($ws.Columns([int]$p[2]), $ws.Columns([int]$p[3])).Hidden = $true }
            'add-sheet' {
                $at = [int]$p[1]
                if ($at -lt $wb.Worksheets.Count) { [void]$wb.Worksheets.Add($wb.Worksheets.Item($at + 1)) }
                else { [void]$wb.Worksheets.Add([Type]::Missing, $wb.Worksheets.Item($wb.Worksheets.Count)) }
            }
            'delete-sheet' { $wb.Worksheets.Item($p[1]).Delete() }
            'rename' { $wb.Worksheets.Item($p[1]).Name = $p[2] }
            'move' {
                $ws = $wb.Worksheets.Item($p[1]); $to = [int]$p[2]
                if ($to -eq 0) { $ws.Move($wb.Worksheets.Item(1)) }
                else {
                    $others = @($wb.Worksheets | Where-Object { $_.Name -ne $ws.Name })
                    $ws.Move([Type]::Missing, $others[$to - 1])
                }
            }
            'sort' {
                $ws = $wb.Worksheets.Item($p[1])
                $ws.Sort.SortFields.Clear()
                foreach ($key in $p[3].Split(',')) {
                    $col = $key.TrimEnd('-')
                    $order = if ($key.EndsWith('-')) { 2 } else { 1 }
                    [void]$ws.Sort.SortFields.Add($ws.Range("${col}1"), 0, $order)
                }
                $ws.Sort.SetRange($ws.Range($p[2]))
                $ws.Sort.Header = 2
                $ws.Sort.MatchCase = ($p.Count -gt 4 -and $p[4] -eq 'case')
                $ws.Sort.Apply()
            }
            'filter' {
                $ws = $wb.Worksheets.Item($p[1]); $range = $ws.Range($p[2]); $field = [int]$p[3]; $what = $p[4]
                if ($ws.AutoFilterMode -and $ws.AutoFilter.Range.Address() -ne $range.Address()) { $ws.AutoFilterMode = $false }
                $none = [Type]::Missing
                if ($what -eq 'above') { [void]$range.AutoFilter($field, 33, 11, $none, $true) }
                elseif ($what.StartsWith('top:')) { [void]$range.AutoFilter($field, $what.Substring(4), 3, $none, $true) }
                elseif ($what.StartsWith('values:')) { [void]$range.AutoFilter($field, [string[]]$what.Substring(7).Split(';'), 7, $none, $true) }
                else {
                    $tests = $what.Split('&')
                    if ($tests.Count -gt 1) { [void]$range.AutoFilter($field, $tests[0], 1, $tests[1], $true) }
                    else { [void]$range.AutoFilter($field, $tests[0], 1, $none, $true) }
                }
            }
            default { throw "unknown edit $edit" }
        }
        Write-Host "Excel: $edit"
    }
    $wb.SaveAs($byExcel, 51)
    $wb.Close($false)
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}

$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
cargo build -q -p sg-core --example structure_edits
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
& (Join-Path $target 'debug\examples\structure_edits.exe') $source $byUs @Edits
if ($LASTEXITCODE -ne 0) { throw 'structure_edits failed' }

if ($Edits -like 'filter|*') {
    $excel = New-Object -ComObject Excel.Application
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    try {
        $shown = foreach ($file in $byExcel, $byUs) {
            $wb = $excel.Workbooks.Open($file, 0, $true)
            $lines = foreach ($ws in $wb.Worksheets) {
                if (-not $ws.AutoFilterMode) { continue }
                $areas = @($ws.AutoFilter.Range.Columns(1).SpecialCells(12).Areas | ForEach-Object { $_.Address($false, $false) })
                "$($ws.Name) $($ws.AutoFilter.Range.Address($false, $false)) mode $($ws.FilterMode): $($areas -join ',')"
            }
            $lines -join "`n"
            $wb.Close($false)
        }
    } finally {
        $excel.Quit()
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    }
    if ($shown[0] -cne $shown[1]) {
        $cut = { param($s) if ($s.Length -gt 600) { $s.Substring(0, 600) + '...' } else { $s } }
        Write-Host "Rows shown differ.`nExcel: $(& $cut $shown[0])`nOurs: $(& $cut $shown[1])"
        throw 'the filters differ'
    }
    Write-Host "The same rows show ($($shown[0].Split(',').Count) blocks)."
}

if ($Edits -like 'sort|*') {
    $excel = New-Object -ComObject Excel.Application
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    try {
        $places = foreach ($file in $byExcel, $byUs) {
            $wb = $excel.Workbooks.Open($file, 0, $true)
            $found = @{}
            foreach ($ws in $wb.Worksheets) {
                foreach ($shape in $ws.Shapes) {
                    if ($shape.Type -eq 4) { continue } # a note's box
                    $cell = $shape.TopLeftCell
                    $found["$($ws.Name)/$($shape.ID)/$($shape.Name)"] = "$($cell.Address($false, $false)) +$([math]::Round($shape.Left - $cell.Left)),$([math]::Round($shape.Top - $cell.Top))"
                }
            }
            $wb.Close($false)
            $found
        }
    } finally {
        $excel.Quit()
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    }
    $off = @($places[0].Keys | Where-Object { $places[0][$_] -cne $places[1][$_] })
    if ($off.Count -or $places[0].Count -ne $places[1].Count) {
        $off | Select-Object -First 10 | ForEach-Object { Write-Host "$_ : Excel $($places[0][$_]), ours $($places[1][$_])" }
        throw "$($off.Count) of $($places[0].Count) drawn objects are elsewhere (ours has $($places[1].Count))"
    }
    Write-Host "All $($places[0].Count) pictures, shapes and charts are in the same places."
}

& (Join-Path $PSScriptRoot 'excel-check.ps1') $byUs
& (Join-Path $PSScriptRoot 'excel-compare.ps1') $byExcel $byUs