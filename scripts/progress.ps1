#requires -Version 5.1
<#
.SYNOPSIS
    Validates (and optionally syncs derived fields of) PROGRESS.md.

.DESCRIPTION
    Strict checks on the Chamfer progress tracker:
      - required header fields and date format
      - "Current milestone" is the first milestone that is not Done
      - "Active task" agrees with the single In Progress row (WIP limit = 1)
      - Done tasks have a Completed date and real Evidence
      - task IDs are unique and well formed
      - the milestone summary table matches the task rows
      - "Next up" lists 1-5 existing Todo tasks
      - "Blocked", "Handoff", and the session log satisfy their rules

    -Sync recomputes only derived fields: Overall progress, the milestone
    summary table (Done/Total and Status), and Current milestone. It never
    invents task statuses.

    Exit code 0 means valid; 1 means one or more violations.

.EXAMPLE
    powershell -NoProfile -File scripts\progress.ps1 -Sync
    powershell -NoProfile -File scripts\progress.ps1
#>
[CmdletBinding()]
param(
    [switch]$Sync,
    [string]$Path
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($Path)) {
    $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
    $repoRoot = Split-Path -Parent $scriptDir
    $Path = Join-Path $repoRoot 'PROGRESS.md'
}

if (-not (Test-Path -LiteralPath $Path)) {
    Write-Host "PROGRESS.md not found at: $Path" -ForegroundColor Red
    exit 1
}

$raw = [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8)
$lines = New-Object 'System.Collections.Generic.List[string]'
foreach ($l in ($raw -split "`r?`n")) { [void]$lines.Add($l) }
if ($lines.Count -gt 0 -and $lines[$lines.Count - 1] -eq '') {
    $lines.RemoveAt($lines.Count - 1)
}

$errors = New-Object 'System.Collections.Generic.List[string]'
$today = (Get-Date).ToString('yyyy-MM-dd')

function Split-Row {
    param([string]$Line)
    $trimmed = $Line.Trim()
    if ($trimmed.StartsWith('|')) { $trimmed = $trimmed.Substring(1) }
    if ($trimmed.EndsWith('|')) { $trimmed = $trimmed.Substring(0, $trimmed.Length - 1) }
    $cells = @($trimmed.Split('|') | ForEach-Object { $_.Trim() })
    return ,$cells
}

function Get-Header {
    param([string]$Label)
    $pattern = '^- \*\*' + [regex]::Escape($Label) + ':\*\*\s*(.+?)\s*$'
    foreach ($l in $lines) {
        if ($l -match $pattern) { return $Matches[1] }
    }
    return $null
}

function Get-SectionText {
    param([string]$HeadingPattern)
    $inSection = $false
    $collected = @()
    foreach ($l in $lines) {
        if (-not $inSection) {
            if ($l -match $HeadingPattern) { $inSection = $true }
            continue
        }
        if ($l -match '^#{2,3}\s') { break }
        $collected += $l
    }
    return (($collected -join "`n").Trim())
}

# ---------------------------------------------------------------- parse tasks
$tasks = @()
$taskById = @{}
$seenIds = @{}

foreach ($line in $lines) {
    if ($line -match '^\|\s*(M\d+-\d+)\s*\|') {
        $id = $Matches[1]
        $cells = Split-Row $line
        if ($cells.Count -ne 6) {
            $errors.Add("Task $id row has $($cells.Count) columns; expected 6 (ID|Task|Done when|Status|Completed|Evidence)")
            continue
        }
        if ($seenIds.ContainsKey($id)) {
            $errors.Add("Duplicate task ID $id")
        }
        $seenIds[$id] = $true

        $dash = $id.IndexOf('-')
        $ms = $id.Substring(0, $dash)
        $status = $cells[3]
        $completed = $cells[4]
        $evidence = $cells[5]

        if (@('Todo', 'In Progress', 'Blocked', 'Done') -notcontains $status) {
            $errors.Add("Task $id has invalid status '$status' (allowed: Todo, In Progress, Blocked, Done)")
        }

        if ($status -eq 'Done') {
            $parsedDate = [datetime]::MinValue
            $okDate = [datetime]::TryParseExact(
                $completed,
                'yyyy-MM-dd',
                [System.Globalization.CultureInfo]::InvariantCulture,
                [System.Globalization.DateTimeStyles]::None,
                [ref]$parsedDate
            )
            if (-not $okDate) {
                $errors.Add("Task $id is Done but Completed '$completed' is not a YYYY-MM-DD date")
            }
            if ([string]::IsNullOrWhiteSpace($evidence) -or $evidence -eq '-') {
                $errors.Add("Task $id is Done but has no Evidence")
            }
        }
        else {
            if ($completed -ne '-') {
                $errors.Add("Task $id is '$status' but Completed should be '-'")
            }
            if ($evidence -ne '-') {
                $errors.Add("Task $id is '$status' but Evidence should be '-'")
            }
        }

        $task = New-Object psobject -Property @{
            ID        = $id
            Milestone = $ms
            Status    = $status
            Completed = $completed
            Evidence  = $evidence
        }
        $tasks += $task
        $taskById[$id] = $task
    }
}

