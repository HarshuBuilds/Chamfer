param(
    [switch]$SkipBuild,
    [string]$Binary = "target/debug/chamfer.exe"
)

# M3 gate demo: the desktop Chamfer UI (headless harness driving the real UI
# shell) and an external agent edit the same project live through the embedded
# local server. The agent imports media and applies a cut over HTTP, the human
# sees the change live with an activity entry and a clip pulse, undoes the agent
# batch, the agent applies the final cut + caption, and the human exports from
# the render queue.
# Run from anywhere:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/demo-m3.ps1

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$work = Join-Path $root "target\m3-gate-demo"
$bin = Join-Path $root $Binary
if (-not $SkipBuild) {
    Push-Location $root
    & cargo build -p chamfer
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "cargo build -p chamfer failed" }
    Pop-Location
}
if (-not (Test-Path $bin)) { throw "chamfer binary not found at $bin" }
foreach ($tool in @("ffmpeg", "ffprobe")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool not found on PATH" }
}
if (Test-Path $work) { Remove-Item -Recurse -Force $work }

Write-Host "[1/2] Running the M3 gate scenario (human + agent live co-editing + export)..."
$jsonText = & $bin ui-script --gate-demo $work
if ($LASTEXITCODE -ne 0) { throw "chamfer ui-script --gate-demo failed with exit code $LASTEXITCODE" }
$summary = $jsonText | ConvertFrom-Json

Write-Host "[2/2] Verifying the gate summary..."
if ($summary.ok -ne $true) { throw ("gate summary is not ok:`n" + $jsonText) }
if ($summary.human_sees_agent_clip_live -ne $true) { throw "human did not see the agent clip live" }
if ($summary.activity_has_agent_entry -ne $true) { throw "activity feed has no agent entry" }
if ($summary.agent_pulse_seen -ne $true) { throw "agent clip pulse not seen" }
if ($summary.human_undo_ok -ne $true) { throw "agent-batch undo failed" }
if ($summary.agent_clip_removed_after_undo -ne $true) { throw "agent clip still present after undo" }
if ($summary.agent_api_sees_undo -ne $true) { throw "agent API does not see the undo" }
if ($summary.final_clip_visible_live -ne $true) { throw "final agent cut not visible live" }
if ($summary.export.status -ne "done") { throw "export job did not finish" }
if ([int64]$summary.export.bytes -le 0) { throw "export file is empty" }
$probe = & ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,nb_frames -of json $summary.export.output | ConvertFrom-Json
$stream = $probe.streams[0]
if ($stream.codec_name -ne "h264" -or $stream.width -ne 640 -or $stream.height -ne 360) {
    throw "unexpected exported video stream"
}

Write-Host ""
Write-Host "M3 gate summary:"
Write-Host ("  server: {0}" -f $summary.server_url)
Write-Host ("  project: {0} ({1} panels, open {2:N0} ms)" -f $summary.session_id, $summary.panel_count, $summary.open_ms)
Write-Host ("  receipts verified: {0}" -f $summary.receipts_verified)
Write-Host ("  agent batch revision: {0}, final revision: {1}" -f $summary.agent_batch_revision, $summary.final_revision)
Write-Host ("  live edits: media={0} clip={1} activity={2} pulse={3}" -f $summary.media_seen_live, $summary.human_sees_agent_clip_live, $summary.activity_has_agent_entry, $summary.agent_pulse_seen)
Write-Host ("  undo: human_undo={0} removed={1} agent_sees={2}" -f $summary.human_undo_ok, $summary.agent_clip_removed_after_undo, $summary.agent_api_sees_undo)
Write-Host ("  export: {0} ({1} bytes, {2} {3}x{4}, {5} frames)" -f $summary.export.status, $summary.export.bytes, $stream.codec_name, $stream.width, $stream.height, $stream.nb_frames)
Write-Host ("  captions: {0}, activity entries: {1}" -f $summary.captions, $summary.activity_entries)
Write-Host ""
Write-Host "M3 gate demo passed."
