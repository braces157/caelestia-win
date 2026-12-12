#requires -Version 5.1
# Package the executable and explicit public files only. Run cargo build --release --locked first.
param([string]$ExePath)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if (-not $ExePath) { $ExePath = 'target\release\caelestia-shell.exe' }
    $exe = Get-Item -LiteralPath $ExePath
    $out = New-Item -ItemType Directory -Force -Path 'target\dist'
    $stage = New-Item -ItemType Directory -Path (Join-Path $out.FullName ([guid]::NewGuid().ToString('N')))
    $bin = New-Item -ItemType Directory -Path (Join-Path $stage.FullName 'caelestia-win')
    $scripts = New-Item -ItemType Directory -Path (Join-Path $bin.FullName 'scripts')
    Copy-Item -LiteralPath $exe.FullName -Destination (Join-Path $bin.FullName 'caelestia-shell.exe')
    Copy-Item -LiteralPath 'scripts\install-startup.ps1','scripts\glazewm-snippet.yaml' -Destination $scripts.FullName
    Copy-Item -LiteralPath 'LICENSE','THIRD_PARTY.md' -Destination $bin.FullName
    Copy-Item -LiteralPath 'licenses' -Destination $bin.FullName -Recurse
    $packages = cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE) { throw 'Could not read the locked dependency list.' }
    $notices = Join-Path $bin.FullName 'licenses\rust-dependencies.txt'
    foreach ($pkg in ($packages | ConvertFrom-Json).packages) {
        if (-not $pkg.source) { continue }
        $dir = Split-Path -Parent $pkg.manifest_path
        $files = Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match '^(LICENSE(-MIT|-UNICODE)?|COPYRIGHT|NOTICE)$' }
        if (-not $files) { throw "Missing license for $($pkg.name)" }
        "----- $($pkg.name) $($pkg.version) -----" | Add-Content -LiteralPath $notices -Encoding UTF8
        foreach ($file in $files) {
            Get-Content -LiteralPath $file.FullName -Encoding UTF8 -Raw | Add-Content -LiteralPath $notices -Encoding UTF8
        }
    }
    $zip = Join-Path $out.FullName 'caelestia-win-x64.zip'
    Compress-Archive -LiteralPath $bin.FullName -DestinationPath $zip -Force
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  caelestia-win-x64.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ASCII
    Write-Output "Created $zip"
} finally {
    Pop-Location
}
