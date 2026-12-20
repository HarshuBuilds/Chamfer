# Runs the M5-06 Windows QA matrix and records the environment plus the test
# output. The matrix drives the real chamfer binary end to end (probe, decode,
# compositor, encoder, QC) for GPU/hardware encoding, CPU fallback, VFR,
# rotation metadata, portrait 1080x1920, and odd/rational frame rates.
param(
    [string]$LogPath = "target\qa-windows.txt"
)

# Keep Continue for native commands: PowerShell 5.1 turns their stderr
# warnings into terminating errors when ErrorActionPreference is Stop.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $LogPath) | Out-Null

$lines = [System.Collections.Generic.List[string]]::new()
function Add-Line([string]$text) {
    Write-Output $text
    $lines.Add($text)
}

Add-Line "Chamfer Windows QA matrix"
Add-Line ("Date: " + (Get-Date -Format "yyyy-MM-dd"))
$os = Get-CimInstance Win32_OperatingSystem
Add-Line ("OS: " + $os.Caption + " " + $os.Version + " (build " + $os.BuildNumber + ")")
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
Add-Line ("CPU: " + $cpu.Name.Trim())
Get-CimInstance Win32_VideoController | ForEach-Object {
    Add-Line ("GPU: " + $_.Name + " (driver " + $_.DriverVersion + ")")
}
$ffmpeg = Get-Command ffmpeg -ErrorAction SilentlyContinue
if ($null -ne $ffmpeg) {
    Add-Line ("FFmpeg: " + ((& $ffmpeg.Source -version | Select-Object -First 1)))
} else {
    Add-Line "FFmpeg: not found on PATH"
}
$version = & cargo run --quiet -p chamfer -- --json version 2>&1 | Out-String
Add-Line ("Version: " + ($version.Trim() -replace "\s+", " "))
$check = & cargo run --quiet -p chamfer -- --json setup check 2>&1 | Out-String
Add-Line ("Setup check: " + ($check.Trim() -replace "\s+", " "))
Add-Line ""
Add-Line "Running: cargo test -p chamfer --test m5_qa_matrix -- --nocapture"
$output = & cargo test -p chamfer --test m5_qa_matrix -- --nocapture 2>&1
$exitCode = $LASTEXITCODE
$output | ForEach-Object { Add-Line ("$_") }
Add-Line ""
if ($exitCode -eq 0) {
    Add-Line "QA MATRIX PASS"
} else {
    Add-Line ("QA MATRIX FAIL (exit " + $exitCode + ")")
}
Set-Content -Path $LogPath -Value $lines -Encoding UTF8
exit $exitCode
