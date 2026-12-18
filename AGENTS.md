# AGENTS.md — Operating Contract for Chamfer

This file is binding for every AI agent (and every human) working in this repository.
If instructions conflict, the order of precedence is:

1. The user's explicit instruction for the current session.
2. This file (`AGENTS.md`).
3. `DECISIONS.md` (locked architecture decisions).
4. `PROGRESS.md` (current task and state).
5. `ROADMAP.md`.
6. `plan.md` (local architecture reference, if present).

**Do not skip the start-of-session or end-of-session protocol.** Progress that is not written into `PROGRESS.md` did not happen.

---

## 1. What Chamfer is

**Chamfer** is a local-first, multiplayer video editing engine where humans and AI agents share one non-destructive timeline, one set of typed operations, and one undo history.

- Stack: Rust, wgpu, egui, FFmpeg sidecar, MCP/HTTP/WebSocket/CLI.
- License: MIT OR Apache-2.0.
- First users: short-form creators and agent developers.
- Current phase: see `PROGRESS.md` (header fields and `## Now`).
- Full architecture and scope: `plan.md` (local only, git-ignored, **never commit it**).

---

## 2. Sources of truth

| File | What it is | Who updates it |
|---|---|---|
| `AGENTS.md` | This contract: workflow, rules, quality gates | Only when the workflow itself changes |
| `PROGRESS.md` | **Single source of truth** for status, active task, next tasks, handoff, session log | Every session, at start and end |
| `ROADMAP.md` | Milestones, exit gates, release targets | Rarely; when the roadmap changes |
| `DECISIONS.md` | Append-only log of locked architecture decisions (ADRs) | Whenever a decision is made or changed |
| `plan.md` | Full architecture reference | Human-maintained; local only, ignored by git |
| `README.md` | Public overview | When the public picture changes |
| `scripts/progress.ps1` | Validator and derived-field sync for `PROGRESS.md` | When the tracking format changes |

Rules:

- **Never duplicate status in another file.** If it is about "where we are", it belongs in `PROGRESS.md`.
- **Never edit `plan.md` unless the user asks.** It is reference material, not a scratchpad.
- **Never commit `plan.md`.** It is intentionally ignored by git.
- **Never delete or rewrite old session-log rows.** Append only.

---

## 3. Mandatory start-of-session protocol

Run these before changing anything:

```powershell
git status --short --branch
git log -5 --oneline
```

Then read, in this order:

1. `AGENTS.md` (this file)
2. `PROGRESS.md` — header, `## Now`, and the current milestone's task rows
3. `ROADMAP.md` — the current milestone's exit gate
4. `DECISIONS.md` — locked decisions that affect the task
5. `plan.md` — only the sections relevant to the task, if the file is present

Then decide what to work on:

- If `PROGRESS.md` has an `Active task`, **resume it** unless the user explicitly directs otherwise.
- If there is no active task and the user gave no task, take the first item in `### Next up`.
- If the user asks for work that is **not on the task board**, add it as a new `Todo` row under the right milestone (next free ID) before starting, or put it in `## Parking lot` if it is out of scope for the current milestone.
- If the working tree is dirty, inspect the diff before proceeding. Never discard someone else's work.

---

## 4. Task lifecycle (strict)

### 4.1 Status values

Allowed values in the `Status` column: `Todo`, `In Progress`, `Blocked`, `Done`. Nothing else.

| Status | Meaning |
|---|---|
| `Todo` | Not started, or paused and safe to pick up later |
| `In Progress` | Actively being worked on right now |
| `Blocked` | Cannot proceed until an external condition is resolved; blocker is documented |
| `Done` | All completion criteria met, verified, with evidence recorded |

### 4.2 WIP limit: one task at a time

- At most **one** task in the entire file may be `In Progress`.
- The header field `- **Active task:**` must be either `none` or the exact ID of that one `In Progress` task.
- To switch tasks, first move the current task back to `Todo` or `Blocked` and record the handoff.

### 4.3 Starting a task

1. Set `- **Active task:**` to the task ID (for example `M0-01`).
2. Change that row's `Status` to `In Progress`.
3. Remove the task from `### Next up` and renumber the list so it still contains only `Todo` tasks (add the next unstarted task to keep 1–5 entries).
4. Update `- **Last updated:**` to today's date (`YYYY-MM-DD`).
5. Update `### Current focus` to one sentence describing the task.
6. Clear or refresh `### In progress` to name the task and what you are doing.
7. Run the validator with sync (see §6) and commit the progress update with your first code commit for the task, or as a standalone `chore(progress): start M0-01` commit if the task will span sessions.

