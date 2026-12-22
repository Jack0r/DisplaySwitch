# Creates resources/app.ico (display icon with switch arrows) in several sizes.
# The entries are PNG-compressed (supported since Windows Vista), which keeps the file small.
# Usage: powershell -ExecutionPolicy Bypass -File tools/make-icon.ps1
Add-Type -AssemblyName System.Drawing

$sizes = 16, 20, 24, 32, 48, 64, 256
$pngs = @()
foreach ($s in $sizes) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.Clear([System.Drawing.Color]::Transparent)
    $u = $s / 16.0

    # Display (frame + screen) and stand
    $frame = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 40, 44, 52))
    $screen = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 56, 152, 236))
    $g.FillRectangle($frame, [single](0.5 * $u), [single](1.5 * $u), [single](15 * $u), [single](10 * $u))
    $g.FillRectangle($screen, [single](1.5 * $u), [single](2.5 * $u), [single](13 * $u), [single](8 * $u))
    $g.FillRectangle($frame, [single](6.5 * $u), [single](11.5 * $u), [single](3 * $u), [single](2 * $u))
    $g.FillRectangle($frame, [single](4 * $u), [single](13.5 * $u), [single](8 * $u), [single](1.5 * $u))

    # Two arrows (switching), white
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::White), ([single][Math]::Max(1.0, 1.3 * $u))
    $g.DrawLine($pen, [single](4 * $u), [single](5 * $u), [single](11 * $u), [single](5 * $u))
    $g.DrawLine($pen, [single](9 * $u), [single](3.6 * $u), [single](11 * $u), [single](5 * $u))
    $g.DrawLine($pen, [single](12 * $u), [single](8 * $u), [single](5 * $u), [single](8 * $u))
    $g.DrawLine($pen, [single](7 * $u), [single](9.4 * $u), [single](5 * $u), [single](8 * $u))
    $g.Dispose()

    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    $pngs += , @($s, $ms.ToArray())
}

$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([UInt16]0); $w.Write([UInt16]1); $w.Write([UInt16]$pngs.Count)
$offset = 6 + 16 * $pngs.Count
foreach ($p in $pngs) {
    $dim = if ($p[0] -ge 256) { 0 } else { $p[0] }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([UInt16]1); $w.Write([UInt16]32)
    $w.Write([UInt32]$p[1].Length); $w.Write([UInt32]$offset)
    $offset += $p[1].Length
}
foreach ($p in $pngs) { $w.Write($p[1]) }
$w.Flush()
$target = Join-Path $PSScriptRoot '..\resources\app.ico'
[System.IO.File]::WriteAllBytes($target, $out.ToArray())
"app.ico written: $((Get-Item $target).Length) bytes"