if ($tasks.Count -eq 0) {
    $errors.Add('No task rows found (expected rows like | M0-01 | ... |)')
}

$allMs = @()
foreach ($t in $tasks) {
    if ($allMs -notcontains $t.Milestone) { $allMs += $t.Milestone }
}
$allMs = @($allMs | Sort-Object { [int]($_.Substring(1)) })

# ----------------------------------------------------------- compute stats
$stats = @{}
$msNames = @{}
foreach ($ms in $allMs) {
    $rows = @($tasks | Where-Object { $_.Milestone -eq $ms })
    $total = $rows.Count
    $done = @($rows | Where-Object { $_.Status -eq 'Done' }).Count
    $wip = @($rows | Where-Object { $_.Status -eq 'In Progress' }).Count
    $blocked = @($rows | Where-Object { $_.Status -eq 'Blocked' }).Count
    if ($done -eq $total -and $total -gt 0) { $status = 'Done' }
    elseif (($done + $wip + $blocked) -eq 0) { $status = 'Not started' }
    else { $status = 'In progress' }
    $stats[$ms] = New-Object psobject -Property @{
        Total = $total; Done = $done; InProgress = $wip; Blocked = $blocked; Status = $status
    }
    $msNames[$ms] = $ms
}

$totalAll = $tasks.Count
$doneAll = @($tasks | Where-Object { $_.Status -eq 'Done' }).Count
$wipAll = @($tasks | Where-Object { $_.Status -eq 'In Progress' })
$blockedAll = @($tasks | Where-Object { $_.Status -eq 'Blocked' })
$pctAll = 0
if ($totalAll -gt 0) { $pctAll = [int][math]::Floor((100.0 * $doneAll) / $totalAll) }

$expectedCurrent = $null
foreach ($ms in $allMs) {
    if ($stats[$ms].Status -ne 'Done') { $expectedCurrent = $ms; break }
}
if (-not $expectedCurrent -and $allMs.Count -gt 0) { $expectedCurrent = $allMs[$allMs.Count - 1] }

$overallText = "$doneAll/$totalAll ($pctAll%)"

# -------------------------------------------------- milestone summary markers
$summaryStart = -1
$summaryEnd = -1
for ($i = 0; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match '<!--\s*progress:summary:start\s*-->') { $summaryStart = $i }
    if ($lines[$i] -match '<!--\s*progress:summary:end\s*-->') { $summaryEnd = $i; break }
}

# ------------------------------------------------------------------- sync
if ($Sync) {
    for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($lines[$i] -match '^- \*\*Overall progress:\*\*') {
            $lines[$i] = "- **Overall progress:** $overallText"
        }
        elseif ($lines[$i] -match '^- \*\*Current milestone:\*\*') {
            $lines[$i] = "- **Current milestone:** $expectedCurrent"
        }
    }

    if ($summaryStart -lt 0 -or $summaryEnd -lt 0 -or $summaryEnd -le $summaryStart) {
        $errors.Add('Summary markers are missing or out of order; cannot sync summary table')
    }
    else {
        for ($i = $summaryStart + 1; $i -lt $summaryEnd; $i++) {
            $l = $lines[$i]
            if ($l -match '^\|\s*(M\d+)\s*\|') {
                $ms = $Matches[1]
                $cells = Split-Row $l
                if ($cells.Count -ne 5) {
                    $errors.Add("Summary row for $ms has $($cells.Count) columns; expected 5")
                    continue
                }
                if ($stats.ContainsKey($ms)) {
                    $s = $stats[$ms]
                    $cells[2] = "$($s.Done)/$($s.Total)"
                    $cells[3] = $s.Status
                    $msNames[$ms] = $cells[1]
                    $lines[$i] = '| ' + ($cells -join ' | ') + ' |'
                }
                else {
                    $errors.Add("Summary row for $ms has no matching tasks")
                }
            }
            elseif ($l -match '^\|\s*\*\*Total\*\*\s*\|') {
                $lines[$i] = "| **Total** | | $overallText | | |"
            }
        }
    }

    $outText = ($lines -join "`n") + "`n"
    [System.IO.File]::WriteAllText($Path, $outText, (New-Object System.Text.UTF8Encoding($false)))
}