### 4.4 While working

- Keep commits small and coherent. Reference the task ID in every commit that belongs to it.
- Stay inside the task. New ideas go to `## Parking lot`; do not implement them.
- If you discover that a task is wrong or must be split, update the task board first (with user approval if it changes scope), then continue.
- If a decision changes architecture, records, protocol, dependencies, or license, append an ADR to `DECISIONS.md` **before** building on it.

### 4.5 Completing a task

A task is `Done` only when **all** of these are true:

- [ ] Every requirement in the task's `Done when` column is satisfied.
- [ ] Relevant tests were added or updated and pass.
- [ ] Repository gates pass (§5.3).
- [ ] Documentation affected by the change is updated.
- [ ] `PROGRESS.md` is updated: `Status` = `Done`, `Completed` = today's date, `Evidence` = concrete proof.
- [ ] `### Handoff`, `### Next up`, and the session log are updated.
- [ ] Changes are committed; working tree is clean.

**Evidence must be real and verifiable.** Examples: `cargo test -p chamfer-time — 24 passed`, `demo: docs/demos/m0-gate.md`, `commit a1b2c3d, CI run 123`. Never write `-`, `yes`, `done`, or a guess as evidence.

### 4.6 Blocked or interrupted tasks

- If blocked: set `Status` to `Blocked`, set `Active task` to `none`, document the blocker under `### Blocked` (what is blocking, what was tried, exact condition that unblocks it), and update `### Next up`.
- If the session ends mid-task: keep the task `In Progress` (or move to `Todo` if no useful state exists), and write `### Handoff` so the next session can resume without guessing. Include: what changed, files touched, test state, exact next step, traps.

---

## 5. Engineering rules

### 5.1 Architecture laws (breaking one requires a new ADR)

1. **Engine-first.** Every feature works headless through the engine and CLI; the UI is a client.
2. **One command bus.** UI, CLI, HTTP, WebSocket, and MCP submit the same typed `Op`s. No side-door mutations.
3. **One evaluator.** Preview, thumbnails, contact sheets, QC, and export call the same frame-evaluation path.
4. **Exact time.** Model time is integer `Tick`s at `TICKS_PER_SECOND = 254_016_000_000`. Frame rates are rationals. No `f64` seconds in the model.
5. **Determinism.** Rendering never reads wall-clock time. Fixed frame stepping. Same document + same time = same frame.
6. **Atomic batches.** An `OpBatch` applies completely or not at all; stale `base_revision` is rejected with structured conflict details.
7. **Local-first.** No account or network required to edit or export; media stays on disk.
8. **Agent-native.** Compact reads by default, dry-run preview, receipts, permissions, attribution.
9. **Bounded scope.** v1 scope is listed in `ROADMAP.md`. Deferred items go to the parking lot.

### 5.2 Licensing and provenance

- All code in this repository must be licensable under **MIT OR Apache-2.0**.
- Do not add dependencies or code under GPL, AGPL, PolyForm, or other terms incompatible with MIT/Apache-2.0.
- If third-party code or assets are added, keep their license notice and list them in `NOTICE` when that file exists. Prefer reimplementing from the idea when in doubt.
- Never copy code from a repository whose license you have not verified.

### 5.3 Quality gates

Run before marking any implementation task `Done` (once the corresponding tooling exists):

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

- Warnings are errors in CI. Do not merge or commit code that fails a gate.
- Add tests for every behavior change: unit tests next to the logic, integration tests under `tests/`.
- Time and tick math, op apply/invert, and invariants require tests before the feature is considered usable.
- Golden-frame and audio tests are required for rendering and audio changes.
- CI must be green before a task is marked `Done`.

### 5.4 Code conventions

- Format with `rustfmt` defaults. No `#[allow(...)]` without a nearby comment explaining why.
- Prefer `thiserror` in library crates and `anyhow` at binary boundaries.
- No `unwrap()` or `expect()` on user, media, or file input paths; return typed errors.
- Public types are `serde`-serializable where they cross the API boundary; schema changes require a migration or schema version bump.
- IDs are stable, typed newtypes (`ClipId`, `TrackId`, `AssetId`, ...), never raw `u64` or strings.
- Commit messages follow Conventional Commits with the task ID, for example `feat(time): add rational frame-rate conversion (M0-03)`.

