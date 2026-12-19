param(
    [switch]$SkipBuild,
    [string]$Binary = "target/debug/chamferd.exe",
    [string]$Work = "target/m4-gate-demo",
    [double]$Scale = 0.2,
    [int]$Duration = 60,
    [int]$Fps = 5
)

# M4 gate demo: a folder of rushes, a brief, and a music track become a
# captioned vertical cut plus three aspect-ratio variants in one session.
# Every step goes through the same public tool surface the agent and UI use.
# Run from anywhere:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/demo-m4.ps1

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$workPath = if ([System.IO.Path]::IsPathRooted($Work)) { $Work } else { Join-Path $root $Work }
$bin = if ([System.IO.Path]::IsPathRooted($Binary)) { $Binary } else { Join-Path $root $Binary }
if (-not $SkipBuild) {
    Push-Location $root
    & cargo build -p chamferd
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "cargo build -p chamferd failed" }
    Pop-Location
}
if (-not (Test-Path $bin)) { throw "chamferd binary not found at $bin" }
foreach ($tool in @("ffmpeg", "ffprobe")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool not found on PATH" }
}
if (Test-Path $workPath) { Remove-Item -Recurse -Force $workPath }

Write-Host "[1/3] Running the M4 gate demo (rushes + brief + music -> vertical cut + 3 variants)..."
$jsonText = & $bin --gate-demo $workPath --gate-scale $Scale --gate-duration $Duration --gate-fps $Fps
if ($LASTEXITCODE -ne 0) { throw "chamferd --gate-demo failed with exit code $LASTEXITCODE" }
$report = $jsonText | ConvertFrom-Json

Write-Host "[2/3] Verifying the manifest, captions, and loudness..."
$manifestPath = Join-Path $workPath "output/manifest.json"
if (-not (Test-Path $manifestPath)) { throw "manifest not written at $manifestPath" }
$manifest = Get-Content -Raw $manifestPath | ConvertFrom-Json
if ($manifest.outputs.Count -ne 4) { throw ("expected 4 outputs, got " + $manifest.outputs.Count) }
if ($manifest.captions.cue_count -lt 2) { throw "expected at least 2 caption cues" }
if ($manifest.captions.srt_warnings.Count -ne 0) { throw "caption reading-speed warnings present" }
if (-not (Test-Path (Join-Path $workPath "output/shortform-vertical.srt"))) { throw "SRT file missing" }
if (-not (Test-Path (Join-Path $workPath "output/shortform-vertical.vtt"))) { throw "VTT file missing" }
if ($manifest.analysis.main.analyses.transcript.stored -ne $true) { throw "transcript not stored" }
if ($manifest.analysis.main.analyses.scenes.stored -ne $true) { throw "scene analysis not stored" }
if ($manifest.analysis.main.analyses.beats.stored -ne $true) { throw "beat analysis not stored" }
if ($manifest.analysis.subjects.analyses.subjects.summary.hint_count -ne 1) { throw "subject hint not stored" }
if ($manifest.loudness.qc.passed -ne $true) { throw "loudness QC failed" }
foreach ($output in $manifest.outputs) {
    if ($output.integrated_lufs -lt -14.6 -or $output.integrated_lufs -gt -13.4) {
        throw ("output not at -14 LUFS: " + $output.path + " = " + $output.integrated_lufs)
    }
    if ($output.true_peak_db -gt -0.85) {
        throw ("true peak above -1 dBTP: " + $output.path + " = " + $output.true_peak_db)
    }
    if ($output.bytes -le 1000) { throw ("output is too small: " + $output.path) }
}

