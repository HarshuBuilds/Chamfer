# Crash recovery and autosave

Chamfer is local-first and treats data loss as a correctness bug. This document
describes how saves and exports survive forced kills (power loss, Task Manager
end task, CI `kill -9`), how stale temp files are cleaned up, and how the
failure behavior is tested.

## Bundle commit protocol

A `.chamfer` bundle stores:

- `project.json` — snapshot at revision N
- `history/oplog.json` — committed op log entries 1..N
- `history/journal.json` — transient journal for the in-flight batch
- `autosave/project.json` — recovery snapshot written on every commit

A batch commit (`Bundle::apply` → `persist_commit`) writes in this order:

1. `history/journal.json` (atomic temp + rename). **This is the commit point.**
2. `project.json` snapshot
3. `history/oplog.json`
4. `autosave/project.json`
5. remove `history/journal.json`

Every write is `atomic_write_json`: serialize to a hidden sibling
`.name.<pid>.tmp`, flush + sync, then rename over the target. A kill before
step 1 leaves the previous revision untouched and no journal. A kill at or
after step 1 leaves a journal, so the next `Bundle::open` replays the committed
batch and rewrites the snapshot/log/autosave (`write_repair`). Revisions must
be contiguous `1..N`; a corrupt primary snapshot falls back to the autosave.

`Bundle::open_with_report(path)` returns an `OpenReport` describing what
happened (migration, journal replay, replayed log entries, repair, stale temp
files removed). `Bundle::open` is the same call discarding the report.

### Stale temp files

`Bundle::open` removes leftover `.name.<pid>.tmp` files from the bundle root,
`history/` and `autosave/`. Active writers use unique temp names, and the
bundle is single-writer, so any such file at open time belongs to a dead
process.

### Recovery repair crash safety

Repair itself uses the same atomic writes and preserves the journal until all
three files are rewritten. A kill during repair (`repair_snapshot`,
`repair_oplog`, `repair_autosave`) is therefore recoverable on the next open.

## Export publication

`Export` mixes audio to a hidden temp WAV, encodes video chunks or a direct
encode, muxes to a hidden temp MP4 sibling, runs QC, writes `qc_report.json`
atomically, and only then renames the completed MP4 onto the requested output
path.

- Killing export before the rename leaves any previous output at the target
  path byte-for-byte intact and never publishes a partial MP4.
- Hidden temps from a dead export (`.out.mp4.<pid>.*.tmp.*`) are removed at the
  start of the next export to the same target.
- A failure or cancellation before rename removes the temp WAV, chunks, and
  temp MP4; it does not delete an existing good output.
- Chunked exports store finished chunks in the content-keyed segment cache
  (ADR-022) by atomically renaming the completed chunk temp into
  `<bundle>/cache/segments/<sha256>.mp4` (cross-volume copies stage a hidden
  temp inside the cache directory and rename it into place). A chunk that
  finished before a cancel or failure stays valid in the cache and is reused
  by the next export; partial chunks are never stored, and a cache directory
  that cannot be written falls back to the normal temp-chunk concat. Cache
  entries are immutable and deleting `cache/segments` (or `.chamfer-cache`) is
  always safe.
- A kill after the rename (`after_rename`) leaves a complete, probeable MP4;
  only the QC report may be missing and a re-export regenerates it.

## Agent jobs

Daemon jobs persist to SQLite with WAL. `JobStore::open` marks any job left
`queued` or `running` from a previous process as `interrupted`, so restarted
daemons never show immortal in-flight jobs and the work can be resubmitted.

## Test hooks (debug builds only)

Forced-kill tests inject a fatal exit (`std::process::exit(137)`) at named
points. The env vars are ignored in release builds.

- `CHAMFER_TEST_CRASH_AT`: `after_journal`, `after_snapshot`, `after_oplog`,
  `after_autosave`, `repair_snapshot`, `repair_oplog`, `repair_autosave`
- `CHAMFER_TEST_CRASH_EXPORT_AT`: `after_audio_mix`, `mid_encode`,
  `before_rename`, `after_rename`

Helpers:

- `chamfer-store-crash-helper` (`crates/chamfer-store/src/bin/crash_helper.rs`)
  applies one clip batch with an optional crash point; `clip_id = recover` only
  opens the bundle and prints its `OpenReport` JSON (used to kill recovery
  mid-repair).
- `chamfer export` honors `CHAMFER_TEST_CRASH_EXPORT_AT`.

## Test coverage

| Test | What it proves |
|---|---|
| `cargo test -p chamfer-store --test crash_recovery` | initial/later commit kills lose zero committed batches, stress loop over every commit point, stale temp cleanup, repair-time kills |
| `cargo test -p chamfer --test m5_crash` | export killed at every point never publishes a partial output, preserves previous output, cleans stale temps, clean re-export passes QC |
| `cargo test -p chamfer-agent` | job store marks in-flight jobs interrupted on reopen |