### 5.5 Forbidden

- Committing `plan.md`, `.chamfer` bundles, raw media, generated caches, `target/`, secrets, tokens, or `.env` files.
- Fabricating test results, dates, commit hashes, or completion evidence.
- Marking tasks `Done` on someone else's behalf without verifying the criteria.
- Silently changing architecture or scope; use `DECISIONS.md` and the parking lot.
- Force-pushing shared branches or rewriting history that others may have pulled.
- Adding a second `In Progress` task or an unapproved `Next up` entry.

---

## 6. Progress automation

The validator lives at `scripts/progress.ps1`. It checks header fields, status consistency, summary counts, `Next up`, `Handoff`, and the session log.

```powershell
# Windows PowerShell 5.1
powershell -NoProfile -File scripts\progress.ps1 -Sync
powershell -NoProfile -File scripts\progress.ps1

# PowerShell 7 / CI / Linux / macOS
pwsh ./scripts/progress.ps1 -Sync
pwsh ./scripts/progress.ps1
```

- `-Sync` recomputes derived fields only: `Overall progress`, the milestone summary table (`Done/Total`, `Status`), and `Current milestone`. It does not invent task statuses.
- Always run `-Sync`, then run the validator without arguments. Both must succeed before you finish a session or push.
- CI runs the validator on every push and pull request. CI also fails if source paths (`crates/`, `apps/`, `Cargo.toml`, `Cargo.lock`) change in a commit range that does not touch `PROGRESS.md`.

### Progress format cheat sheet

- Header lines must match exactly:
  - `- **Last updated:** YYYY-MM-DD`
  - `- **Current milestone:** M0` (first milestone that is not `Done`)
  - `- **Active task:** none` or an exact task ID
  - `- **Overall progress:** done/total (percent)`
- Task rows have six columns: `ID | Task | Done when | Status | Completed | Evidence`.
- Task IDs are `M<digit>-<two digits>` and unique. Do not renumber existing tasks or delete them; split or add new IDs instead.
- `Next up` lists 1 to 5 ordered task IDs, all currently `Todo` (never the active task, `Blocked`, or `Done`); the first should normally be the next task in board order. When you claim the first item, remove it from `Next up` and append the next unstarted `Todo` task.
- Summary rows have five columns: `Milestone | Name | Done/Total | Status | Target`. Do not hand-edit the block enclosed by `<!-- progress:summary:start -->` / `<!-- progress:summary:end -->`; `-Sync` owns it.
- The session log has five columns: `Date | Actor | Summary | Commits | Next`.

---

## 7. Milestone gates

- A milestone is only finished when **every task under it is `Done`** and its **Gate** statement is demonstrated with evidence in the session log or a demo doc.
- The validator computes milestone status from task rows (`Not started`, `In progress`, `Done`). When the last task is marked `Done`, write a session-log entry that explicitly says the gate passed and how it was verified.
- Do not start the next milestone while the current gate is unmet unless the user explicitly reprioritizes tasks in `PROGRESS.md`.

---

## 8. Mandatory end-of-session protocol

Complete every item before your final message, even if the session was short or ended mid-task:

- [ ] Leave at most one task `In Progress`; `Active task` matches it (or is `none`).
- [ ] Update `- **Last updated:**` to today's date.
- [ ] Update `### Current focus`, `### In progress`, `### Blocked`, and `### Next up`.
- [ ] Write `### Handoff`: what changed, files touched, test/gate results, exact next action, traps. Someone with zero context must be able to resume from it.
- [ ] Append a session-log row: `YYYY-MM-DD | actor | summary | commit hashes or - | next task ID`.
- [ ] Run `-Sync` and then the validator; fix every error.
- [ ] Commit all work (including `PROGRESS.md`). Do not leave a dirty tree, unless the user explicitly told you not to commit.
- [ ] In your final message to the user, state: task ID and status, what changed, verification performed and its real result, and the next task.

---

## 9. Final checklist (quick reference)

**Start:** `git status` → `git log -5` → read AGENTS/PROGRESS/ROADMAP/DECISIONS → pick active or first `Next up` → claim it (`Active task`, `In Progress`, date, focus) → sync/validate.

**Work:** one task only → tests with behavior → small commits → ADR for decisions → parking lot for ideas.

**End:** update task row and Now sections → handoff → session log → sync/validate → commit → report task ID, status, verification, next.
