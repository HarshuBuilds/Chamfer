## Summary

<!-- What task ID does this solve, and what changed? -->

Task: <!-- e.g. M0-01 -->

## Verification

<!-- Commands run and their real results, or demo evidence. -->

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] `cargo deny check`
- [ ] `powershell -NoProfile -File scripts\progress.ps1` (or `pwsh ./scripts/progress.ps1`)

## Progress checklist

- [ ] Task row updated in `PROGRESS.md` (status, completed date, concrete evidence)
- [ ] `Active task` and `In progress` agree with the task board (at most one `In Progress`)
- [ ] `Next up`, `Blocked`, and `Handoff` are current
- [ ] Session log row appended
- [ ] No `plan.md`, raw media, bundles, caches, `target/`, or secrets committed
