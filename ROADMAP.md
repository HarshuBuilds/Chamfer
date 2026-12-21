# Roadmap

Chamfer is building in public, engine-first, in seven milestones. This file describes what each milestone delivers and the gate it must pass. **For live status, active task, and next steps, see [`PROGRESS.md`](PROGRESS.md).**

- **Target user:** short-form creators (vertical cuts, captions, music, reframes, variants) and agent developers who need a programmable editing engine.
- **Solo, full-time estimate:** headless demo at ~3 months, live human + agent demo at ~5 months, public alpha at ~6 months, hardened alpha at ~8 months. Part-time roughly doubles this.
- **Windows first**, macOS and Linux after the alpha.

## Milestones

| Milestone | Weeks | Deliverable | Exit gate |
|---|---|---|---|
| [M0 — Foundation](#m0--foundation) | 1–3 | Workspace, exact time, model, typed ops, undo, project bundle, CLI, OTIO export | Script a 3-clip cut from the CLI; undo/redo; kill during save and reopen with zero lost edits; export valid OTIO |
| [M1 — Render core](#m1--render-core) | 4–9 | FFmpeg media backend, proxies, frame cache, wgpu compositor, v1 effects, text, transitions, audio mix, MP4 export, frame and contact-sheet rendering | CLI cuts a 60 s 1080p video with effects, a transition, text, and audio, and exports MP4; a preview frame equals the export frame |
| [M2 — Agent MVP](#m2--agent-mvp) | 10–13 | Headless `chamferd`, HTTP/WebSocket server, MCP tools, dry-run, receipts, permissions, skills | An external agent builds a captioned 60 s vertical video headless with verified receipts |
| [M3 — Desktop MVP](#m3--desktop-mvp) | 14–21 | egui desktop app with embedded engine and server: preview, timeline, inspector, media bin, activity feed, render queue | A human and an agent edit the same timeline live; the human sees agent changes, undoes an agent batch, and exports |
| [M4 — Short-form workflows](#m4--short-form-workflows) | 22–27 | Transcription, captions, silence/filler removal, scene and beat detection, ducking, loudness, reframe, variants | Rushes + brief + music → a captioned vertical cut plus three variants in one session |
| [M5 — Alpha hardening](#m5--alpha-hardening) | 28–33 | QC, crash recovery, performance, packaging, onboarding docs, external tester program | Ten external testers complete real videos; no open blocker or data-loss bug |
| [M6 — Depth](#m6--depth) | Ongoing | Branches, locks, grading, audio depth, more interchange, plugins, cross-platform, tracking | Each depth item ships complete with tests and docs, prioritized from user feedback |

### Release moments

| When | What |
|---|---|
| Week 13 | Headless demo: an agent cuts a real video from raw footage |
| Week 21 | Live demo: a human and an agent on the same timeline with undo and an activity feed |
| Week 27 | Public alpha: short-form workflows, Windows build, docs |
| Week 33 | Hardened alpha / beta: QC, recovery, performance, external testers |

## M0 — Foundation

- Cargo workspace: `chamfer-time`, `chamfer-model`, `chamfer-ops`, `chamfer-store`, `chamfer-cli`, plus app binaries `chamfer` and `chamferd`.
- Exact integer time: `Tick`, rational `FrameRate`, `TimeRange`, timecode, tested at 23.976, 29.97, 59.94, and 48 kHz.
- Typed model with serde and JSON Schema: project, sequence, track, clip, effect, keyframe, caption.
- Typed ops with validation, atomic apply/rollback, invert, overlap policies, and property tests.
- `.chamfer` project bundle with atomic save, autosave, crash journal, schema version, and migrations.
- CLI: `init`, `import`, `probe`, `add-clip`, `split`, `trim`, `inspect`, `undo`, `redo`, plus OTIO export.

**Gate:** a 3-clip timeline scripted from the CLI, undone and redone, survives a kill during save, reopens cleanly, and exports valid OTIO.

## M1 — Render core

- `MediaBackend` trait with an FFmpeg/ffprobe sidecar, probe, decode, and clear unsupported-media errors.
- Content-hash keyed proxies (540p all-intra), thumbnails, waveforms, and an LRU frame cache.
- wgpu compositor with RGBA16F linear rendering, sRGB output, transform/crop/opacity.
- Effects: brightness/contrast/saturation, blur, sharpen, vignette, grain, 3D LUT.
- Text and captions: shaping, cached textures, presets, word-level highlight.
- Transitions: crossfade, dip to black/white, wipe, slide, zoom.
- Offline 48 kHz audio mix: gain, pan, fades, track mix, limiter, ducking-ready buses.
- One evaluator driving preview, thumbnails, contact sheets, QC, and export.
- MP4 export with progress, cancel, and resumable chunks; golden-frame and audio tests.

**Gate:** the CLI cuts and exports a 60 s 1080p video; preview and export frames match within tolerance.

## M2 — Agent MVP

- `chamfer-server`: axum HTTP + WebSocket, actor tokens, project sessions.
- Read tools, analysis tools, write tools, job control, and recipe execution.
- Dry-run diff preview, read-back verification, structured conflict errors.
- Permission modes (`read_only`, `suggest`, `edit`, `autopilot`), scopes, folder allowlist, audit log, kill switch.
- MCP over stdio and streamable HTTP with compact tool schemas.
- Bounded frame and contact-sheet inspection tools.
- `chamferd` headless daemon with durable render jobs in SQLite.
- Built-in recipes: rough-cut, silence-cut, caption, vertical-reframe, beat-sync, music-duck, qc-deliver.

**Gate:** an external agent connects over MCP, imports media, builds a captioned 60 s vertical video headless, and returns verified receipts.

## M3 — Desktop MVP

- `chamfer-ui`: egui + egui-wgpu app with embedded engine and server.
- Custom theme, fonts, icons, and a four-panel layout with top bar and bottom tabs.
- Preview driven by the audio clock, transport controls, safe areas, compare, transform gizmo.
- Timeline: ruler, tracks, clips, waveforms, thumbnails, zoom/pan/fit, editing interactions, snapping, linked A/V, keyframe lanes.
- Inspector for effects, parameters, audio, and captions.
- Live collaboration: presence, agent pulses, activity feed, follow mode, approvals, per-agent undo.
- Media bin, import, missing-media relink, project lifecycle, render queue.

**Gate:** a human and an agent edit the same timeline live in the desktop app, with visible agent changes, batch undo, and export.

## M4 — Short-form workflows

- `chamfer-index`: SQLite, FTS5, resumable analysis jobs.
- Whisper transcription with word timestamps; transcript and text-based editing.
- Silence/VAD detection and silence/filler removal.
- Scene cut detection and beat/downbeat detection.
- Captions workflow: presets, word highlight, SRT/VTT, reading-speed warnings.
- Music ducking and EBU R128 loudness normalization.
- Vertical reframe: guided 9:16 crop, manual keyframes, subject hint where available.
- Variants/templates: one timeline → 16:9, 9:16, 1:1, 4:5 exports.
- Skill recipes and docs; north-star end-to-end test.

**Gate:** rushes + brief + music → a captioned 60 s vertical cut plus three variants in one session.

## M5 — Alpha hardening

- QC engine and `qc_report.json`: black/frozen frames, silence, clipping, loudness, true peak, caption speed and safe areas, missing media, stream/duration mismatches, A/V drift.
- Crash recovery and autosave stress testing.
- Performance targets: scrub < 100 ms, smooth 1080p30 two-track playback, export ≥ 1× realtime with a hardware encoder, open 100 clips < 2 s, memory < 2 GB.
- Missing-media relink hardening.
- Windows packaging: portable ZIP + MSI, FFmpeg setup check/downloader.
- Windows QA matrix and fixes.
- Onboarding docs, alpha release notes, 10-tester program, gate review.

**Gate:** ten external testers complete real videos; no open blocker or data-loss bug remains.

## M6 — Depth

Branches and versions, multi-agent locks, keyframe curve editing, color grading, audio DSP, macOS/Linux parity, FCPXML/EDL/XML interchange, plugin SDK, visual search and tracking, alternate frontend evaluation.

**Status (2026-12-21):** M6-01..M6-10 are committed on `deepai-code/m6-depth-complete` (PR #10, 64 one-file commits, gates green), and the product-parity wave M6-13..M6-20 is committed on `deepai-code/m6-product-parity` (CLI parity, `chamfer quick`, onboarding, export manifests with `chamfer verify`, content-keyed segment cache, batch calls, and the desktop command palette with persistent shortcuts and Copy as CLI/MCP). M6-11 (external NLE validation) and M5-09 (external testers) are Blocked on external dependencies; M6-12 (browser/Tauri prototype) is deferred by user decision while the product-parity wave ships. The M5 gate still has to be re-signed with real tester results before M6 is declared closed.

**Entry criteria:** M5 must pass first: ten external testers complete real videos, all reports are triaged, no open P0 blocker or data-loss bug remains, and the gate is signed off in the session log (`docs/qa/alpha-gate-review.md` is the current review record; as of 2026-12-20 the gate is blocked on M5-09). Do not start M6 tasks while the M5 gate is unmet.

**Post-alpha sequencing (updated at the M5-10 gate review):** order the M6 task board by severity and frequency of alpha tester feedback, while keeping the board's task IDs stable:
1. First fix any P0/P1 alpha follow-ups or repeated workflow friction surfaced by testers (new tasks go under the right milestone instead of renumbering).
2. Prefer workflow-depth items that unblock real tester/agent usage first: branches/versions and multi-agent locks/leases (M6-01, M6-02), then keyframe curves/effects (M6-03), color grading depth (M6-04), and audio DSP depth (M6-05).
3. Platform parity (M6-06), interchange depth (M6-07), plugin SDK (M6-08), visual search/tracking (M6-09), and alternate frontend ADR (M6-10) follow unless feedback reorders them; the ADR for M6-10 still requires a decision record before any frontend build.

**Gate:** each item ships complete with tests and docs, chosen by post-alpha user feedback; the M6 milestone itself closes only when every M6 task is Done and this statement is demonstrated in the session log or a demo doc.

## M7 — Creator workflow (P-01..P-10)

User-approved creator-workflow pilot wave (P-01..P-10), worked as raw step alongside M5/M6 on 2026-12-22: CLI agent onboarding, agent-surface parity, skill docs, pacing profiles and cut receipts, schema v3 brand kit, review notes, future rules and regeneration lock, reference and taste profile with opt-in `yt-dlp` fetch, the `layered-paper` directing pilot, the cover-frame recipe, and the interop demand note. ADR-025..029 are accepted in `DECISIONS.md`.

**Status (2026-12-22):** M7-01..M7-10 are Done on branch `new-features`. This wave is tracked outside the M5/M6 gates; it does not close them.

**Gate:** every M7 task is Done with tests and docs, ADR-025..029 are accepted, and the full workspace gates pass.

## v1 scope boundaries

**In scope for v1:** MP4/MOV H.264/AAC in and MP4 out; 1080p and 1080×1920; two video tracks, two audio tracks, one caption/text track; transform, crop, opacity, color adjustments, hue/saturation, color wheels, RGB curves, tint, blur, sharpen, vignette, grain, LUT (path or managed name), fades; six transitions; titles and word-level captions; per-clip gain, pan, fades, EQ, compressor, noise reduction, ducking, loudness, true peak; keyframes with bezier curves; local analysis (transcription, scenes, beats, silence, loudness, visual embeddings, subject tracking); MCP + HTTP + WebSocket + CLI; egui desktop UI; OTIO/EDL/FCPXML/FCP7 interchange; branches and multi-agent leases; declarative plugin/skill SDK; local bundle with autosave, crash recovery, managed LUTs, branches, plugins, and skill packages.

**Deferred:** 4K, HDR, 10-bit, ProRes, RAW, own codecs, multicam, compound clips, masks, native/dynamic-library plugins and a plugin marketplace, cloud sync, teams, accounts, render farm, mobile/web UI (ADR-020 keeps egui), and OS-level packaging beyond the three-platform CI matrix.

## How progress is tracked

- [`PROGRESS.md`](PROGRESS.md) holds the live task board (100 tasks across M0-M7), the active task, the next up to five tasks, blockers, handoff notes, and the session log.
- [`AGENTS.md`](AGENTS.md) defines the mandatory workflow every agent follows at the start and end of each session.
- [`DECISIONS.md`](DECISIONS.md) records locked architecture decisions.
- `scripts/progress.ps1` validates `PROGRESS.md`; CI enforces it on every push and pull request.
