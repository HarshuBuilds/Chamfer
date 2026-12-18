# Decisions

Locked architecture and product decisions for Chamfer, recorded as lightweight ADRs (Architecture Decision Records).

**Policy**

- Append-only. Never delete or rewrite an accepted decision. To change one, add a new ADR that supersedes it and mark the old one `Superseded by ADR-NNN`.
- Every ADR has a status: `Accepted`, `Superseded`, or `Proposed`.
- Any change to architecture, data formats, protocol, core dependencies, or licensing requires an ADR **before** the code lands.
- If code and an accepted ADR disagree, the ADR wins until a new ADR is accepted.

| ADR | Title | Status | Date |
|---|---|---|---|
| [001](#adr-001--clean-room-engine-no-fork) | Clean-room engine, no fork | Accepted | 2026-12-19 |
| [002](#adr-002--ffmpeg-sidecar-behind-mediabackend) | FFmpeg sidecar behind `MediaBackend` | Accepted | 2026-12-19 |
| [003](#adr-003--op-log-and-snapshots-not-a-crdt-timeline) | Op log and snapshots, not a CRDT timeline | Accepted | 2026-12-19 |
| [004](#adr-004--single-evaluator) | Single evaluator | Accepted | 2026-12-19 |
| [005](#adr-005--egui--egui-wgpu-for-desktop-v1) | egui + egui-wgpu for desktop v1 | Accepted | 2026-12-19 |
| [006](#adr-006--project-bundle-not-a-single-file) | Project bundle, not a single file | Accepted | 2026-12-19 |
| [007](#adr-007--integer-ticks-at-254016000000-per-second) | Integer ticks at 254,016,000,000 per second | Accepted | 2026-12-19 |
| [008](#adr-008--license-mit-or-apache-20) | License MIT OR Apache-2.0 | Accepted | 2026-12-19 |
| [009](#adr-009--name-and-namespace) | Name and namespace: Chamfer | Accepted | 2026-12-19 |

---

## ADR-001 — Clean-room engine, no fork

**Status:** Accepted · 2026-12-19

**Context.** Chamfer needs a typed command bus, deterministic evaluation, exact integer time, and multi-editor concurrency from the protocol up. Existing editors are built around single-user UI-driven state and would impose their data model and release cadence.

**Decision.** Build the engine from scratch in Rust. Do not fork or vendor another editor. All code in this repository must be licensable under MIT OR Apache-2.0; any third-party code must be compatible and attributed.

**Consequences.** More upfront work on foundation crates, but full control over the op protocol, determinism, collaboration, and agent surface. Dependency choices are constrained to permissive, well-maintained crates.

---

## ADR-002 — FFmpeg sidecar behind `MediaBackend`

**Status:** Accepted · 2026-12-19

**Context.** v1 needs broad decode support and reliable H.264/AAC encode without the build and licensing pain of linking FFmpeg.

**Decision.** All media probing, decoding, proxy generation, and encoding go through a `MediaBackend` trait. v1 implements it by invoking external `ffmpeg` / `ffprobe`. An in-process library backend can replace it later behind the same trait.

**Consequences.** Users need an FFmpeg binary (bundled or downloaded via a setup check). The sidecar is process-isolated and easy to ship. Performance is managed with proxies, read-ahead, and a frame cache. Swapping in an in-process backend later does not touch the engine model.

---

## ADR-003 — Op log and snapshots, not a CRDT timeline

**Status:** Accepted · 2026-12-19

**Context.** Video edits are order-dependent and non-commutative. A CRDT timeline would allow invalid states and make deterministic rendering and undo far harder.

**Decision.** The project has one authoritative engine. Every mutation is a typed `Op` inside an `OpBatch` with a `base_revision`. Batches validate against the current document, apply atomically, append to an op log, and produce snapshots plus a `Receipt`. Stale revisions are rejected with structured conflict details. History is revertible per batch, per actor, and per session. Branching (v2) forks at a revision and merges by re-applying batches.

**Consequences.** Single-writer serialization is simple and correct. Human + agent collaboration works through the same bus with optimistic concurrency. Automatic merge is not attempted in v1; clients re-read and retry.

---

## ADR-004 — Single evaluator

**Status:** Accepted · 2026-12-19

**Context.** Preview, thumbnails, QC, and export must show the same picture; any divergence destroys trust.

**Decision.** There is exactly one frame-evaluation path: `eval(sequence, time) -> RenderPlan`. Preview, thumbnails, contact sheets, QC, and export all call it.

**Consequences.** No "export looks different from preview" bugs. Golden-frame tests can validate one code path. Any new visual feature must plug into the evaluator and its render graph.

---

## ADR-005 — egui + egui-wgpu for desktop v1

**Status:** Accepted · 2026-12-19

**Context.** The desktop app must ship quickly, render GPU previews natively, and stay a pure-Rust single binary for a solo developer.

**Decision.** Build the v1 desktop client with `egui` + `egui-wgpu`, embedding the engine and local server in one process. The UI is a client of the engine and submits every edit as an op. A Tauri/React or web frontend can be added later without changing the engine.

**Consequences.** No IPC between UI and preview. Native wgpu preview in the same process. The UI needs custom theming and early testing of text input and IME. UI state must never become authoritative document state.

---

## ADR-006 — Project bundle, not a single file

**Status:** Accepted · 2026-12-19

**Context.** A project carries media references, history, snapshots, indexes, proxies, thumbnails, waveforms, and caches. A single monolithic file would be slow, opaque, and fragile.

**Decision.** A Chamfer project is a directory `Name.chamfer/` containing human-readable `project.json`, `history/` (op log batches and snapshots), `index.sqlite`, `cache/`, `proxies/`, `thumbs/`, `waveforms/`, `autosave/`, and `logs/`. Writes are atomic (temp file + rename). The op log is written before the snapshot; the journal is replayed on open. The bundle carries a schema version and migrations.

**Consequences.** Project JSON is diffable and mappable. Crash recovery is straightforward. Users can inspect projects. The bundle is the source of truth; OTIO and other formats are exports.

---

## ADR-007 — Integer ticks at 254,016,000,000 per second

**Status:** Accepted · 2026-12-19

**Context.** Floating-point seconds drift and cannot exactly represent 23.976, 29.97, 59.94, or audio boundaries.

**Decision.** Model time is an integer `Tick` with `TICKS_PER_SECOND = 254_016_000_000`. Frame rates are rationals (`num / den`). The tick base divides common frame rates and 44.1/48 kHz exactly. Seconds are computed only at UI and API boundaries and when constructing FFmpeg arguments. No `f64` seconds in the model.

**Consequences.** Frame-accurate trims, splits, speed changes, and A/V sync. Slightly more verbose math in UI code. Property tests cover conversion round-trips and boundary cases.

---

## ADR-008 — License MIT OR Apache-2.0

**Status:** Accepted · 2026-12-19

**Context.** The project wants maximum adoption, patent protection for contributors, and compatibility with the widest set of permissive dependencies.

**Decision.** Chamfer is dual-licensed under MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Unless explicitly stated otherwise, contributions are dual-licensed under the same terms.

**Consequences.** Users may choose either license. Dependencies must be compatible with this choice; CI runs `cargo deny` once crates exist. Third-party code or assets require attribution and a license record.

---

## ADR-009 — Name and namespace

**Status:** Accepted · 2026-12-19

**Context.** The project needed a name with a clean namespace and a meaning connected to cutting and joining.

**Decision.** The project is **Chamfer** — the angled cut made on an edge. Crates use the prefix `chamfer-*`; desktop binary `chamfer`; headless daemon `chamferd`; project bundle extension `.chamfer`.

**Consequences.** Repository `github.com/HarshuBuilds/Chamfer`. A formal trademark search should happen before public launch (tracked in `PROGRESS.md` parking lot once the name is prepared for launch).

---

## Adding a decision

Copy the template below to the end of this file, assign the next ADR number, add it to the table at the top, and reference it in the relevant task or session-log entry.

```markdown
## ADR-NNN — Short title

**Status:** Proposed | Accepted | Superseded by ADR-NNN · YYYY-MM-DD

**Context.** What problem or constraint prompted this?

**Decision.** What was decided, in one or two sentences.

**Consequences.** What becomes easier, harder, or forbidden as a result?
```
