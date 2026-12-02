# Generates the mic icon (assets\icon\mic.ico and mic-256.png) by drawing with Windows GDI+.
# White microphone on a blue rounded square. To change the drawing, edit and run again:
#   powershell -ExecutionPolicy Bypass -File assets\icon\make-icon.ps1

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$out = $PSScriptRoot
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256

function New-RoundedRect([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = 2 * $r
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    $p
}

# Draws in the coordinates of a 256x256 grid, scaled to `size`.
function New-IconBitmap([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::Transparent)
    $s = $size / 256.0
    $g.ScaleTransform($s, $s)

    # Background: blue with a slight top-to-bottom gradient.
    $bg = New-RoundedRect 8 8 240 240 56
    $grad = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        (New-Object System.Drawing.PointF(0, 8)), (New-Object System.Drawing.PointF(0, 248)),
        [System.Drawing.Color]::FromArgb(255, 59, 130, 246), [System.Drawing.Color]::FromArgb(255, 29, 78, 216))
    $g.FillPath($grad, $bg)

    # Thicker stroke at small sizes, so the drawing does not vanish.
    $stroke = if ($size -le 24) { 22 } elseif ($size -le 48) { 18 } else { 15 }
    $white = [System.Drawing.Color]::White
    $pen = New-Object System.Drawing.Pen($white, $stroke)
    $pen.StartCap = 'Round'; $pen.EndCap = 'Round'

    # Microphone capsule.
    $capsule = New-RoundedRect 94 40 68 112 34
    $g.FillPath((New-Object System.Drawing.SolidBrush($white)), $capsule)
    # "U" holder, stem and base.
    $g.DrawArc($pen, 66, 64, 124, 124, 0, 180)
    $g.DrawLine($pen, 128, 188, 128, 210)
    $g.DrawLine($pen, 98, 212, 158, 212)

    $g.Dispose()
    $bmp
}

# .ico file with the images as PNG (accepted by Windows since Vista).
$pngs = foreach ($size in $sizes) {
    $bmp = New-IconBitmap $size
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    if ($size -eq 256) { $bmp.Save((Join-Path $out 'mic-256.png'), [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    , $ms.ToArray()
}

$ico = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter($ico)
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $dim = if ($sizes[$i] -ge 256) { 0 } else { $sizes[$i] }   # 0 means 256
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$pngs[$i].Length); $w.Write([uint32]$offset)
    $offset += $pngs[$i].Length
}
foreach ($png in $pngs) { $w.Write($png) }
$w.Flush()
[IO.File]::WriteAllBytes((Join-Path $out 'mic.ico'), $ico.ToArray())
Write-Host "Generated: mic.ico ($($sizes -join ', ') px) and mic-256.png"
