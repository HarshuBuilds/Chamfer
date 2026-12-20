# Validate M5-05 Windows packaging artifacts:
# - ZIP/MSI exist and match SHA256SUMS.txt
# - ZIP extracts and contains expected files/version output
# - MSI installs per-user, runs version/setup check, and exports a short clip
param(
    [string]$DistDir = "dist",
    [string]$Version = ""
)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
if (-not $Version) {
    $cargo = Get-Content (Join-Path $Root "Cargo.toml") -Raw
    if ($cargo -match '(?ms)\[workspace\.package\].*?version\s*=\s*"([^"]+)"') { $Version = $Matches[1] }
}
$OutRoot = (Resolve-Path $DistDir).Path
$zip = Join-Path $OutRoot "chamfer-$Version-windows-x64.zip"
$msi = Join-Path $OutRoot "chamfer-$Version-windows-x64.msi"
$sums = Join-Path $OutRoot "SHA256SUMS.txt"
foreach ($file in @($zip, $msi, $sums)) {
    if (-not (Test-Path $file)) { throw "missing artifact: $file" }
}
# Verify checksums.
foreach ($line in Get-Content $sums) {
    if ($line -match '^\s*([0-9a-fA-F]{64})\s+(.+?)\s*$') {
        $expected = $Matches[1].ToLowerInvariant()
        $file = Join-Path $OutRoot $Matches[2]
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
        if ($actual -ne $expected) { throw "checksum mismatch for $file" }
    }
}
Write-Host "SHA256SUMS verified"

