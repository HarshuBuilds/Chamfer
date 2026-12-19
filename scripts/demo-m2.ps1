param(
    [switch]$SkipBuild,
    [int]$DurationSeconds = 60
)

# M2 gate demo: an external agent drives the headless chamferd daemon over MCP
# stdio, imports media, builds a captioned 1080x1920 vertical video, ducks the
# music, renders it headless, and verifies the receipts and output.
# Run from anywhere:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m2.ps1

$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
$work = Join-Path $root "target\m2-gate-demo"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Path $work | Out-Null

$chamferd = Join-Path $root "target/release/chamferd.exe"
if (-not $SkipBuild) {
    Push-Location $root
    & cargo build --release -p chamferd
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "cargo build --release -p chamferd failed" }
    Pop-Location
}
if (-not (Test-Path $chamferd)) { throw "chamferd binary not found at $chamferd" }
foreach ($tool in @("ffmpeg", "ffprobe")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool not found on PATH" }
}

$script:rpcId = 0

function Invoke-Rpc {
    param([System.Diagnostics.Process]$Proc, [string]$Method, $Params)
    $script:rpcId++
    $id = $script:rpcId
    $message = @{ jsonrpc = "2.0"; id = $id; method = $Method; params = $Params } | ConvertTo-Json -Depth 40 -Compress
    $Proc.StandardInput.WriteLine($message)
    $Proc.StandardInput.Flush()
    while ($true) {
        $line = $Proc.StandardOutput.ReadLine()
        if ($null -eq $line) {
            throw ("chamferd closed stdout: " + $Proc.StandardError.ReadToEnd())
        }
        $object = $line | ConvertFrom-Json
        if ($object.id -eq $id) {
            if ($null -ne $object.error) { throw ("JSON-RPC error: " + ($object.error | ConvertTo-Json -Compress)) }
            return $object
        }
    }
}

function Invoke-Tool {
    param([System.Diagnostics.Process]$Proc, [string]$Name, $Arguments = @{})
    $response = Invoke-Rpc $Proc "tools/call" @{ name = $Name; arguments = $Arguments }
    if ($response.result.isError -eq $true) {
        throw ("tool " + $Name + " failed: " + $response.result.content[0].text)
    }
    return ($response.result.content[0].text | ConvertFrom-Json)
}

function Assert-Verified {
    param([string]$Name, $Response)
    if ($Response.data.verified -ne $true) { throw ($Name + " did not return a verified receipt") }
}

Write-Host ("[1/5] Generating {0} s 1920x1080 source video and music WAV..." -f $DurationSeconds)
$source = Join-Path $work "source.mp4"
& ffmpeg -y -hide_banner -loglevel error -f lavfi -i ("testsrc2=size=1920x1080:rate=30:duration=" + $DurationSeconds) -c:v libx264 -preset veryfast -crf 28 -pix_fmt yuv420p $source
if ($LASTEXITCODE -ne 0) { throw "ffmpeg source generation failed" }
$music = Join-Path $work "music.wav"
& ffmpeg -y -hide_banner -loglevel error -f lavfi -i ("sine=frequency=440:sample_rate=48000:duration=" + $DurationSeconds) -af "volume=0.8" -ac 2 -c:a pcm_s16le $music
if ($LASTEXITCODE -ne 0) { throw "ffmpeg music generation failed" }

Write-Host "[2/5] Starting chamferd MCP stdio server and building the vertical timeline..."
$bundle = Join-Path $work "M2Gate.chamfer"
$stderrLog = Join-Path $work "chamferd-stderr.log"
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $chamferd
$psi.Arguments = '--mcp-stdio --project "' + $bundle + '" --create --name "M2 Gate" --width 1080 --height 1920 --fps 30 --actor "mcp-agent:autopilot:gate-token:' + $work + '"'
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.CreateNoWindow = $true
$proc = [System.Diagnostics.Process]::Start($psi)

