# Progress

> Live state of Chamfer. `AGENTS.md` is the operating contract; this file is the single source of truth for what is done, what is active, and what comes next.
> Agents: update this file at the start and end of every session, then run `powershell -NoProfile -File scripts/progress.ps1 -Sync` followed by `powershell -NoProfile -File scripts/progress.ps1`. On CI or with PowerShell 7, use `pwsh` instead of `powershell`.

- **Last updated:** 2026-12-19
- **Current milestone:** M3
- **Active task:** none
- **Overall progress:** 36/78 (46%)

## Now

### Current focus
M2 is complete (all 11 tasks Done). The work is committed on branch `deepai-code/m2-agent-mvp` and open as PR #5 for merge into `master`. Next task is M3-01 — chamfer-ui shell with egui + egui-wgpu.

### In progress
_none_

### Blocked
_none_

### Next up
1. M3-01 — Build `chamfer-ui` shell with egui + egui-wgpu, embedding engine and server in one process
2. M3-02 — Add custom theme, bundled fonts and icons, spacing, and top bar
3. M3-03 — Implement preview panel (wgpu texture, audio-clock playback, transport, J/K/L, safe areas, compare)

### Handoff
- **M2 complete and committed** on branch `deepai-code/m2-agent-mvp` (made from `origin/master` 6ec4e10): 33 one-file commits (26 M2 files, refreshed `README.md` and `CONTRIBUTING.md`, ffmpeg skip guards in the new agent/chamferd tests, CI ffmpeg install, and two `PROGRESS.md` updates), pushed to origin, PR #5 open against `master` (https://github.com/HarshuBuilds/Chamfer/pull/5). Merge with a merge commit or rebase — never squash, to keep the per-file history. `plan.md` untouched and never committed. CI note: GitHub runners have no ffmpeg, so the CI test job now installs ffmpeg (apt on Linux, choco on Windows) and the M2 render-backed tests skip when ffmpeg/ffprobe are absent. Next session: confirm PR #5 CI is green, merge it, then start M3-01.
- M2-01 `chamfer-server`: axum 0.8 HTTP + WebSocket + bearer actor tokens + session registry. Routes `/health`, `GET/POST /v1/projects`, `POST /v1/projects/open`, `POST /v1/projects/{project}/tools/{tool}`, `POST /v1/projects/{project}/mcp`, `GET /v1/projects/{project}/ws`, `GET /v1/admin/actors`, `POST /v1/admin/revoke`. Structured `ApiError` maps tool codes to HTTP status (401/403/404/409/422/503). WS sends `hello`, `presence`, `subscribed`, `pong`, and broadcasts `ops`/`job`/`presence` events; presence is shared across clients.
- M2-02..M2-05 `chamfer-agent`: 8 read tools (compact JSON with `revision`; timeline range filter; `clip_get` full model; `media_probe` registered or path), 3 analysis read tools (`transcript_get` with word query filter, `scenes_get`, `beats_get`), and 9 write tools (`op_preview` dry-run diff/estimated frames/warnings, `op_apply` with `verified` read-back, `undo`, `media_import`, `analysis_start`, `render_start`, `job_status`, `job_cancel`, `recipe_run`). Preview and apply validate overlapping ops, missing assets, stale `base_revision` (`stale_revision` with expected/provided/conflict resolution), and 300-op batches (`too_large`). All writes go through `Bundle::apply`/`undo`; receipts re-open the bundle from disk to compute `verified`.
- M2-06 permissions: modes `read_only`, `suggest` (proposals for `op_apply`/`recipe_run`, no mutation), `edit` (destructive ops need `confirmation_required` token `confirm-<hash>`; boolean `confirm: true` accepted), `autopilot`; scopes (`read`, `write`, `render`, `analysis`, `media`, `admin`, `*`); track/sequence restrictions; folder allowlists (canonicalized); per-project JSONL audit log `logs/audit.jsonl` (`ok`/`denied`/`proposal`/`killed`); admin kill switch revokes tokens (`killed`). Admin actor list never returns tokens.
- M2-07 MCP: hand-written JSON-RPC 2.0 server (`chamfer-agent::mcp`) over newline stdio and HTTP POST; methods `initialize` (protocol `2024-11-05`), `ping`, `tools/list` (23 tools with JSON input schemas), `tools/call` (compact JSON text; inline base64 PNG for frame tools), `resources/list` (3 project resources), `prompts/list` (7 recipes). Notifications return no response (`202` over HTTP). All calls share the same permission/audit/op-bus path as HTTP.
- M2-08 frame tools: `render_frame` (time or frame, width/height, `timeframe` keyed cache under `<bundle>/cache/frames/<key>.png`) and `render_contact_sheet` (count/columns/cell size or explicit times, cache under `cache/sheets/`, bounded ≤24 cells and ≤16 MP); out-of-range returns `out_of_range`, oversized returns `too_large`; second call reports `cached: true`.
- M2-09 daemon: `apps/chamferd` clap binary (`--project`, `--bind 127.0.0.1`, `--port` with `0` for ephemeral, repeatable `--actor name:mode:token[:allowlist;...]`, `--create`, `--name`, `--width/--height/--fps`, `--mcp-stdio`). Render jobs persist in bundle `jobs.sqlite` (`rusqlite` bundled); running/queued jobs become `interrupted` on reopen; done job results survive restart. Analysis index in bundle `index.sqlite` (`chamfer-index` with 3 stable fixture kinds + `analyze_kind`).
- M2-10 recipes: `rough-cut`, `silence-cut`, `caption`, `vertical-reframe` (adds `transform` scale effect to fill vertical sequence), `beat-sync`, `music-duck` (audio.gain + audio.fades), `qc-deliver` (QC then optional render job). Each plans typed ops applied through the op bus and returns verified receipts; suggest mode returns proposals; `qc-deliver` fails with `qc_failed` + QC details when QC has blocking errors.
- M2-11 demo/e2e: `apps/chamferd/tests/m2_daemon.rs` covers HTTP+MCP+restart durability, stdio transport, and a 1080x1920 captioned vertical export via MCP stdio with ffprobe checks. `scripts/demo-m2.ps1` + `docs/demos/m2-gate.md` run the full 60 s 1080x1920 captioned vertical gate demo through MCP stdio (release `chamferd.exe`).
- Decisions: ADR-013 (axum HTTP/WS + hand-written JSON-RPC MCP transports) and ADR-014 (actor tokens/permissions/audit + SQLite job/index stores) appended to `DECISIONS.md`. New workspace deps: `axum 0.8`, `tokio 1`, `rusqlite 0.44` (bundled); `cargo deny check` PASS.
- Verification (2026-12-19, Rust 1.99.1, cargo-deny 0.22.3, ffmpeg/ffprobe 9.1): `cargo fmt --all -- --check` PASS; `cargo clippy --workspace --all-targets -- -D warnings` PASS; `cargo test --workspace` PASS — 123 tests (previous 92 + chamfer-index 3, chamfer-agent 6 unit + 6 permissions + 9 tools, chamfer-server 4, chamferd 3); `cargo deny check` PASS; M2 gate demo PASS (`powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m2.ps1 -SkipBuild`: 60 s 1080x1920 h264 1800 frames, AAC 48 kHz stereo, 11 captions, 5 verified receipts, 20,715,721 bytes, SHA256 E4C7ED80...A6FC09; see `docs/demos/m2-gate.md`); progress validator PASS (36/78, 46%, M2 11/11 Done).
- Environment: `pwsh` is not installed; use `powershell -NoProfile -File scripts\progress.ps1` (Windows PowerShell 5.1). Use `-SkipBuild` on demo scripts after a release build. Generated demo media lives in gitignored `target/m2-gate-demo`.
- Traps: `ActorConfig::from_spec` splits on the first three `:` so Windows drive letters in the allowlist work (`name:mode:token:C:\path`), and multiple allowlists use `;`. `handle.path`/output paths are canonicalized (Windows `\\?\` prefix) in job records; compare with the job's own `output` value. `timeline_get` has no `sequence` block — use `project_summary` for width/height; compact timeline `effects` are kind strings. Demo render of 60 s 1080x1920 is CPU-heavy; run it in the background with a long timeout.
- Next action: merge PR #5 (merge commit or rebase, no squash), then start M3-01.

## Milestones

<!-- progress:summary:start -->
| Milestone | Name | Done/Total | Status | Target |
|---|---|---|---|---|
| M0 | Foundation | 12/12 | Done | Weeks 1-3 |
| M1 | Render core | 13/13 | Done | Weeks 4-9 |
| M2 | Agent MVP | 11/11 | Done | Weeks 10-13 |
| M3 | Desktop MVP | 0/11 | Not started | Weeks 14-21 |
| M4 | Short-form workflows | 0/11 | Not started | Weeks 22-27 |
| M5 | Alpha hardening | 0/10 | Not started | Weeks 28-33 |
| M6 | Depth | 0/10 | Not started | Ongoing |
| **Total** | | 36/78 (46%) | | |
<!-- progress:summary:end -->

## Task board

Tasks are worked in order unless a task is blocked. At most one task may be `In Progress` at a time.

### M0 — Foundation (Weeks 1–3)

**Gate:** A 3-clip timeline is scripted from the CLI, undone and redone, survives a kill during save, reopens cleanly, and exports valid OTIO.

| ID | Task | Done when | Status | Completed | Evidence |
|---|---|---|---|---|---|
| M0-01 | Create Cargo workspace, crate skeletons, and app binaries `chamfer` + `chamferd` | `cargo check --workspace` passes with the crate layout in plan §5.3 | Done | 2026-12-19 | `cargo check --workspace` PASS; `cargo fmt --all -- --check` PASS; `cargo clippy --workspace --all-targets -D warnings` PASS; `cargo test --workspace` PASS (0 tests) |
| M0-02 | Add CI quality gates (`fmt`, `clippy`, `test`, `cargo-deny`) and `deny.toml` | CI workflow is green on `master` and `cargo deny check` passes | Done | 2026-12-19 | `.github/workflows/ci.yml` + `deny.toml` (fmt, clippy, test on ubuntu+windows, cargo-deny); `cargo deny check` PASS locally (advisories/bans/licenses/sources ok); CI runs on PR/push
| M0-03 | Implement `chamfer-time` (`Tick`, `FrameRate`, `TimeRange`, timecode) | Unit tests cover 23.976, 29.97, 59.94, and 48 kHz; no `f64` seconds in the model | Done | 2026-12-19 | `cargo test -p chamfer-time` — 13 passed (23.976/29.97/59.94/48k/44.1k, drop-frame timecode, ranges); clippy/fmt/deny PASS |
| M0-04 | Implement `chamfer-model` entities with serde, JSON Schema, and invariants | Round-trip tests pass for project, sequence, track, clip, effect, keyframe, and caption | Done | 2026-12-19 | `cargo test -p chamfer-model` — 8 passed (round-trip all entities, JSON Schema, invariant rejection); clippy/fmt/deny PASS |
| M0-05 | Implement `chamfer-ops` core (`Op`, `OpBatch`, `Receipt`, validate, apply, rollback, invert) | Invalid batch rolls back atomically; inverse restores the prior state | Done | 2026-12-19 | `cargo test -p chamfer-ops` — 16 passed (atomic rollback, stale revision, invert/undo/redo, typed ops); clippy/fmt PASS |
| M0-06 | Implement overlap policies: `reject`, `override`, `push`, `split_and_insert`, `fit` | Each policy has unit tests and preserves track invariants | Done | 2026-12-19 | 5 policy unit tests + random insertion invariant sweep in `chamfer-ops` (16 total passed); undo restores exact prior state |
| M0-07 | Add property tests for random op sequences and undo/redo | 1,000 generated sequences preserve invariants and undo restores state | Done | 2026-12-19 | `cargo test -p chamfer-ops` — 2 integration property tests passed (proptest `cases: 1000` + deterministic 1,000-sequence LCG sweep; invariants + undo/redo restore) |
| M0-08 | Implement `chamfer-store` bundle (`.chamfer`), atomic save, autosave, crash journal, schema version, migrations | Forced-kill test reopens with zero lost committed batches | Done | 2026-12-19 | `cargo test -p chamfer-store` — 8 unit + 3 forced-kill integration tests passed (kill at 4 save points, zero lost batches, journal replay, autosave fallback, v0→v1 migration) |
| M0-09 | Implement `chamfer-cli` commands: `init`, `import`, `probe`, `add-clip`, `split`, `trim`, `inspect`, `undo`, `redo`, with `--json` | Every command has integration tests plus human and JSON output | Done | 2026-12-19 | `cargo test -p chamfer-cli` — 2 unit + 5 integration tests passed covering every command in human and JSON modes, CLI errors, overlap flag |
| M0-10 | Implement OTIO export with a fixture round-trip test | Exported `.otio` parses and matches clips, tracks, and ranges | Done | 2026-12-19 | `tests/fixtures/otio/three_clips.otio`; `cargo test -p chamfer-cli` — 4 OTIO tests passed (fixture equality, parsed tracks/clips/gaps/ranges, 29.97 metadata, malformed rejection) |
| M0-11 | Add end-to-end CLI scenario test (3 clips, split/trim, undo/redo, kill/reopen, OTIO) | Test runs in CI and passes consistently | Done | 2026-12-19 | `apps/chamfer/tests/m0_e2e.rs`; `cargo test -p chamfer` — 1 e2e test passed (real binary: 3 clips, split/trim, undo/redo, kill during save, reopen replay, OTIO); CI runs workspace tests |
| M0-12 | Record the M0 gate demo (30 s terminal clip) and gate evidence | Demo shows scripted 3-clip cut, undo/redo, crash replay, and OTIO export | Done | 2026-12-19 | `docs/demos/m0-gate.md` + `scripts/demo-m0.ps1`; demo exit 0 with captured transcript (3-clip cut, split/trim, undo/redo, forced kill + journal replay, OTIO verified); workspace gates: fmt/clippy/test (62 tests)/cargo-deny PASS |

### M1 — Render core (Weeks 4–9)

**Gate:** The CLI cuts a 60-second 1080p video with effects, a transition, text, and audio, and exports MP4; a preview frame equals the export frame.

| ID | Task | Done when | Status | Completed | Evidence |
|---|---|---|---|---|---|
| M1-01 | Implement `MediaBackend` trait and FFmpeg/ffprobe sidecar discovery + probe parsing | Probes MP4/MOV H.264/AAC correctly and reports clear errors for unsupported files | Done | 2026-12-19 | `chamfer-media` sidecar discovery + `probe.rs`: exact probe parsing for H.264/AAC MP4/MOV, typed errors for unsupported files; `tests/media.rs` `probe_parses_decimal_seconds_exactly` + `probes_h264_aac_mp4_and_rejects_unsupported_media` PASS |
| M1-02 | Implement frame decode to RGBA and audio decode to float PCM with rotation/VFR normalization | Tests cover rotated, VFR, and 48 kHz sources | Done | 2026-12-19 | `chamfer-media` `decode.rs`: frame decode to RGBA with rotation metadata + VFR timestamp normalization; audio decode to 48 kHz stereo float PCM; `decodes_frames_with_rotation_and_vfr_normalization` + `decodes_audio_to_48k_stereo_float_pcm` PASS |
| M1-03 | Implement proxy (540p all-intra), thumbnail, and waveform generation on import | Artifacts are content-hash keyed and generated in the background | Done | 2026-12-19 | `chamfer-media` `artifacts.rs`: content-hash keyed 540p all-intra proxy, thumbnail, and waveform generation with background service; `generates_content_hash_keyed_proxy_thumbnail_and_waveform` PASS |
| M1-04 | Implement decode service (thread pool, read-ahead, cancel/restart, LRU frame cache) | Seeking during playback cancels stale decodes; cache hits are tested | Done | 2026-12-19 | `chamfer-media` `service.rs`: decode thread pool, read-ahead prefetch, stale-seek cancel/restart, bounded LRU frame cache; `frame_cache_lru_evicts_oldest_and_counts_hits`, `decode_service_caches_hits_and_prefetches`, `decode_service_cancels_stale_seek_and_bounds_cache` PASS |
| M1-05 | Implement wgpu compositor core (RGBA16F targets, linear compositing, sRGB output, transform/crop/opacity) | Golden tests cover transform, crop, and alpha compositing | Done | 2026-12-19 | `chamfer-compositor`: wgpu 31 backend (RGBA16F linear targets, sRGB output, transform/crop/opacity/alpha) + deterministic CPU reference; golden tests `transform_crop_opacity_and_alpha_compositing`, `golden_frames_match`, `gpu_backend_matches_cpu_reference` PASS |
| M1-06 | Implement v1 video effects (brightness/contrast/saturation, blur, sharpen, vignette, grain, 3D LUT) | Each effect has a golden-frame test and a param schema | Done | 2026-12-19 | `chamfer-compositor` `effects.rs`: brightness/contrast/saturation, blur, sharpen, vignette, grain, 3D LUT with param schemas and known-kind validation; `effects_analytic_behaviour`, `effect_catalog_schemas_and_parsing`, and golden frames PASS |
| M1-07 | Implement text and caption rendering (cosmic-text shaping, cached textures, presets, word highlight) | Titles, outline/shadow presets, and word-level highlight match golden frames | Done | 2026-12-19 | `chamfer-compositor` `text.rs`: cosmic-text shaping with bundled Roboto, cached textures, title/outline/shadow/karaoke presets, word-level highlight; `text_presets_highlight_and_cache` + golden frames PASS |
| M1-08 | Implement transitions (crossfade, dip to black/white, wipe, slide, zoom) with clip handles | Each transition renders correctly at start, midpoint, and end | Done | 2026-12-19 | `chamfer-compositor` `transitions.rs`: crossfade, dip to black/white, wipe, slide, zoom with clip handles; `transitions_endpoints_and_midpoints` at start/mid/end + golden frames PASS |
| M1-09 | Implement `chamfer-audio` offline mix (48 kHz, gain, pan, fades, track mix, limiter, ducking-ready buses) | Mixdown WAV matches reference levels and has tests | Done | 2026-12-19 | `chamfer-audio`: 48 kHz stereo offline mix with `audio.gain`/`pan`/`fades`, track mute/solo/gain/pan, per-track buses, -1 dBFS limiter, float WAV; 6 tests incl. FFmpeg tone/loudness oracle PASS |
| M1-10 | Implement the single evaluator (`eval` → `RenderPlan`) shared by preview, thumbnails, contact sheets, QC, and export | Only one frame-evaluation code path exists and every caller uses it | Done | 2026-12-19 | `chamfer-render` `eval.rs`: single evaluator `eval -> RenderPlan` used by preview, contact sheets, and export; keyframes linear/hold/ease/bezier, transitions, karaoke, LUT loading; 4 eval tests PASS |
| M1-11 | Implement MP4 export (frame loop, raw frames + WAV to FFmpeg H.264/AAC, progress, cancel, chunking) | A 60 s 1080p project exports to a valid MP4 with progress events | Done | 2026-12-19 | `chamfer-render` `export.rs`: offline WAV + frame loop to FFmpeg H.264/AAC with progress events, cancel cleanup, GOP chunking via concat; `preview_export_audio_oracle_and_chunking` + CLI M1 export/chunk/range tests PASS |
| M1-12 | Add golden-frame, audio-oracle, and preview-equals-export tests | The suite runs in CI or a local GPU runner and matches within tolerance | Done | 2026-12-19 | 19 golden PNGs in `tests/golden/compositor/`, audio oracle on exported AAC, preview-equals-export pixel tolerance, GPU-vs-CPU tolerance; compositor 7 + audio 6 + render 6 tests PASS |
| M1-13 | Record the M1 gate demo (CLI cuts and exports a 60 s video) | Demo shows effects, transition, caption, audio mix, and verified output | Done | 2026-12-19 | `scripts/demo-m1.ps1` + `docs/demos/m1-gate.md`: generated 60 s 1080p source, built 4-clip timeline with effects/keyframes/transitions/captions/audio solo, rendered preview + sheet, exported 60 s 1080p MP4 (h264 1920x1080 1800 frames, AAC 48 kHz stereo mean -32.2 dB max -29 dB, 36,797,260 bytes, SHA256 808D1E6F...0F383, 14 progress events), demo exit 0 PASS |

### M2 — Agent MVP (Weeks 10–13)

**Gate:** An external agent connects over MCP, imports media, builds a captioned 60-second vertical video headless, and returns verified receipts.

| ID | Task | Done when | Status | Completed | Evidence |
|---|---|---|---|---|---|
| M2-01 | Implement `chamfer-server` axum HTTP + WebSocket skeleton with actor tokens and project sessions | Authenticated requests open a project and unauthorized requests are rejected | Done | 2026-12-19 | `chamfer-server` router (`/health`, `/v1/projects`, `/v1/projects/open`, `/tools/{tool}`, `/mcp`, `/ws`, `/v1/admin/*`), bearer `ActorRegistry`, `SessionRegistry`; `cargo test -p chamfer-server --test server` 4 passed (`http_auth_project_open_and_tool_routes`, `mcp_http_transport_speaks_json_rpc_and_uses_tool_permissions`, `websocket_streams_events_and_presence_over_loopback`, `admin_kill_switch_revokes_actors_and_audits_lists_them`); ADR-013 |
| M2-02 | Implement read tools: `capabilities`, `project_summary`, `timeline_get`, `clip_get`, `media_list`, `media_probe`, `history_list`, `presence_get` | Each returns compact JSON by default with the revision included | Done | 2026-12-19 | `crates/chamfer-agent/src/tools.rs` 8 read tools returning compact JSON with `revision` (timeline range filter, compact clip effects, history actor attribution, shared presence); `cargo test -p chamfer-agent --test tools read_tools_return_compact_data_with_revision` PASS |
| M2-03 | Implement analysis read tools: `transcript_get`, `scenes_get`, `beats_get` | Schemas are stable and tested with fixtures | Done | 2026-12-19 | `chamfer-index` SQLite index + `transcript_get`/`scenes_get`/`beats_get` with word query filter, `analysis_missing` error, and stable schemas; `cargo test -p chamfer-index` 3 passed + `cargo test -p chamfer-agent --test tools analysis_tools_round_trip_fixtures` PASS |
| M2-04 | Implement write tools: `op_preview`, `op_apply`, `undo`, `media_import`, `analysis_start`, `render_start`, `job_status`, `job_cancel`, `recipe_run` | Every write goes through the op bus and returns a receipt | Done | 2026-12-19 | 9 write tools in `crates/chamfer-agent/src/tools.rs`; all mutations use `Bundle::apply`/`undo` and return receipts; `cargo test -p chamfer-agent --test tools` 9 passed (`op_apply_undo_receipts_and_readback_verification`, `media_import_goes_through_op_bus`, `render_jobs_run_to_completion_and_can_be_cancelled`, `every_recipe_runs_through_the_op_bus`, ...) |
| M2-05 | Implement dry-run diff preview, read-back verification (`verified`), and structured errors | Stale `base_revision` returns conflict details; `verified` reflects real read-back | Done | 2026-12-19 | `op_preview` dry-run diff/warnings/estimated frames/dirty ranges; receipts re-open bundle from disk for `verified`; `stale_revision` includes expected/provided revisions + conflict resolution, `confirmation_required`, `validation_failed`, `too_large`; `op_preview_diff_and_structured_validation_errors` + `edit_mode_requires_confirmation_for_destructive_ops_and_reports_stale_conflicts` PASS |
| M2-06 | Implement permission modes (`read_only`, `suggest`, `edit`, `autopilot`), scopes, folder allowlist, audit log, kill switch | Tests prove each mode enforces its limits | Done | 2026-12-19 | `chamfer-agent` permissions: 4 modes, scopes, track/sequence restrictions, canonical folder allowlist, JSONL audit log, deterministic confirm tokens, revoked tokens → `killed`; `cargo test -p chamfer-agent --test permissions` 6 passed; server kill-switch test PASS; ADR-014 |
| M2-07 | Implement MCP server (stdio + streamable HTTP) exposing the v1 tool set with compact schemas | An MCP client lists tools and completes a scripted edit session | Done | 2026-12-19 | `chamfer-agent::mcp` JSON-RPC 2.0: initialize/ping/tools/list (23 tools with schemas)/tools/call/resources/list/prompts/list (7 recipes) over newline stdio and HTTP POST; `mcp_http_transport_speaks_json_rpc_and_uses_tool_permissions` + `cargo test -p chamferd --test m2_daemon` 3 passed (`mcp_stdio_transport_serves_tools_and_exits_cleanly`, `external_agent_produces_captioned_vertical_video_with_verified_receipts`, ...) |
| M2-08 | Implement frame inspection tools `render_frame` and `render_contact_sheet`, bounded and cached | Tools return PNG artifacts and reject out-of-range or oversized requests | Done | 2026-12-19 | `render_frame`/`render_contact_sheet` return cached PNGs under bundle `cache/frames` and `cache/sheets`, reject out-of-range (`out_of_range`) and oversized (`too_large`, ≤24 cells, ≤16 MP), report cache hits; `frame_and_contact_sheet_tools_are_bounded_and_cached` PASS |
| M2-09 | Wire `chamferd` headless daemon (engine + server + durable render jobs in SQLite) | Daemon starts, serves MCP, and survives restart with job state intact | Done | 2026-12-19 | `apps/chamferd` clap daemon (`--project`, `--port`, `--actor`, `--create`, `--mcp-stdio`); SQLite `jobs.sqlite` persists jobs and marks queued/running jobs `interrupted` on reopen; `cargo test -p chamferd --test m2_daemon daemon_serves_http_mcp_and_keeps_jobs_across_restart` PASS; `cargo test -p chamfer-agent --lib` jobs durability test PASS |
| M2-10 | Implement built-in skill recipes: rough-cut, silence-cut, caption, vertical-reframe, beat-sync, music-duck, qc-deliver | Each recipe runs through tools and has a smoke test | Done | 2026-12-19 | 7 recipes in `chamfer-agent::recipes` with typed-op batches, verified receipts, suggest-mode proposals, QC gate for `qc-deliver`; `every_recipe_runs_through_the_op_bus` + `suggest_mode_recipe_run_returns_proposal_only` PASS; `capabilities` and MCP lists expose 7 recipes |
| M2-11 | Run the external-agent end-to-end test and record the M2 gate demo | Agent produces a captioned 60 s vertical video headless with verified receipts | Done | 2026-12-19 | `cargo test -p chamferd --test m2_daemon external_agent_produces_captioned_vertical_video_with_verified_receipts` PASS (MCP stdio, 1080x1920, captions, transform, ffprobe-verified h264); `scripts/demo-m2.ps1` + `docs/demos/m2-gate.md` full 60 s 1080x1920 captioned vertical export via MCP stdio PASS (h264 1080x1920 1800 frames, AAC 48 kHz stereo, 11 captions, 5 verified receipts, 20,715,721 bytes, SHA256 E4C7ED80...A6FC09) |

### M3 — Desktop MVP (Weeks 14–21)

**Gate:** A human and an agent edit the same timeline live in the desktop app; the human sees agent changes, undoes an agent batch, and exports the result.

| ID | Task | Done when | Status | Completed | Evidence |
|---|---|---|---|---|---|
| M3-01 | Build `chamfer-ui` shell with egui + egui-wgpu, embedding engine and server in one process | App launches, opens a project, and shows the 4-panel layout | Todo | - | - |
| M3-02 | Add custom theme, bundled fonts and icons, spacing, and top bar | UI no longer uses default egui styling and renders correctly at 100% and 150% DPI | Todo | - | - |
| M3-03 | Implement preview panel (wgpu texture, audio-clock playback, transport, J/K/L, safe areas, compare) | 1080p30 proxy playback is smooth and scrub latency is under 100 ms | Todo | - | - |
| M3-04 | Implement timeline widget (ruler, tracks, clips, waveforms, thumbnails, zoom/pan/fit) | A 100-clip project opens and navigates in under 2 s | Todo | - | - |
| M3-05 | Implement timeline editing interactions (select, move, trim, split, ripple delete, snap, linked A/V, shortcuts) | Every interaction emits ops and is undoable | Todo | - | - |
| M3-06 | Implement inspector (effects, params, keyframes, audio) and caption editor | Edits round-trip through ops and display live | Todo | - | - |
| M3-07 | Implement live collaboration UI (WebSocket events, agent pulses, activity feed, follow mode, approvals, per-agent undo) | A second client's edits appear live with activity entries and undo controls | Todo | - | - |
| M3-08 | Implement media bin, import dialog, missing-media relink, and render queue UI | Import → edit → export works without the CLI | Todo | - | - |
| M3-09 | Implement project lifecycle UI (new/open/save/autosave/recovery, recent projects) | Force-kill reopens with zero lost edits through the UI | Todo | - | - |
| M3-10 | Add UI/engine state isolation tests and conflict handling | The UI holds no authoritative document state; stale ops surface a visible conflict | Todo | - | - |
| M3-11 | Record the M3 gate demo (human + agent live co-editing session) | Demo shows live edits, activity feed, agent-batch undo, and export | Todo | - | - |

### M4 — Short-form workflows (Weeks 22–27)

**Gate:** From a folder of rushes, a brief, and a music track, a user gets a captioned 60-second vertical cut plus three variants in one session.

| ID | Task | Done when | Status | Completed | Evidence |
|---|---|---|---|---|---|
| M4-01 | Implement `chamfer-index` (SQLite schema, FTS5, analysis queue, content-hash keyed jobs) | Index survives reopen; jobs are resumable and cancellable | Todo | - | - |
| M4-02 | Integrate whisper-rs transcription with word timestamps and transcript storage | A 10-minute clip transcribes with word-level timings and results persist | Todo | - | - |
| M4-03 | Implement silence/VAD detection and silence/filler removal recipes | Silence-cut produces an undoable batch and handles edge gaps | Todo | - | - |
| M4-04 | Implement scene cut detection with thumbnail capture | Scene boundaries are stored and visible in the timeline and API | Todo | - | - |
| M4-05 | Implement beat/downbeat detection and beat-synced cutting | BPM and beat grid are returned and used by the beat-sync recipe | Todo | - | - |
| M4-06 | Build the captions workflow (presets, word highlight styling, SRT/VTT import/export, reading-speed warnings) | Captions render identically in preview and export and round-trip SRT/VTT | Todo | - | - |
| M4-07 | Implement music ducking and EBU R128 loudness normalization workflow | Dialogue stays intelligible over music and output passes loudness QC | Todo | - | - |
| M4-08 | Implement vertical reframe workflow (guided 9:16 crop + manual keyframes; subject hint if available) | Safe areas are respected and crop keyframes export correctly | Todo | - | - |
| M4-09 | Implement variants/templates (one timeline → 16:9, 9:16, 1:1, 4:5 exports with platform presets) | One action queues four outputs with the correct settings | Todo | - | - |
| M4-10 | Harden built-in skills and docs; add the north-star end-to-end test | Automated test covers rushes + brief + music → vertical cut + 3 variants | Todo | - | - |
| M4-11 | Record the M4 gate demo and publish short-form workflow docs | Demo completes end-to-end in one session and is reproducible | Todo | - | - |

### M5 — Alpha hardening (Weeks 28–33)

**Gate:** Ten external testers complete real videos with Chamfer; no open blocker or data-loss bug remains.

| ID | Task | Done when | Status | Completed | Evidence |
|---|---|---|---|---|---|
| M5-01 | Implement the QC engine and `qc_report.json` (black/frozen frames, silence, clipping, LUFS, true peak, caption CPS/line length/safe area, missing media, stream/duration, A/V drift) | QC runs on export and findings match golden fixtures | Todo | - | - |
| M5-02 | Harden crash recovery and autosave under forced kills during save and export | Stress test shows zero lost committed edits and clean reopen | Todo | - | - |
| M5-03 | Performance pass: scrub < 100 ms, smooth 1080p30 two-track playback, export ≥ 1× realtime with hardware encoder, open 100 clips < 2 s, memory < 2 GB | Benchmarks are recorded and green | Todo | - | - |
| M5-04 | Harden missing/offline media handling and relink UX | Moving files offline and back relinks without project corruption | Todo | - | - |
| M5-05 | Build Windows packaging: portable ZIP + MSI, FFmpeg setup check/downloader, version info | A clean Windows machine installs and exports | Todo | - | - |
| M5-06 | Run Windows QA matrix (GPU drivers, CPU fallback, VFR, rotation, portrait, odd frame rates) and fix critical bugs | Matrix results are recorded with no open critical issues | Todo | - | - |
| M5-07 | Write onboarding docs (install, first project, MCP setup for agents, CLI reference, skills, troubleshooting) | A new user follows the docs to a first export without help | Todo | - | - |
| M5-08 | Cut the alpha release: tag, release notes, known limitations, feedback channel | Release artifacts and notes are published on GitHub | Todo | - | - |
| M5-09 | Run the external tester program (10 testers) and triage all reports | 10 testers finish real videos and blockers are fixed | Todo | - | - |
| M5-10 | Complete the alpha gate review and update the roadmap for M6 | Gate checklist is signed off in a session log entry | Todo | - | - |

### M6 — Depth (Ongoing)

**Gate:** Each shipped depth item is complete with tests and docs; prioritize from user feedback after alpha.

| ID | Task | Done when | Status | Completed | Evidence |
|---|---|---|---|---|---|
| M6-01 | Branches/versions: fork history, diff, merge or cherry-pick batches | An agent can branch and render while a human merges or discards | Todo | - | - |
| M6-02 | Multi-agent locks/leases and per-agent/session undo refinements | Concurrent agents cannot silently overwrite each other; locks release on disconnect | Todo | - | - |
| M6-03 | Keyframe curve editor (bezier handles, curves) and additional effects/transitions | Curves edit in UI and API and evaluate identically in export | Todo | - | - |
| M6-04 | Color grading depth (scopes, wheels, curves, LUT management) | Grading tools work in preview and export with tests | Todo | - | - |
| M6-05 | Audio DSP depth (EQ, compressor, noise reduction, richer ducking) | New processors are in the offline mix and covered by tests | Todo | - | - |
| M6-06 | macOS and Linux builds with platform parity | CI builds all three platforms and a core edit/export smoke test passes on each | Todo | - | - |
| M6-07 | Interchange depth: FCPXML, EDL, XML beyond OTIO | Exports import into external tools and round-trip within tolerance | Todo | - | - |
| M6-08 | Plugin/effect SDK and template/skill sharing groundwork | An external sample plugin loads and registers an effect | Todo | - | - |
| M6-09 | Embeddings/visual search and subject tracking for reframe | Search returns relevant shots and tracking improves auto-reframe | Todo | - | - |
| M6-10 | Evaluate an alternate frontend (Tauri/React or web) without switching the engine | Decision is recorded as an ADR with prototype notes | Todo | - | - |

## Parking lot

Ideas that are not yet committed to a milestone. Nothing here is scheduled; do not build from this list without promoting the item to the task board and getting user approval.

- Formal trademark search for the Chamfer name before public launch (see `DECISIONS.md` ADR-009).

## Session log

Append one row per work session. Do not edit or delete older rows.

| Date | Actor | Summary | Commits | Next |
|---|---|---|---|---|
| 2026-12-19 | Setup agent | Initialized repo workflow: agent.md, PROGRESS.md, ROADMAP.md, DECISIONS.md, licenses, progress validator, CI | - | M0-01 |
| 2026-12-19 | Setup agent | Removed CLAUDE.md; renamed AGENTS.md to agent.md and updated references | - | M0-01 |
| 2026-12-19 | Setup agent | Renamed agent.md back to AGENTS.md (standard name) and updated references | - | M0-01 |
| 2026-12-19 | Iceman Free | M0-01: scaffolded Cargo workspace (13 crates + 2 apps) on `deepai-code/start-m0-01-workspace`; checks/fmt/clippy/test pass | eee6799 | M0-02 |
| 2026-12-19 | Lead agent | M0-02: added CI quality gates workflow (fmt/clippy/test/deny) and deny.toml; `cargo deny check` passes | bc73758 | M0-03 |
| 2026-12-19 | Lead agent | M0-03: implemented `chamfer-time` exact integer ticks, rational frame rates, timecode and sample rates; 13 tests pass | 9e574f0 | M0-04 |
| 2026-12-19 | Lead agent | M0-04: implemented `chamfer-model` entities, JSON Schema generation, and invariant validation; 8 tests pass | 7d39744 | M0-05 |
| 2026-12-19 | Lead agent | M0-05+M0-06: implemented typed ops, atomic batches, receipt, invert/undo/redo, and all five overlap policies; 16 ops tests pass | 457afa4 | M0-07 |
| 2026-12-19 | Lead agent | M0-07: added proptest + deterministic 1,000-sequence invariant and undo/redo property tests | 36f2d9d | M0-08 |
| 2026-12-19 | Lead agent | M0-08: implemented crash-safe `.chamfer` bundle store with journal replay, autosave, migrations, and forced-kill tests | 03e6dd1 | M0-09 |
| 2026-12-19 | Lead agent | M0-09: implemented complete CLI (`init/import/probe/add-clip/split/trim/inspect/undo/redo/export-otio`) with human + JSON output and integration tests | 9e802d1 | M0-10 |
| 2026-12-19 | Lead agent | M0-10: added OTIO exporter, validator/parser, and committed fixture round-trip test | 6e974a7 | M0-11 |
| 2026-12-19 | Lead agent | M0-11: added end-to-end CLI binary scenario test covering 3 clips, split/trim, undo/redo, kill/reopen, OTIO | c6410e9 | M0-12 |
| 2026-12-19 | Lead agent | M0-12 + M0 gate passed: demo script/transcript (3-clip cut, undo/redo, crash replay, OTIO export), README/CONTRIBUTING updated; fmt, clippy, 62 workspace tests, cargo-deny, progress validator all PASS | pending | M1-01 |
| 2026-12-19 | Lead agent | M1-01..M1-13 + M1 gate passed: media pipeline, compositor (wgpu+CPU), text/transitions, offline audio mix, single evaluator, MP4 export/preview/contact sheet, CLI commands, golden/audio-oracle tests, demo script and transcript; fmt, clippy, 92 workspace tests, cargo-deny, progress validator all PASS | d5de111..b38994b | M2-01 |
| 2026-12-19 | Lead agent | Committed M1 work as 70 one-file commits (`d5de111..b38994b`), added golden PNG tracking exception and Roboto license file, pushed `deepai-code/m1-render-core`, opened PR #3 to `master`; check_commits 70/70 PASS, gates rerun PASS | d5de111..b38994b, PR #3 | M2-01 |
| 2026-12-19 | Lead agent | Updated README.md status/layout/build examples and CONTRIBUTING.md M1 demo reference for PR #3; progress validator PASS | 7e72393, f644ef7 | M2-01 |
| 2026-12-19 | Freebuff | M2-01..M2-11 + M2 gate passed on branch `deepai-code/m2-agent-mvp` (uncommitted per user request): chamfer-server HTTP/WS/MCP + tokens; chamfer-agent 23 tools, permissions/audit/kill switch, 7 recipes, frame/sheet cache, SQLite jobs/index; chamferd daemon + MCP stdio; ADR-013/014; 60 s vertical gate demo (`docs/demos/m2-gate.md`). Gates: fmt, clippy, 123 workspace tests, cargo deny, progress validator PASS | - | M3-01 |
| 2026-12-19 | M2 agent | Committed the M2 work as one-file commits on `deepai-code/m2-agent-mvp`: 26 M2 files (server, agent tools, permissions, MCP, durable jobs, recipes, chamferd, gate demo), refreshed README/CONTRIBUTING for M2, checked in this PROGRESS.md update; pushed and opened PR #5 to `master`. Gates rerun PASS (fmt, clippy, 123 tests, cargo deny, progress validator) | 6ec4e10..ff5740e, PR #5 | M3-01 |
| 2026-12-19 | M2 agent | Fixed PR #5 CI red: new M2 tests panicked when ffmpeg was missing; added skip guards to `chamfer-agent/tests/tools.rs` and `chamferd/tests/m2_daemon.rs` (verified with ffmpeg removed from PATH: 9+3 pass) and installed ffmpeg in the CI test job (apt on Linux, choco on Windows); fmt, clippy, full workspace tests (exit 0), progress validator PASS | ba21f77, e5ffa4c, f21b961, PR #5 | M3-01 |
