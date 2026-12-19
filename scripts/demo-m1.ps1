param(
    [switch]$SkipBuild
)

# M1 gate demo: the CLI cuts, effects, captions, mixes audio, and exports a
# 60 second 1080p MP4 from generated media, then verifies the output.
# Run from anywhere: powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m1.ps1

$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
$work = Join-Path $root "target\m1-gate-demo"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Path $work | Out-Null

$chamfer = Join-Path $root "target/release/chamfer.exe"
if (-not $SkipBuild) {
    Push-Location $root
    & cargo build --release -p chamfer
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "cargo build --release -p chamfer failed" }
    Pop-Location
}
if (-not (Test-Path $chamfer)) { throw "chamfer binary not found at $chamfer" }
foreach ($tool in @("ffmpeg", "ffprobe")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool not found on PATH" }
}

function Invoke-Chamfer {
    param([string[]]$Arguments)
    $output = & $chamfer @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw ("chamfer failed: " + ($Arguments -join " ") + "`n" + ($output -join "`n"))
    }
    return ($output -join "`n")
}

Write-Host "[1/6] Generating 60 s 1080p source video and music WAV..."
$source = Join-Path $work "source.mp4"
& ffmpeg -y -hide_banner -loglevel error -f lavfi -i "testsrc2=size=1920x1080:rate=30:duration=60" -c:v libx264 -preset veryfast -crf 28 -pix_fmt yuv420p $source
if ($LASTEXITCODE -ne 0) { throw "ffmpeg source generation failed" }
$music = Join-Path $work "music.wav"
& ffmpeg -y -hide_banner -loglevel error -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=60" -af "volume=0.8" -ac 2 -c:a pcm_s16le $music
if ($LASTEXITCODE -ne 0) { throw "ffmpeg music generation failed" }

Write-Host "[2/6] Building the 60 s timeline with the Chamfer CLI..."
$bundle = Join-Path $work "M1Gate.chamfer"
$bundleS = $bundle
$null = Invoke-Chamfer @("init", $bundleS, "--name", "M1 Gate", "--fps", "30", "--width", "1920", "--height", "1080")
$importVideo = Invoke-Chamfer @("--json", "import", $bundleS, $source)
$importAudio = Invoke-Chamfer @("--json", "import", $bundleS, $music)
$importedVideo = $importVideo | ConvertFrom-Json
$importedAudio = $importAudio | ConvertFrom-Json
Write-Host ("  imported video: {0} ({1}x{2} @ {3}/{4})" -f $importedVideo.asset.id, $importedVideo.asset.width, $importedVideo.asset.height, $importedVideo.asset.frame_rate.num, $importedVideo.asset.frame_rate.den)
Write-Host ("  imported audio: {0} ({1} Hz, {2} ch)" -f $importedAudio.asset.id, $importedAudio.asset.sample_rate, $importedAudio.asset.channels)

$cuts = @(
    @("c1", "0s", "15s", "0s"),
    @("c2", "15s", "15s", "15s"),
    @("c3", "30s", "15s", "30s"),
    @("c4", "45s", "15s", "45s")
)
foreach ($cut in $cuts) {
    $null = Invoke-Chamfer @("add-clip", $bundleS, "--track", "V1", "--asset", "asset-1", "--start", $cut[1], "--duration", $cut[2], "--source-start", $cut[3], "--clip-id", $cut[0])
}
$null = Invoke-Chamfer @("add-clip", $bundleS, "--track", "A1", "--asset", "asset-2", "--start", "0s", "--duration", "60s", "--clip-id", "music")

# Effects: transforms, BCS, vignette, grain, blur, sharpen, audio gain/fades.
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "c1", "--kind", "brightness_contrast_saturation", "--param", "brightness=0.05", "--param", "contrast=0.1", "--param", "saturation=1.15")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "c1", "--kind", "vignette", "--param", "amount=0.35", "--param", "smoothness=0.5")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "c2", "--kind", "grain", "--param", "amount=0.05", "--param", "seed=11")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "c3", "--kind", "blur", "--param", "sigma=2")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "c4", "--kind", "sharpen", "--param", "amount=0.8")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "c4", "--kind", "transform", "--param", "scale=0.95")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "music", "--kind", "audio.gain", "--param", "gain_db=-6")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "music", "--kind", "audio.fades", "--param", "fade_in=1", "--param", "fade_out=2")
$null = Invoke-Chamfer @("track-audio", $bundleS, "--track", "A1", "--solo")

