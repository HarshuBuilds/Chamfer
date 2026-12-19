# M2 Gate Demo — Agent MVP

**Gate:** An external agent connects over MCP, imports media, builds a captioned 60-second vertical video headless, and returns verified receipts.

**Status:** Passed on 2026-12-19.

The demo is a reproducible script driven by
[`scripts/demo-m2.ps1`](../../scripts/demo-m2.ps1). It starts the headless
`chamferd` daemon in MCP stdio mode and acts as an external MCP client: it
imports media, builds a 1080x1920 timeline, adds captions, reframes the
horizontal source to vertical, ducks the music, renders the 60-second video
headless, and verifies the receipts and the output with `ffprobe` and `ffmpeg`.

## Run it

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m2.ps1
```

The script builds and uses `target\release\chamferd.exe`. The 60 s 1080x1920
export is CPU-heavy on this machine (software render and per-frame decode), so
run it in the background or with a long timeout. Add `-SkipBuild` after a
release build, or `-DurationSeconds N` for a short smoke run. Generated media
is kept in the gitignored `target/m2-gate-demo` folder.

Expected final line:

```text
M2 gate demo passed.
```

## What the script does

1. Generates `source.mp4` (testsrc2, 1920x1080, 30 fps, 60 s) and `music.wav`
   (440 Hz sine, 48 kHz stereo, 60 s) with FFmpeg.
2. Starts `chamferd --mcp-stdio --project <bundle> --create --width 1080
   --height 1920 --fps 30 --actor mcp-agent:autopilot:<allowlist>`.
3. Sends MCP `initialize`, then `tools/list` (23 tools).
4. Calls `media_import` for the video and music; the receipt is `verified`.
5. Calls `op_apply` with two `add_clip` ops (V1 video, A1 music); the receipt
   is `verified`.
6. Calls `analysis_start` with a transcript payload, then runs the `caption`
   recipe (karaoke style, 4 words per caption), `vertical-reframe` (adds a
   `transform` scale effect to fill 1080x1920), and `music-duck` (gain + fades).
   All recipe receipts are `verified`.
7. Calls `qc_report` (must pass), `timeline_get` (11 captions, transform
   effect present), `project_summary` (1080x1920), `render_frame` and
   `render_contact_sheet` (cached PNG artifacts inside the bundle).
8. Calls `render_start` and polls `job_status` until the export job is `done`.
9. Closes stdin (daemon exits 0), then verifies the MP4 with `ffprobe` and
   `ffmpeg`: h264 1080x1920, 30/1 fps, 1800 frames, AAC 48 kHz stereo, full
   decode with no errors, audio peak under the -1 dBFS limiter ceiling, and
   SHA256.

## Captured run output

```text
[1/5] Generating 60 s 1920x1080 source video and music WAV...
[2/5] Starting chamferd MCP stdio server and building the vertical timeline...
  MCP server chamfer 0.1.0, protocol 2024-11-05, 23 tools
  imported asset-2 (1920x1080) and asset-1 (audio); revision 1, receipt verified
  op_apply -> revision 2, receipt verified
  analysis_start transcript: 44 words
  recipes applied: caption, vertical-reframe, music-duck -> revision 5
  QC passed; timeline revision 5, 11 captions, 1 clips
  inspected frame 1080x1920 (2dc6942bb3aa...a6de); contact sheet 8 cells
[3/5] Rendering the captioned vertical video headless...
  queued render job job-1 (1080x1920, 1800 frames)
  progress 0% .. progress 100% (steps of 5%)
  render done: 1080x1920, 1800 frames, 20715721 bytes
  history: 5 batches, can_undo True
[4/5] Verifying the exported MP4 with ffprobe/ffmpeg...
[5/5] Verification passed:
  M2 gate verification
  output: <work>\m2-gate.mp4
  video: h264 1080x1920 30/1 fps frames=1800
  audio: aac 48000 Hz channels=2 mean=-35.1dB max=-32dB
  duration_s: 60
  bytes: 20715721
  sha256: E4C7ED801C16E1272466C18BD33A132DC3E0346183F803A16DF62851AAA6FC09
  captions: 11
  receipts_verified: 5
  render_job: job-1
  frame_png: <work>\M2Gate.chamfer\cache/frames\2dc6942bb3aa...a6de.png
  contact_sheet_png: <work>\M2Gate.chamfer\cache/sheets\2aa6f3d2fc08...2552.png
M2 gate demo passed.
```

## Automated evidence

All commands run from the repository root on 2026-12-19 with Rust 1.99.1,
cargo-deny 0.22.3, FFmpeg/ffprobe 9.1:

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --workspace` | PASS — 123 tests (previous 92 + chamfer-index 3, chamfer-agent 6 unit + 6 permissions + 9 tools, chamfer-server 4, chamferd 3) |
| `cargo deny check` | PASS — advisories, bans, licenses, sources ok |
| `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m2.ps1 -SkipBuild` | PASS — exit 0, transcript above |
| `powershell -NoProfile -File scripts\progress.ps1` | PASS — 36/78 (46%), M2 11/11 Done |

Implemented in M2:

- `chamfer-server`: axum 0.8 HTTP + WebSocket server with bearer actor tokens,
  project session registry, `/v1/projects` routes, tool route, MCP route,
  WebSocket event/presence streaming, admin actor list, and admin kill switch.
- `chamfer-agent`: 23 tools (8 read, 3 analysis read, 12 write/inspection),
  permission modes (`read_only`, `suggest`, `edit`, `autopilot`), scopes,
  track/sequence restrictions, folder allowlist, JSONL audit log, destructive
  op confirmation tokens, dry-run diff preview, read-back `verified` receipts,
  structured errors, bounded frame/contact-sheet caches, and 7 built-in
  recipes (`rough-cut`, `silence-cut`, `caption`, `vertical-reframe`,
  `beat-sync`, `music-duck`, `qc-deliver`).
- `chamfer-agent::mcp`: hand-written JSON-RPC 2.0 MCP server over newline
  stdio and HTTP POST with `initialize`, `ping`, `tools/list`, `tools/call`,
  `resources/list`, and `prompts/list`.
- `chamfer-index`: SQLite analysis index with typed transcripts, scenes,
  beats, silence, deterministic fixtures, and stable schemas.
- `apps/chamferd`: headless daemon with durable SQLite render jobs in the
  bundle (`jobs.sqlite`) that survive restart, MCP stdio mode, and HTTP mode.
- Decisions: ADR-013 (axum HTTP/WS + hand-written JSON-RPC MCP transports) and
  ADR-014 (actor tokens/permissions/audit + SQLite job/index stores).
