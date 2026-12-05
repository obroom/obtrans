# 画图标: 蓝色圆角方块 + 白色的「文」(翻译的通用记号, 16 像素下也认得出)。改了样子后跑一遍:
#   pwsh -File win\assets\make-icon.ps1
# 产出:
#   obtrans.ico        16..256, 嵌进 exe (build.rs)
#   obtrans-icon.png   1024, Mac 版用它生成 .icns (mac/build.sh)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$dir = Split-Path -Parent $MyInvocation.MyCommand.Path

function Draw([int]$n) {
    $bmp = New-Object System.Drawing.Bitmap($n, $n, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.TextRenderingHint = 'AntiAliasGridFit'
    $g.Clear([System.Drawing.Color]::Transparent)
    # 圆角方块: 四周留一点边, 圆角约 22%
    $m = [float]($n * 0.04); $s = [float]($n - 2 * $m); $r = [float]($s * 0.22)
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc($m, $m, 2 * $r, 2 * $r, 180, 90)
    $path.AddArc($m + $s - 2 * $r, $m, 2 * $r, 2 * $r, 270, 90)
    $path.AddArc($m + $s - 2 * $r, $m + $s - 2 * $r, 2 * $r, 2 * $r, 0, 90)
    $path.AddArc($m, $m + $s - 2 * $r, 2 * $r, 2 * $r, 90, 90)
    $path.CloseFigure()
    $blue = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(0x2B, 0x7D, 0xE9))
    $g.FillPath($blue, $path)
    # 字按轮廓画并按实际外框居中 (DrawString 的行框会让字偏上)
    $glyph = New-Object System.Drawing.Drawing2D.GraphicsPath
    $glyph.AddString('文', (New-Object System.Drawing.FontFamily('Microsoft YaHei')), [int][System.Drawing.FontStyle]::Bold, [float]($n * 0.62), (New-Object System.Drawing.PointF(0, 0)), [System.Drawing.StringFormat]::GenericTypographic)
    $b = $glyph.GetBounds()
    $mx = New-Object System.Drawing.Drawing2D.Matrix
    $mx.Translate([float](($n - $b.Width) / 2 - $b.X), [float](($n - $b.Height) / 2 - $b.Y))
    $glyph.Transform($mx)
    $g.FillPath([System.Drawing.Brushes]::White, $glyph)
    $g.Dispose()
    $bmp
}

function PngBytes($bmp) {
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    , $ms.ToArray()
}

# ICO: 每个尺寸一张 PNG, 都是按那个尺寸直接画的 (比大图缩小清楚)
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$pngs = foreach ($n in $sizes) { , @($n, (PngBytes (Draw $n))) }
$out = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter($out)
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$pngs.Count)
$offset = 6 + 16 * $pngs.Count
foreach ($p in $pngs) {
    $n = $p[0]; $len = $p[1].Length
    $bw.Write([byte]($n % 256)); $bw.Write([byte]($n % 256)); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32); $bw.Write([uint32]$len); $bw.Write([uint32]$offset)
    $offset += $len
}
foreach ($p in $pngs) { $bw.Write($p[1]) }
[IO.File]::WriteAllBytes((Join-Path $dir 'obtrans.ico'), $out.ToArray())
[IO.File]::WriteAllBytes((Join-Path $dir 'obtrans-icon.png'), (PngBytes (Draw 1024)))
"obtrans.ico: $($sizes -join ', '), $((Get-Item (Join-Path $dir 'obtrans.ico')).Length) bytes"
