# Inserts pictures of every kind into the installed Excel (hidden, COM) and
# compares the size, the turn and the mirroring with what fs-io gives them.
#   ./scripts/excel-insert.ps1 <empty folder for the pictures>
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Folder | Out-Null
$Folder = (Resolve-Path $Folder).Path
$ours = cargo run -q -p fs-io --example insert_pictures -- $Folder
if ($LASTEXITCODE -ne 0) { throw 'the example failed' }
$bad = 0
$excel = New-Object -ComObject Excel.Application
try {
    $excel.Visible = $false
    $excel.DisplayAlerts = $false
    $book = $excel.Workbooks.Add()
    $sheet = $book.Worksheets.Item(1)
    foreach ($line in $ours) {
        $name, $w, $h, $turn, $flipH, $flipV = $line -split "`t"
        $s = $sheet.Shapes.AddPicture((Join-Path $Folder $name), 0, -1, 10, 10, -1, -1)
        $theirs = '{0:0.00} x {1:0.00}, {2} deg, mirrored {3}/{4}' -f $s.Width, $s.Height, $s.Rotation, [bool]$s.HorizontalFlip, [bool]$s.VerticalFlip
        $mine = '{0:0.00} x {1:0.00}, {2} deg, mirrored {3}/{4}' -f [double]$w, [double]$h, $turn, [bool]::Parse($flipH), [bool]::Parse($flipV)
        $same = [Math]::Abs($s.Width - [double]$w) -le 0.1 -and [Math]::Abs($s.Height - [double]$h) -le 0.1 -and
            $s.Rotation -eq [double]$turn -and [bool]$s.HorizontalFlip -eq [bool]::Parse($flipH) -and [bool]$s.VerticalFlip -eq [bool]::Parse($flipV)
        if ($same) { "SAME $name`: $mine" } else { $bad++; "DIFF $name`: Excel $theirs; ours $mine" }
    }
    $book.Close($false)
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}
if ($bad) { exit 1 }
