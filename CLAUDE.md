# CLAUDE.md

Read [`AGENTS.md`](AGENTS.md) first and follow it for the entire session. It is the operating contract for this repository.

The short version:

1. **Start:** run `git status` and `git log -5 --oneline`. Read `PROGRESS.md`, `ROADMAP.md`, and `DECISIONS.md`. Resume the `Active task` in `PROGRESS.md`, or take the first item in `### Next up` if none is active.
2. **Work:** at most one task is `In Progress`. Mark it active before starting, keep commits small, add tests, and record new decisions in `DECISIONS.md`.
3. **End:** update `PROGRESS.md` (status, evidence, handoff, next up, session log), run the validator with `-Sync` and then without arguments, commit everything, and report the task ID, status, verification, and next task.
