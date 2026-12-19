# Clipboard round trips with the installed Excel (hidden, through COM), for M5.
#
#   ./scripts/excel-clipboard.ps1 dump <folder>
#       Fills a sheet in Excel with values, formulas and formats, copies it,
#       and saves what Excel put on the clipboard (text.txt, html.html,
#       xmlss.xml) into <folder>: what our reader must understand.
#   ./scripts/excel-clipboard.ps1 paste <folder>
#       Puts <folder>'s text.txt, html.html and xmlss.xml (written by our
#       writer: `cargo run -p fs-io --example clipboard_out -- <folder>`) on
#       the clipboard, pastes it into Excel and checks every cell against
#       <folder>/expected.tsv (row, column, formula, value as Excel shows it,
#       bold, number format). Fails on any difference.
#       -Only xml|html|text puts just that format on the clipboard (with the
#       text, as programs always do) and checks expected-<format>.tsv.
#       -AsIs pastes what is on the clipboard already (put there by the app's
#       own code: `cargo run -p fs-app --example clipboard_live -- put <folder>`).
#   ./scripts/excel-clipboard.ps1 dump <folder> -Run '<command>'
#       Runs <command> while Excel's copy is still on the clipboard (Excel
#       renders its formats on request), e.g. the app's reader:
#       -Run 'cargo run -q -p fs-app --example clipboard_live -- get <folder>'.
param(
    [Parameter(Mandatory)][ValidateSet('dump', 'paste')][string]$Mode,
    [Parameter(Mandatory)][string]$Folder,
    [ValidateSet('all', 'xml', 'html', 'text')][string]$Only = 'all',
    [switch]$AsIs,
    [string]$Run
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
# Raw clipboard bytes of a named format (.NET's own reading of
# "HTML Format" comes back empty for Excel's).
Add-Type -Namespace Fs -Name Clip -MemberDefinition @"
[DllImport("user32.dll")] static extern bool OpenClipboard(IntPtr h);
[DllImport("user32.dll")] static extern bool CloseClipboard();
[DllImport("user32.dll")] static extern IntPtr GetClipboardData(uint f);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern uint RegisterClipboardFormatW(string n);
[DllImport("kernel32.dll")] static extern IntPtr GlobalLock(IntPtr h);
[DllImport("kernel32.dll")] static extern bool GlobalUnlock(IntPtr h);
[DllImport("kernel32.dll")] static extern UIntPtr GlobalSize(IntPtr h);
public static byte[] Get(string name) {
    if (!OpenClipboard(IntPtr.Zero)) return null;
    try {
        IntPtr h = GetClipboardData(RegisterClipboardFormatW(name));
        if (h == IntPtr.Zero) return null;
        IntPtr p = GlobalLock(h);
        int n = (int)GlobalSize(h);
        byte[] b = new byte[n];
        System.Runtime.InteropServices.Marshal.Copy(p, b, 0, n);
        GlobalUnlock(h);
        return b;
    } finally { CloseClipboard(); }
}
"@
New-Item -ItemType Directory -Force $Folder | Out-Null
$Folder = (Resolve-Path $Folder).Path

$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
$failed = 0
try {
    $wb = $excel.Workbooks.Add()
    $ws = $wb.Worksheets.Item(1)
    if ($Mode -eq 'dump') {
        $ws.Range('A1').Value2 = 'Name'
        $ws.Range('B1').Value2 = 'Amount'
        $ws.Range('C1').Value2 = 'Date'
        $ws.Range('D1').Value2 = 'Double'
        $ws.Range('A1:D1').Font.Bold = $true
        $ws.Range('A1:D1').Interior.Color = 0x00FFFF   # BGR: yellow
        $ws.Range('A2').Value2 = 'Apples'
        $ws.Range('A3').Value2 = "Line one`nline two"
        $ws.Range('A3').WrapText = $true
        $ws.Range('A4').Value2 = "tab`there"
        $ws.Range('B2').Value2 = 1234.5
        $ws.Range('B3').Value2 = -7
        $ws.Range('B2:B3').NumberFormat = '#,##0.00'
        $ws.Range('B3').Font.Color = 0x0000FF          # red
        $ws.Range('C2').Formula = '=DATE(2026,1,31)'
        $ws.Range('C2').NumberFormat = 'm/d/yyyy'
        $ws.Range('C3').Value2 = 0.25
        $ws.Range('C3').NumberFormat = '0%'
        $ws.Range('D2').Formula = '=B2*2'
        $ws.Range('D3').Formula = '=SUM($B$2:B3)'
        $ws.Range('D4').Formula = '=1/0'
        $ws.Range('B4').Value2 = $true
        $ws.Range('C4').Value2 = "'007"
        $ws.Range('A5').Value2 = 'Merged title'
        $ws.Range('A5:C5').Merge()
        $ws.Range('A5').HorizontalAlignment = -4108    # center
        $ws.Range('D5').Value2 = 'Big'
        $ws.Range('D5').Font.Name = 'Arial'
        $ws.Range('D5').Font.Size = 14
        $ws.Range('D5').Font.Italic = $true
        $ws.Range('D5').Font.Underline = 2
        $ws.Range('A1:D1').Borders.Item(9).LineStyle = 1  # bottom edge
        $ws.Range('A1:D1').Borders.Item(9).Weight = -4138 # medium
        $ws.Range('A1:D5').Copy() | Out-Null
        $data = [System.Windows.Forms.Clipboard]::GetDataObject()
        Write-Host ('Formats: ' + ($data.GetFormats() -join ', '))
        $text = $data.GetData('UnicodeText')
        [IO.File]::WriteAllText((Join-Path $Folder 'text.txt'), $text, [Text.UTF8Encoding]::new($false))
        # The raw bytes (UTF-8 with CF_HTML's byte offsets), not .NET's string.
        $bytes = [Fs.Clip]::Get('HTML Format')
        $end = [Array]::IndexOf($bytes, [byte]0)
        if ($end -ge 0) { $bytes = $bytes[0..($end - 1)] }
        [IO.File]::WriteAllBytes((Join-Path $Folder 'html.html'), [byte[]]$bytes)
        $xml = $data.GetData('XML Spreadsheet')
        if ($xml -is [IO.Stream]) {
            $bytes = [byte[]]::new($xml.Length); [void]$xml.Read($bytes, 0, $bytes.Length)
            [IO.File]::WriteAllBytes((Join-Path $Folder 'xmlss.xml'), $bytes)
        }
        Write-Host "Saved to $Folder"
        if ($Run) {
            Invoke-Expression $Run
            if ($LASTEXITCODE -ne 0) { Write-Host "FAIL $Run" -ForegroundColor Red; $failed++ }
        }
    } else {
        $data = [System.Windows.Forms.DataObject]::new()
        $text = [IO.File]::ReadAllText((Join-Path $Folder 'text.txt'))
        $data.SetData('UnicodeText', $text)
        $htmlPath = Join-Path $Folder 'html.html'
        if ((Test-Path $htmlPath) -and ($Only -in 'all', 'html')) {
            $bytes = [IO.File]::ReadAllBytes($htmlPath)
            $data.SetData('HTML Format', [IO.MemoryStream]::new($bytes))
        }
        $xmlPath = Join-Path $Folder 'xmlss.xml'
        if ((Test-Path $xmlPath) -and ($Only -in 'all', 'xml')) {
            $data.SetData('XML Spreadsheet', [IO.MemoryStream]::new([IO.File]::ReadAllBytes($xmlPath)))
        }
        if (-not $AsIs) { [System.Windows.Forms.Clipboard]::SetDataObject($data, $true) }
        $ws.Activate()
        $ws.Range('A1').Select() | Out-Null
        $ws.Paste()
        $name = if ($Only -in 'html', 'text') { "expected-$Only.tsv" } else { 'expected.tsv' }
        $expected = Import-Csv (Join-Path $Folder $name) -Delimiter "`t"
        foreach ($e in $expected) {
            $cell = $ws.Cells.Item([int]$e.row, [int]$e.col)
            $formula = if ($cell.HasFormula) { $cell.Formula } else { '' }
            $got = @{ formula = $formula; text = $cell.Text; bold = [string]$cell.Font.Bold; format = $cell.NumberFormat }
            foreach ($k in 'formula', 'text', 'bold', 'format') {
                if ($e.$k -ne $null -and $e.$k -ne '*' -and $e.$k -ne $got[$k]) {
                    Write-Host ("FAIL R{0}C{1} {2}: expected '{3}', Excel has '{4}'" -f $e.row, $e.col, $k, $e.$k, $got[$k]) -ForegroundColor Red
                    $failed++
                }
            }
        }
        if ($failed -eq 0) { Write-Host "OK   $($expected.Count) cells as expected" -ForegroundColor Green }
    }
    $wb.Close($false)
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}
exit $failed