$receiptsVerified = 0
try {
    $init = Invoke-Rpc $proc "initialize" @{}
    $serverInfo = $init.result.serverInfo
    $tools = Invoke-Rpc $proc "tools/list" @{}
    Write-Host ("  MCP server {0} {1}, protocol {2}, {3} tools" -f $serverInfo.name, $serverInfo.version, $init.result.protocolVersion, @($tools.result.tools).Count)

    $imported = Invoke-Tool $proc "media_import" @{ paths = @($source, $music); intent = "import source video and music" }
    Assert-Verified "media_import" $imported
    $receiptsVerified++
    $assets = @($imported.data.assets)
    $videoAsset = $assets | Where-Object { $_.kind -eq "video" } | Select-Object -First 1
    $audioAsset = $assets | Where-Object { $_.kind -eq "audio" } | Select-Object -First 1
    if ($null -eq $videoAsset -or $null -eq $audioAsset) { throw "expected one video and one audio asset" }
    Write-Host ("  imported {0} ({1}x{2}) and {3} (audio); revision {4}, receipt verified" -f $videoAsset.id, $videoAsset.width, $videoAsset.height, $audioAsset.id, $imported.revision)

    $videoTicks = [int64]$videoAsset.duration
    $audioTicks = [int64]$audioAsset.duration
    $ops = @(
        @{ type = "add_clip"; track_id = "V1"; clip = @{ id = "clip-1"; name = "main"; asset_id = $videoAsset.id; start = [int64]0; duration = $videoTicks; source_start = [int64]0 } },
        @{ type = "add_clip"; track_id = "A1"; clip = @{ id = "music-1"; name = "music"; asset_id = $audioAsset.id; start = [int64]0; duration = $audioTicks; source_start = [int64]0 } }
    )
    $applied = Invoke-Tool $proc "op_apply" @{ base_revision = [int64]$imported.revision; ops = $ops; intent = "place video and music on the 1080x1920 timeline" }
    Assert-Verified "op_apply" $applied
    $receiptsVerified++
    Write-Host ("  op_apply -> revision {0}, receipt verified" -f $applied.revision)

    $transcriptText = "chamfer imports the source clip builds a vertical timeline adds captions ducks the music and exports a verified video for short form creators and agents with receipts confirming every change and every frame of the final render is exactly what was planned and checked"
    $analysis = Invoke-Tool $proc "analysis_start" @{ asset_id = $videoAsset.id; kinds = @("transcript"); payload = @{ text = $transcriptText } }
    Write-Host ("  analysis_start transcript: {0} words" -f $analysis.data.analyses.transcript.summary.word_count)

    $captioned = Invoke-Tool $proc "recipe_run" @{ recipe = "caption"; options = @{ words_per_caption = 4; style = "karaoke" } }
    Assert-Verified "recipe caption" $captioned
    $receiptsVerified += @($captioned.data.receipts).Count
    $reframed = Invoke-Tool $proc "recipe_run" @{ recipe = "vertical-reframe"; options = @{ focus_x = 0.5 } }
    Assert-Verified "recipe vertical-reframe" $reframed
    $receiptsVerified += @($reframed.data.receipts).Count
    $ducked = Invoke-Tool $proc "recipe_run" @{ recipe = "music-duck"; options = @{ duck_db = -9; fade_ms = 400 } }
    Assert-Verified "recipe music-duck" $ducked
    $receiptsVerified += @($ducked.data.receipts).Count
    Write-Host ("  recipes applied: caption, vertical-reframe, music-duck -> revision {0}" -f $ducked.revision)

    $qc = Invoke-Tool $proc "qc_report" @{}
    if ($qc.data.passed -ne $true) { throw ("QC failed: " + ($qc.data | ConvertTo-Json -Depth 10)) }
    $timeline = Invoke-Tool $proc "timeline_get" @{ detail = "full" }
    $captions = @($timeline.data.captions)
    $effects = @($timeline.data.tracks[0].clips[0].effects)
    if ($captions.Count -lt 1) { throw "timeline has no captions" }
    if (-not ($effects -contains "transform")) { throw "vertical transform effect is missing" }
    $summary = Invoke-Tool $proc "project_summary" @{}
    if ($summary.data.sequence.width -ne 1080 -or $summary.data.sequence.height -ne 1920) { throw "project sequence is not 1080x1920" }
    Write-Host ("  QC passed; timeline revision {0}, {1} captions, {2} clips" -f $timeline.revision, $captions.Count, @($timeline.data.tracks[0].clips).Count)

    $frame = Invoke-Tool $proc "render_frame" @{ time_ticks = [int64]([math]::Floor([double]$videoTicks / 6.0)); inline_image = $false }
    $sheet = Invoke-Tool $proc "render_contact_sheet" @{ count = 8; columns = 4; cell_width = 270; inline_image = $false }
    Write-Host ("  inspected frame {0}x{1} ({2}); contact sheet {3} cells" -f $frame.data.width, $frame.data.height, $frame.data.key, $sheet.data.cells)

    Write-Host "[3/5] Rendering the captioned vertical video headless..."
    $output = Join-Path $work "m2-gate.mp4"
    $started = Invoke-Tool $proc "render_start" @{ output = $output; crf = 24; intent = "export the captioned vertical video" }
    $jobId = [string]$started.data.job_id
    $expectedFrames = $DurationSeconds * 30
    Write-Host ("  queued render job {0} ({1}x{2}, {3} frames)" -f $jobId, $started.data.request.width, $started.data.request.height, $expectedFrames)
    $deadline = (Get-Date).AddSeconds(3600 + 30 * $DurationSeconds)
    $lastLine = ""
    while ($true) {
        Start-Sleep -Seconds 2
        $status = Invoke-Tool $proc "job_status" @{ job_id = $jobId }
        $job = $status.data.job
        if ($job.status -eq "done") { break }
        if ($job.status -eq "failed" -or $job.status -eq "cancelled" -or $job.status -eq "interrupted") {
            throw ("render job " + $job.status + ": " + $job.error)
        }
        if ((Get-Date) -gt $deadline) { throw "render job timed out" }
        $line = ("  progress {0:P0}" -f [double]$job.progress)
        if ($line -ne $lastLine) { Write-Host $line; $lastLine = $line }
    }
    Write-Host ("  render done: {0}x{1}, {2} frames, {3} bytes" -f $job.result.width, $job.result.height, $job.result.frames, $job.result.bytes)

    $history = Invoke-Tool $proc "history_list" @{ limit = 50 }
    Write-Host ("  history: {0} batches, can_undo {1}" -f $history.data.total, $history.data.can_undo)

    $proc.StandardInput.Close()
    if (-not $proc.WaitForExit(30000)) { $proc.Kill(); throw "chamferd did not exit after stdin closed" }
    if ($proc.ExitCode -ne 0) { throw ("chamferd exited " + $proc.ExitCode) }
    if ($proc.StandardError.Peek() -ge 0) { $stderrText = $proc.StandardError.ReadToEnd(); if ($stderrText.Trim()) { $stderrText | Set-Content -Encoding ASCII $stderrLog } }
} catch {
    if (-not $proc.HasExited) { $proc.Kill() }
    throw
}

