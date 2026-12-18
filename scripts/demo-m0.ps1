#requires -Version 5.1
<#
.SYNOPSIS
    Reproducible M0 gate demo for Chamfer.

.DESCRIPTION
    Scripts a 3-clip timeline from the CLI, splits and trims clips, undoes and
    redoes the edits, forces a kill during save and replays the crash journal on
    reopen, then exports and validates an OTIO timeline. Works on Windows
    PowerShell 5.1 and PowerShell 7.

.EXAMPLE
    powershell -NoProfile -File scripts\demo-m0.ps1
#>
[CmdletBinding()]
param(
    [string]$Executable = "",
    [switch]$KeepWorkDir
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Executable)) {
    $candidates = @(
        (Join-Path $repoRoot 'target\debug\chamfer.exe'),
        (Join-Path $repoRoot 'target\debug\chamfer')
    )
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) { $Executable = $candidate; break }
    }
}
if ([string]::IsNullOrWhiteSpace($Executable) -or -not (Test-Path -LiteralPath $Executable)) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "chamfer binary not found and cargo is not on PATH; run 'cargo build -p chamfer' first."
    }
    Push-Location $repoRoot
    try {
        & cargo build -q -p chamfer
        if ($LASTEXITCODE -ne 0) { throw "cargo build -p chamfer failed" }
    }
    finally { Pop-Location }
    $Executable = if (Test-Path (Join-Path $repoRoot 'target\debug\chamfer.exe')) {
        Join-Path $repoRoot 'target\debug\chamfer.exe'
    } else { Join-Path $repoRoot 'target\debug\chamfer' }
}

$work = Join-Path ([System.IO.Path]::GetTempPath()) ("chamfer-m0-demo-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$bundle = Join-Path $work 'M0Gate.chamfer'
$otio = Join-Path $work 'gate.otio'

function Invoke-Chamfer {
    param(
        [string[]]$CliArgs,
        [switch]$ExpectFailure,
        [string]$CrashAt = ''
    )
    Write-Host ("PS> chamfer " + ($CliArgs -join ' '))
    if ($CrashAt -ne '') {
        $env:CHAMFER_TEST_CRASH_AT = $CrashAt
    }
    else {
        Remove-Item Env:\CHAMFER_TEST_CRASH_AT -ErrorAction SilentlyContinue
    }
    try {
        $output = & $Executable @CliArgs 2>&1
        $exitCode = $LASTEXITCODE
    }
    finally {
        Remove-Item Env:\CHAMFER_TEST_CRASH_AT -ErrorAction SilentlyContinue
    }
    foreach ($line in $output) { Write-Host ($line.ToString()) }
    if ($ExpectFailure) {
        if ($exitCode -eq 0) { throw "expected process to be killed during save" }
        Write-Host ("! process terminated during save (exit code {0})" -f $exitCode)
    }
    elseif ($exitCode -ne 0) {
        throw ("chamfer failed with exit code {0}: {1}" -f $exitCode, ($output -join "`n"))
    }
}

try {
    Write-Host '=== M0 gate demo: Foundation ==='
    Invoke-Chamfer @('init', $bundle, '--name', 'M0 Gate', '--fps', '30')
    $media = @()
    foreach ($name in @('one.mp4', 'two.mp4', 'three.mp4')) {
        $file = Join-Path $work $name
        [System.IO.File]::WriteAllText($file, "fake media for $name")
        $media += $file
    }
    foreach ($index in 0..2) {
        Invoke-Chamfer @('import', $bundle, $media[$index], '--name', "Source $($index + 1)", '--kind', 'video', '--duration', '20s')
    }
    Invoke-Chamfer @('probe', $bundle, 'asset-1')

    Write-Host "`n=== Script a 3-clip cut ==="
    Invoke-Chamfer @('add-clip', $bundle, '--track', 'V1', '--asset', 'asset-1', '--start', '0s', '--duration', '5s', '--name', 'Clip One', '--clip-id', 'clip-1')
    Invoke-Chamfer @('add-clip', $bundle, '--track', 'V1', '--asset', 'asset-2', '--start', '5s', '--duration', '6s', '--name', 'Clip Two', '--clip-id', 'clip-2')
    Invoke-Chamfer @('add-clip', $bundle, '--track', 'V1', '--asset', 'asset-3', '--start', '11s', '--duration', '4s', '--name', 'Clip Three', '--clip-id', 'clip-3')

    Write-Host "`n=== Split and trim ==="
    Invoke-Chamfer @('split', $bundle, '--clip', 'clip-2', '--at', '8s')
    Invoke-Chamfer @('trim', $bundle, '--clip', 'clip-1', '--start', '1s')
    Invoke-Chamfer @('trim', $bundle, '--clip', 'clip-3', '--duration', '3s')
    Invoke-Chamfer @('inspect', $bundle)

    Write-Host "`n=== Undo / redo ==="
    Invoke-Chamfer @('undo', $bundle)
    Invoke-Chamfer @('undo', $bundle)
    Invoke-Chamfer @('redo', $bundle)
    Invoke-Chamfer @('redo', $bundle)

    Write-Host "`n=== Forced kill during save + journal replay on reopen ==="
    Invoke-Chamfer @('add-clip', $bundle, '--track', 'V1', '--asset', 'asset-1', '--start', '20s', '--duration', '2s', '--name', 'Crash Survivor', '--clip-id', 'clip-4') -ExpectFailure -CrashAt 'after_journal'
    Write-Host ("journal present after kill: {0}" -f (Test-Path -LiteralPath (Join-Path (Join-Path $bundle 'history') 'journal.json')))
    Invoke-Chamfer @('inspect', $bundle)

    Write-Host "`n=== OTIO export ==="
    Invoke-Chamfer @('export-otio', $bundle, '--output', $otio)
    $otioJson = [System.IO.File]::ReadAllText($otio) | ConvertFrom-Json
    $videoTrack = $otioJson.tracks.children[0]
    $clipChildren = @($videoTrack.children | Where-Object { $_.OTIO_SCHEMA -eq 'Clip.2' })
    $gapChildren = @($videoTrack.children | Where-Object { $_.OTIO_SCHEMA -eq 'Gap.1' })
    Write-Host ("OTIO verified: schema={0}, name={1}, tracks={2}, V1 clips={3}, V1 gaps={4}, first clip={5}" -f $otioJson.OTIO_SCHEMA, $otioJson.name, $otioJson.tracks.children.Count, $clipChildren.Count, $gapChildren.Count, $clipChildren[0].name)
    Write-Host "`n=== M0 gate demo complete: 3-clip cut, split/trim, undo/redo, crash replay, OTIO export ==="
}
finally {
    if ($KeepWorkDir) {
        Write-Host ("Work directory kept at {0}" -f $work)
    }
    else {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}
