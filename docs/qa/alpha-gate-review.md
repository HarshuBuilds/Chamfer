# M5 alpha gate review (2026-12-20)

**Decision: GATE NOT PASSED — blocked on the external tester program (M5-09).**
The M5-10 review itself is complete and this checklist is signed off with that
outcome; M6 is **not** started because the milestone gate is unmet.

## Gate statement (ROADMAP.md)

> Ten external testers complete real videos with Chamfer; no open blocker or
> data-loss bug remains.

| Criterion | Result | Evidence / gap |
|---|---|---|
| Ten external testers complete real videos | **NOT MET (0 / 10)** | `docs/qa/alpha-tester-log.md` has 0 completed tester slots; recruitment issue <https://github.com/HarshuBuilds/Chamfer/issues/8> is open. AI agents cannot recruit/wait for real external humans or fabricate completions. |
| No open blocker or data-loss bug remains | **PROVISIONAL / NOT VERIFIABLE EXTERNALLY** | No open P0/data-loss bug is known from internal QA or the M5 hardening suites (M5-02 crash stress, M5-03 benchmarks, M5-04 relink, M5-05 package test, M5-06 Windows QA matrix, M5-07 quickstart), but external testers have not yet reported. Re-check after 10 tester reports are triaged. |
| M5 tasks M5-01..M5-08 Done | **PASS** | See task table and `PROGRESS.md` evidence rows. |
| M5-09 external tester program | **BLOCKED** | Blocked on real external testers; kit, intake log, diagnostics script, feedback templates, and recruitment issue prepared. |
| M5-10 gate review + M6 roadmap update | **DONE (review with gate not passed)** | This document; `ROADMAP.md` M6 entry/sequencing updated; no M6 task started. |

## Task-by-task review

| ID | Review result | Key verification |
|---|---|---|
| M5-01 QC engine | Pass | Golden fixtures `tests/fixtures/qc/{clean,issues,av_drift}.json`; `chamfer-render` qc 4/4, render 7/7; CLI `qc_commands` 2/2; agent tools 9/9; full workspace tests passed; `docs/qc.md`. Regression coverage for frozen-frame localized motion added in M5-06. |
| M5-02 crash recovery | Pass | `chamfer-store` `crash_recovery` 6/6 (forced kills at all 4 commit points, repair kills, stale temps); `chamfer` `m5_crash` 1/1 (export kill points, no partial output); `docs/recovery.md`. |
| M5-03 performance | Pass | `scripts/bench-m5.ps1` rows in `docs/benchmarks/m5.md`: open 242.4 ms (<2 s), scrub 18.3 ms (<100 ms), 1080p30 two-track playback 31.3 ms/frame / 32.0 fps, export 4.46 s = 1.12x realtime `h264_qsv`, peak 931.1 MB (<2 GB). |
| M5-04 offline media/relink | Pass | `media_relink` tool + folder scan + UI batch relink; `m5_relink` 1/1, `relink::tests` 2/2, UI relink 2/2, render offline export 1/1; `docs/relink.md`. |
| M5-05 Windows packaging | Pass | Release artifacts rebuilt at tag commit `b4ea240252a7`; `scripts/test-package-windows.ps1` PASS (SHA256SUMS verified, ZIP version 0.1.0 commit `b4ea240252a7` + setup ok, MSI install/uninstall, clean-PATH local FFmpeg discovery, installed export 22,450 B); `docs/windows-install.md`. |
| M5-06 Windows QA matrix | Pass | `scripts/qa-windows.ps1` `QA MATRIX PASS` on Windows 11 build 26300 / i7-10510U / Intel UHD 31.0.101.2141 / FFmpeg 9.1 gyan; GPU wgpu+h264_qsv, CPU/libx264 fallback, VFR, rotate=90, 1080x1920 portrait with audio, 24000/1001, 30000/1001, 25/1, 60000/1001; frozen-frame false positive fixed with regression test; `docs/qa/windows-alpha.md`. Known host limit: NVENC/AMF hardware was absent (auto fallback covered by unit test). |
| M5-07 onboarding docs | Pass | Quickstart in `docs/getting-started.md` produced a 60-frame 1080x1920 export (948,868 B) with QC PASS 0 errors/0 warnings; MCP stdio smoke 30 tools / 9 prompts exit 0; links checked; `docs/mcp-setup.md`, `docs/cli-reference.md`, `docs/troubleshooting.md`, `docs/skills/README.md`. |
| M5-08 alpha release | Pass | Annotated tag `v0.1.0-alpha` at `b4ea240252a7`; GitHub prerelease <https://github.com/HarshuBuilds/Chamfer/releases/tag/v0.1.0-alpha> with ZIP (22,099,124 B, SHA256 `194b2139...fb7`), MSI (18,497,536 B, SHA256 `343c6fb8...2a0`), SHA256SUMS; release notes `docs/release-notes/v0.1.0-alpha.md`; feedback issue templates `.github/ISSUE_TEMPLATE/{bug_report,feedback}.yml`. |
| M5-09 external testers | **Blocked** | Kit `docs/alpha-testers.md`; intake log `docs/qa/alpha-tester-log.md` (0/10); diagnostics `scripts/tester-diagnostics.ps1` tested (exit 0); recruitment issue #8. No real tester videos/reports exist yet, so completion/triage cannot honestly be claimed. |
| M5-10 gate review | Done (gate not passed) | This checklist; `ROADMAP.md` M6 entry criteria/sequencing updated; gate checklist signed off in PROGRESS session log. |

## What was verified for this review

- Repository quality gates on the final tree: `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `cargo deny check` (results recorded in PROGRESS
  session log).
- Package validation and Windows QA matrix above were run on the release
  packaging pipeline and recorded in `docs/qa/` and `docs/benchmarks/m5.md`.
- Release assets were published and verified through `gh release view`:
  `isDraft=false`, `isPrerelease=true`, 3 uploaded assets with matching SHA-256
  digests.

## Sign-off

- Reviewer: M5 agent, 2026-12-20.
- Outcome: **alpha gate NOT passed**. M5-09 remains `Blocked`; M5-10 review is
  recorded; M6 remains `Todo`/not started per AGENTS.md §7.

## Exact conditions to close the M5 gate

1. Recruit 10 external Windows testers (issue #8 and other outreach) and record
   each only after they actually install a published artifact, export a real
   video, and submit diagnostics/report in `docs/qa/alpha-tester-log.md`.
2. Triage every report in GitHub Issues (P0/P1/P2), fix any P0/P1 blocker or
   data-loss bug with a regression test, and record outcomes in the log. If
   code changes, cut a new prerelease tag (do not mutate `v0.1.0-alpha`), rerun
   package validation/QA as applicable, and rerun the repository gates.
3. When the log shows 10/10 completed and no P0/P1 blocker or data-loss bug is
   open, append a session-log entry to `PROGRESS.md` that explicitly says the
   M5 gate passed and how it was verified; mark M5-09 Done; then M6-01 may
   start.
