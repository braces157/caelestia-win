#requires -Version 5.1
# Regenerate the README using offscreen Direct2D frames and a synthetic media session.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
$oldDemo = $env:SHELL_DEMO_PATH
$oldRender = $env:SHELL_RENDER_DIR
$oldIcon = $env:SHELL_RENDER_ICON_EXE
try {
    $null = Get-Command ffmpeg -ErrorAction Stop
    $out = New-Item -ItemType Directory -Force -Path 'target\demo'
    $null = New-Item -ItemType Directory -Force -Path 'docs\media'
    $env:SHELL_DEMO_PATH = Join-Path $out.FullName 'dashboard.bgra'
    $env:SHELL_RENDER_DIR = $out.FullName
    $env:SHELL_RENDER_ICON_EXE = $null
    cargo test --locked -p caelestia-shell render_shell
    if ($LASTEXITCODE) { throw 'Offscreen render failed.' }

    $video = @('-v', 'error', '-y', '-f', 'rawvideo', '-pix_fmt', 'bgra', '-s', '930x510', '-r', '20', '-i', $env:SHELL_DEMO_PATH)
    $palette = 'split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle'
    ffmpeg @video -filter_complex $palette -loop 0 docs/media/dashboard.gif
    if ($LASTEXITCODE) { throw 'GIF encoding failed.' }
    ffmpeg @video -c:v libx264 -crf 16 -pix_fmt yuv420p -movflags +faststart target/demo/dashboard.mp4
    if ($LASTEXITCODE) { throw 'MP4 encoding failed.' }

    foreach ($item in @{ 'light' = 10; 'audio' = 5; 'notifications' = 18; 'network' = 13 }.GetEnumerator()) {
        ffmpeg -v error -y -i "target/demo/view$($item.Value).png" -frames:v 1 -compression_level 9 "docs/media/$($item.Key).png"
        if ($LASTEXITCODE) { throw "Failed exporting $($item.Key)" }
    }
    Remove-Item -LiteralPath $env:SHELL_DEMO_PATH
} finally {
    $env:SHELL_DEMO_PATH = $oldDemo
    $env:SHELL_RENDER_DIR = $oldRender
    $env:SHELL_RENDER_ICON_EXE = $oldIcon
    Pop-Location
}
