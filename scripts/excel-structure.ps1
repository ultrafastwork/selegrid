# Makes the same structure edits in the installed Excel (hidden, COM) and in
# FastSpreadsheet (crates/fs-core/examples/structure_edits.rs), then checks
# that Excel opens ours without repairs and compares the two cell by cell
# (excel-compare.ps1). The original is only read.
# Usage: ./scripts/excel-structure.ps1 original.xlsx out-folder edit [edit ...]
#   edits as structure_edits takes them: 'insert-rows|Sheet1|5|2',
#   'delete-cols|Data|3|1', 'add-sheet|1', 'delete-sheet|Old', 'rename|A|B',
#   'move|Data|0', 'hide-rows|Sheet1|4|6', 'sort|Sheet1|A2:F90|B,D-[|case]'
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
cargo build -q -p fs-core --example structure_edits
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
& (Join-Path $target 'debug\examples\structure_edits.exe') $source $byUs @Edits
if ($LASTEXITCODE -ne 0) { throw 'structure_edits failed' }

& (Join-Path $PSScriptRoot 'excel-check.ps1') $byUs
& (Join-Path $PSScriptRoot 'excel-compare.ps1') $byExcel $byUs