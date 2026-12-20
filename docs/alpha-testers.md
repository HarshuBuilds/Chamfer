# Alpha tester program (v0.1.0-alpha)

Chamfer's M5 exit gate requires **ten external testers to complete real videos
and for any blockers or data-loss bugs to be fixed** (ROADMAP.md). This
document is the tester kit and triage process for the `v0.1.0-alpha` release.

> **Program status:** open for recruitment. No external tester completions
> have been recorded yet; see [qa/alpha-tester-log.md](qa/alpha-tester-log.md)
> for the live intake table. Reports arrive through GitHub Issues using the
> release feedback templates.

## Who we need

- 10 external testers on Windows 10/11 x64 who make short-form or
  talking-head videos (vertical 9:16, square, or landscape).
- Mix of surfaces: at least a few using the CLI, at least a few using the
  desktop app, and 2–3 agent developers connecting an MCP client.
- No prior Chamfer knowledge required. The goal is to find onboarding
  friction, crashes, export/QC failures, data loss, and missing capabilities.

## Tester kit (about 45–60 minutes)

1. Download the alpha release:
   <https://github.com/HarshuBuilds/Chamfer/releases/tag/v0.1.0-alpha>
   Verify `SHA256SUMS.txt`, then install the portable ZIP or per-user MSI
   ([windows-install.md](windows-install.md)).
2. Run `chamfer setup check`; install FFmpeg with `chamfer setup ffmpeg`
   (or `--use-system` if you already have FFmpeg).
3. Follow [getting-started.md](getting-started.md) to create a project, import
   a real clip on `V1` and its audio on `A1`, add a caption, preview a frame,
   and export an MP4.
4. Make **one real short video** (15–60 s, 1080x1920 preferred) using your own
   footage:
   - Edit on the timeline (trim/split, caption, effect/transition, audio).
   - Export with default settings, then optionally try the fallback flags
     `--renderer cpu --encoder software`.
   - Inspect `qc_report.json` and confirm the exported MP4 plays in a normal
     player.
5. Try one advanced path if you can:
   - Short-form workflow/recipes via MCP (`shortform`, `vertical-reframe`,
     `music-duck`, `caption`; see [mcp-setup.md](mcp-setup.md) and
     [shortform-workflows.md](shortform-workflows.md)).
   - Move a source file, reopen the project, and relink it
     ([relink.md](relink.md)).
   - Kill the app/export mid-render and confirm the previous output/project
     survives ([recovery.md](recovery.md)).
6. Collect diagnostics (redact private paths/secrets as needed):

   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\tester-diagnostics.ps1
   ```

   The script writes `chamfer-diagnostics-<timestamp>.txt` with
   `chamfer version --json`, `chamfer setup check --json`, OS/CPU/GPU/FFmpeg
   versions, and the paths of any QC reports you point it to. It never reads
   media contents or tokens.
7. File a report using the templates:
   - Bug/crash/blocker: <https://github.com/HarshuBuilds/Chamfer/issues/new?template=bug_report.yml>
   - Usability/feature feedback: <https://github.com/HarshuBuilds/Chamfer/issues/new?template=feedback.yml>

## What counts as a completed tester

A tester slot is complete when:

1. They installed `v0.1.0-alpha` from the published artifact(s) and passed
   `chamfer setup check --require`.
2. They exported at least one real MP4 with real footage and confirmed it plays.
3. They submitted a report (even "no blockers, here is what I made") with
   version/setup diagnostics and any issues/feedback.
4. All blocking issues they filed have been triaged; any blocker/data-loss bug
   has a fix or an explicitly accepted, documented workaround before the M5 gate
   can pass.

Record each tester in [qa/alpha-tester-log.md](qa/alpha-tester-log.md) only
after they have actually completed these steps (no placeholder passes).

## Triage process

Severity:

| Severity | Examples | Target |
|---|---|---|
| P0 blocker / data loss | Install/export impossible, crash on open, lost committed edits, corrupted output, offline media with no relink path, security/permission bypass | Fix or document explicit workaround before M5 gate; add regression test |
| P1 major | Wrong export duration/A-V drift, QC false failure, hardware encoder failure without fallback, broken MCP tool, misleading docs blocking completion | Fix before gate if reproducible; otherwise document known limitation |
| P2 minor | UI polish, wording, non-blocking doc gap, performance annoyance | Triage, schedule or document |

Triage flow:

1. Confirm the report has `version --json`, `setup check --json`, steps, and
   logs/QC report (request them if missing).
2. Reproduce on the QA machine with the published artifact or current branch.
   For export issues inspect `qc_report.json`, ffprobe output, and try
   `--renderer cpu --encoder software`.
3. Label/decide severity in the issue and update the tester log table.
4. For P0/P1 code fixes: add a regression test, run repository gates, link the
   issue/commit in the log, and (when appropriate) ship a follow-up prerelease.
   Do not edit the published tag/artifacts; cut a new prerelease tag instead.
5. Close the loop with the tester; record outcome in the issue and log.
6. Gate review ([qa/alpha-gate-review.md](qa/alpha-gate-review.md)) checks that
   all 10 slots are complete and that no P0/P1 blocker or data-loss bug remains
   open.

## Privacy and safety

- Testers keep their media local; Chamfer never uploads media or requires an
  account.
- Do not upload private footage, credentials, tokens, or personal paths in
  public issues. Use synthetic clips for reproductions where possible.
- Tester names/handles are recorded in the log only with consent; otherwise use
  "Tester N (anonymous)".

## Outcome / release hygiene

- Reports and fixes are public on GitHub Issues with links from the tester log.
- The alpha gate review will be signed off in a session log entry only when
  the ROADMAP gate condition is true: ten external testers have completed real
  videos and no blocker or data-loss bug remains open.
