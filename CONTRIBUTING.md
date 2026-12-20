# Contributing to Chamfer

Chamfer is an early-stage, solo-led open-source project. Issues, design feedback, and focused pull requests are welcome.

## Before you start

1. Read [`AGENTS.md`](AGENTS.md). It is the operating contract for agents and humans: task lifecycle, architecture laws, quality gates, and the end-of-session protocol.
2. Check [`PROGRESS.md`](PROGRESS.md) for the active task and the next tasks. Work in progress is tracked there, not in ad-hoc TODOs.
3. Skim [`DECISIONS.md`](DECISIONS.md) before proposing an architectural change. Changing a locked decision requires a new ADR.

For anything larger than a small fix, open an issue first so design and scope can be agreed before code is written.

## Development setup

- Rust stable (edition 2021)
- Git
- Windows PowerShell 5.1 or PowerShell 7 (`pwsh`)
- FFmpeg + ffprobe on `PATH` (required from M1 onward)

The Cargo workspace, engine, agent surface, desktop UI, and M6 depth features are in place. Run the full gate before pushing:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
powershell -NoProfile -File scripts\progress.ps1 -Sync
powershell -NoProfile -File scripts\progress.ps1
```

Use `pwsh` instead of `powershell` on PowerShell 7, CI, Linux, or macOS. See [docs/demos/m0-gate.md](docs/demos/m0-gate.md), [docs/demos/m1-gate.md](docs/demos/m1-gate.md), [docs/demos/m2-gate.md](docs/demos/m2-gate.md), [docs/demos/m3-gate.md](docs/demos/m3-gate.md), and [docs/demos/m4-gate.md](docs/demos/m4-gate.md) for the reproducible M0 CLI, M1 render/export, M2 agent-over-MCP, M3 live co-editing, and M4 short-form demos.

## Commit style

Use [Conventional Commits](https://www.conventionalcommits.org/) and reference the task ID from `PROGRESS.md`:

```
feat(time): add rational frame-rate conversion (M0-03)
fix(ops): reject stale base revision atomically (M0-05)
docs(progress): complete M0-02 (M0-02)
```

## Pull requests

- Keep a PR to one task (or one small fix). The task board allows only one `In Progress` task per worker for a reason.
- If source files change, `PROGRESS.md` must change in the same PR (CI enforces this).
- Update `PROGRESS.md`: task status, completion date, concrete evidence, handoff, next up, and a session-log row.
- Run the progress validator before pushing. CI runs the same script.
- Describe what you verified and include the exact commands or demo evidence.

The PR template lists the required checks.

## License

By contributing, you agree that your contributions are dual-licensed under **MIT OR Apache-2.0**, without additional terms or conditions, unless you explicitly state otherwise.

- Do not add code, assets, or dependencies that cannot be licensed under these terms.
- If you add third-party code or assets, keep the original license notice and record the attribution in `NOTICE` when that file exists.
