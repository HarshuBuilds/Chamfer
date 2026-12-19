# M4 Gate Demo — Short-Form Workflows

**Gate:** From a folder of rushes, a brief, and a music track, a user gets a
captioned 60-second vertical cut plus three variants in one session.

**Status:** Passed on 2026-12-19.

The demo is a reproducible script driven by
[`scripts/demo-m4.ps1`](../../scripts/demo-m4.ps1). It runs the real headless
daemon demo (`chamferd --gate-demo`) which drives the same public tool surface
that MCP/HTTP/CLI agents use: `media_import`, `analysis_start`,
`captions_export`, `loudness_get`, `recipe_run` (`shortform`),
`render_variants`, and `job_status`.

## Run it

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m4.ps1
```

The script builds `target\debug\chamferd.exe` (or pass `-SkipBuild` after a
build), runs `chamferd --gate-demo target\m4-gate-demo --gate-scale 0.2
--gate-duration 60 --gate-fps 5`, and verifies the manifest, captions, loudness,
and all four MP4 files with `ffprobe`. Generated media stays in the gitignored
`target/m4-gate-demo` folder. `ffmpeg` and `ffprobe` must be on `PATH`.

Options: `-Scale` (default `0.2`), `-Duration` (default `60`), `-Fps` (default
`5`). Use `-Scale 1.0 -Fps 30` for full 1080x1920 30 fps outputs; the demo uses
a proxy resolution and frame rate so the CPU-only export finishes in about two
minutes on this machine.

Expected final line:

```text
M4 gate demo passed.
```

## What the scenario does

1. Generates a folder of rushes (`rushes/take-01.mp4` with four color segments
   every 15 s and a 60 s voice tone, plus `take-02.mp4` and `take-03.mp4`), a
   `brief.txt` narration script (120 words with "um"/"uh" fillers), and a 60 s
   48 kHz stereo `music.wav` with FFmpeg.
2. Creates the `Shortform.chamfer` vertical project bundle (1080x1920 scaled by
   0.2 = 216x384, 5 fps demo profile).
3. Imports the rushes folder and the music track through `media_import`.
4. Runs `analysis_start` on the main rush: transcript from the brief, scene
   cuts with thumbnails (real decoded-frame histogram detection), beat grid,
   and silence/VAD ranges; stores a subject hint (`focus_x` 0.56) with a second
   call and analyzes the music beats. Every analysis is a content-hash keyed
   job that ends `done`.
5. Runs the `shortform` recipe in one action: V1 video clip, A1 voice clip, a
   new A2 music track with `audio.duck` (-12 dB) and `audio.fades`, cover
   `transform` for 9:16 at focus 0.55, karaoke captions from the timed
   transcript, main render at `-14 LUFS` / `-1 dBTP`, and three variant jobs
   (16:9, 1:1, 4:5) via `render_variants`.
6. Exports captions as SRT and VTT while the jobs render and runs `loudness_get`.
7. Waits for the vertical job and three variant jobs to finish, then checks
   every output with `ffprobe` and against the manifest.

## Captured run output

Real run on 2026-12-19 (`scripts\demo-m4.ps1 -SkipBuild`, about 2 minutes):

```text
M4 gate summary:
  project: 216x384 @ 5 fps, 60s cut (resolution scale 0.2)
  analysis: transcript words=120, scene cuts=3, bpm=181.5, silence ranges=0, subject hints=1
  captions: 24 cues, warnings=0
  mix loudness: -21.74 LUFS -> gain 7.74 dB -> QC passed=True
  9:16 vertical cut: h264 216x384, 300 frames, 60s, 1342024 bytes, -14 LUFS, -12.86 dBTP
  16:9 variant: h264 384x216, 300 frames, 60s, 1303707 bytes, -14 LUFS, -12.86 dBTP
  1:1 variant: h264 216x216, 300 frames, 60s, 1302861 bytes, -14 LUFS, -12.86 dBTP
  4:5 variant: h264 216x270, 300 frames, 60s, 1318458 bytes, -14 LUFS, -12.86 dBTP
  manifest: target/m4-gate-demo/output/manifest.json

M4 gate demo passed.
```

(The run printed the absolute work-folder path for the manifest; it was
normalized here. Byte sizes vary slightly per run with the encoder.)

Artifacts written under `target/m4-gate-demo`:

- `rushes/take-01.mp4`, `rushes/take-02.mp4`, `rushes/take-03.mp4`
- `brief.txt`, `music.wav`
- `Shortform.chamfer/` project bundle
- `output/shortform-vertical.mp4` (9:16 main cut)
- `output/shortform-vertical-16x9.mp4`, `-1x1.mp4`, `-4x5.mp4`
- `output/shortform-vertical.srt`, `output/shortform-vertical.vtt`
- `output/manifest.json`, `output/probe-summary.json`

## Automated coverage

`apps/chamferd/tests/m4_northstar.rs` runs the same `run_m4_gate_demo` code path
with a 2-second, 0.1-scale proxy profile and asserts: all inputs exist, stored
transcript/scenes/beats/silence/subject hints, SRT/VTT captions, exactly four
outputs with the expected 9:16/16:9/1:1/4:5 dimensions, `ffprobe` durations near
2 s for each file, `-14 LUFS` within 0.5 LU and true peak at or below -1 dBTP,
the persisted bundle has two audio buses and `audio.duck`, and the manifest
lists all four outputs. Focused tests live in
`crates/chamfer-agent/tests/m4_tools.rs`, `crates/chamfer-index` (FTS5, jobs,
10-minute transcript persistence), `crates/chamfer-audio` (sidechain ducking,
loudness normalization), and `crates/chamfer-render` (export loudness
normalization, preview/export parity).

## What this gate does not cover

- The demo is headless; it does not launch the desktop window. Timeline scene
  markers are implemented in `chamfer-ui` and covered by the UI build/tests,
  but were not visually inspected in a native window here.
- Whisper CLI (`whisper-cli`) and the optional `whisper-rs` feature are not
  installed in this environment. The transcript path used here is the
  deterministic word-timed brief fallback; the whisper runner and its parsing
  are unit-tested without a model.
- Outputs are proxy resolution at 5 fps for CPU speed, not a full 1080p30
  distribution master.