# --------------------------------------------------------- header validation
$lastUpdated = Get-Header 'Last updated'
$parsed = [datetime]::MinValue
$lastOk = $false
if ($lastUpdated) {
    $lastOk = [datetime]::TryParseExact(
        $lastUpdated,
        'yyyy-MM-dd',
        [System.Globalization.CultureInfo]::InvariantCulture,
        [System.Globalization.DateTimeStyles]::None,
        [ref]$parsed
    )
}
if (-not $lastOk) {
    $errors.Add("Header 'Last updated' is missing or not YYYY-MM-DD")
}

$current = Get-Header 'Current milestone'
if (-not $current) {
    $errors.Add("Header 'Current milestone' is missing")
}
elseif ($allMs -notcontains $current) {
    $errors.Add("Header 'Current milestone' is '$current', which is not a task-board milestone")
}
elseif ($current -ne $expectedCurrent) {
    $errors.Add("Header 'Current milestone' is '$current' but should be '$expectedCurrent' (first milestone not Done); run with -Sync")
}

$overall = Get-Header 'Overall progress'
if (-not $overall) {
    $errors.Add("Header 'Overall progress' is missing")
}
elseif ($overall -ne $overallText) {
    $errors.Add("Header 'Overall progress' is '$overall' but computed is '$overallText'; run with -Sync")
}

if ($wipAll.Count -gt 1) {
    $errors.Add("WIP limit violated: $($wipAll.Count) tasks are In Progress; at most one is allowed")
}

$active = Get-Header 'Active task'
if ($null -eq $active) {
    $errors.Add("Header 'Active task' is missing")
}
elseif ($active -eq 'none') {
    if ($wipAll.Count -ne 0) {
        $errors.Add("Header 'Active task' is 'none' but $($wipAll.Count) task(s) are In Progress")
    }
}
else {
    if (-not $taskById.ContainsKey($active)) {
        $errors.Add("Header 'Active task' is '$active', which is not a task ID in the board")
    }
    elseif ($taskById[$active].Status -ne 'In Progress') {
        $errors.Add("Header 'Active task' is '$active' but that task's status is '$($taskById[$active].Status)'")
    }
    if ($wipAll.Count -ne 1) {
        $errors.Add("Header 'Active task' is '$active' but there are $($wipAll.Count) In Progress tasks (expected exactly 1)")
    }
}

# ------------------------------------------------------ summary-table validation
if ($summaryStart -lt 0 -or $summaryEnd -lt 0 -or $summaryEnd -le $summaryStart) {
    $errors.Add('Summary markers <!-- progress:summary:start --> / <!-- progress:summary:end --> are missing or out of order')
}
else {
    $summaryRows = @{}
    $totalRowFound = $false
    for ($i = $summaryStart + 1; $i -lt $summaryEnd; $i++) {
        $l = $lines[$i]
        if ($l -match '^\|\s*(M\d+)\s*\|') {
            $ms = $Matches[1]
            $cells = Split-Row $l
            if ($cells.Count -ne 5) {
                $errors.Add("Summary row for $ms has $($cells.Count) columns; expected 5")
                continue
            }
            if (-not $stats.ContainsKey($ms)) {
                $errors.Add("Summary row for $ms has no tasks in the task board")
                continue
            }
            if ($summaryRows.ContainsKey($ms)) {
                $errors.Add("Duplicate summary row for $ms")
            }
            $summaryRows[$ms] = $true
            $msNames[$ms] = $cells[1]
            $s = $stats[$ms]
            if ($cells[2] -ne "$($s.Done)/$($s.Total)") {
                $errors.Add("Summary for $ms says '$($cells[2])' but tasks compute to '$($s.Done)/$($s.Total)'; run with -Sync")
            }
            if ($cells[3] -ne $s.Status) {
                $errors.Add("Summary for $ms says '$($cells[3])' but tasks compute to '$($s.Status)'; run with -Sync")
            }
        }
        elseif ($l -match '^\|\s*\*\*Total\*\*\s*\|') {
            $cells = Split-Row $l
            $totalRowFound = $true
            if ($cells.Count -lt 3 -or $cells[2] -ne $overallText) {
                $errors.Add("Summary Total row should show '$overallText'; run with -Sync")
            }
        }
    }
    foreach ($ms in $allMs) {
        if (-not $summaryRows.ContainsKey($ms)) {
            $errors.Add("Summary table is missing a row for $ms")
        }
    }
    if (-not $totalRowFound) {
        $errors.Add('Summary table is missing the **Total** row')
    }
}

