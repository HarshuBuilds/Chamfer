# Windows QA matrix — alpha (M5-06)

Date: 2026-12-20
Scope: Chamfer alpha on Windows 11, automated end to end through the real
`chamfer` CLI (`apps/chamfer/tests/m5_qa_matrix.rs`) plus environment probing.
Repeat with:

```powershell
powershell -NoProfile -File scripts\qa-windows.ps1
```

The script prints and records the machine/FFmpeg/encoder environment in
`target/qa-windows.txt` and exits non-zero if any matrix case fails.

## Environment tested

| Item | Value |
|---|---|
| OS | Windows 11 Home Single Language 10.0.26300 (build 26300) |
| CPU | Intel Core i7-10510U @ 1.80 GHz |
| GPU / driver | Intel UHD Graphics, driver 31.0.101.2141 |
| FFmpeg / ffprobe | 9.1-full_build-www.gyan.dev on PATH |
| Compositor | wgpu GPU backend (auto) + deterministic CPU fallback |
| Hardware probe (`chamfer setup check`) | `auto_encoder=h264_qsv`, available hardware `["h264_qsv"]`; NVENC/AMF not available on this GPU |

## Matrix results

| Case | How it was exercised | Result |
|---|---|---|
| GPU compositor / drivers | `export --renderer auto` reports `renderer: "gpu"`; `render-frame --renderer gpu` renders a PNG through wgpu | PASS |
| Hardware encoder | `export --encoder hardware` selects `h264_qsv`; ffprobe verifies H.264 160x90 @ 30/1, 30 frames, AAC audio muxed, QC passed | PASS |
| CPU fallback | `export --renderer cpu --encoder software` uses CPU compositor + `libx264`; ffprobe verifies output; QC passed | PASS |
| No-hardware fallback | `resolve_video_encoder` with unavailable/bogus FFmpeg falls back to `libx264` for auto and returns a clear error for `--encoder hardware` (`chamfer-media` test) | PASS |
| VFR source | Quadratically timestamped VFR fixture flagged `is_vfr` by probe; export normalizes to 30/1, 30 frames, QC passed | PASS |
| Rotation metadata | 320x180 source with `rotate=90` probes as display 180x320; exported into 180x320 canvas, 30 frames, QC passed | PASS |
| Portrait 1080x1920 (9:16) | 1080x1920@30 H.264 + AAC source with linked V1/A1 clips; exported through GPU compositor + QSV; 30 frames, AAC muxed, audio peak present, QC passed | PASS |
| Odd / rational frame rates | `24000/1001` (24 frames), `30000/1001` (30), `25/1` (25), `60000/1001` (60); ffprobe verifies exact `avg_frame_rate`, frame count, dimensions; QC passed | PASS |
| Concurrent exports | Parallel variant exports (`m4_tools render_variants_queues_four_aspect_ratios` 3/3, `m4_northstar` 1/1) after unique per-export/per-report temp names | PASS |

## Defects found and fixed

1. **QC false `frozen_frames` error on portrait / static-background motion**
   (fixed in `crates/chamfer-render/src/qc.rs`). The frozen-frame check compared
   only the 32x18 thumbnail mean difference, which averaged away small moving
   elements on a vertical 1080x1920 frame (the 9:16 test pattern moved
   substantially — PSNR ~21.8 dB between sampled frames — yet the mean thumbnail
   difference stayed below 1/255). Export then failed QC (`frozen_frames`,
   error). The check now requires both the thumbnail mean difference and the
   peak thumbnail cell difference to be ≤ `frozen_diff_threshold`. Regression
   test: `qc_frozen_check_detects_small_localized_change` in
   `crates/chamfer-render/tests/qc.rs`; the 1080x1920 portrait QA case covers the
   end-to-end path.
2. **Concurrent exports collided on temporary output/QC report names**
   (fixed in M5-05, `crates/chamfer-render/src/export.rs` and `qc.rs`). Temp
   names were process-id-only; parallel jobs in one process could rename the
   same temp file and fail with `os error 2`. Temp names now include an atomic
   sequence counter; QC report publish retries briefly. Verified with the
   parallel variant tests above.

## Known environment limitations

- NVENC and AMD AMF were not available on the test machine; their unavailable
  case is handled by the same encoder probe/fallback code path tested for
  unavailable hardware. QSV hardware encoding was exercised end to end.
- VFR sources are normalized to the sequence frame rate (by design); this keeps
  frame timing deterministic and exact in ticks.
- Rotation is normalized from display-matrix metadata on decode; the exported
  sequence canvas is upright with no rotation tag.
- The matrix uses short synthetic fixtures to stay fast in `cargo test`; visual
  quality of real camera footage remains part of external alpha testing
  (M5-09).
