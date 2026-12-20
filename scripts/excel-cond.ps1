# Compares conditional formats with the installed Excel (hidden, COM):
#   ./scripts/excel-cond.ps1 file.xlsx [more.xlsx ...]
# For each file: our saved copy must list the same rules in Excel as the
# original, and every cell a rule covers must show the same fill, text color
# and bold in the original (Excel), the copy (Excel) and our own engine.
param([Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Files)
$ErrorActionPreference = 'Stop'
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
cargo build -q -p fs-io --example cond_looks
if ($LASTEXITCODE) { exit 1 }
$out = Join-Path ([IO.Path]::GetTempPath()) "fs-excel-cond-$PID"
New-Item -ItemType Directory -Force $out | Out-Null

function Rgb($bgr) { $b = [int]$bgr; '{0:X2}{1:X2}{2:X2}' -f ($b -band 255), (($b -shr 8) -band 255), (($b -shr 16) -band 255) }

# The rules of a workbook, and what each cell in `$cells` shows.
function Read-Workbook($excel, $path, $cells) {
    $book = $excel.Workbooks.Open($path, 0, $true)
    $rules = foreach ($ws in $book.Worksheets) {
        $all = $ws.Cells.FormatConditions
        for ($i = 1; $i -le $all.Count; $i++) {
            $f = $all.Item($i)
            $one = try { $f.Formula1 } catch { '' }
            $two = try { $f.Formula2 } catch { '' }
            $op = try { $f.Operator } catch { '' }
            $stop = try { $f.StopIfTrue } catch { '' }
            "$($ws.Name) $i type $($f.Type) op $op stop $stop $($f.AppliesTo.Address($false, $false)) $one $two"
        }
    }
    $shown = @{}
    foreach ($c in $cells) {
        $cell = $book.Worksheets.Item([int]$c[0]).Cells.Item([int]$c[1], [int]$c[2])
        $d = $cell.DisplayFormat
        $fill = if ($d.Interior.Pattern -eq -4142) { '' } else { Rgb $d.Interior.Color }
        $own = if ($cell.Interior.Pattern -eq -4142) { '' } else { Rgb $cell.Interior.Color }
        $font = Rgb $d.Font.Color
        # Only what the rules change, as our engine reports it.
        $shown["$($c[0]) $($c[1]) $($c[2])"] = @(
            $(if ($fill -eq $own) { '' } else { $fill }),
            $(if ($font -eq (Rgb $cell.Font.Color)) { '' } else { $font }),
            ([bool]$d.Font.Bold -and -not [bool]$cell.Font.Bold)
        ) -join ' '
    }
    $book.Close($false)
    @{ rules = @($rules); shown = $shown }
}

$excel = New-Object -ComObject Excel.Application
$bad = 0
try {
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    foreach ($file in $Files) {
        $path = (Resolve-Path $file).Path
        $saved = Join-Path $out ((Split-Path $path -LeafBase) + '.saved.xlsx')
        $ours = & (Join-Path $target 'debug\examples\cond_looks.exe') $path $saved
        if ($LASTEXITCODE) { "FAIL $path"; $bad++; continue }
        $cells = @($ours | ForEach-Object { , ($_ -split "`t") })
        $a = Read-Workbook $excel $path $cells
        $b = Read-Workbook $excel $saved $cells
        $rules = @(Compare-Object $a.rules $b.rules)
        $copy = @($a.shown.Keys | Where-Object { $a.shown[$_] -ne $b.shown[$_] })
        $off = foreach ($c in $cells) {
            $key = "$($c[0]) $($c[1]) $($c[2])"
            $mine = "$($c[3]) $($c[4]) $($c[5])"
            if ($mine -ne $a.shown[$key]) { "  sheet, row, column $key`: Excel '$($a.shown[$key])', ours '$mine'" }
        }
        $off = @($off)
        $state = if ($rules.Count + $copy.Count + $off.Count) { $bad++; 'DIFF' } else { 'SAME' }
        "$state $(Split-Path $path -Leaf): $($a.rules.Count) rules, $($cells.Count) cells; rules changed by saving $($rules.Count), cells changed by saving $($copy.Count), cells judged differently $($off.Count)"
        $rules | Select-Object -First 10 | ForEach-Object { "  $($_.SideIndicator) $($_.InputObject)" }
        $off | Select-Object -First 25
    }
}
finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    Remove-Item -Recurse -Force $out -ErrorAction SilentlyContinue
}
exit [int]($bad -gt 0)