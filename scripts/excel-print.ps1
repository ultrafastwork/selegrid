# Compares printing with the installed Excel (hidden, COM):
#   ./scripts/excel-print.ps1 file.xlsx [more.xlsx ...] [-Out folder]
# Each file's page setup, number of pages and page breaks, as Excel sees them,
# must be the same in ours and in a copy saved twice by our code. Nothing goes
# to a printer: both write a PDF of the whole workbook into <folder>\excel and
# <folder>\ours, to lay side by side. Excel measures with its active printer:
# "Microsoft Print to PDF", for this Excel only.
[CmdletBinding(PositionalBinding = $false)]
param([Parameter(ValueFromRemainingArguments)][string[]]$Files, [string]$Out)
$ErrorActionPreference = 'Stop'
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
cargo build -q -p fs-app --profile dev-release --example print_pages
if ($LASTEXITCODE) { exit 1 }
$run = Join-Path $target 'dev-release\examples\print_pages.exe'
if (-not $Out) { $Out = Join-Path $target 'excel-print' }
$theirs = Join-Path $Out 'excel'
$ours = Join-Path $Out 'ours'
New-Item -ItemType Directory -Force $theirs, $ours | Out-Null

# A line per visible sheet: its pages, and everything in Page Setup.
function Read-Workbook($excel, $path, $pdf) {
    $book = $excel.Workbooks.Open($path, 0, $true)
    try {
        foreach ($ws in $book.Worksheets) {
            if ($ws.Visible -ne -1) { continue }
            $ws.Activate()
            $excel.ActiveWindow.View = 2
            $p = $ws.PageSetup
            $rows = for ($i = 1; $i -le $ws.HPageBreaks.Count; $i++) { $ws.HPageBreaks.Item($i).Location.Row }
            $cols = for ($i = 1; $i -le $ws.VPageBreaks.Count; $i++) { $ws.VPageBreaks.Item($i).Location.Column }
            $sides = foreach ($s in 'Left', 'Right', 'Top', 'Bottom', 'Header', 'Footer') {
                [Math]::Round($p."${s}Margin", 1)
            }
            $texts = foreach ($s in 'LeftHeader', 'CenterHeader', 'RightHeader', 'LeftFooter', 'CenterFooter', 'RightFooter') { $p.$s }
            $more = foreach ($s in 'PaperSize', 'Orientation', 'Zoom', 'FitToPagesWide', 'FitToPagesTall', 'PrintArea',
                'PrintTitleRows', 'PrintTitleColumns', 'CenterHorizontally', 'CenterVertically', 'PrintGridlines',
                'PrintHeadings', 'BlackAndWhite', 'Order', 'FirstPageNumber', 'PrintErrors',
                'OddAndEvenPagesHeaderFooter', 'DifferentFirstPageHeaderFooter') { "$s $($p.$s)" }
            [pscustomobject]@{
                Sheet = $ws.Name
                Pages = "pages $($p.Pages.Count) | rows $($rows -join ',') | cols $($cols -join ',')"
                Setup = "margins $($sides -join ' ') | texts $($texts -join ' / ') | $($more -join ' | ')"
            }
        }
        if ($pdf) {
            try { $book.ExportAsFixedFormat(0, $pdf) }
            catch { Write-Warning "Excel wrote no PDF of $(Split-Path $path -Leaf): $($_.Exception.Message)" }
        }
    }
    finally { $book.Close($false) }
}

$excel = New-Object -ComObject Excel.Application
$bad = 0
try {
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    $excel.AutomationSecurity = 3
    [void]$excel.Workbooks.Add()
    $devices = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Devices'
    $port = ($devices.'Microsoft Print to PDF' -split ',')[1]
    $excel.ActivePrinter = "Microsoft Print to PDF on $port"
    foreach ($file in $Files) {
        $path = (Resolve-Path $file).Path
        $name = Split-Path $path -LeafBase
        $mine = @{}
        foreach ($line in & $run $ours $path) {
            $part = $line -split ' \| '
            $mine[$part[1]] = ($part[2..4] | ForEach-Object Trim) -join ' | '
        }
        $diffs = @()
        $a = @(Read-Workbook $excel $path (Join-Path $theirs "$name.pdf"))
        $b = @(Read-Workbook $excel (Join-Path $ours "$name.saved.xlsx"))
        foreach ($sheet in $a) {
            $pages = ($sheet.Pages -split ' \| ' | ForEach-Object Trim) -join ' | '
            if ($mine[$sheet.Sheet] -ne $pages) {
                $diffs += "  $($sheet.Sheet)`n    Excel $pages`n    ours  $($mine[$sheet.Sheet])"
            }
            $copy = $b | Where-Object Sheet -eq $sheet.Sheet
            if ("$($copy.Pages) $($copy.Setup)" -ne "$($sheet.Pages) $($sheet.Setup)") {
                $diffs += "  $($sheet.Sheet)`n    original   $($sheet.Pages) $($sheet.Setup)`n    saved copy $($copy.Pages) $($copy.Setup)"
            }
        }
        $state = if ($diffs) { $bad++; 'DIFF' } else { 'SAME' }
        "$state $name`: $($a.Count) sheets"
        $diffs
    }
}
finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}
"PDFs: $theirs and $ours"
exit [int]($bad -gt 0)
