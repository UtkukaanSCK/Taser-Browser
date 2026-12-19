# Puts the README's screenshots together from what the self-test build
# captured with XB_SELFTEST_SHOTS=1 (src/selftest.rs, mod shots): for each of
# light and dark, shot-<theme>.txt names the window's size and each part
# (strip, page, overlay) with its place in the window, in physical pixels.
# The parts are drawn in that order, the picture is cut to -Height logical
# pixels from the top (the window's lower part is empty new tab page), given
# a one-pixel edge and written to docs/media/screenshot-<theme>.png. The cut
# must hold the whole overlay (the main menu, to its bottom edge): a cut
# that would split it is refused.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File docs/media/make_screenshots.ps1 -Shots <folder>
#
# Uses only System.Drawing, which ships with Windows PowerShell.

param(
    [Parameter(Mandatory = $true)][string]$Shots,
    [int]$Height = 548
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$out = $PSScriptRoot
$edges = @{ light = '#d0d7de'; dark = '#30363d' }

foreach ($theme in 'light', 'dark') {
    $list = Join-Path $Shots "shot-$theme.txt"
    # @(): a file of one line would otherwise be a string, not a list.
    $lines = @(Get-Content -LiteralPath $list)
    $head = $lines[0] -split ' '
    if ($head[0] -ne 'window') { throw "${list}: the first line is not the window" }
    $width = [int]$head[1]
    $scale = [double]::Parse($head[3], [Globalization.CultureInfo]::InvariantCulture)
    $cut = [Math]::Min([int]$head[2], [int][Math]::Round($Height * $scale))

    # Every part the run listed must have been taken, and the picture needs
    # all three: nothing is written from a run that lost one.
    if ($lines.Count -lt 2) { throw "${list}: no parts listed" }
    $parts = @()
    foreach ($line in $lines[1..($lines.Count - 1)]) {
        if (-not $line.Trim()) { continue }
        $f = $line -split ' '
        if ($f.Count -ne 6 -or [int]$f[3] -le 0 -or [int]$f[4] -le 0) {
            throw "${list}: part '$($f[0])' has no place in the window"
        }
        if (-not (Test-Path -LiteralPath (Join-Path $Shots $f[5]) -PathType Leaf)) {
            throw "${list}: part '$($f[0])' was not captured ($($f[5]) is missing)"
        }
        $parts += , $f
    }
    foreach ($need in 'ui', 'page', 'overlay') {
        if (-not ($parts | Where-Object { $_[0] -eq $need })) { throw "${list}: no '$need' part" }
    }
    foreach ($f in $parts | Where-Object { $_[0] -eq 'overlay' }) {
        $bottom = [int]$f[2] + [int]$f[4]
        if ($bottom -ge $cut) { throw "${list}: the overlay ends at $bottom, past the cut at $cut; raise -Height" }
    }

    $picture = New-Object System.Drawing.Bitmap $width, $cut
    $g = [System.Drawing.Graphics]::FromImage($picture)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
    foreach ($f in $parts) {
        $part = [System.Drawing.Image]::FromFile((Join-Path $Shots $f[5]))
        # Each capture is the part's own size; drawn 1:1 at its place.
        $g.DrawImage($part, [int]$f[1], [int]$f[2], [int]$f[3], [int]$f[4])
        $part.Dispose()
    }
    $pen = New-Object System.Drawing.Pen ([System.Drawing.ColorTranslator]::FromHtml($edges[$theme])), 1
    $g.DrawRectangle($pen, 0, 0, $width - 1, $cut - 1)
    $pen.Dispose()
    $g.Dispose()

    $target = Join-Path $out "screenshot-$theme.png"
    $picture.Save($target, [System.Drawing.Imaging.ImageFormat]::Png)
    $picture.Dispose()
    "{0}: {1}x{2}, {3} bytes" -f $target, $width, $cut, (Get-Item -LiteralPath $target).Length
}
