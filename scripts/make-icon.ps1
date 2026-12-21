<#
.SYNOPSIS
  Draws the Selegrid mark and writes installer/icon.svg and installer/icon.ico.

.DESCRIPTION
  The mark is the logo's two interlocking pieces, redrawn as polygons so every
  size is sharp and the background is clear. The second piece is the first turned
  half a turn about the centre. The .ico holds every size Windows asks for (Start,
  Search, taskbar, Explorer, title bar at 100-300% scaling), each stored as PNG.

  Run it after changing the shape or colour; build.rs and the installer pick up
  installer/icon.ico.
#>
[CmdletBinding()]
param(
    [string]$OutDir = (Join-Path $PSScriptRoot '..\installer')
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

# The logo's green.
$green = '#3BCB8A'
# One piece, around the centre (0,0), y down. Every slanted edge leans the same:
# 0.946 across for 1 down.
$piece = @(
    @(-83.8, -580), @(627.5, -580), @(444, -386), @(-5.8, -386), @(-371, 0),
    @(-326.5, 47), @(136.5, 47), @(-48, 242), @(-403.6, 242), @(-632.5, 0)
)
$pieces = @($piece, @($piece | ForEach-Object { , @(-$_[0], -$_[1]) }))
# The mark is 1265 wide; leave a little room around it.
$side = 1346.0

function Format-Num([double]$v) { $v.ToString('0.###', [Globalization.CultureInfo]::InvariantCulture) }

# The SVG, for anything that wants the vector.
$half = $side / 2
$paths = foreach ($p in $pieces) {
    $d = ($p | ForEach-Object { '{0},{1}' -f (Format-Num ($_[0] + $half)), (Format-Num ($_[1] + $half)) }) -join ' '
    "  <polygon points=`"$d`" fill=`"$green`"/>"
}
$svg = @(
    "<svg xmlns=`"http://www.w3.org/2000/svg`" viewBox=`"0 0 $(Format-Num $side) $(Format-Num $side)`" width=`"256`" height=`"256`">"
    $paths
    '</svg>'
) -join "`n"
[IO.File]::WriteAllText((Join-Path $OutDir 'icon.svg'), $svg + "`n")

# One PNG per size.
function New-IconPng([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $g.Clear([System.Drawing.Color]::Transparent)
        $brush = New-Object System.Drawing.SolidBrush ([System.Drawing.ColorTranslator]::FromHtml($green))
        $scale = $size / $side
        foreach ($p in $pieces) {
            $pts = [System.Drawing.PointF[]]($p | ForEach-Object {
                    New-Object System.Drawing.PointF ([float](($_[0] + $half) * $scale)), ([float](($_[1] + $half) * $scale))
                })
            $g.FillPolygon($brush, $pts)
        }
        $brush.Dispose()
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        return , $ms.ToArray()
    } finally {
        $g.Dispose(); $bmp.Dispose()
    }
}

$sizes = 16, 20, 24, 32, 40, 48, 64, 96, 128, 256
$images = foreach ($s in $sizes) { , (New-IconPng $s) }

# ICONDIR, one ICONDIRENTRY per image, then the PNGs.
$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $len = $images[$i].Length
    $w.Write([byte]($s % 256)); $w.Write([byte]($s % 256))  # 256 is written as 0
    $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$len); $w.Write([uint32]$offset)
    $offset += $len
}
foreach ($img in $images) { $w.Write($img) }
$w.Flush()
[IO.File]::WriteAllBytes((Join-Path $OutDir 'icon.ico'), $out.ToArray())
$w.Dispose()
Write-Host "Wrote icon.svg and icon.ico ($($sizes -join ', ') px) to $((Resolve-Path $OutDir).Path)"
