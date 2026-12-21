# Chamfer

**A local-first, multiplayer video editing engine where humans and AI agents share one timeline, one set of typed operations, and one undo history.**

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust](https://img.shields.io/badge/Rust-stable-orange.svg)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/platform-Windows--first-lightgrey.svg)](#status)

---

## One-liner

**An agent should be able to work like an editor, not like a chatbot that produces a finished file.**

## 30-second demo

From a folder of rushes (at least one video with audio; optionally a separate music file and `brief.txt`) to a captioned, loudness-normalized vertical short with three aspect-ratio variants, SRT/VTT captions, QC, and an integrity manifest:

```powershell
# After `cargo build -p chamfer` the binary is target\debug\chamfer.exe (or install the release build).
chamfer quick .\rushes                     # -> .\rushes\quick-output\quick-short.chamfer + renders + reports
chamfer verify .\rushes\quick-output\quick-short.chamfer `
  --export .\rushes\quick-output\quick-short-vertical.mp4
```

`quick` scans the rushes, imports and analyzes them, cuts a short, reframes to 9:16, adds captions and ducked music, normalizes loudness, exports the vertical cut plus `16:9`, `1:1`, and `4:5` variants, runs QC, and writes `quick_report.json` and `export_manifest.json`. Add `--plan` to print the deterministic plan without rendering, or `--scale 0.2` for a fast low-resolution test. `verify` checks the MP4's size and SHA-256, the timeline and asset hashes, and the recorded QC without re-rendering (exits 1 on a tampered output or a changed timeline). You can also open `quick-short.chamfer` in the desktop app (`chamfer --project .\rushes\quick-output\quick-short.chamfer`).

## Status

**Pre-release alpha (v0.1.0-alpha). M0—M4 and M6 depth (M6-01..M6-10) are complete; the product-parity wave M6-13..M6-20 is complete on `deepai-code/m6-product-parity`.** M0–M4 cover the engine, wgpu compositor, agent/MCP surface, desktop app, and short-form workflows (local analysis, filler/silence cutting, captions, 9:16 reframe, beat sync, ducking, loudness normalization, multi-aspect variants). M5 is complete except the external 10-tester program (M5-09), which is blocked on real testers: Windows alpha packaging (portable ZIP + per-user MSI, FFmpeg setup check/downloader, version info), the Windows QA matrix, offline media relink, crash-safe exports/bundles, and QC gates. M6 depth (merged) adds branches/versions, multi-agent locks/leases, keyframe curve editing, color grading depth (scopes, wheels, curves, managed LUTs), audio DSP (EQ, compressor, noise reduction, richer ducking), macOS/Linux CI parity, EDL/FCPXML/FCP7 interchange, a plugin/skill SDK, visual search + subject tracking, and the alternate-frontend decision (ADR-020 keeps egui).

On `deepai-code/m6-product-parity` the product-parity wave adds CLI parity for every agent tool and recipe (`chamfer tool`, `recipe`, `analysis`, `captions`, `jobs`, `variants`, `loudness`, `relink`), one-command `chamfer quick` plus a desktop **Quick** button, onboarding (`chamfer setup mcp` for Claude/Cursor/VS Code, `chamfer setup whisper`, `chamfer doctor`), export manifests with `chamfer verify`, a content-keyed export segment cache that reuses unchanged chunks on chunked exports, sequential non-atomic batch calls (MCP `tools/batch`, HTTP `POST /v1/projects/{project}/tools/batch`, CLI `tool batch --file`) with per-call results and stop-on-error, and the desktop command palette (`Ctrl+K` or **Palette**) covering UI actions and every agent tool with disabled reasons, persistent rebindable shortcuts (`shortcuts.json`), and **Copy CLI** / **Copy MCP** for each run action. External-NLE validation (M6-11) and the tester program (M5-09) remain blocked; the alternate-frontend prototype (M6-12) is deferred. The M4 gate demo (rushes + brief + music → captioned 60-second vertical cut + three variants) is in [docs/demos/m4-gate.md](docs/demos/m4-gate.md); the Windows QA record is in [docs/qa/windows-alpha.md](docs/qa/windows-alpha.md).

- **Alpha release notes (v0.1.0-alpha):** [docs/release-notes/v0.1.0-alpha.md](docs/release-notes/v0.1.0-alpha.md) · **Feedback:** [GitHub Issues](https://github.com/HarshuBuilds/Chamfer/issues/new/choose)
- **Start here (install → first export):** [docs/getting-started.md](docs/getting-started.md)
- **Windows install, FFmpeg setup, packaging:** [docs/windows-install.md](docs/windows-install.md)
- **MCP setup for agents:** [docs/mcp-setup.md](docs/mcp-setup.md)
- **CLI reference:** [docs/cli-reference.md](docs/cli-reference.md)
- **Desktop command palette, shortcuts, Copy as CLI/MCP:** [docs/command-palette.md](docs/command-palette.md)
- **Built-in skills (recipes):** [docs/skills/README.md](docs/skills/README.md)
- **Short-form workflow guide:** [docs/shortform-workflows.md](docs/shortform-workflows.md)
- **Troubleshooting:** [docs/troubleshooting.md](docs/troubleshooting.md)
- **QC engine:** [docs/qc.md](docs/qc.md) · **Offline media / relink:** [docs/relink.md](docs/relink.md) · **Crash recovery:** [docs/recovery.md](docs/recovery.md)
- **Depth (M6):** [branches](docs/branches.md) · [locks](docs/locks.md) · [keyframe curves](docs/keyframe-curves.md) · [color grading](docs/color-grading.md) · [audio DSP](docs/audio-dsp.md) · [interchange](docs/interchange.md) · [plugin SDK](docs/plugin-sdk.md) · [visual search](docs/visual-search.md) · [platforms](docs/platforms.md) · [alternate frontend](docs/alternate-frontend.md)
- **M0 gate demo:** [docs/demos/m0-gate.md](docs/demos/m0-gate.md) · **M1:** [m1-gate.md](docs/demos/m1-gate.md) · **M2:** [m2-gate.md](docs/demos/m2-gate.md) · **M3:** [m3-gate.md](docs/demos/m3-gate.md) · **M4:** [m4-gate.md](docs/demos/m4-gate.md)
- **Live status and next task:** [PROGRESS.md](PROGRESS.md)
- **Milestones and exit gates:** [ROADMAP.md](ROADMAP.md)
- **Locked architecture decisions:** [DECISIONS.md](DECISIONS.md)

## Why Chamfer

Today an agent that wants to edit video has three bad options:

1. **Drive a closed NLE through a scripting bridge.** Powerful, but proprietary, brittle, and not designed for agents.
2. **Generate a video from a prompt or JSON spec.** Fast, but not editing: no timeline, no review, no human collaboration, no fine control.
3. **Use a thin web editor with MCP tools.** A great demo, but shallow editing depth and single-writer assumptions.

Chamfer is built from the protocol up for **multiple editors — human and machine**:

- A real, non-destructive, multi-track timeline.
- Every edit is a typed, atomic, reversible operation.
- Humans and agents use the same operations and the same undo history.
- Agents can inspect the timeline compactly, dry-run a change, apply it, verify it, and render a frame to see the result.
- A human can watch an agent edit live, take over, undo the agent's batch, or approve a proposed plan.

## For humans

- **Desktop app:** run `chamfer` (or `chamfer --project <bundle>`) for the egui timeline, live preview, media bin, inspector, activity feed, render queue, and an always-visible **Quick** button. Open a project, edit, preview, export, and check QC; watch agents work live, approve or reject suggestions, or undo an agent's last batch without losing your own edits.
- **CLI:** the same engine headless — `chamfer init` / `import` / `add-clip` / `export`, one-command `chamfer quick <rushes>`, `chamfer verify` for export integrity, `chamfer qc`, `chamfer render-frame`, `chamfer contact-sheet`, and EDL/FCPXML/FCP7/OTIO interchange.
- **Start here:** [docs/getting-started.md](docs/getting-started.md) (install → first export) · [docs/cli-reference.md](docs/cli-reference.md) · [docs/shortform-workflows.md](docs/shortform-workflows.md) · [docs/windows-install.md](docs/windows-install.md) · [docs/troubleshooting.md](docs/troubleshooting.md)

## For agents

- **MCP server:** `chamferd --project <bundle> --mcp-stdio` speaks MCP over stdio (or HTTP on `127.0.0.1`), exposing 55 tools, 11 recipe prompts, and project resources through the same permission, audit, and op-bus path as every other client (ADR-013/014).
- **Wire it up in one command:** `chamfer setup mcp --client claude|cursor|vscode` prints or merges a ready client config (`--print` writes nothing), and `chamfer doctor` checks FFmpeg, whisper, and daemon setup. Details: [docs/mcp-setup.md](docs/mcp-setup.md).
- **Safe editing loop:** read compact state (`timeline_get`, `project_summary`), dry-run (`op_preview`), apply atomically (`op_apply`, receipts with read-back verification), then render or check (`render_frame`, `render_start`, `chamfer verify`). Modes `read_only`/`suggest`/`edit`/`autopilot`, scopes, allowlists, and per-project audit logs bound what an agent can change; built-in recipes live in [docs/skills/README.md](docs/skills/README.md).
- **CLI parity:** `chamfer tool list|schema|call`, `chamfer recipe list|run`, and typed wrappers (`analysis`, `captions`, `jobs`, `variants`, `loudness`, `relink`) expose the same surface to scripts and CI.

## Quick stats (v1 targets)

| Metric | Target |
|---|---|
| Time to first exported cut (new user) | < 20 min |
| Agent north-star task success | > 80% without human repair |
| 1080p30 playback, 2 video tracks | Smooth on a mid-range GPU |
| Export speed | ≥ 1× realtime with a hardware encoder |
| Project open, 100 clips | < 2 s |
| Crash-recovery data loss | 0 committed edits |

## v1 scope

### Editing

- 2 video tracks, 2 audio tracks, 1 caption/text track
- Insert, overwrite, split, trim, ripple delete, move, slip, speed (0.25–4×), freeze frame
- Linked A/V, overlap policies, keyframes with linear, ease, bezier, and hold interpolation

### Collaboration

- Branches: fork a project snapshot, diff, merge or cherry-pick batches, discard
- Multi-agent leases on project, timeline, track, and clip with TTL expiry and release on WebSocket disconnect
- Per-agent undo that applies that actor's inverse batch without disturbing other actors' edits

### Video

- Transform: position, scale, rotation, anchor, crop, opacity
- Brightness, contrast, saturation, hue/saturation, color wheels, RGB curves, tint, blur, sharpen, vignette, grain, 3D LUT (path or managed LUT name), fades
- Transitions: crossfade, dip to black/white, wipe, slide, zoom, push
- Color scopes: histogram, luma waveform, vectorscope

### Text and captions

- Titles, lower thirds, caption presets
- Word-level highlight, SRT/VTT import and export
- Styled presets: clean, bold, outline, shadow, karaoke

### Audio

- Per-clip gain, pan, fades, speed; track mixer
- Parametric EQ, compressor, noise reduction/gate
- Music ducking with lookahead and high-pass, EBU R128 loudness normalization, true peak
- Waveforms and min/max peaks per ~10 ms bucket

### Analysis

- Whisper transcription with word timestamps
- Scene cut detection
- Beat detection (BPM, beat times)
- Silence / VAD ranges
- Deterministic 64-dim visual embeddings for shot search and saliency-based subject tracking for reframe

### Agent surface

- MCP, HTTP, WebSocket, and CLI on the same command bus
- `op_preview` (dry-run with projected diff) and `op_apply` (atomic batch, returns a receipt)
- Read-back verification, permissions, scopes, audit log, per-agent undo
- Branches, locks, keyframe curves, scopes, LUTs, plugins/skills, visual search, and subject tracking tools (55 tools total, including `project_inspect`)
- Built-in skill recipes: rough-cut, silence-cut, caption, vertical-reframe, beat-sync, music-duck, qc-deliver, filler-cut, shortform; skill packages can be exported and listed

### Export

- MP4 (H.264/AAC) output
- 1080p landscape and 1080×1920 vertical
- 720p proxy for fast scrubbing
- Deterministic rendering: same document + same time = same frame
- Chunked export with progress, cancel, and atomic publish (failed exports never replace an existing output)
- `export_manifest.json` integrity manifest beside every export (timeline/asset hashes, settings, output SHA-256, QC) checked by `chamfer verify`
- Interchange: OpenTimelineIO JSON, CMX3600 EDL, FCPXML 1.9, and FCP7 XML (export + parse)

### Project bundle

- Local `.chamfer` bundle with autosave and crash recovery
- OTIO, EDL, FCPXML, and FCP7 XML export for interchange
- SQLite index for transcripts, scenes, beats, FTS, visual embeddings
- Branches, managed `.cube` LUTs, plugin manifests, and skill packages stored in the bundle
- Proxies, thumbnails, and waveforms keyed by content hash

**Deferred beyond v1:** 4K, HDR, 10-bit, ProRes, RAW, built-in codecs, multicam, compound clips, masks, native/dynamic-library plugins and a plugin marketplace, cloud sync, teams, accounts, render farm, mobile/web UI (ADR-020 keeps egui), and OS-level packaging beyond the three-platform CI matrix.

## Architecture principles

1. **Engine-first** — every feature works without a window
2. **One document, one command bus** — UI, CLI, HTTP, and MCP submit the same typed ops
3. **One evaluator** — preview, thumbnails, QC, and export call the same frame function
4. **Exact time** — integer ticks, rational frame rates, no `f64` seconds in the model
5. **Deterministic by default** — no wall-clock in rendering; fixed frame stepping
6. **Local-first** — no account required; media stays on disk
7. **Agent-native** — compact reads, dry-run, receipts, permissions, attribution
8. **UI is a client** — egui now; another frontend can replace it later

## Repository layout

The current workspace layout:

```
chamfer/
  crates/
    chamfer-time/          # ticks, rational fps, timecode, ranges
    chamfer-model/         # project, sequence, track, clip, effect, keyframe, caption
    chamfer-ops/           # typed ops, validation, apply, invert, diff
    chamfer-store/         # project bundle, autosave, crash journal, migrations
    chamfer-media/         # FFmpeg sidecar, probe, decode, encode, proxies, thumbnails
    chamfer-compositor/    # wgpu render graph, effects, text, transitions
    chamfer-audio/         # mix, loudness, ducking, EQ/compressor/noise-reduction DSP
    chamfer-index/         # transcripts, scenes, beats, search, embeddings
    chamfer-render/        # frame eval, export, QC, export manifests, curves/LUTs
    chamfer-agent/         # MCP tools, permissions, receipts, skills, quick, locks
    chamfer-plugin/        # plugin manifests, registry, skill packages
    chamfer-server/        # axum HTTP/WS, sessions, auth, presence
    chamfer-ui/            # egui panels, timeline widget, preview, Quick dialog
    chamfer-cli/           # CLI client/headless commands, tool parity, quick, onboarding
  apps/
    chamfer/               # desktop binary (engine + server + UI) and CLI entry
    chamferd/              # headless daemon (HTTP/WS + MCP stdio)
  docs/                    # guides, skills, QA records, demos
  plugins/                 # sample plugin manifests
  scripts/                 # repo automation
  skills/                  # user skill package workspace (built-in recipes in docs/skills)
  tests/                   # golden frames and fixtures
```

## Building

The Cargo workspace builds with Rust stable (edition 2021). Requirements and current scope:

- Rust stable (edition 2021)
- FFmpeg and ffprobe on `PATH` (required for media import, rendering, and export)
- Windows 10/11 first; Linux and macOS run the CI test matrix (see [docs/platforms.md](docs/platforms.md))

```powershell
# Build, test, and lint the workspace
cargo build -p chamfer
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p chamfer --test m6_cross_platform   # core edit/export smoke test
cargo deny check

# Try the CLI
target\debug\chamfer --help
target\debug\chamfer init Sample.chamfer --name "Sample" --fps 30

# Agent parity from the CLI: tool catalog, recipes, onboarding
target\debug\chamfer tool list
target\debug\chamfer setup mcp --client claude --print
target\debug\chamfer doctor

# Headless daemon: HTTP + WebSocket, or MCP over stdio
target\debug\chamferd --create Daemon.chamfer --name "Demo" --port 0 --actor editor:edit:dev-token
target\debug\chamferd --project Daemon.chamfer --mcp-stdio

# Reproducible gate demos
powershell -NoProfile -File scripts\demo-m0.ps1   # 3-clip cut, undo/redo, crash replay, OTIO export
powershell -NoProfile -File scripts\demo-m1.ps1   # 60 s 1080p render: effects, captions, audio, MP4 export
powershell -NoProfile -File scripts\demo-m2.ps1   # agent-driven 60 s 1080x1920 vertical cut over MCP stdio
powershell -NoProfile -File scripts\demo-m3.ps1   # human + agent live co-editing and export
powershell -NoProfile -File scripts\demo-m4.ps1   # rushes + brief + music -> captioned vertical cut + 3 variants
```

See [docs/demos/m0-gate.md](docs/demos/m0-gate.md), [m1-gate.md](docs/demos/m1-gate.md), [m2-gate.md](docs/demos/m2-gate.md), [m3-gate.md](docs/demos/m3-gate.md), and [m4-gate.md](docs/demos/m4-gate.md) for the captured transcripts and evidence. The progress validator is `powershell -NoProfile -File scripts\progress.ps1 -Sync` followed by `powershell -NoProfile -File scripts\progress.ps1` (use `pwsh` on CI, Linux, or macOS).

## Contributing

Read [AGENTS.md](AGENTS.md) before opening an issue or pull request — it is the operating contract for both AI agents and humans. Development setup, commit style, and license terms are in [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the project by you shall be dual licensed as MIT OR Apache-2.0, without any additional terms or conditions.