Write-Host "[3/3] Probing the four exported MP4 files with ffprobe..."
$expected = @(
    @{ Name = "shortform-vertical.mp4"; Width = 216; Height = 384; Label = "9:16 vertical cut" },
    @{ Name = "shortform-vertical-16x9.mp4"; Width = 384; Height = 216; Label = "16:9 variant" },
    @{ Name = "shortform-vertical-1x1.mp4"; Width = 216; Height = 216; Label = "1:1 variant" },
    @{ Name = "shortform-vertical-4x5.mp4"; Width = 216; Height = 270; Label = "4:5 variant" }
)
$probes = @()
foreach ($item in $expected) {
    $path = Join-Path $workPath ("output/" + $item.Name)
    if (-not (Test-Path $path)) { throw ("missing output: " + $item.Name) }
    $probe = & ffprobe -v error -show_entries "stream=codec_type,codec_name,width,height,nb_frames" -show_entries "format=duration" -of json $path | ConvertFrom-Json
    $video = $probe.streams | Where-Object { $_.codec_type -eq "video" } | Select-Object -First 1
    $audio = $probe.streams | Where-Object { $_.codec_type -eq "audio" } | Select-Object -First 1
    if ($video.codec_name -ne "h264") { throw ($item.Label + " is not h264") }
    if ($video.width -ne $item.Width -or $video.height -ne $item.Height) {
        throw ($item.Label + " size is " + $video.width + "x" + $video.height)
    }
    if ($null -eq $audio -or $audio.codec_name -ne "aac") { throw ($item.Label + " has no AAC audio") }
    $durationSeconds = [double]$probe.format.duration
    if ([Math]::Abs($durationSeconds - $Duration) -gt 0.6) {
        throw ($item.Label + " duration is " + $durationSeconds + "s, expected " + $Duration + "s")
    }
    $probes += [pscustomobject]@{
        label = $item.Label
        file = $item.Name
        codec = $video.codec_name
        audio = $audio.codec_name
        width = $video.width
        height = $video.height
        frames = $video.nb_frames
        duration_seconds = [Math]::Round($durationSeconds, 3)
        bytes = (Get-Item $path).Length
        integrated_lufs = [Math]::Round([double]($manifest.outputs | Where-Object { $_.path.EndsWith($item.Name) } | Select-Object -First 1).integrated_lufs, 2)
        true_peak_db = [Math]::Round([double]($manifest.outputs | Where-Object { $_.path.EndsWith($item.Name) } | Select-Object -First 1).true_peak_db, 2)
    }
}

Write-Host ""
Write-Host "M4 gate summary:"
Write-Host ("  project: {0}x{1} @ {2} fps, {3}s cut (resolution scale {4})" -f $manifest.project.width, $manifest.project.height, $manifest.project.fps, $manifest.project.duration_seconds, $manifest.project.scale)
Write-Host ("  analysis: transcript words={0}, scene cuts={1}, bpm={2}, silence ranges={3}, subject hints={4}" -f $manifest.analysis.main.analyses.transcript.summary.word_count, $manifest.analysis.main.analyses.scenes.summary.cut_count, $manifest.analysis.main.analyses.beats.summary.bpm, $manifest.analysis.main.analyses.silence.summary.range_count, $manifest.analysis.subjects.analyses.subjects.summary.hint_count)
Write-Host ("  captions: {0} cues, warnings={1}" -f $manifest.captions.cue_count, $manifest.captions.srt_warnings.Count)
Write-Host ("  mix loudness: {0:N2} LUFS -> gain {1:N2} dB -> QC passed={2}" -f $manifest.loudness.integrated_lufs, $manifest.loudness.gain_to_target_db, $manifest.loudness.qc.passed)
foreach ($p in $probes) {
    Write-Host ("  {0}: {1} {2}x{3}, {4} frames, {5}s, {6} bytes, {7} LUFS, {8} dBTP" -f $p.label, $p.codec, $p.width, $p.height, $p.frames, $p.duration_seconds, $p.bytes, $p.integrated_lufs, $p.true_peak_db)
}
Write-Host ("  manifest: {0}" -f $manifestPath)
$probes | ConvertTo-Json -Depth 4 | Set-Content -Path (Join-Path $workPath "output/probe-summary.json") -Encoding UTF8
Write-Host ""
Write-Host "M4 gate demo passed."
