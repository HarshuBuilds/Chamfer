# M1 Gate Demo — Render Core

**Gate:** The CLI cuts a 60-second 1080p video with effects, a transition, text, and audio, and exports MP4; a preview frame equals the export frame.

**Status:** Passed on 2026-12-19.

The demo is a reproducible script driven by
[`scripts/demo-m1.ps1`](../../scripts/demo-m1.ps1). It generates a 60 s
1920x1080 30 fps source video and a 60 s 48 kHz stereo music WAV with FFmpeg.
Then it builds the timeline with the real `chamfer` CLI, renders a preview
frame and a contact sheet, exports a 60 s 1080p MP4, and verifies the output
with `ffprobe` and `ffmpeg`.

## Run it

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m1.ps1
```

The script builds and uses `target\release\chamfer.exe`. The release build
takes about 8 minutes the first time on a clean target folder. The 60 s 1080p
export takes about 15 minutes on this machine (software render and per-frame
decode). Generated media is kept in the gitignored `target/m1-gate-demo`
folder.

Expected final line:

```text
M1 gate demo passed.
```

## What the script does

1. Generates `source.mp4` (testsrc2, 1920x1080, 30 fps, 60 s) and `music.wav`
   (440 Hz sine, 48 kHz stereo, 60 s) with FFmpeg.
2. Runs `chamfer init --fps 30 --width 1920 --height 1080`, imports the two
   files with real probe data, and adds four 15 s clips on V1 (`c1..c4`) plus
   the music on A1.
3. Adds effects: brightness/contrast/saturation, vignette, grain, blur,
   sharpen, transform, `audio.gain`, and `audio.fades`.
4. Sets A1 to solo with `track-audio --solo` and adds keyframes: opacity ease
   in on `c1`, and `brightness_contrast_saturation.brightness` linear ramp on
   `c2`.
5. Adds transitions at each cut: crossfade at 15 s, dip to black at 30 s, wipe
   (direction left) at 45 s.
6. Adds captions with the karaoke and outline presets.
7. Renders a preview still at the 15 s transition and a 6-frame contact sheet.
8. Exports `m1-gate.mp4` with `--crf 20 --keep-audio`, recording progress
   events.
9. Verifies streams, duration, frame count, decoded audio levels, and SHA256.

## Captured run output (paths shortened to `<work>`)

```text
[1/6] Generating 60 s 1080p source video and music WAV...
[2/6] Building the 60 s timeline with the Chamfer CLI...
  imported video: asset-1 (1920x1080 @ 30/1)
  imported audio: asset-2 (48000 Hz, 2 ch)
  project revision 27, tracks 3, captions 3
[3/6] Rendering preview still and contact sheet...
  preview 1920x1080, sheet 984x378
[4/6] Exporting 60 s 1080p MP4 (this takes a few minutes)...
Exported <work>\m1-gate.mp4 (1920x1080, 30/1 fps, 1800 frames, 00:01:00:00 (15240960000000t))
  bytes: 36797260
  audio peak: -29.01 dBFS (limiter gain 1.000)
[5/6] Verifying the exported MP4 with ffprobe/ffmpeg...
[6/6] Verification passed:
  M1 gate verification
  output: <work>\m1-gate.mp4
  video: h264 1920x1080 30/1 fps frames=1800
  audio: aac 48000 Hz channels=2 mean=-32.2dB max=-29dB
  duration_s: 60
  bytes: 36797260
  sha256: 808D1E6FE850DE073F71F95D2C73CA711B6AE0330B93C543B675400D6820F383
  progress_events_logged: 14
  preview_png: <work>\preview-transition.png
  contact_sheet_png: <work>\contact-sheet.png
  kept_wav: <work>\m1-gate.wav
M1 gate demo passed.
```

Progress events logged during the export:

```text
progress: audio 0/1800 (0%)
progress: video 1/1800 (0%)
progress: video 180/1800 (10%)
progress: video 360/1800 (20%)
progress: video 540/1800 (30%)
progress: video 720/1800 (40%)
progress: video 900/1800 (50%)
progress: video 1080/1800 (60%)
progress: video 1260/1800 (70%)
progress: video 1440/1800 (80%)
progress: video 1620/1800 (90%)
progress: video 1800/1800 (100%)
progress: mux 1800/1800 (100%)
progress: done 1800/1800 (100%)
```

## Automated evidence

All commands run from the repository root on 2026-12-19 with Rust 1.99.1,
cargo-deny 0.22.3, FFmpeg/ffprobe 9.1:

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --workspace` | PASS — 92 tests (time 13, model 8, ops 16 + 2 property, store 8 + 3 forced-kill, cli 2 + 5 integration + 2 M1 + 4 OTIO, e2e 1, media 9, compositor 7, audio 6, render 6) |
| `cargo deny check` | PASS — advisories, bans, licenses, sources ok |
| `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m1.ps1 -SkipBuild` | PASS — exit 0, transcript above |
| `powershell -NoProfile -File scripts\progress.ps1` | PASS |

Implemented in M1:

- `chamfer-media`: FFmpeg/ffprobe sidecar discovery and exact probe parsing;
  RGBA frame decode with rotation and VFR normalization; 48 kHz stereo float
  audio decode; content-hash keyed 540p all-intra proxy, thumbnail, and
  waveform artifacts; decode service with read-ahead, stale-seek cancel, and
  LRU frame cache; H.264/AAC encoder and chunk `concat_segments`.
- `chamfer-compositor`: wgpu 31 compositor with RGBA16F linear targets and
  sRGB output plus a deterministic CPU reference; transform, crop, opacity,
  alpha; brightness/contrast/saturation, blur, sharpen, vignette, grain, 3D
  LUT; cosmic-text captions with bundled Roboto fonts and title, outline,
  shadow, and karaoke presets with word highlight; crossfade, dip to black,
  dip to white, wipe, slide, and zoom transitions with clip handles; 19 golden
  PNG frames in `tests/golden/compositor/`.
- `chamfer-audio`: offline 48 kHz stereo mix with `audio.gain`, `audio.pan`,
  `audio.fades`, track mute/solo/gain/pan and track effects, limiter at
  -1 dBFS, float WAV reader/writer, and an FFmpeg loudness oracle test.
- `chamfer-render`: single evaluator `eval -> RenderPlan` used by preview,
  contact sheet, and export; keyframes (linear, hold, ease, bezier);
  transitions; karaoke; `FrameRenderer` with GPU preferred and CPU fallback;
  `export_mp4` with offline WAV mix, progress events, cancel cleanup, and GOP
  chunking; preview-equals-export and audio-oracle tests.
- `chamfer-cli`: `effect-add`, `transition-add`, `caption-add`,
  `keyframe-add`, `track-audio`, `render-frame`, `contact-sheet`, `export`;
  real media probe on `import`; `add-clip --source-start`; decimal seconds.
- Model schema v2 (track transitions/effects/muted/solo), ops
  `AddTransition`, `RemoveTransition`, `SetTrackAudio`, and store migration;
  ADR-010, ADR-011, ADR-012; bundled Roboto provenance in
  `docs/provenance.md`.