$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("chamfer-pkg-test-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $temp | Out-Null
try {
    # Snapshots of FFmpeg env variables? Run packaged setup check with PATH stripped? We only validate binary starts.
    $extract = Join-Path $temp "zip"
    Expand-Archive -LiteralPath $zip -DestinationPath $extract -Force
    $stage = Join-Path $extract "chamfer-$Version-windows-x64"
    foreach ($rel in @("chamfer.exe", "chamferd.exe", "VERSION.txt", "version.json", "setup-ffmpeg.cmd", "docs\windows-install.md", "LICENSE-MIT", "LICENSE-APACHE")) {
        if (-not (Test-Path (Join-Path $stage $rel))) { throw "ZIP missing $rel" }
    }
    $zipVersion = & (Join-Path $stage "chamfer.exe") version --json
    if ($LASTEXITCODE -ne 0) { throw "packaged chamfer version failed" }
    $zipInfo = $zipVersion | ConvertFrom-Json
    if ($zipInfo.version -ne $Version) { throw "ZIP version $($zipInfo.version) != $Version" }
    $zipCheck = & (Join-Path $stage "chamfer.exe") --json setup check
    if ($LASTEXITCODE -ne 0) { throw "packaged setup check failed" }
    $checkInfo = $zipCheck | ConvertFrom-Json
    Write-Host "ZIP OK: version $($zipInfo.version), commit $($zipInfo.commit), setup ok=$($checkInfo.ok)"

    # MSI administrative extract is not enough: install per-user into a test target.
    $installDir = Join-Path $temp "installed"
    $log = Join-Path $temp "msi-install.log"
    $args = @("/i", "`"$msi`"", "/qn", "/norestart", "/l*v", "`"$log`"", "INSTALLFOLDER=`"$installDir`"")
    $proc = Start-Process -FilePath "msiexec.exe" -ArgumentList $args -Wait -PassThru
    if ($proc.ExitCode -ne 0) {
        $tail = if (Test-Path $log) { (Get-Content $log -Tail 20) -join "`n" } else { "" }
        throw "msiexec install failed with $($proc.ExitCode): $tail"
    }
    if (-not (Test-Path (Join-Path $installDir "chamfer.exe"))) {
        # Some Windows Installer versions ignore INSTALLFOLDER for per-user standard folders.
        $installDir = Join-Path $env:LOCALAPPDATA "Chamfer"
    }
    if (-not (Test-Path (Join-Path $installDir "chamfer.exe"))) {
        throw "MSI did not install chamfer.exe (checked override and LocalAppData)"
    }
    $msiVersion = & (Join-Path $installDir "chamfer.exe") version --json
    if ($LASTEXITCODE -ne 0) { throw "installed chamfer version failed" }
    $msiInfo = $msiVersion | ConvertFrom-Json
    if ($msiInfo.version -ne $Version) { throw "MSI version $($msiInfo.version) != $Version" }
    $msiCheck = & (Join-Path $installDir "chamfer.exe") --json setup check
    if ($LASTEXITCODE -ne 0) { throw "installed setup check failed" }
    $installedCheck = $msiCheck | ConvertFrom-Json
    Write-Host "MSI OK: installed $installDir, version $($msiInfo.version), setup ok=$($installedCheck.ok)"

    # Emulate a clean machine: install FFmpeg beside the installed app (portable
    # layout) using --use-system, then strip PATH of system FFmpeg for the
    # setup check and export. Discovery must use the installed local copy.
    $localFfmpeg = Join-Path $installDir "ffmpeg"
    & (Join-Path $installDir "chamfer.exe") setup ffmpeg --use-system --force --install-dir $localFfmpeg | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "installed chamfer setup ffmpeg --use-system failed" }
    if (-not (Test-Path (Join-Path $localFfmpeg "ffmpeg.exe"))) { throw "local ffmpeg was not installed" }
    $source = Join-Path $temp "source.mp4"
    & (Join-Path $localFfmpeg "ffmpeg.exe") -y -hide_banner -loglevel error -f lavfi -i "testsrc2=size=320x180:rate=10:duration=1" -c:v libx264 -preset ultrafast -crf 32 -pix_fmt yuv420p $source
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg fixture generation failed" }

    $savedPath = $env:PATH
    $savedFfmpeg = $env:CHAMFER_FFMPEG
    $savedFfprobe = $env:CHAMFER_FFPROBE
    $savedFfmpegDir = $env:CHAMFER_FFMPEG_DIR
    try {
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
        Remove-Item Env:CHAMFER_FFMPEG,Env:CHAMFER_FFPROBE,Env:CHAMFER_FFMPEG_DIR -ErrorAction SilentlyContinue
        $cleanCheck = & (Join-Path $installDir "chamfer.exe") --json setup check
        if ($LASTEXITCODE -ne 0) { throw "clean-PATH setup check failed to run" }
        $cleanInfo = $cleanCheck | ConvertFrom-Json
        if (-not $cleanInfo.ok) { throw "clean-PATH setup check did not find local FFmpeg" }
        if ($cleanInfo.ffmpeg.ffmpeg_path -notlike "*$localFfmpeg*") {
            throw "clean-PATH setup check used unexpected ffmpeg: $($cleanInfo.ffmpeg.ffmpeg_path)"
        }

        $project = Join-Path $temp "PkgDemo.chamfer"
        & (Join-Path $installDir "chamfer.exe") init $project --name "PkgDemo" --width 320 --height 180 --fps 10 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "installed chamfer init failed" }
        $import = & (Join-Path $installDir "chamfer.exe") --json import $project $source
        if ($LASTEXITCODE -ne 0) { throw "installed chamfer import failed" }
        $assetId = ($import | ConvertFrom-Json).asset.id
        & (Join-Path $installDir "chamfer.exe") add-clip $project --track V1 --asset $assetId --start 0s --duration 1s | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "installed chamfer add-clip failed" }
        $export = Join-Path $temp "demo.mp4"
        & (Join-Path $installDir "chamfer.exe") export $project --output $export | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "installed chamfer export failed" }
        if (-not (Test-Path $export) -or (Get-Item $export).Length -lt 1000) { throw "installed chamfer export produced no file" }
        Write-Host "CLEAN-PATH LOCAL FFMPEG + EXPORT OK: $export ($((Get-Item $export).Length) bytes)"
    } finally {
        $env:PATH = $savedPath
        if ($null -ne $savedFfmpeg) { $env:CHAMFER_FFMPEG = $savedFfmpeg } else { Remove-Item Env:CHAMFER_FFMPEG -ErrorAction SilentlyContinue }
        if ($null -ne $savedFfprobe) { $env:CHAMFER_FFPROBE = $savedFfprobe } else { Remove-Item Env:CHAMFER_FFPROBE -ErrorAction SilentlyContinue }
        if ($null -ne $savedFfmpegDir) { $env:CHAMFER_FFMPEG_DIR = $savedFfmpegDir } else { Remove-Item Env:CHAMFER_FFMPEG_DIR -ErrorAction SilentlyContinue }
    }

    # Uninstall and make sure the test install is clean.
    $uninstallLog = Join-Path $temp "msi-uninstall.log"
    $uargs = @("/x", "`"$msi`"", "/qn", "/norestart", "/l*v", "`"$uninstallLog`"")
    $uproc = Start-Process -FilePath "msiexec.exe" -ArgumentList $uargs -Wait -PassThru
    if ($uproc.ExitCode -ne 0 -and $uproc.ExitCode -ne 1605) {
        throw "msiexec uninstall failed with $($uproc.ExitCode)"
    }
    Write-Host "MSI UNINSTALL OK"
} finally {
    Remove-Item -Recurse -Force $temp -ErrorAction SilentlyContinue
}
Write-Host "PACKAGE VALIDATION PASS"
