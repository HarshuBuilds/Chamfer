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
| [010](#adr-010--model-schema-v2-for-track-transitions-effects-and-audio-flags) | Model schema v2 for track transitions, effects, and audio flags | Accepted | 2026-12-18 |
| [011](#adr-011--wgpu-compositor-with-deterministic-cpu-reference-backend) | wgpu compositor with deterministic CPU reference backend | Accepted | 2026-12-18 |
| [012](#adr-012--bundled-roboto-fonts-for-deterministic-captions) | Bundled Roboto fonts for deterministic captions | Accepted | 2026-12-18 |
| [013](#adr-013--axum-http--websocket-server-and-hand-written-json-rpc-mcp-transports) | axum HTTP + WebSocket server and hand-written JSON-RPC MCP transports | Accepted | 2026-12-19 |
| [014](#adr-014--actor-tokens-permissions-audit-log-and-sqlite-jobindex-stores) | Actor tokens, permissions, audit log, and SQLite job/index stores | Accepted | 2026-12-19 |
| [015](#adr-015--desktop-ui-as-a-pure-client-with-embedded-server-and-audio-clock) | Desktop UI as a pure client with embedded server and audio clock | Accepted | 2026-12-19 |
| [016](#adr-016--allow-unlicense-for-optional-whisper-rs-transcription) | Allow Unlicense for optional whisper-rs transcription | Accepted | 2026-12-20 |
| [017](#adr-017--branch-snapshots-with-replay-merge-leases-and-compensating-per-agent-undo) | Branch snapshots with replay merge, leases, and compensating per-agent undo | Accepted | 2026-12-20 |
| [018](#adr-018--declarative-plugin-manifests-and-shareable-skill-packages) | Declarative plugin manifests and shareable skill packages | Accepted | 2026-12-20 |
| [019](#adr-019--edl-fcpxml-and-fcp7-xml-interchange-with-boundary-conversion) | EDL, FCPXML, and FCP7 XML interchange with boundary conversion | Accepted | 2026-12-20 |
| [020](#adr-020--keep-egui-desktop-frontend-and-defer-alternate-frontends) | Keep egui desktop frontend and defer alternate frontends | Accepted | 2026-12-20 |
| [021](#adr-021--export-manifests-with-sha-256-integrity-and-chamfer-verify) | Export manifests with SHA-256 integrity and `chamfer verify` | Accepted | 2026-12-21 |
| [022](#adr-022--content-keyed-export-segment-cache) | Content-keyed export segment cache | Accepted | 2026-12-21 |
| [023](#adr-023--non-atomic-per-call-tool-batches) | Non-atomic per-call tool batches | Accepted | 2026-12-21 |
| [024](#adr-024--desktop-command-palette-and-versioned-shortcut-map) | Desktop command palette and versioned shortcut map | Accepted | 2026-12-21 |
| [025](#adr-025--cli-agent-onboarding-keeps-chamfer-as-the-mcp-server) | CLI agent onboarding keeps Chamfer as the MCP server | Accepted | 2026-12-22 |
| [026](#adr-026--creator-metadata-brand-kit-notes-rules-and-references-in-model-schema-v3) | Creator metadata (brand kit, notes, rules, references) in model schema v3 | Accepted | 2026-12-22 |
| [027](#adr-027--motion-graphics-pilot-is-one-original-style-on-the-existing-evaluator) | Motion-graphics pilot is one original style on the existing evaluator | Accepted | 2026-12-22 |
| [028](#adr-028--deterministic-pacing-profiles-retake-detection-and-cut-receipts) | Deterministic pacing profiles, retake detection, and cut receipts | Accepted | 2026-12-22 |
| [029](#adr-029--filmcraft-and-mpl-20-boundary) | FilmCraft and MPL-2.0 boundary | Accepted | 2026-12-22 |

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

## ADR-010 — Model schema v2 for track transitions, effects, and audio flags

**Status:** Accepted · 2026-12-18

**Context.** M1 rendering needs transitions at edit points with clip handles, per-track effect chains, and track mute/solo for the audio mixer. Schema v1 had no fields for these.

**Decision.** Bump `MODEL_SCHEMA_VERSION` to 2. Add `Track.muted`, `Track.solo`, `Track.transitions` (`Transition { id, kind, at, duration, enabled, params }`), and `Track.effects`. The store migration updates an older stored project version to the current schema and the ops `AddTransition`/`RemoveTransition`/`SetTrackAudio` edit them. Transitions are anchored at a cut (`at`) and share their duration evenly across the two sides through source handles.

**Consequences.** Older projects migrate on open. Transition kinds and params stay strings/params in the model, validated by the compositor at evaluation time. Removing transitions checks their ids on the owning track. Audio mute/solo is tracked per audio track, and the offline mixer keeps per-track buses separate before summing so later milestones can add ducking.

---

## ADR-011 — wgpu compositor with deterministic CPU reference backend

**Status:** Accepted · 2026-12-18

**Context.** M1 needs GPU compositing in linear light with sRGB output, plus golden-frame tests that run on CI machines without a GPU adapter.

**Decision.** `chamfer-compositor` provides two backends behind one `Renderer`: a wgpu 31 GPU path (RGBA16F linear offscreen targets, WGSL shader passes for transform/crop/opacity, brightness/contrast/saturation, separable Gaussian blur, sharpen, vignette, grain, 3D LUT, transitions, and sRGB present) and a deterministic CPU reference implementation that mirrors the same formulas. `Renderer::new()` prefers the GPU adapter (hardware, then fallback) and falls back to the CPU renderer when no adapter is available. Golden frames are generated by the CPU reference; GPU output is compared against CPU output within tolerance when an adapter exists.

**Consequences.** CI tests pass without a GPU. GPU and CPU share one visual contract enforced by tolerance tests (tight mean difference; larger single-pixel differences allowed only at sharp sub-pixel edges). The GPU path is deterministic per scene and does not read wall-clock time.

---

## ADR-012 — Bundled Roboto fonts for deterministic captions

**Status:** Accepted · 2026-12-18

**Context.** Caption golden frames must not depend on whatever system fonts a machine has installed. Text shaping and rasterization use `cosmic-text` with a font database.

**Decision.** Bundle Roboto Regular and Roboto Bold (`Roboto-Regular.ttf`, `Roboto-Bold.ttf`, Apache-2.0) under `tests/fixtures/fonts/` with the license text, and embed them in the renderer with `include_bytes!`. `TextRenderer::with_font_data` loads these fonts so caption rasterization, karaoke word highlight, outline, and shadow presets are deterministic across machines. The license notice is recorded in `docs/provenance.md`.

**Consequences.** Captions render identically everywhere without requiring installed fonts. The binary carries two font files (about 350 KB). New fonts can still be loaded via `load_font_file`, but golden tests stay on the bundled set.

---

## ADR-013 — axum HTTP + WebSocket server and hand-written JSON-RPC MCP transports

**Status:** Accepted · 2026-12-19

**Context.** M2 needs an authenticated HTTP/WebSocket server (`chamfer-server`), an MCP server over both stdio and streamable HTTP (`chamfer-agent::mcp`), and a headless daemon (`chamferd`) that serves both. The engine is synchronous Rust; the server needs async I/O, WebSocket upgrades, and graceful task handling.

**Decision.** Add `axum 0.8` (with the `ws` feature) and `tokio 1` to the workspace. `chamfer-server` exposes `GET /health`, `GET /v1/projects`, `POST /v1/projects/open`, `POST /v1/projects/{project}/tools/{tool}`, `POST /v1/projects/{project}/mcp`, `GET /v1/projects/{project}/ws`, `GET /v1/admin/actors`, and `POST /v1/admin/revoke`. MCP is implemented directly as JSON-RPC 2.0 (initialize, ping, tools/list, tools/call, resources/list, prompts/list) over newline-delimited stdio and HTTP POST; tools are exposed with compact JSON text content and inline base64 PNG for frame inspection calls. Render work runs on worker threads so async handlers never block.

**Consequences.** `chamferd` is the single headless entry point (`--mcp-stdio` or HTTP bind with `--actor name:mode:token[:allowlist]`). MCP stays dependency-light and shares the exact permission, audit, and op-bus code path as HTTP because both call `chamfer_agent::call_tool`. Streamable HTTP MCP returns `202 Accepted` for notifications and supports JSON-RPC batches.

---

## ADR-014 — Actor tokens, permissions, audit log, and SQLite job/index stores

**Status:** Accepted · 2026-12-19

**Context.** Agents need scoped, revocable access with attribution and a kill switch; render jobs must survive daemon restart; analysis reads (`transcript_get`, `scenes_get`, `beats_get`) need stored fixture data in M2 before real analysis lands in M4.

**Decision.** Bearer tokens map to `ActorConfig { name, mode, scopes, allowlist, tracks, sequence, ... }`. Modes are `read_only`, `suggest`, `edit`, and `autopilot`. Suggestions return proposals instead of mutating; destructive ops in `edit` mode return `confirmation_required` with a deterministic `confirm-<hash>` token; `read_only` denies all non-read tools; scopes restrict tool classes; folder allowlists canonicalize paths; `POST /v1/admin/revoke` flips a token into `killed`. Every tool call is appended to `logs/audit.jsonl` inside the project bundle with actor, tool, outcome, revision, and error code. Durable render jobs live in `jobs.sqlite` inside the bundle (`rusqlite`, bundled SQLite); on reopen, queued/running jobs become `interrupted`. The analysis index is `index.sqlite` in the bundle (`chamfer-index`), and `chamfer-index` provides deterministic analysis fixtures plus `analyze_kind`. Frame and contact-sheet PNGs are cached under `cache/frames/<key>.png` and `cache/sheets/<key>.png` with bounded LRU pruning.

**Consequences.** No side-door mutations: `op_apply`, `undo`, `media_import`, `recipe_run`, and all write flows go through `Bundle::apply`/`undo`; receipts re-open the bundle from disk to compute `verified`. Tokens never appear in admin listings. The bundled SQLite build adds no system dependency. Real transcription/beat/silence analysis in M4 can replace the fixture payloads without changing tool schemas.

---

## ADR-015 — Desktop UI as a pure client with embedded server and audio clock

**Status:** Accepted · 2026-12-19

**Context.** M3 adds the desktop app (`chamfer-ui` in `apps/chamfer`). The UI must never become a second source of truth, must share the same command bus as HTTP/MCP/CLI so agents and humans collaborate live, and must stay usable while a native window and an embedded local server run in one process.

**Decision.** `chamfer-ui` is a pure client: it reads immutable `DocumentSnapshot` values from the shared `ProjectSession` and sends every edit (move, trim, split, effect/keyframe/caption changes, relink, undo, redo, import, render) through `call_tool` as the local human actor. The desktop binary starts an embedded `chamfer-server` on `127.0.0.1` with the human owner and one agent actor, registers the UI's session with it, and drives the UI from live session events (activity feed, agent pulses, follow mode, proposals/approvals, per-agent undo, kill switch). Playback uses a 48 kHz audio sample clock as the master clock (audio output is not wired to a device in v1); J/K/L shuttle, looping, stepping, safe areas, compare, and proxy/original preview all stay in UI state, and preview frames come from the same `FrameRenderer::render_at` single evaluator as export (proxy downscales to a 540 px long edge). `chamfer-ops` gains `RelinkAsset { asset_id, path }` (undoable, validated, permission-tracked) for missing-media repair. Linked A/V uses a model-level heuristic (same asset, start, and duration on another video/audio track) because schema v2 has no link-group field. Redo is executed through `Bundle::redo` and publishes an `ops` event; suggest-mode proposals from `op_apply`/`recipe_run` are published as `proposal` events for the UI approval queue. Every committed batch autosaves through the store; a leftover journal on open is shown as recovered. The headless `HeadlessUi` harness drives the real `ChamferApp::ui` on an egui context (clearing texture deltas since there is no painter) for tests and the M3 gate demo. The `eframe`/`egui` `default_fonts` feature is disabled: the only bundled font data is Chamfer's Roboto regular/bold (ADR-012), which keeps third-party font licenses (`OFL-1.1`, `Ubuntu-font-1.0` in `epaint_default_fonts`) out of the dependency graph and keeps `cargo deny check licenses` green.

**Consequences.** UI state is disposable and rebuilds from the session snapshot; stale edits surface a visible conflict with reload/retry instead of corrupting state. New UI capabilities that need new mutations must add a typed op and a tool path rather than mutating the bundle directly. Per-agent undo applies stored backward ops as a new batch when the target is not the latest revision. The M3 gate runs without a native window (frame-driven headless harness) and requires `ffmpeg`/`ffprobe`; real-window launch is checked manually.

---

## ADR-016 — Allow Unlicense for optional whisper-rs transcription

**Status:** Accepted · 2026-12-20

**Context.** M4-02 adds a default-off `whisper-rs` Cargo feature in `chamfer-index` for in-process whisper.cpp transcription. `whisper-rs 0.16.0` and `whisper-rs-sys 0.15.0` are released under the `Unlicense`, which is not in the `deny.toml` allow list, so the CI `cargo-deny-action` (which checks `--all-features`) rejected them even though the default build never compiles them.

**Decision.** Allow `Unlicense` in `deny.toml` alongside the existing permissive licenses. The Unlicense is an OSI-approved public-domain dedication compatible with MIT OR Apache-2.0; GPL/AGPL/PolyForm and other incompatible terms stay forbidden. The feature remains optional and off by default, and no whisper-rs code is vendored or compiled in the default build.

**Consequences.** `cargo deny check` and the CI action's `--all-features` graph accept `whisper-rs`/`whisper-rs-sys`; enabling the feature still requires cmake/libclang and a C/C++ toolchain. Future `Unlicense` dependencies are allowed by policy without further ADRs.

---

## ADR-017 — Branch snapshots with replay merge, leases, and compensating per-agent undo

**Status:** Accepted · 2026-12-20

**Context.** M6-01/M6-02 require agents to explore edits off the main line while humans merge or discard them, and require concurrent agents to avoid silently overwriting each other. The op log is linear and order-dependent (ADR-003), so automatic merge is unsafe.

**Decision.** Branches (in `chamfer_store::branches`, stored as JSON under `<bundle>/branches/`) hold a full project snapshot at a base revision plus ordered batches. Merge and cherry-pick replay selected batches as typed ops through the normal op bus against the current main revision; no automatic conflict resolution is attempted. Coordination uses in-memory time-limited leases (`chamfer_agent::locks`) on `project`, `timeline`, `track:<id>`, and `clip:<id>`, checked before mutating ops and released on expiry, explicit release, or WebSocket disconnect. Per-agent undo applies the target actor's latest not-yet-undone batch inverse as a new forward batch, leaving other actors' edits intact.

**Consequences.** Branch edits and branch renders never disturb the main session; merging still validates overlap, stale revisions, permissions, and leases. Leases are advisory across processes (same server session only) and expire by TTL. Per-agent undo creates new history revisions instead of rewinding shared history, so redo remains coherent.

---

## ADR-018 — Declarative plugin manifests and shareable skill packages

**Status:** Accepted · 2026-12-20

**Context.** M6-08 needs external plugins to register effects without loading untrusted dynamic libraries into the engine process, and needs a portable unit for sharing recipes/prompts.

**Decision.** Plugins are JSON manifests (`plugin.json`, schema version 1) validated by the new `chamfer-plugin` crate. Each effect declares a `kind`, parameter schema, and a `processor` from the SDK's supported list; processors are implemented in-tree (starting with `tint` in `chamfer-compositor`) so preview and export stay deterministic and MIT/Apache-2.0 clean. Sessions load plugins from `<bundle>/plugins` and `./plugins`. Skill/template packages are `skill/skill.json` files with a prompt, tags, and a validated list of built-in recipe names, stored under `<bundle>/skills`.

**Consequences.** No native code loading or sandboxing is needed in v1; adding a new processor requires an engine release and an ADR if it changes the dependency/licensing boundary. External plugins can still be authored, versioned, and loaded as data, and skill packages can be zipped or shared as folders.

---

## ADR-019 — EDL, FCPXML, and FCP7 XML interchange with boundary conversion

**Status:** Accepted · 2026-12-20

**Context.** M6-07 requires interchange beyond OTIO. External tools expect frame-based formats, while Chamfer's model uses exact integer ticks (ADR-007).

**Decision.** Add `chamfer-cli::interchange` with export and parse functions for CMX3600 EDL, FCPXML 1.9, and FCP7 XML (`xmeml` v4), plus CLI commands (`export-edl`, `export-fcpxml`, `export-fcpxml-xml`, `parse-*`). Conversion between ticks and frames happens only at the document boundary using the sequence frame rate; round-trip comparison uses ±1 frame tolerance. Track names/kinds use Chamfer metadata comments (EDL) or attributes (`chamferTrack`/`chamferKind` in FCPXML and FCP7 track tags) so they survive round trips; files remain readable by external tools that ignore unknown comments/attributes.

**Consequences.** No new dependencies are required. Parsers intentionally support Chamfer-exported structures and basic external documents; complex external timelines (nested sequences, filters) are not imported. EDL timecode is non-drop and nominal-rate; exact fractional rates travel in the Chamfer FPS comment. Validation in real NLEs remains a follow-up task.

---

## ADR-020 — Keep egui desktop frontend and defer alternate frontends

**Status:** Accepted · 2026-12-20

**Context.** M6-10 asks whether to switch to a Tauri/React or browser frontend without changing the engine.

**Decision.** Keep the `egui`/`eframe` desktop client as the v1 frontend and do not add Tauri/React or a browser UI now. Prototype notes and the evaluation are recorded in `docs/alternate-frontend.md`. Any future web/Tauri client must consume the existing `chamferd` HTTP/WS/MCP surface as a pure client (ADR-015) without engine forks; interactive frame streaming would need its own design before a browser client is scheduled.

**Consequences.** No new JavaScript toolchain or WebView runtime dependency enters the workspace. The engine/API surface remains the canonical integration point, so a future frontend can be added without touching the model, op bus, or evaluator. Desktop-specific UX (native dialogs, embedded wgpu preview) stays in the egui shell.

---

## ADR-021 — Export manifests with SHA-256 integrity and `chamfer verify`

**Status:** Accepted · 2026-12-21

**Context.** Exports are shareable files, but nothing recorded which project revision, timeline, settings, or QC produced them, so a drifted timeline or a modified output could not be detected after the fact (M6-15).

**Decision.** Every successful `export_mp4` writes `export_manifest.json` next to the output (schema `chamfer.export_manifest`, `schema_version: 1`). The manifest records the source bundle `revision`, a SHA-256 of the canonical serialized rendered sequence (`timeline.hash`), one descriptor SHA-256 per asset referenced by the sequence, export settings (CRF, range, chunking, loudness, encoder, renderer, QC flags), output metadata including size and SHA-256, and the QC summary. `chamfer verify <bundle> [--export FILE] [--manifest FILE] [--json]` recomputes these values from the current bundle and files; it exits 1 when output hash/size, timeline hash, or asset hashes differ, warns when only the revision advanced or QC reported errors, and reports every check. SHA-256 is computed in-process with the RustCrypto `sha2` crate (MIT/Apache-2.0); manifests hold no wall-clock timestamps so they are deterministic.

**Consequences.** Outputs can be verified offline against a bundle without rendering, and tampering or timeline drift is caught. A manifest describes one output per folder (last export wins), matching the `qc_report.json` convention; multi-variant folders keep the manifest of the most recent variant. Content-keyed segment caching (M6-16) will reuse the same hashing primitives.

---

## ADR-022 — Content-keyed export segment cache

**Status:** Accepted · 2026-12-21

**Context.** Chunked exports (`chunk_frames` set) split video into GOP-aligned segments, but every export re-decodes, re-composites, and re-encodes all segments even when an edit only touches one part of the timeline (M6-16). The cache must never serve a stale segment when content, media, encoding settings, or the renderer/toolchain changes, and a warm export must produce the same file as a cold export.

**Decision.** Each chunk gets a SHA-256 key computed before encoding from: a cache schema version and crate version; the encode settings that affect the bitstream (width, height, frame rate, CRF, resolved encoder codec plus FFmpeg version, compositor kind `gpu`/`cpu`); and, for every frame in the chunk, the pixel-affecting fields of its evaluated `RenderPlan` (canvas, background, layers/transitions including source time, transform, crop, opacity, resolved effects including LUT data, caption text/style/highlight). Every asset referenced by those plans adds its descriptor hash, canonical resolved path, file size, and modification time; evaluations include LUT file contents so edited LUTs invalidate too. Segments are stored as `<sha256>.mp4` under `<bundle>/cache/segments` (or `<output folder>/.chamfer-cache/segments` when no bundle/base directory is known). Misses encode to the existing hidden sibling temp file and are moved into the cache atomically after the encoder finishes; the cache is best-effort (if the cache directory is unavailable the export falls back to temp chunks). Cache entries are immutable and content-addressed; deleting the cache directory is always safe. Audio mixing, concatenation, QC, and manifest writing are not cached, and QC-sampled frames on reused chunks are re-rendered so warm QC reports match cold exports. `ExportResult` and CLI/agent outputs report `segments_total`, `segments_reused`, and `segments_encoded`; the manifest schema is unchanged. No eviction is added in v1.

**Consequences.** A repeat chunked export after a one-segment change reuses the unchanged chunks without decoding, compositing, or encoding them, while changed content, media, CRF, encoder, toolchain, renderer, or timeline settings re-key only the affected chunks. Byte-for-byte equality with a cold export holds when the encoder is deterministic (software `libx264`); hardware encoders are keyed by identity but are not guaranteed to produce identical bitstreams across sessions. Because the key must cover every pixel input, new `ResolvedEffect` variants force an exhaustive hashing update and renderer semantics changes must bump the cache schema version. The cache has no automatic size cap and grows until the user deletes `cache/segments` (or `.chamfer-cache`).

---

## ADR-023 — Non-atomic per-call tool batches

**Status:** Accepted · 2026-12-21

**Context.** Agents and scripts often need several tool calls in one round trip (orient, preview, apply, verify), but every tool already enforces its own permissions, scopes, lock preflight, typed dispatch, receipts, and audit row, and some tools queue render jobs or mix audio rather than mutating the timeline (M6-17). Wrapping calls in a new transaction layer would create a second mutation path and hide partial effects.

**Decision.** Add batch entry points that all share one engine function (`chamfer_agent::batch`): MCP JSON-RPC method `tools/batch` (params `{calls: [...], stop_on_error}`), HTTP `POST /v1/projects/{project}/tools/batch` (same body), and CLI `chamfer tool batch <bundle> --file <file|->` (JSON body). A request is an object with `calls` (non-empty array, max 100), each entry `{tool: string, arguments?: object}` (arguments default `{}`), and optional `stop_on_error` (boolean, default `true`). The whole request is validated before any call runs; malformed requests are rejected as `invalid_request` (HTTP 400, MCP `-32602`, CLI usage error) with zero calls executed. Calls run sequentially in order through `call_tool`, so actor mode, scopes, allowlists, lock preflight, receipts, and one audit row per attempted call under its own tool name are identical to calling each tool directly. A batch is **not** an atomic `OpBatch`: each successful call commits its own revision immediately (internal atomicity of one `op_apply` batch is unchanged), and a later failure or stop never rolls back earlier calls. Each result is `{index, tool, ok, revision, data}` on success, `{index, tool, ok: false, revision, error}` on failure, and `{index, tool, ok: false, skipped: true, reason: "stopped_after_error", revision}` for calls not attempted after a failure when `stop_on_error` is true. The envelope is `{ok, count, executed, succeeded, failed, skipped, stop_on_error, revision, results}` with `ok = failed == 0`; per-call failures are data, not a transport error (HTTP 200; MCP result `isError` mirrors `ok`; CLI prints the envelope and exits 1 when `ok` is false).

**Consequences.** One request can drive a multi-step agent plan while returning a partial-success receipt that shows which calls ran, which failed, and what the resulting revision is. Callers composing dependent edits must use `base_revision` or the reported revisions because earlier calls remain applied after a stop; callers wanting all-or-nothing timeline changes should use one `op_apply` batch instead. The batch is a transport entry point, not a new tool: the tool catalog stays at 54 and no new mutation path bypasses `call_tool`.

---

## ADR-024 — Desktop command palette and versioned shortcut map

**Status:** Accepted · 2026-12-21

**Context.** The desktop app exposes dozens of shortcuts and the same 54 agent tools available through MCP/HTTP/CLI, but keyboard actions were hard-coded and there was no way to discover commands, run an action as an agent equivalent, or copy the matching CLI/MCP call (M6-19). The palette must remain a pure client of the shared tool bus, must not bypass permissions, locks, receipts, audit rows, or undo history, and a user's shortcut file must never break startup or produce ambiguous chords.

**Decision.** `chamfer-ui::palette` adds a client-side command palette opened with `Ctrl+K` or the top-bar **Palette** button. Entries are eight `ui:*` actions that reuse the same `ChamferApp` op/args builders as the desktop controls, followed by every `TOOL_NAMES` tool as `tool:<name>` with its descriptor and default `{}` arguments. Search is multi-token and case-insensitive, ranked title-exact, title-prefix, title-contains, id, then description/category. Every entry is enabled or disabled with a concrete reason: no project open, actor revoked, permission mode/scope rejecting the tool's class, or an unmet UI precondition (nothing to undo/redo, playhead outside a clip, no selected clip, nothing to delete/trim, empty export path). Running a tool entry calls `UiBackend::call` (the same `call_tool` path as MCP/HTTP/CLI); running a UI entry calls the same `submit`/action methods as the UI. Each executed entry with a tool equivalent records `PaletteInvocation` with a ready-to-copy CLI command (`chamfer tool call "<bundle>" <tool> --args '<compact json>' --actor <name> --mode <mode>`) and a JSON-RPC 2.0 `tools/call` request; Redo and Save have no tool equivalent and report `No CLI/MCP tool equivalent`. Shortcuts are stored per user in `<config_dir>/shortcuts.json` (`schema` implied by `version: 1`, `shortcuts: {action_id: chord}`), written atomically via a temp file and rename. `ShortcutMap::load` falls back to defaults on missing, corrupt, or wrong-version files; unknown, invalid, or conflicting rows are ignored individually so defaults survive. `ShortcutMap::set_binding` rejects unknown actions, unparsable chords, and chords already bound to another action. Global shortcut handling reads the map from key events: `command_palette` toggles the palette even with no project open or a focused text field; every other shortcut requires an open project, a closed palette, and no focused text input. Legacy `shortcuts_executed` strings are preserved for diagnostics/tests.

**Consequences.** The palette cannot bypass actor permissions, lock checks, audit rows, or undo history because UI entries go through the existing op/action paths and tool entries go through the shared tool bus. Copy CLI/MCP is always derived from the exact arguments the UI action submitted, so a copied command reproduces the same change (subject to the same revision check). Tool entries launched from the palette use `{}` arguments and may fail argument validation; the palette is a discovery/launcher surface, and Copy CLI/MCP is how a caller edits arguments. New tools appear in the palette automatically; new shortcuts require adding a `SHORTCUT_ACTIONS` row, after which old `shortcuts.json` files still load with the default binding. Because conflicting rows are dropped rather than reordered, hand-edited files with duplicate chords fall back to the default for the later row.

---

## ADR-025 — CLI agent onboarding keeps Chamfer as the MCP server

**Status:** Accepted · 2026-12-22

**Context.** Local CLI coding agents (Claude Code, Codex, Gemini/Antigravity, OpenCode) are a common way to drive MCP servers. Chamfer already offers `chamfer setup mcp --client claude|cursor|vscode`, but it does not detect installed CLI agents, report versions or credentials, or print a connect prompt. Another editor adds a detection-and-prompt onboarding flow; its code and wording stay out of Chamfer.

**Decision.** `chamfer setup agent --client <claude-code|codex|gemini|opencode|cursor|vscode|claude-desktop>` detects the agent executable on `PATH` (or `--bin-dir`), reads its `--version` first line, looks for credentials in vendor environment variables or known sign-in files (never reads their contents), and prints or merges only the `chamfer` MCP entry. The default is print-only; `--write` merges the entry for JSON-config clients, and Codex/OpenCode get a paste-ready snippet because their config formats differ. Malformed or non-object configs are refused without writing. The report includes a paste-ready original connect prompt and the skill docs path. Chamfer stays an MCP server started by the client; it does not host or sandbox other agents and never passes permissive flags such as `--allow-all-tools` or `--dangerously-skip-permissions`. Existing permission modes, actor tokens, and allowlists are unchanged.

**Consequences.** No engine change and no new dependency. Onboarding is one CLI command with tests for print, merge, malformed-config refusal, and the non-destructive default. Docs live in `docs/mcp-setup.md`. New clients only need a row in `AgentClient`.

---

## ADR-026 — Creator metadata (brand kit, notes, rules, references) in model schema v3

**Status:** Accepted · 2026-12-22

**Context.** The model (ADR-010, schema v2) has assets, sequences, tracks, clips, effects, captions, and transitions, but no place for the creator context that short-form work depends on: brand colours and fonts, reviewer notes that must carry into the next build, rules for future builds, per-clip regeneration locks, and a reference/taste profile. Storing these outside the document would bypass validation and undo.

**Decision.** Bump `MODEL_SCHEMA_VERSION` to 3 and add serde-defaulted fields to the document: `Project.brand_kit` (`BrandKit`: name, hex palette, display/body font names, caption style, logo path, tone, extra params), `Project.review_notes` (`ReviewNote`: id, author, text, optional tick, optional clip id, resolved flag and resolution), `Project.future_rules` (`FutureRule`: id, text, active), `Project.taste` (`TasteProfile`: written summary plus `ReferenceItem` entries with local path or URL, kind, tags, 1–5 rating, summary, and metadata params), and `Clip.regen_locked` (default `false`). Types are newtyped IDs, time uses `Tick`, and validation rejects bad hex colours, empty text, duplicate IDs, and ratings outside 1–5. Every mutation is a typed op through the command bus (`SetBrandKit`, `ClearBrandKit`, `AddReviewNote`, `ResolveReviewNote`, `RemoveReviewNote`, `AddFutureRule`, `RemoveFutureRule`, `AddReference`, `RateReference`, `RemoveReference`, `SetTasteSummary`, `SetClipRegenLock`), with inverse-diff undo restoration. `project_inspect` returns one compact document view with brand kit, open notes, rules, references, locked clips, and brief context; recipes skip `regen_locked` clips and append open notes and active rules to the shortform brief. Media and logos stay on disk as referenced paths; no media is copied or uploaded.

**Consequences.** Version 2 documents load and migrate to version 3 with defaults (store migration test plus model serde and validation tests). The command bus, locks, permissions, and CLI/MCP tools cover the new fields automatically through `op_apply` and `project_inspect`. The reference profile is deliberately v0: one document-level summary, no background network, and no media copies. A future schema change needs a new ADR and another migration test.

---

## ADR-027 — Motion-graphics pilot is one original style on the existing evaluator

**Status:** Accepted · 2026-12-22

**Context.** A reference editor shows a directing workflow built on a web motion runtime, but its code, assets, and prompts are proprietary. Chamfer already has one evaluator (ADR-004), typed effects, keyframes, and captions, plus deterministic CPU/GPU compositor paths.

**Decision.** Motion graphics in v1 are one original 2.5D style named `layered-paper`, defined only as typed ops in `chamfer-agent::directing`: four camera-move presets (`push-in`, `pull-out`, `pan-left`, `tilt-up`) that add a `transform` effect and linear keyframes; three lighting moods (`warm-afternoon`, `cool-evening`, `soft-studio`) that add `brightness_contrast_saturation` and `tint` effects; and three text presets (`title-card`, `lower-third`, `caption-badge`) expressed as caption style params. The `directing` recipe applies these presets to unlocked video clips and skips `regen_locked` clips with a warning. No Electron, Node, Chromium, Remotion, Three.js, style pack, or new dependency is added. The full preset surface is listed in the `capabilities` tool output under `directing`.

**Consequences.** Preview, export, undo, permissions, and receipts work through the existing op bus and evaluator with no renderer change. Scope is deliberately small; a larger scene or character system requires a new ADR and pilot evidence. Preset values are deterministic constants in code, so golden comparisons stay stable.

---

## ADR-028 — Deterministic pacing profiles, retake detection, and cut receipts

**Status:** Accepted · 2026-12-22

**Context.** Chamfer has transcript, silence, filler, scene, and beat analysis, but no named pause policy, no false-start/stutter/retake pass, and no record of why a cut run removed each range.

**Decision.** Add `chamfer_index::pacing` with pure, deterministic functions over word-timed transcripts: `PacingProfile` (`tight`, `natural`, `conversational`) sets the pause length that triggers shortening and the pause kept; `detect_pacing_cuts` finds stutters (same word repeated within 350 ms), retakes (a one-to-four-word phrase repeated immediately, keeping the second take), false starts (a restart cue before a pause of 400 ms or more), filler words, and long pauses; an optional `VocalEnergy` sample list gates pause cuts to quiet ranges and speech cuts to audible ones. `plan_pacing_cuts` returns a `chamfer.cut_receipt.v0` JSON receipt with profile, duration, kept/removed ticks, and sorted non-overlapping removed ranges with reasons. The `filler-cut` recipe accepts `pacing_profile`; when set, it cuts the receipt ranges and `recipe_run` writes `artifacts/cut-receipt-<revision>.json` and returns its path. No wall-clock dependence, no network, and no vendor prompt or code is used.

**Consequences.** Cut runs are explainable and reproducible from the same transcript and profile. Index functions have unit tests and recipe tests cover profile cuts and receipt files. More cues or profile values need new tests; changing existing thresholds changes receipts, so treat them as versioned behaviour.

---

## ADR-029 — FilmCraft and MPL-2.0 boundary

**Status:** Accepted · 2026-12-22

**Context.** A desktop editor benchmark was checked for feature and interop ideas. Its main code is MIT OR Apache-2.0, but a codec crate depends on `symphonia` (MPL-2.0) and its lockfile resolves 136 git-sourced packages. Chamfer's `deny.toml` allows neither MPL-2.0 nor git sources (`allow-git = []`).

**Decision.** Treat that project as a benchmark and interop peer only. Copy or vendor no code, assets, or configuration from it, and keep Chamfer's `deny.toml` allow list and `allow-git = []` unchanged. Reimplement workflow ideas from written behaviour notes in original code and wording. Interoperability uses published formats only; any future reuse of third-party code requires a new ADR, a file-level licence check, a `NOTICE` entry, and a passing `cargo deny check`.

**Consequences.** Feature decisions and UX notes stay clean-room. The interop demand check is a written note only; no importer or new exchange format is added by this decision.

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
