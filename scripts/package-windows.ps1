# Build Windows alpha artifacts: portable ZIP + per-user MSI + SHA-256 sums.
# Usage:
#   powershell -NoProfile -File scripts\package-windows.ps1
#   powershell -NoProfile -File scripts\package-windows.ps1 -FfmpegDir C:\ffmpeg\bin
# Options:
#   -Version <semver>   Override workspace version (default from Cargo.toml).
#   -OutDir <dir>       Output directory (default: dist).
#   -FfmpegDir <dir>    Optionally copy ffmpeg.exe/ffprobe.exe into the portable ZIP.
#                       The MSI never bundles FFmpeg; use `chamfer setup ffmpeg`.
#   -SkipBuild          Reuse target\release binaries.
#   -SkipZip / -SkipMsi Skip one artifact.
#   -KeepStage          Keep the staging folder in OutDir.
param(
    [string]$Version = "",
    [string]$OutDir = "dist",
    [string]$FfmpegDir = "",
    [switch]$SkipBuild,
    [switch]$SkipZip,
    [switch]$SkipMsi,
    [switch]$KeepStage
)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

if (-not $Version) {
    $cargo = Get-Content (Join-Path $Root "Cargo.toml") -Raw
    if ($cargo -match '(?ms)\[workspace\.package\].*?version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "cannot read workspace version from Cargo.toml"
    }
}

if (-not $SkipBuild) {
    # Stamp the exact commit into the binary even if Cargo reuses cached
    # build-script output.
    $commit = (& git rev-parse --short=12 HEAD 2>$null)
    if ($LASTEXITCODE -eq 0 -and $commit) {
        $env:CHAMFER_GIT_COMMIT = $commit.Trim()
    }
    cargo build --release --locked -p chamfer -p chamferd
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
$Release = Join-Path $Root "target\release"
foreach ($name in @("chamfer.exe", "chamferd.exe")) {
    $path = Join-Path $Release $name
    if (-not (Test-Path $path)) { throw "missing release binary: $path" }
}

New-Item -ItemType Directory -Force (Join-Path $Root $OutDir) | Out-Null
$OutRoot = (Resolve-Path (Join-Path $Root $OutDir)).Path
$StageName = "chamfer-$Version-windows-x64"
$Stage = Join-Path $OutRoot $StageName
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force $Stage | Out-Null
New-Item -ItemType Directory -Force (Join-Path $Stage "docs") | Out-Null

Copy-Item (Join-Path $Release "chamfer.exe") $Stage
Copy-Item (Join-Path $Release "chamferd.exe") $Stage
foreach ($file in @("README.md", "LICENSE-MIT", "LICENSE-APACHE")) {
    Copy-Item (Join-Path $Root $file) $Stage
}
foreach ($doc in @("windows-install.md", "qc.md", "recovery.md", "relink.md", "benchmarks/m5.md")) {
    $src = Join-Path $Root "docs\$doc"
    if (Test-Path $src) {
        $dest = Join-Path $Stage "docs\$doc"
        New-Item -ItemType Directory -Force (Split-Path -Parent $dest) | Out-Null
        Copy-Item $src $dest
    }
}
Copy-Item (Join-Path $Root "docs\windows-install.md") (Join-Path $Stage "INSTALL.md")

$Commit = "unknown"
try {
    $Commit = (& git rev-parse --short=12 HEAD 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $Commit) { $Commit = "unknown" }
} catch { $Commit = "unknown" }
$Commit = $Commit.Trim()

$versionText = @"
chamfer $Version
commit: $Commit
target: windows-x64
license: MIT OR Apache-2.0
ffmpeg: not bundled in the default package; run `chamfer setup ffmpeg` or setup-ffmpeg.cmd
"@
Set-Content -Path (Join-Path $Stage "VERSION.txt") -Value $versionText -Encoding ASCII

$versionJson = & (Join-Path $Stage "chamfer.exe") version --json
if ($LASTEXITCODE -ne 0) { throw "chamfer version --json failed" }
Set-Content -Path (Join-Path $Stage "version.json") -Value ($versionJson -join "`n") -Encoding ASCII

$setupCmd = @"
@echo off
setlocal
"%~dp0chamfer.exe" setup check --require >nul 2>&1
if errorlevel 1 (
  echo FFmpeg is missing. Downloading FFmpeg into the user-local Chamfer folder...
  "%~dp0chamfer.exe" setup ffmpeg
  if errorlevel 1 exit /b 1
)
"%~dp0chamfer.exe" setup check
"@
Set-Content -Path (Join-Path $Stage "setup-ffmpeg.cmd") -Value $setupCmd -Encoding ASCII

$bundledFfmpeg = $false
if ($FfmpegDir) {
    $ff = Join-Path $FfmpegDir "ffmpeg.exe"
    $fp = Join-Path $FfmpegDir "ffprobe.exe"
    if (-not (Test-Path $ff) -or -not (Test-Path $fp)) {
        throw "-FfmpegDir must contain ffmpeg.exe and ffprobe.exe: $FfmpegDir"
    }
    New-Item -ItemType Directory -Force (Join-Path $Stage "ffmpeg") | Out-Null
    Copy-Item $ff (Join-Path $Stage "ffmpeg")
    Copy-Item $fp (Join-Path $Stage "ffmpeg")
    $ffmpegNote = @"
FFmpeg binaries included in this package were supplied by the packager via -FfmpegDir.
They are not built by Chamfer. Review the FFmpeg build's license and include its
license/notice files when redistributing. Chamfer's own code is MIT OR Apache-2.0.
"@
    Set-Content -Path (Join-Path $Stage "ffmpeg\FFMPEG-NOTICE.txt") -Value $ffmpegNote -Encoding ASCII
    $bundledFfmpeg = $true
}

$hashLines = New-Object System.Collections.Generic.List[string]
$zipPath = Join-Path $OutRoot "chamfer-$Version-windows-x64.zip"
$msiPath = Join-Path $OutRoot "chamfer-$Version-windows-x64.msi"

if (-not $SkipZip) {
    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
    Compress-Archive -Path $Stage -DestinationPath $zipPath -CompressionLevel Optimal
    $zipHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zipPath).Hash.ToLowerInvariant()
    $hashLines.Add("$zipHash  chamfer-$Version-windows-x64.zip")
    Write-Host "ZIP: $zipPath ($([math]::Round((Get-Item $zipPath).Length / 1MB, 2)) MB)"
}

