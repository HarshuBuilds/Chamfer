# Short-Form Workflows (M4)

This guide covers the M4 short-form toolchain: local analysis, filler/silence
cutting, captions, guided vertical reframe, beat sync, music ducking, EBU R128
loudness, and one-action aspect-ratio variants. Everything runs headless through
the same tool surface (CLI, HTTP, WebSocket, MCP) and writes typed ops through
the command bus, so every edit is undoable.

## Quick path: rushes + brief + music -> vertical cut + three variants

1. Import media.
   - `media_import` with `{"folder": "rushes", "recursive": true}` imports a
     folder of rushes, then `media_import` with `{"paths": ["music.wav"]}`
     imports the music bed.
2. Analyze the main take.
   - `analysis_start` with
     `{"asset_id": "<take>", "kinds": ["transcript", "scenes", "beats", "silence"], "text": "<brief text>"}`
     stores word-level transcript timings, scene cuts with thumbnails, a beat
     grid, and silence/VAD ranges in the local SQLite index.
   - Add subject hints with `kinds: ["subjects"]` and
     `{"payload": {"hints": [{"label": "host", "start_ticks": 0, "end_ticks": <ticks>, "focus_x": 0.56, "focus_y": 0.5}]}}`.
   - Analyze the music bed with `kinds: ["beats", "silence"]` when you want a
     beat-synced edit.
3. Run the `shortform` recipe in one call.
   - `recipe_run` with
     `{"recipe": "shortform", "options": {"asset_id": "<take>", "music_asset_id": "<music>", "output": "out/vertical.mp4", "variants": true, "style": "karaoke", "focus_x": 0.55, "duck_db": -12, "target_lufs": -14, "true_peak_db": -1}}`.
   - It builds the vertical cut (default up to 60 s), adds an A2 music bus when
     needed, adds a voice bus, applies `audio.duck` + `audio.fades` on the
     music, adds a cover `transform` for 9:16, creates word-grouped captions
     from the stored transcript or brief text, queues the loudness-normalized
     main render, and queues three variants (16:9, 1:1, 4:5) by default.
4. Poll `job_status` until every job is `done`, then export captions with
   `captions_export` (`srt` or `vtt`).

The reproducible end-to-end run is
[`scripts/demo-m4.ps1`](../scripts/demo-m4.ps1); its captured output is in
[docs/demos/m4-gate.md](demos/m4-gate.md).

## One command: `chamfer quick` (M6-14)

`chamfer quick <rushes>` performs the quick path above in one call. It scans
the rushes folder (recursively, skipping hidden names and its own output
folder), picks `take-01*` as the main rush when present (otherwise the first
video), uses the first audio file as music when `--music` is omitted, and reads
`rushes/brief.txt` when neither `--brief` nor `--brief-file` is passed.

It then creates or opens the vertical bundle, imports media, analyzes
transcript/scenes/beats/silence, runs the `shortform` recipe with the requested
scale, CRF, caption style, focus, ducking, and loudness targets, exports SRT and
WebVTT captions, measures loudness, waits for the vertical render and every
variant, runs deep QC on the vertical export, and writes
`<output-dir>/quick_report.json`. A non-zero QC error count fails the command.

```powershell
chamfer quick C:\footage\rushes --name "My Short"
chamfer quick C:\footage\rushes --name "My Short" --plan   # read-only plan
```

Defaults: name `Quick Short`, 30 fps, scale `1.0`, CRF 28, presets
`16:9,1:1,4:5`, style `karaoke`, focus `0.5/0.5`, ducking `-12 dB`, target
`-14 LUFS` / `-1 dBTP`. Outputs land in `<rushes>/quick-output` unless
`--output-dir` is passed:

- `<slug>.chamfer` project bundle
- `<slug>-vertical.mp4` plus one `<slug>-vertical-<label>.mp4` per preset
- `<slug>-vertical.srt` and `<slug>-vertical.vtt`
- `qc_report.json` (QC on the vertical export)
- `export_manifest.json` (sizes, SHA-256 hashes, export settings, and QC
  summary for the latest export—check with `chamfer verify`; see
  [cli-reference.md](cli-reference.md#preview-export-and-qc))
- `quick_report.json` (inputs, settings, steps, outputs, loudness, warnings)

The same workflow runs from the desktop app's always-visible **Quick** button;
the dialog accepts the rushes folder, optional music/brief/output folder, and a
scale, then opens the finished project. `chamfer quick --plan` and the engine's
`plan_quick` share the same deterministic resolver.

## Analysis jobs and search

- `chamfer-index` stores analyses in SQLite (`analyses`), durable jobs in
  `analysis_jobs`, and transcript full-text search in `transcript_fts` (FTS5).
- Job keys are `BLAKE3(content_hash, kind, options_hash)`. Repeat requests with
  the same options reuse a `done` job; `refresh: true` re-runs it.
- `analysis_start` accepts `queue_only: true` to enqueue without running.
- `analysis_status` lists jobs (optionally by `asset_id`) or one `job_key`.
  `analysis_cancel` cancels a queued/running/interrupted job.
- Running jobs that were open when the index closed become `interrupted` on
  reopen and are listed as resumable; calling `analysis_start` again resumes
  them.
- Engines: transcript uses whisper CLI (`whisper-cli`/`whisper`) or the optional
  `whisper-rs` feature, falling back to evenly timed words from `text` when no
  model/binary is present. Silence uses energy VAD, scenes use decoded-frame
  histogram cuts (thumbnails are saved under the media artifacts folder and
  referenced by `scenes_get`), beats use spectral flux/autocorrelation.
- The desktop timeline draws stored scene cuts as accent markers over the
  video clip (`TimelineView.scene_markers`).

## Captions

- Presets: `clean`, `bold`, `outline`, `shadow`, `karaoke` (word highlight).
- `captions_export` writes SRT or WebVTT and returns the text plus
  reading-speed warnings. `captions_import` parses SRT/VTT from `content` or a
  file `path`, replaces existing captions by default, applies a style preset,
  and returns a verified receipt.
- Reading-speed rule: warn above 25 characters per second or 42 characters in
  one cue.
- Preview, thumbnails, and export share one evaluator, so caption layout is
  identical in preview and export. Existing render export tests compare preview
  frames and exported frames on the same caption.

## Vertical reframe

- `vertical-reframe` installs an exact cover `transform`:
  `scale = max(target_w/src_w, target_h/src_h)`, focus clamped so the image
  always covers the frame (no black edges), and
  `translate = (0.5 - focus) * scaled_dimension`.
- Focus sources: `focus_x`/`focus_y` options, manual `keyframes`
  (`time_ticks`/`time`, `focus_x`, `focus_y`), or stored `subjects` hints.
  Keyframes are added on `transform.translate_x` and
  `transform.translate_y` at clip-relative times, so crop motion exports with
  the timeline.
- Safe areas remain available in preview (`safe_areas` toggle) for checking
  captions and crops before export.

## Audio: ducking and loudness

- `audio.duck` on a music clip ducks that bus by `duck_db` (default -12 dB)
  while any other non-ducked bus exceeds `threshold_db` (default -30 dB), with
  `attack_ms` (40) and `release_ms` (250). Legacy alias `gain_db` is accepted.
- `loudness_get` mixes the timeline and reports per-bus integrated LUFS,
  sample/true peak, limiter gain, and QC. With `target_lufs` and
  `true_peak_db`, it adds a `normalization_preview` and `qc.passed` showing
  whether the target is reachable under the true-peak ceiling.
- Render/export accepts `target_lufs` and `true_peak_db`. After slicing, export
  applies ITU-R BS.1770 loudness normalization (48 kHz, K-weighting, 400 ms /
  100 ms gated blocks) and a 4x true-peak estimate; the result reports
  `integrated_lufs`, `true_peak_db`, `loudness_before_lufs`, and
  `loudness_gain_db`.

## Variants and platform presets

`render_variants` clones the timeline once per preset, sets the sequence
resolution, removes old transform effects, installs the matching cover crop
(focus options `focus_x`/`focus_y` are honored), and queues one render job per
variant. Defaults:

| Preset | Size | Typical use |
|---|---|---|
| `16:9` | 1920x1080 | YouTube, landscape |
| `9:16` | 1080x1920 | Shorts, Reels, TikTok |
| `1:1` | 1080x1080 | Feed square |
| `4:5` | 1080x1350 | Feed portrait |

Options: `presets` (names or `{width, height, label}` objects), `scale`
(resolution multiplier, minimum 16 and even dimensions), `basename`, `crf`,
`preset`, `chunk_frames`, `target_lufs`, `true_peak_db`, `focus_x`/`focus_y`,
`start`/`end`. One action queues all four outputs; the `shortform` recipe
queues the vertical main cut plus `16:9`, `1:1`, and `4:5` variants unless
`variant_presets` says otherwise.

## Tool and recipe reference

- Tools (55 total): the short-form tools added in M4 are `analysis_status`, `analysis_cancel`, `captions_export`,
  `captions_import`, `loudness_get`, `render_variants`; `media_relink` was added in M5-04.
  M6 adds branches, locks, keyframe curves, scopes, LUTs, plugins/skills, visual search,
  and subject tracking. The creator-workflow pilot adds `project_inspect` (one-call document view with brand kit, open notes, rules, references, locked clips, and brief) — see [mcp-setup.md](mcp-setup.md) for the full tool table.
- Recipes (11 total): `rough-cut`, `silence-cut`, `caption`, `vertical-reframe`,
  `beat-sync`, `music-duck`, `qc-deliver`, `filler-cut`, `shortform`, `directing`, `cover`.
  `filler-cut` accepts a named `pacing_profile` (`tight`, `natural`, `conversational`) and writes
  `artifacts/cut-receipt-<revision>.json`; see [skills/shortform-directing.md](skills/shortform-directing.md).
- Per-recipe docs: [docs/skills/](skills/README.md).
- Analysis-related ops added for the two-bus shortform assembly:
  `Op::AddTrack` and `Op::RemoveTrack` (both undoable).

## Limits and notes

- The optional `whisper-rs` Cargo feature is off by default. The CLI sidecar
  path and the text-hint fallback are the tested paths in this environment;
  compiling `whisper-rs` needs CMake and a whisper.cpp build.
- Waveform/thumbnail generation and scene thumbnails require `ffmpeg` and
  `ffprobe` on `PATH`.
- The 60-second gate demo runs at a proxy resolution scale (0.2, 216x384) and
  5 fps so the CPU-only export finishes in about two minutes. Use `--gate-scale
  1.0 --gate-fps 30` on a faster machine for full 1080x1920 30 fps outputs; the
  code path is identical.
- CPU export decodes source frames through FFmpeg per frame; long high-fps
  renders cost time proportional to frames, which is why the gate profile uses
  a lower frame rate.