# Keyframes: fade in and animated brightness.
$null = Invoke-Chamfer @("keyframe-add", $bundleS, "--clip", "c1", "--property", "opacity", "--time", "0s", "--value", "0", "--interpolation", "ease")
$null = Invoke-Chamfer @("keyframe-add", $bundleS, "--clip", "c1", "--property", "opacity", "--time", "1s", "--value", "1", "--interpolation", "linear")
$null = Invoke-Chamfer @("keyframe-add", $bundleS, "--clip", "c2", "--property", "brightness_contrast_saturation.brightness", "--time", "15.5s", "--value", "0")
$null = Invoke-Chamfer @("keyframe-add", $bundleS, "--clip", "c2", "--property", "brightness_contrast_saturation.brightness", "--time", "29.5s", "--value", "0.15")
$null = Invoke-Chamfer @("effect-add", $bundleS, "--clip", "c2", "--kind", "brightness_contrast_saturation", "--param", "brightness=0", "--param", "contrast=0.05")

# Transitions at each cut.
$null = Invoke-Chamfer @("transition-add", $bundleS, "--track", "V1", "--kind", "crossfade", "--at", "15s", "--duration", "0.8s")
$null = Invoke-Chamfer @("transition-add", $bundleS, "--track", "V1", "--kind", "dip_to_black", "--at", "30s", "--duration", "0.8s")
$null = Invoke-Chamfer @("transition-add", $bundleS, "--track", "V1", "--kind", "wipe", "--at", "45s", "--duration", "0.8s", "--param", "direction=left")

# Captions: karaoke and outline presets.
$null = Invoke-Chamfer @("caption-add", $bundleS, "--text", "CHAMFER M1 GATE DEMO", "--start", "2s", "--end", "8s", "--style-param", "preset=karaoke")
$null = Invoke-Chamfer @("caption-add", $bundleS, "--text", "EFFECTS TRANSITION CAPTION AUDIO", "--start", "20s", "--end", "28s", "--style-param", "preset=outline", "--style-param", "font_size=0.05")
$null = Invoke-Chamfer @("caption-add", $bundleS, "--text", "SIXTY SECONDS 1080P", "--start", "50s", "--end", "58s", "--style-param", "preset=karaoke")

$inspect = (Invoke-Chamfer @("--json", "inspect", $bundleS)) | ConvertFrom-Json
Write-Host ("  project revision {0}, tracks {1}, captions {2}" -f $inspect.revision, $inspect.project.sequences[0].tracks.Count, $inspect.project.captions.Count)

Write-Host "[3/6] Rendering preview still and contact sheet..."
$previewPath = Join-Path $work "preview-transition.png"
$frameJson = (Invoke-Chamfer @("--json", "render-frame", $bundleS, "--time", "15.2s", "--output", $previewPath)) | ConvertFrom-Json
$sheetPath = Join-Path $work "contact-sheet.png"
$sheetJson = (Invoke-Chamfer @("--json", "contact-sheet", $bundleS, "--output", $sheetPath, "--count", "6", "--columns", "3")) | ConvertFrom-Json
Write-Host ("  preview {0}x{1}, sheet {2}x{3}" -f $frameJson.width, $frameJson.height, $sheetJson.width, $sheetJson.height)

Write-Host "[4/6] Exporting 60 s 1080p MP4 (this takes a few minutes)..."
$output = Join-Path $work "m1-gate.mp4"
$progressLog = Join-Path $work "export-progress.log"
$summaryPath = Join-Path $work "export-summary.txt"
$exportArgs = @("export", $bundleS, "--output", $output, "--crf", "20", "--keep-audio") | ForEach-Object { '"' + $_ + '"' }
$exportProcess = Start-Process -FilePath $chamfer -ArgumentList ($exportArgs -join " ") -RedirectStandardOutput $summaryPath -RedirectStandardError $progressLog -NoNewWindow -Wait -PassThru
if ($exportProcess.ExitCode -ne 0) { throw ("export failed (exit " + $exportProcess.ExitCode + "`n" + (Get-Content $summaryPath -Raw) + "`n" + (Get-Content $progressLog -Raw)) }
$exportStdout = Get-Content $summaryPath
Write-Host ($exportStdout -join "`n")

