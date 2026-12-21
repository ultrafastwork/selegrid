# Compares charts with the installed Excel (hidden, COM):
#   ./scripts/excel-charts.ps1 file.xlsx [more.xlsx ...]
# Each file is opened and saved by our code, and the copy saved again; every
# chart must have the same name, place, size, type, titles, legend and
# series with the same cells in the original (Excel), the second copy
# (Excel) and our own reading.
#   ./scripts/excel-charts.ps1 -Made
# Charts inserted and edited by the app's own code: Excel makes a chart of
# the same cells itself, or finds the edits. A file Excel has to repair
# fails to open here.
param([Parameter(ValueFromRemainingArguments)][string[]]$Files, [switch]$Made)
$ErrorActionPreference = 'Stop'
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
cargo build -q -p sg-io --example charts
if ($LASTEXITCODE) { exit 1 }
$list = Join-Path $target 'debug\examples\charts.exe'
$out = Join-Path ([IO.Path]::GetTempPath()) "sg-excel-charts-$PID"
New-Item -ItemType Directory -Force $out | Out-Null

$kinds = @{
    51 = 'column'; 52 = 'column stacked'; 53 = 'column 100%'; 57 = 'bar'; 58 = 'bar stacked'; 59 = 'bar 100%'
    4 = 'line'; 65 = 'line'; 63 = 'line stacked'; 66 = 'line stacked'; 64 = 'line 100%'; 67 = 'line 100%'
    5 = 'pie'; 69 = 'pie'; -4169 = 'scatter'; 72 = 'scatter'; 73 = 'scatter'; 74 = 'scatter'; 75 = 'scatter'
}
$sides = @{ -4107 = 'bottom'; -4152 = 'right'; -4160 = 'top'; -4131 = 'left'; 2 = 'corner'; -4161 = 'moved' }

# Title, the axes' titles, legend and series, as the example writes them.
function Read-Chart($c) {
    $title = if ($c.HasTitle) { $c.ChartTitle.Formula -replace '[\r\n]+', ' ' } else { '-' }
    $axes = foreach ($a in 1, 2) {
        $t = '-'
        try { if ($c.HasAxis($a, 1) -and $c.Axes($a, 1).HasTitle) { $t = $c.Axes($a, 1).AxisTitle.Formula } } catch { }
        $t
    }
    $legend = if ($c.HasLegend) { $sides[[int]$c.Legend.Position] } else { '-' }
    $n = $c.SeriesCollection().Count
    $series = for ($i = 1; $i -le $n; $i++) {
        $s = $c.SeriesCollection($i)
        "$($kinds[[int]$s.ChartType] ?? "type $($s.ChartType)") $($s.Formula)"
    }
    $series = @($series) | Sort-Object { [int]([regex]::Match($_, ',(\d+)\)$').Groups[1].Value) }
    @($title, $axes[0], $axes[1], $legend, ($series -join ' | '))
}

function Read-Workbook($excel, $path) {
    $book = $excel.Workbooks.Open($path, 0, $true)
    $n = 0
    foreach ($ws in $book.Worksheets) {
        $n++
        foreach ($s in $ws.Shapes) {
            if (-not $s.HasChart) { continue }
            # Text, so that a list of one chart stays a list.
            (@($n, $s.Name, $s.Placement, $s.Left, $s.Top, $s.Width, $s.Height) + (Read-Chart $s.Chart)) -join "`t"
        }
    }
    $book.Close($false)
}

# A workbook's own names are `[0]!Name` in the file and have its name in Excel.
function Edit-Names($text) { $text -replace "(?:'[^'!]*\.xls[xm]'|[\w.-]+\.xls[xm]|\[0\])!", '[0]!' }

