# Collects non-secret diagnostics for an alpha tester report.
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\tester-diagnostics.ps1
#   ... -Bundle C:\work\My.chamfer -Output C:\Users\me\Desktop\diagnostics.txt
param(
    [string]$Bundle = "",
    [string]$Output = ""
)

$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot

function Find-Chamfer {
    foreach ($candidate in @(
        (Join-Path $root "target\release\chamfer.exe"),
        (Join-Path $root "target\debug\chamfer.exe"),
        (Join-Path $env:LOCALAPPDATA "Chamfer\chamfer.exe")
    )) {
        if (Test-Path $candidate) { return $candidate }
    }
    $command = Get-Command chamfer.exe -ErrorAction SilentlyContinue
    if ($null -ne $command) { return $command.Source }
    return $null
}

$chamfer = Find-Chamfer
if (-not $Output) {
    $Output = Join-Path (Get-Location) ("chamfer-diagnostics-" + (Get-Date -Format "yyyyMMdd-HHmmss") + ".txt")
}

$lines = [System.Collections.Generic.List[string]]::new()
function Add-Line([string]$text) {
    $lines.Add($text)
}

Add-Line "Chamfer alpha tester diagnostics"
Add-Line ("Collected: " + (Get-Date -Format "yyyy-MM-dd HH:mm:ss"))
Add-Line ("Chamfer binary: " + $(if ($chamfer) { $chamfer } else { "NOT FOUND" }))
$os = Get-CimInstance Win32_OperatingSystem
Add-Line ("OS: " + $os.Caption + " " + $os.Version + " (build " + $os.BuildNumber + ")")
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
Add-Line ("CPU: " + $cpu.Name.Trim())
Get-CimInstance Win32_VideoController | ForEach-Object {
    Add-Line ("GPU: " + $_.Name + " (driver " + $_.DriverVersion + ", " + $_.DriverDate + ")")
}
$ffmpeg = Get-Command ffmpeg -ErrorAction SilentlyContinue
if ($null -ne $ffmpeg) {
    Add-Line ("FFmpeg: " + (& $ffmpeg.Source -version | Select-Object -First 1))
} else {
    Add-Line "FFmpeg: not found on PATH"
}
$ffprobe = Get-Command ffprobe -ErrorAction SilentlyContinue
if ($null -ne $ffprobe) {
    Add-Line ("ffprobe: " + (& $ffprobe.Source -version | Select-Object -First 1))
} else {
    Add-Line "ffprobe: not found on PATH"
}
if ($chamfer) {
    Add-Line ""
    Add-Line "--- chamfer version --json ---"
    Add-Line ((& $chamfer --json version 2>&1 | Out-String).Trim())
    Add-Line ""
    Add-Line "--- chamfer setup check --json ---"
    Add-Line ((& $chamfer --json setup check 2>&1 | Out-String).Trim())
}
if ($Bundle) {
    Add-Line ""
    Add-Line ("--- bundle: " + $Bundle + " ---")
    $bundlePath = Resolve-Path $Bundle -ErrorAction SilentlyContinue
    if ($null -eq $bundlePath) {
        Add-Line "bundle not found"
    } else {
        $resolved = $bundlePath.Path
        if ($chamfer) {
            Add-Line ((& $chamfer --json inspect $resolved 2>&1 | Out-String).Trim())
        }
        foreach ($candidate in @(
            (Join-Path $resolved "logs\qc_report.json"),
            (Join-Path $resolved "qc_report.json"),
            (Join-Path $resolved "logs\audit.jsonl")
        )) {
            if (Test-Path $candidate) {
                Add-Line ("found: " + $candidate)
            }
        }
        Get-ChildItem -Path $resolved -Filter "*.qc_report.json" -ErrorAction SilentlyContinue |
            ForEach-Object { Add-Line ("found: " + $_.FullName) }
        $rootQc = Join-Path $resolved "qc_report.json"
        if (Test-Path $rootQc) {
            Add-Line "--- qc_report.json ---"
            Add-Line (Get-Content $rootQc -Raw)
        }
    }
}
Add-Line ""
Add-Line "Review this file before posting: private media names and paths may appear."
Set-Content -Path $Output -Value $lines -Encoding UTF8
Write-Output ("Wrote diagnostics to " + $Output)