# --------------------------------------------------------------- Next up rules
$nextIds = @()
$inNextUp = $false
foreach ($l in $lines) {
    if (-not $inNextUp) {
        if ($l -match '^###\s+Next up\s*$') { $inNextUp = $true }
        continue
    }
    if ($l -match '^#{2,3}\s') { break }
    if ($l -match '^\d+\.\s+\*{0,2}(M\d+-\d+)\*{0,2}\b') {
        $nextIds += $Matches[1]
    }
}
if ($nextIds.Count -lt 1 -or $nextIds.Count -gt 5) {
    $errors.Add("'### Next up' must list 1 to 5 task IDs (found $($nextIds.Count))")
}
foreach ($id in $nextIds) {
    if (-not $taskById.ContainsKey($id)) {
        $errors.Add("'Next up' references unknown task ID $id")
    }
    elseif ($taskById[$id].Status -ne 'Todo') {
        $errors.Add("'Next up' references $id which is '$($taskById[$id].Status)', not Todo")
    }
}

# ------------------------------------------------------ Blocked/Handoff rules
$blockedText = Get-SectionText '^###\s+Blocked\s*$'
if ($blockedAll.Count -gt 0) {
    if ([string]::IsNullOrWhiteSpace($blockedText) -or $blockedText -eq '_none_') {
        $errors.Add("$($blockedAll.Count) task(s) are Blocked but '### Blocked' is empty; document the blocker and unblock condition")
    }
}
elseif ($blockedText -ne '_none_') {
    $errors.Add("No task is Blocked but '### Blocked' is not '_none_'; keep it as '_none_' when there is no active blocker")
}

$handoffText = Get-SectionText '^###\s+Handoff\s*$'
if ([string]::IsNullOrWhiteSpace($handoffText) -or $handoffText -eq '_none_') {
    $errors.Add("'### Handoff' must contain concrete handoff notes")
}

# --------------------------------------------------------------- session log
$inLog = $false
$logRows = 0
foreach ($l in $lines) {
    if (-not $inLog) {
        if ($l -match '^##\s+Session log\s*$') { $inLog = $true }
        continue
    }
    if ($l -match '^##\s+') { break }
    if ($l -match '^\|\s*\d{4}-\d{2}-\d{2}\s*\|') {
        $cells = Split-Row $l
        $logRows++
        if ($cells.Count -ne 5) {
            $errors.Add("Session log row has $($cells.Count) columns; expected 5: $l")
            continue
        }
        for ($c = 1; $c -lt 5; $c++) {
            if ([string]::IsNullOrWhiteSpace($cells[$c])) {
                $errors.Add("Session log row for $($cells[0]) has an empty column $($c + 1)")
            }
        }
    }
}
if ($logRows -eq 0) {
    $errors.Add("'## Session log' has no data rows")
}

# ---------------------------------------------------------------- report
if ($errors.Count -gt 0) {
    Write-Host ""
    Write-Host "PROGRESS.md validation FAILED ($($errors.Count) error(s)):" -ForegroundColor Red
    foreach ($e in $errors) { Write-Host "  - $e" -ForegroundColor Red }
    Write-Host ""
    exit 1
}

Write-Host ""
Write-Host "PROGRESS.md OK" -ForegroundColor Green
Write-Host ("  Last updated : {0}" -f $lastUpdated)
Write-Host ("  Milestone    : {0} ({1})" -f $expectedCurrent, $stats[$expectedCurrent].Status)
Write-Host ("  Active task  : {0}" -f $active)
Write-Host ("  Progress     : {0}/{1} ({2}%)" -f $doneAll, $totalAll, $pctAll)
foreach ($ms in $allMs) {
    $s = $stats[$ms]
    $name = $msNames[$ms]
    Write-Host ("    {0} {1,-22} {2,2}/{3,2}  {4}" -f $ms, $name, $s.Done, $s.Total, $s.Status)
}
Write-Host ("  Next up      : {0}" -f ($nextIds -join ', '))
Write-Host ""
exit 0