# Whether two descriptions (title on) are the same.
function Test-Same($a, $b) {
    if ("$($a[0])$($b[0])" -like '*? *') { return $true }
    foreach ($k in 0..4) {
        $x = Edit-Names "$($a[$k])"; $y = Edit-Names "$($b[$k])"
        if ($x -ceq $y) { continue }
        # A legend moved by hand has no side in Excel.
        if ($k -eq 3 -and 'moved' -in $x, $y -and '-' -notin $x, $y) { continue }
        # The series' name as the title: Excel gives the text.
        if ($k -eq 0 -and "$x$y" -like '*(name) *') { continue }
        return $false
    }
    $true
}

function Compare-Charts($a, $b, $names) {
    $a = @($a); $b = @($b)
    if ($a.Count -ne $b.Count) { "  $($names[0]) has $($a.Count) charts, $($names[1]) $($b.Count)" }
    for ($i = 0; $i -lt [Math]::Min($a.Count, $b.Count); $i++) {
        $x = $a[$i] -split "`t"; $y = $b[$i] -split "`t"
        $same = $x[0] -eq $y[0] -and $x[1] -ceq $y[1] -and $x[2] -eq $y[2]
        foreach ($k in 3..6) { $same = $same -and [Math]::Abs([double]$x[$k] - [double]$y[$k]) -le 0.8 }
        $same = $same -and (Test-Same $x[7..11] $y[7..11])
        if (-not $same) { "  $($names[0]): $($a[$i])`n  $($names[1]): $($b[$i])" }
    }
}

$excel = New-Object -ComObject Excel.Application
$bad = 0
try {
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    if ($Made) {
        $path = Join-Path $out 'made.xlsx'
        $cases = cargo run -q -p sg-app --example chart_cases -- $path
        if ($LASTEXITCODE) { throw 'the example failed' }
        $book = $excel.Workbooks.Open($path, 0, $true)
        $ws = $book.Worksheets.Item(1)
        $good = 0
        foreach ($case in $cases) {
            $f = $case -split "`t"
            $s = $ws.Shapes.Item($f[1])
            $ours = Read-Chart $s.Chart
            $size = $s.Width, $s.Height
            if ($f[0] -eq 'insert') {
                $ws.Range($f[2]).Select() | Out-Null
                $theirs = $ws.Shapes.AddChart2(-1, [int]$f[3])
                $want = Read-Chart $theirs.Chart
                $wantSize = $theirs.Width, $theirs.Height
                $theirs.Delete()
                $what = "type $($f[3]) of $($f[2])"
            } else { $want = $f[2..6]; $wantSize = $size; $what = 'edited' }
            $same = [Math]::Abs($size[0] - $wantSize[0]) -le 0.8 -and [Math]::Abs($size[1] - $wantSize[1]) -le 0.8
            if ($same -and (Test-Same $want $ours)) { $good++ }
            else { $bad++; "DIFF $($f[1]), $what`n  wanted: $($want -join ' ; ') $wantSize`n  ours: $($ours -join ' ; ') $size" }
        }
        "$good of $(@($cases).Count) charts made by the app are as Excel's"
        $book.Close($false)
        $Files = @($Files | Where-Object { $_ }) + $path
    }
    foreach ($file in $Files) {
        $path = (Resolve-Path $file).Path
        $base = Join-Path $out (Split-Path $path -LeafBase)
        $mine = & $list $path "$base.saved.xlsx"
        if (-not $LASTEXITCODE) { & $list "$base.saved.xlsx" "$base.again.xlsx" | Out-Null }
        if ($LASTEXITCODE) { "FAIL $path"; $bad++; continue }
        $a = @(Read-Workbook $excel $path)
        $b = @(Read-Workbook $excel "$base.again.xlsx")
        $diffs = @(Compare-Charts $a $mine @('Excel', 'our reading')) + @(Compare-Charts $a $b @('original', 'saved twice'))
        if ($diffs) { $bad++; "DIFF $(Split-Path $path -Leaf)"; $diffs } else { "SAME $(Split-Path $path -Leaf): $($a.Count) charts" }
    }
}
finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
    Remove-Item -Recurse -Force $out -ErrorAction SilentlyContinue
}
exit [int]($bad -gt 0)