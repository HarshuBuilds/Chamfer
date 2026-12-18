# M0 Gate Demo — Foundation

**Gate:** A 3-clip timeline is scripted from the CLI, undone and redone, survives a kill during save, reopens cleanly, and exports valid OTIO.

**Status:** Passed on 2026-12-19.

The demo is a ~30-second reproducible terminal walkthrough driven by
[`scripts/demo-m0.ps1`](../../scripts/demo-m0.ps1). It uses the real `chamfer`
binary, a temporary `.chamfer` bundle, and three dummy media files (M0 stores
media references; decode/render starts in M1).

## Run it

```powershell
cargo build -p chamfer
powershell -NoProfile -File scripts\demo-m0.ps1
```

Expected final line:

```text
=== M0 gate demo complete: 3-clip cut, split/trim, undo/redo, crash replay, OTIO export ===
```

## Captured transcript (paths shortened to `<temp>`)

```text
=== M0 gate demo: Foundation ===
PS> chamfer init <temp>\M0Gate.chamfer --name M0 Gate --fps 30
Initialized 'M0 Gate' at <temp>\M0Gate.chamfer
  sequence: Main (Main @ 30/1), 1920x1080
  tracks: V1, A1, C1
  revision: 0
PS> chamfer import <temp>\M0Gate.chamfer <temp>\one.mp4 --name Source 1 --kind video --duration 20s
Imported asset 'Source 1' (<temp>\one.mp4)
  id: asset-1
  kind: video
  duration: 00:00:20:00 (5080320000000t)
  revision: 1
... (Source 2 = asset-2, Source 3 = asset-3, revisions 2 and 3)
PS> chamfer probe <temp>\M0Gate.chamfer asset-1
Asset 'Source 1'
  id: asset-1
  path: <temp>\one.mp4
  kind: video
  duration: 5080320000000 ticks
  size_bytes: 22

=== Script a 3-clip cut ===
PS> chamfer add-clip <temp>\M0Gate.chamfer --track V1 --asset asset-1 --start 0s --duration 5s --name Clip One --clip-id clip-1
Added clip 'Clip One' on track V1 (00:00:00:00 (0t), duration 00:00:05:00 (1270080000000t), policy reject)
applied 1 op(s): revision 3 -> 4
  - add_clip clip-1 on V1
PS> chamfer add-clip <temp>\M0Gate.chamfer --track V1 --asset asset-2 --start 5s --duration 6s --name Clip Two --clip-id clip-2
Added clip 'Clip Two' on track V1 (00:00:05:00 (1270080000000t), duration 00:00:06:00 (1524096000000t), policy reject)
applied 1 op(s): revision 4 -> 5
  - add_clip clip-2 on V1
PS> chamfer add-clip <temp>\M0Gate.chamfer --track V1 --asset asset-3 --start 11s --duration 4s --name Clip Three --clip-id clip-3
Added clip 'Clip Three' on track V1 (00:00:11:00 (2794176000000t), duration 00:00:04:00 (1016064000000t), policy reject)
applied 1 op(s): revision 5 -> 6
  - add_clip clip-3 on V1

=== Split and trim ===
PS> chamfer split <temp>\M0Gate.chamfer --clip clip-2 --at 8s
Split clip 'clip-2' at 00:00:08:00 (2032128000000t) -> 'clip-2-2'
applied 1 op(s): revision 6 -> 7
  - split_clip clip-2 at 2032128000000 -> clip-2-2
PS> chamfer trim <temp>\M0Gate.chamfer --clip clip-1 --start 1s
Trimmed clip 'clip-1': start 00:00:01:00 (254016000000t), duration 00:00:04:00 (1016064000000t), source_in 00:00:01:00 (254016000000t)
applied 1 op(s): revision 7 -> 8
  - trim_clip clip-1
PS> chamfer trim <temp>\M0Gate.chamfer --clip clip-3 --duration 3s
Trimmed clip 'clip-3': start 00:00:11:00 (2794176000000t), duration 00:00:03:00 (762048000000t), source_in 00:00:00:00 (0t)
applied 1 op(s): revision 8 -> 9
  - trim_clip clip-3
PS> chamfer inspect <temp>\M0Gate.chamfer
Project: M0 Gate (project-1)
Revision: 9
...
Sequence: Main (seq-1) 1920x1080 @ 30/1
  Track V1 (video, enabled, 4 clip(s))
    [clip-1] Clip One: 00:00:01:00 .. 00:00:05:00 (00:00:04:00), source_in 00:00:01:00, asset asset-1, effects 0, keyframes 0
    [clip-2] Clip Two: 00:00:05:00 .. 00:00:08:00 (00:00:03:00), source_in 00:00:00:00, asset asset-2, effects 0, keyframes 0
    [clip-2-2] Clip Two: 00:00:08:00 .. 00:00:11:00 (00:00:03:00), source_in 00:00:03:00, asset asset-2, effects 0, keyframes 0
    [clip-3] Clip Three: 00:00:11:00 .. 00:00:14:00 (00:00:03:00), source_in 00:00:00:00, asset asset-3, effects 0, keyframes 0
  Track A1 (audio, enabled, 0 clip(s))
  Track C1 (caption, enabled, 0 clip(s))

=== Undo / redo ===
PS> chamfer undo <temp>\M0Gate.chamfer
undo 2 op(s): revision 9 -> 10
  - remove_clip clip-3 from V1
  - add_clip clip-3 on V1
PS> chamfer undo <temp>\M0Gate.chamfer
undo 2 op(s): revision 10 -> 11
  - remove_clip clip-1 from V1
  - add_clip clip-1 on V1
PS> chamfer redo <temp>\M0Gate.chamfer
redo 1 op(s): revision 11 -> 12
  - trim_clip clip-1
PS> chamfer redo <temp>\M0Gate.chamfer
redo 1 op(s): revision 12 -> 13
  - trim_clip clip-3

=== Forced kill during save + journal replay on reopen ===
PS> chamfer add-clip <temp>\M0Gate.chamfer --track V1 --asset asset-1 --start 20s --duration 2s --name "Crash Survivor" --clip-id clip-4
! process terminated during save (exit code 137)
journal present after kill: True
PS> chamfer inspect <temp>\M0Gate.chamfer
Project: M0 Gate (project-1)
Revision: 14
...
  Track V1 (video, enabled, 5 clip(s))
    ... [clip-4] Crash Survivor: 00:00:20:00 .. 00:00:22:00 (00:00:02:00), source_in 00:00:00:00, asset asset-1

=== OTIO export ===
PS> chamfer export-otio <temp>\M0Gate.chamfer --output <temp>\gate.otio
Exported OTIO to <temp>\gate.otio (3 track(s), 5 clip(s))
OTIO verified: schema=Timeline.1, name=M0 Gate, tracks=3, V1 clips=5, V1 gaps=2, first clip=Clip One

=== M0 gate demo complete: 3-clip cut, split/trim, undo/redo, crash replay, OTIO export ===
```

