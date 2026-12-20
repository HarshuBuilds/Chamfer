# Branches and versions (M6-01)

Branches fork a full project snapshot at a revision and collect ordered op
batches. Editing a branch never touches the main line. Merging or
cherry-picking replays the branch's typed ops through the normal op bus, so
validation, undo, and read-back verification stay identical to direct edits.

Storage: `<bundle>/branches/<id>.json` (written atomically). Each branch keeps
`base_revision`, `revision`, the full project snapshot, and `batches[]`
(`id`, `revision`, `ops`, `intent`, `actor`, `summary`).

## Tools

| Tool | Class | Purpose |
|---|---|---|
| `branch_create` | Write | Fork a branch at the current revision (`name`, optional `base_revision`). |
| `branch_list` | Read | List branch ids, names, revisions, and batch counts. |
| `branch_get` | Read | One branch summary (`include_project: true` adds the snapshot). |
| `branch_apply` | Write | Apply a typed op batch on a branch (`branch`, `ops`, optional `base_revision`, `intent`). |
| `branch_diff` | Read | Structural diff between the branch and the main project. |
| `branch_merge` | Write | Merge all batches or cherry-pick selected batches (`mode: "merge" | "cherry_pick"`, `batches: [0, ...]`, `dry_run`). |
| `branch_discard` | Write | Delete a branch and its file. |
| `branch_render` | Render | Queue an MP4 export job of the branch snapshot while main stays editable. Poll with `job_status`. |

## Workflow

1. Agent: `branch_create {"name": "alt-cut"}` then `branch_apply` on the branch.
2. Agent: `branch_render {"branch": "alt-cut", "output": "out/alt.mp4"}` and poll `job_status`.
3. Human/agent: `branch_diff {"branch": "alt-cut"}` to review.
4. Merge: `branch_merge {"branch": "alt-cut", "dry_run": true}` then without `dry_run`, or `mode: "cherry_pick", "batches": [0]`.
5. Discard: `branch_discard {"branch": "alt-cut"}`.

Stale `base_revision` on a branch returns `stale_revision` with the branch's
current revision. Merge ops validate against the main revision; add `intent` to
label the resulting history entry. Cherry-pick `batches` are zero-based
indexes (or `b-1`-style ids).

Library entry point: `chamfer_store::{BranchStore, Branch, BranchBatch, diff_projects}`.
Tests: `cargo test -p chamfer-store --test branches` and
`cargo test -p chamfer-agent --test m6_tools branch_tools_fork_apply_diff_merge_discard`.
