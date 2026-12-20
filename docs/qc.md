# Quality control (QC) and `qc_report.json`

Chamfer's QC engine (`chamfer-render::qc`) checks a timeline and its exported
file for delivery problems. It runs through the same single frame evaluator as
preview and export (`FrameRenderer::render_at` → `eval` → compositor) and the
same BS.1770 loudness code as the audio mixer.

QC runs automatically on every export and writes `qc_report.json` next to the
exported MP4 (override with `ExportSettings::qc_report_path`). It is also
available as:

- CLI: `chamfer qc <bundle.chamfer> [--export out.mp4] [--report path] [--json]`
- Agent tool: `qc_report`
- Recipe: `qc-deliver` (blocks export on QC errors unless `force: true`)
- Desktop/UI and HTTP/MCP go through the same tool.

## Checks and finding codes

| Check | Code | Severity | Meaning |
|---|---|---|---|
| timeline | `missing_sequence` | error | project has no sequence |
| timeline | `empty_timeline` | error | timeline has no clips |
| timeline | `missing_asset` | error | clip references an unknown asset |
| timeline | `missing_media` | error | asset file is offline/missing |
| timeline | `source_range_exceeds_asset` | error | clip reads past asset duration |
| timeline | `no_video` / `no_audio` | warning | timeline lacks video/audio clips |
| frames | `black_frames` | warning/error | sampled black run (error at ≥ 1 s) |
| frames | `frozen_frames` | warning/error | near-identical sampled run (error at ≥ 1 s) |
| audio | `audio_clipping` | error | decoded/mixed samples at/above 0.999 |
| audio | `audio_silence` | warning | silent stretch ≥ 2 s |
| audio | `true_peak_exceeded` | error | estimated true peak above ceiling |
| audio | `loudness_out_of_range` | error | integrated LUFS outside target ± tolerance |
| captions | `caption_reading_speed` | warning | over 25 chars/sec |
| captions | `caption_line_length` | warning | line over 42 chars |
| captions | `caption_safe_area` | warning | rendered text leaves the 5% safe area |
| captions | `caption_outside_timeline` / `caption_overlap` | warning | timing problems |
| export | `stream_mismatch` | error | resolution/frame rate/audio stream mismatch |
| export | `duration_mismatch` | error | exported duration differs from timeline |
| export | `av_drift` | error | audio/video stream duration drift > 100 ms |
| export | `export_probe_failed` | error | exported file could not be probed |

A report passes when it has zero errors (`passed: true`).

## `qc_report.json` shape

```json
{
  "schema_version": 1,
  "passed": true,
  "summary": {
    "errors": 0,
    "warnings": 0,
    "passed": true,
    "checks_run": ["timeline", "captions", "frames", "audio", "export"]
  },
  "findings": [
    {
      "code": "caption_reading_speed",
      "check": "captions",
      "severity": "warning",
      "message": "caption 'cap-1' is 31.0 chars/sec (limit 25)",
      "details": {"caption_id": "cap-1", "chars_per_second": 31.0}
    }
  ],
  "metrics": {
    "timeline": {"duration_ticks": 254016000000, "clip_count": 1, "track_count": 3, "asset_count": 1, "missing_media": 0},
    "frames": {"sampled_frames": 30, "black_frames": 0, "black_ranges": [], "frozen_segments": 0, "frozen_ranges": [], "min_mean_luma": 52.1, "max_mean_luma": 190.3, "frame_duration_ticks": 8467200000},
    "audio": {"analyzed": true, "integrated_lufs": -20.1, "true_peak_db": -13.98, "sample_peak_db": -13.98, "clipping_samples": 0, "clipping_ranges": [], "silence_ranges": [], "duration_ticks": 254016000000},
    "captions": {"count": 1, "max_cps": 7.3, "max_line_chars": 11, "safe_area_overflows": 0},
    "export": {"container": "mov,mp4,m4a,3gp,3g2,mj2", "has_video": true, "has_audio": true, "width": 160, "height": 90, "frame_rate": "10/1", "video_duration_ticks": 254016000000, "audio_duration_ticks": 254016000000, "container_duration_ticks": 254016000000, "expected_duration_ticks": 254016000000, "duration_delta_ticks": 0, "av_drift_ticks": 0}
  },
  "duration_ticks": 254016000000
}
```

## Export integration

During export, QC reuses the frames and normalized audio that the encoder
already produced (no second render pass): every `frame_step(total_frames,
max_sampled_frames)`-th frame contributes luma statistics and a 32×18
thumbnail, and the exported MP4 is probed with `ffprobe` for stream, duration,
and A/V drift checks. The report is written atomically and its path and brief
summary are included in the render job result (`qc`, `qc_report`).

## Golden fixtures

The deterministic golden fixtures for clean, issue-laden, and A/V-drift reports
live in `tests/fixtures/qc/`:

- `clean.json` — clean timeline + tone + matching export → passes with no findings
- `issues.json` — missing media, source overrun, black/frozen frames, clipping,
  silence, true peak, loudness, caption CPS/line length/safe area/overlap/outside,
  stream mismatch and duration mismatch
- `av_drift.json` — exported audio stream shorter than video stream

Regenerate them after intentional behavior changes with
`UPDATE_GOLDEN=1 cargo test -p chamfer-render --test qc`.

## Thresholds

Defaults live in `QcConfig` (all fields are serializable and can be overridden
through the `qc_report` tool arguments or CLI flags): black luma ≤ 20/255,
frozen thumbnail mean and peak-cell diff ≤ 1/255, silence ≤ −50 dBFS RMS over ≥ 2 s, clipping at 0.999,
true-peak ceiling −1.0 dBTP, caption 25 cps / 42 chars, 5% safe margin, 100 ms
A/V drift and duration tolerance, at most 120 sampled frames.