Write-Host "[4/5] Verifying the exported MP4 with ffprobe/ffmpeg..."
$probeJson = & ffprobe -v error -print_format json -show_streams -show_format $output
if ($LASTEXITCODE -ne 0) { throw "ffprobe failed" }
$probe = ($probeJson -join "`n") | ConvertFrom-Json
$video = $probe.streams | Where-Object { $_.codec_type -eq "video" } | Select-Object -First 1
$audio = $probe.streams | Where-Object { $_.codec_type -eq "audio" } | Select-Object -First 1
if ($null -eq $video) { throw "export has no video stream" }
if ($null -eq $audio) { throw "export has no audio stream" }
if ($video.codec_name -ne "h264") { throw "video codec is $($video.codec_name), expected h264" }
if ($video.width -ne 1080 -or $video.height -ne 1920) { throw "video size is $($video.width)x$($video.height), expected 1080x1920" }
if ($video.avg_frame_rate -ne "30/1") { throw "video rate is $($video.avg_frame_rate), expected 30/1" }
if ([int]$video.nb_frames -ne ($DurationSeconds * 30)) { throw "video frame count is $($video.nb_frames), expected $($DurationSeconds * 30)" }
if ($audio.codec_name -ne "aac") { throw "audio codec is $($audio.codec_name), expected aac" }
if ($audio.sample_rate -ne "48000") { throw "audio rate is $($audio.sample_rate), expected 48000" }
if ($audio.channels -ne 2) { throw "audio channels is $($audio.channels), expected 2" }
$duration = [double]$probe.format.duration
if ($duration -lt ($DurationSeconds - 0.5) -or $duration -gt ($DurationSeconds + 0.5)) { throw "duration is $duration s, expected ~$DurationSeconds s" }

$decodeErrors = & ffmpeg -hide_banner -loglevel error -i $output -f null - 2>&1
if ($LASTEXITCODE -ne 0) { throw ("decode failed: " + ($decodeErrors -join "`n")) }
if ($decodeErrors) { throw ("decode reported errors: " + ($decodeErrors -join "`n")) }

$volumeLog = & ffmpeg -hide_banner -i $output -vn -af volumedetect -f null - 2>&1
$volumeText = $volumeLog -join "`n"
$maxMatch = [regex]::Match($volumeText, "max_volume:\s*(-?[0-9.]+)\s*dB")
$meanMatch = [regex]::Match($volumeText, "mean_volume:\s*(-?[0-9.]+)\s*dB")
if (-not $maxMatch.Success -or -not $meanMatch.Success) { throw "volumedetect did not report levels" }
$maxVolume = [double]$maxMatch.Groups[1].Value
$meanVolume = [double]$meanMatch.Groups[1].Value
if ($maxVolume -gt -1.0) { throw "audio peak $maxVolume dBFS is above the -1 dBFS limiter ceiling" }
if ($maxVolume -lt -60.0) { throw "audio is silent (peak $maxVolume dBFS)" }

$hash = (Get-FileHash -Algorithm SHA256 -Path $output).Hash
$bytes = (Get-Item $output).Length
Write-Host "[5/5] Verification passed:"
$report = @(
    "M2 gate verification",
    "output: $output",
    "video: $($video.codec_name) $($video.width)x$($video.height) $($video.avg_frame_rate) fps frames=$($video.nb_frames)",
    "audio: $($audio.codec_name) $($audio.sample_rate) Hz channels=$($audio.channels) mean=${meanVolume}dB max=${maxVolume}dB",
    "duration_s: $duration",
    "bytes: $bytes",
    "sha256: $hash",
    "captions: $($captions.Count)",
    "receipts_verified: $receiptsVerified",
    "render_job: $jobId",
    "frame_png: $($frame.data.path)",
    "contact_sheet_png: $($sheet.data.path)"
)
$report | Set-Content -Encoding ASCII (Join-Path $work "verify.txt")
$report | ForEach-Object { Write-Host "  $_" }
Write-Host "M2 gate demo passed."