The in-flight save is forced to die after the crash journal is written and
before the snapshot/op-log finalize (debug failpoint
`CHAMFER_TEST_CRASH_AT=after_journal`). On the next CLI invocation the bundle
replays the journal, clears it, and continues at revision 14 with `clip-4`
present.

## Automated evidence

All commands run from the repository root on 2026-12-19 with Rust 1.99.1,
cargo-deny 0.22.3:

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --workspace` | PASS — 62 tests (time 13, model 8, ops 16 + 2 property, store 8 + 3 forced-kill, cli 2 + 5 integration + 4 OTIO, e2e 1) |
| `cargo deny check` | PASS — advisories, bans, licenses, sources ok |
| `powershell -NoProfile -File scripts\demo-m0.ps1` | PASS — gate transcript above |
| `powershell -NoProfile -File scripts\progress.ps1` | PASS |

Implemented in M0:

- `chamfer-time`: exact integer `Tick` (`TICKS_PER_SECOND = 254_016_000_000`), rational `FrameRate` (23.976/24/25/29.97/30/50/59.94/60 exact), `TimeRange`, 44.1/48 kHz `SampleRate`, non-drop and drop-frame `Timecode`.
- `chamfer-model`: project, sequence, track, clip, asset, effect, keyframe, caption, typed ID newtypes, serde, JSON Schema, invariant validation.
- `chamfer-ops`: typed `Op`/`OpBatch`, `Receipt`, atomic apply/rollback, structured `StaleRevision` conflict, undo/redo history, full-diff `invert_batch`, and overlap policies `reject`, `override`, `push`, `split_and_insert`, `fit`.
- `chamfer-store`: `.chamfer` bundle with atomic writes, journal replay, op log, autosave, schema version + v0→v1 migration, forced-kill recovery.
- `chamfer-cli` + `chamfer` binary: `init`, `import`, `probe`, `add-clip`, `split`, `trim`, `inspect`, `undo`, `redo`, `export-otio`, human and `--json` output; OTIO `Timeline.1` exporter and fixture round-trip test.