Write-Host "[5/6] Verifying the exported MP4 with ffprobe/ffmpeg..."
$probeJson = & ffprobe -v error -print_format json -show_streams -show_format $output
if ($LASTEXITCODE -ne 0) { throw "ffprobe failed" }
$probe = ($probeJson -join "`n") | ConvertFrom-Json
$video = $probe.streams | Where-Object { $_.codec_type -eq "video" } | Select-Object -First 1
$audio = $probe.streams | Where-Object { $_.codec_type -eq "audio" } | Select-Object -First 1
if ($null -eq $video) { throw "export has no video stream" }
if ($null -eq $audio) { throw "export has no audio stream" }
if ($video.codec_name -ne "h264") { throw "video codec is $($video.codec_name), expected h264" }
if ($video.width -ne 1920 -or $video.height -ne 1080) { throw "video size is $($video.width)x$($video.height), expected 1920x1080" }
if ($video.avg_frame_rate -ne "30/1") { throw "video rate is $($video.avg_frame_rate), expected 30/1" }
if ($video.nb_frames -ne "1800") { throw "video frame count is $($video.nb_frames), expected 1800" }
if ($audio.codec_name -ne "aac") { throw "audio codec is $($audio.codec_name), expected aac" }
if ($audio.sample_rate -ne "48000") { throw "audio rate is $($audio.sample_rate), expected 48000" }
if ($audio.channels -ne 2) { throw "audio channels is $($audio.channels), expected 2" }
$duration = [double]$probe.format.duration
if ($duration -lt 59.5 -or $duration -gt 60.5) { throw "duration is $duration s, expected ~60 s" }

# Full decode must complete without errors.
$decodeErrors = & ffmpeg -hide_banner -loglevel error -i $output -f null - 2>&1
if ($LASTEXITCODE -ne 0) { throw ("decode failed: " + ($decodeErrors -join "`n")) }
if ($decodeErrors) { throw ("decode reported errors: " + ($decodeErrors -join "`n")) }

# Audio level check (AAC decoded mean/max volume).
$volumeLog = & ffmpeg -hide_banner -i $output -vn -af volumedetect -f null - 2>&1
$volumeText = $volumeLog -join "`n"
$maxMatch = [regex]::Match($volumeText, "max_volume:\s*(-?[0-9.]+)\s*dB")
$meanMatch = [regex]::Match($volumeText, "mean_volume:\s*(-?[0-9.]+)\s*dB")
if (-not $maxMatch.Success -or -not $meanMatch.Success) { throw "volumedetect did not report levels" }
$maxVolume = [double]$maxMatch.Groups[1].Value
$meanVolume = [double]$meanMatch.Groups[1].Value
if ($maxVolume -gt -1.0) { throw "audio peak $maxVolume dBFS is above the -1 dBFS limiter ceiling" }
if ($maxVolume -lt -60.0) { throw "audio is silent (peak $maxVolume dBFS)" }

$progressLines = @(Get-Content $progressLog)
$progressCount = ($progressLines | Where-Object { $_ -match "^progress:" }).Count
if ($progressCount -lt 10) { throw "expected progress events in export log, got $progressCount" }

$hash = (Get-FileHash -Algorithm SHA256 -Path $output).Hash
$bytes = (Get-Item $output).Length
$report = @(
    "M1 gate verification",
    "output: $output",
    "video: $($video.codec_name) $($video.width)x$($video.height) $($video.avg_frame_rate) fps frames=$($video.nb_frames)",
    "audio: $($audio.codec_name) $($audio.sample_rate) Hz channels=$($audio.channels) mean=${meanVolume}dB max=${maxVolume}dB",
    "duration_s: $duration",
    "bytes: $bytes",
    "sha256: $hash",
    "progress_events_logged: $progressCount",
    "preview_png: $previewPath",
    "contact_sheet_png: $sheetPath",
    "kept_wav: $(Join-Path $work 'm1-gate.wav')"
)
$reportPath = Join-Path $work "verify.txt"
$report | Set-Content -Encoding ASCII $reportPath
Write-Host "[6/6] Verification passed:"
$report | ForEach-Object { Write-Host "  $_" }
Write-Host "M1 gate demo passed."
