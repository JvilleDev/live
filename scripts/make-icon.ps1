# Rasterize the logo (same geometry as assets/logo.svg) into assets/logo.png and assets/live.ico.
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $PSScriptRoot '..\assets'

function New-Logo([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.ScaleTransform($size / 256.0, $size / 256.0)

    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = 112
    $path.AddArc(8, 8, $d, $d, 180, 90)
    $path.AddArc(248 - $d, 8, $d, $d, 270, 90)
    $path.AddArc(248 - $d, 248 - $d, $d, $d, 0, 90)
    $path.AddArc(8, 248 - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    $g.FillPath((New-Object System.Drawing.SolidBrush ([System.Drawing.ColorTranslator]::FromHtml('#E5484D'))), $path)

    $g.FillEllipse([System.Drawing.Brushes]::White, 94, 94, 68, 68)
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::White), 22
    $pen.StartCap = 'Round'; $pen.EndCap = 'Round'
    $r = 69.25
    $box = New-Object System.Drawing.RectangleF (128 - $r), (128 - $r), (2 * $r), (2 * $r)
    $g.DrawArc($pen, $box, 129.8, 100.4)
    $g.DrawArc($pen, $box, -50.2, 100.4)
    $g.Dispose()
    $bmp
}

function Get-PngBytes($bmp) {
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    , $ms.ToArray()
}

$big = New-Logo 256
$big.Save((Join-Path $assets 'logo.png'), [System.Drawing.Imaging.ImageFormat]::Png)

$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$images = foreach ($s in $sizes) { , (Get-PngBytes (New-Logo $s)) }
$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $dim = if ($sizes[$i] -eq 256) { 0 } else { $sizes[$i] }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$images[$i].Length); $w.Write([uint32]$offset)
    $offset += $images[$i].Length
}
foreach ($img in $images) { $w.Write([byte[]]$img) }
$w.Flush()
[System.IO.File]::WriteAllBytes((Join-Path (Resolve-Path $assets) 'live.ico'), $out.ToArray())
Write-Host 'wrote assets\logo.png and assets\live.ico'