if (-not $SkipMsi) {
    $wix = $null
    $wixCmd = Get-Command wix -ErrorAction SilentlyContinue
    if ($wixCmd) {
        $wix = $wixCmd.Source
    } elseif (Test-Path (Join-Path $env:USERPROFILE ".dotnet\tools\wix.exe")) {
        $wix = Join-Path $env:USERPROFILE ".dotnet\tools\wix.exe"
    }
    if (-not $wix) {
        throw "WiX v5 not found. Install with: dotnet tool install --global wix --version 5.0.2"
    }
    if (Test-Path $msiPath) { Remove-Item -Force $msiPath }
    & $wix build -arch x64 -d "SourceDir=$Stage" -d "Version=$Version" -pdbtype none -o $msiPath (Join-Path $Root "packaging\windows\chamfer.wxs")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if (-not (Test-Path $msiPath)) { throw "WiX did not produce $msiPath" }
    $msiHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $msiPath).Hash.ToLowerInvariant()
    $hashLines.Add("$msiHash  chamfer-$Version-windows-x64.msi")
    Write-Host "MSI: $msiPath ($([math]::Round((Get-Item $msiPath).Length / 1MB, 2)) MB)"
}

if ($hashLines.Count -gt 0) {
    Set-Content -Path (Join-Path $OutRoot "SHA256SUMS.txt") -Value ($hashLines -join "`n") -Encoding ASCII
}

if (-not $KeepStage) {
    Remove-Item -Recurse -Force $Stage
}
Write-Host "Portable package version: $Version (commit $Commit, ffmpeg bundled: $bundledFfmpeg)"
