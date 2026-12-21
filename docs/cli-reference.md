# CLI reference

`chamfer` is the headless command-line client for Chamfer. Every command
edits the project through the same typed op bus as the UI and MCP, except
read-only inspection commands and export/QC. Global flag:

| Flag | Meaning |
|---|---|
| `--json` | Emit compact JSON instead of human-readable output (works before or after the subcommand) |
| `-h`, `--help` | Print help |
| `-V`, `--version` | Print the CLI version (same build/version metadata as `chamfer version`) |

Run `chamfer <command> --help` for the authoritative flag list. Time arguments
accept exact tick integers, `1.5s`, `1500ms`, or `HH:MM:SS:FF` (frames are
resolved against the sequence frame rate).

**PowerShell JSON quoting:** Windows PowerShell 5.1 strips embedded double
quotes from native command arguments, so `--style '{"preset":"karaoke"}'`
arrives as invalid JSON. Prefer repeated `--param key=value` / `--style-param
key=value` flags (values are parsed as JSON when valid, otherwise as strings),
or escape embedded quotes (`'{\"preset\":\"karaoke\"}'`). In JSON mode with
`--json`, read complex values with a JSON-aware client or use the MCP/HTTP
API.

## Project and timeline editing

| Command | What it does |
|---|---|
| `init <BUNDLE> [--name NAME] [--fps FPS] [--width W] [--height H]` | Create a `.chamfer` bundle (defaults: 1920x1080, 30 fps). `--fps` accepts rationals like `30000/1001` or decimals like `29.97`. |
| `import <BUNDLE> <FILE> [--name NAME] [--kind video\|audio\|image\|unknown] [--duration D]` | Register a media file by reference; prints the asset id. |
| `probe <BUNDLE> <TARGET>` | Inspect a registered asset (id/name/path) or raw file metadata. |
| `add-clip <BUNDLE> --track <TRACK> --asset <ASSET> --start <TIME> --duration <DURATION> [--name NAME] [--source-start T] [--clip-id ID] [--overlap reject\|override\|push\|split_and_insert\|fit]` | Add a clip on a track (`V1`, `A1`, ...). Default overlap policy is `reject`. |
| `split <BUNDLE> --clip <CLIP> --at <TIME> [--right-id ID]` | Split a clip at an absolute timeline time. |
| `trim <BUNDLE> --clip <CLIP> [--start T] [--duration D \| --end T] [--source-start T]` | Trim timeline range or slip the source in-point; `--duration` and `--end` are mutually exclusive. |
| `effect-add <BUNDLE> --clip <CLIP> --kind <KIND> [--effect-id ID] [--params JSON] [--param key=value]...` | Add a video or audio effect (e.g. `opacity`, `transform`, `blur`, `hue_saturation`, `color_wheels`, `rgb_curves`, `tint`, `lut3d`, `audio.gain`, `audio.fades`, `audio.eq`, `audio.compressor`, `audio.noise_reduction`). |
| `transition-add <BUNDLE> --track <TRACK> --kind <KIND> --at <TIME> --duration D [--transition-id ID] [--params JSON] [--param k=v]...` | Add `crossfade`, `dip_to_black`, `dip_to_white`, `wipe`, `slide`, `zoom`, or `push` at a cut. |
| `caption-add <BUNDLE> --text <TEXT> --start <TIME> --end <TIME> [--caption-id ID] [--style JSON] [--style-param k=v]...` | Add a styled caption (e.g. `--style-param preset=karaoke`; see the PowerShell quoting note above for `--style` JSON). |
| `keyframe-add <BUNDLE> --clip <CLIP> --property <PROP> --time <TIME> --value <VALUE> [--interpolation linear\|hold\|ease\|bezier] [--bezier x1,y1,x2,y2] [--keyframe-id ID]` | Keyframe a clip property or effect param (`opacity`, `transform.translate_x`, `effect.<id>.<param>`, ...). |
| `track-audio <BUNDLE> --track <TRACK> [--mute \| --unmute] [--solo \| --unsolo]` | Set mute/solo on an audio track. |
| `inspect <BUNDLE>` | Show timeline summary, tracks, clips, and history revision. |
| `undo <BUNDLE>` | Undo the latest committed batch. |
| `redo <BUNDLE>` | Redo the latest undone batch. |
| `export-otio <BUNDLE> [-o FILE]` | Export the primary sequence as OpenTimelineIO JSON (stdout when `-o` omitted). |
| `export-edl <BUNDLE> [-o FILE]` | Export the primary sequence as CMX3600 EDL. |
| `export-fcpxml <BUNDLE> [-o FILE]` | Export the primary sequence as FCPXML 1.9. |
| `export-fcpxml-xml <BUNDLE> [-o FILE]` | Export the primary sequence as FCP7 XML (`xmeml` v4). |
| `parse-edl <FILE>` | Parse a CMX3600 EDL and print tracks/clips as JSON. |
| `parse-fcpxml <FILE>` | Parse FCPXML and print tracks/clips as JSON. |
| `parse-fcpxml-xml <FILE>` | Parse FCP7 XML (`xmeml`) and print tracks/clips as JSON. |

- Interchange round-trip tolerance and format details: [interchange.md](interchange.md).
- `lut3d` accepts either `--param path=<file.cube>` or a managed LUT name
  (`--param lut_name=<name>`, registered under `<bundle>/luts/`); see
  [color-grading.md](color-grading.md).
- Effect parameter schemas for the new grading and audio processors are in
  [color-grading.md](color-grading.md) and [audio-dsp.md](audio-dsp.md).

## Preview, export, and QC

| Command | What it does |
|---|---|
| `render-frame <BUNDLE> --time <TIME> -o <OUTPUT> [--renderer auto\|gpu\|cpu]` | Render one PNG through the shared evaluator. |
| `contact-sheet <BUNDLE> -o <OUTPUT> [--times T1,T2,...] [--count N] [--columns N] [--cell-width W] [--cell-height H] [--renderer ...]` | Render a grid of preview frames to PNG. |
| `export <BUNDLE> -o <OUTPUT> [--start T] [--end T] [--crf N] [--chunk-frames N] [--keep-audio] [--encoder auto\|hardware\|software] [--renderer auto\|gpu\|cpu]` | Export H.264/AAC MP4 atomically, with QC (`qc_report.json` next to output) and an integrity manifest (`export_manifest.json` next to output). Default CRF is 20. |
| `qc <BUNDLE> [--export FILE] [--report FILE] [--no-frames] [--no-audio] [--target-lufs N] [--true-peak-db N] [--max-frames N] [--fail-on-error] [--renderer ...]` | Run the QC engine and write a report; `--export` verifies the encoded MP4 (stream, duration, A/V drift). |
| `verify <BUNDLE> [--export FILE] [--manifest FILE] [--json]` | Check an exported file against `export_manifest.json` and the current bundle without re-rendering. Exits 0 when the output size/SHA-256, timeline hash, and asset hashes match; exits 1 with the report on stdout when the output was tampered with or the timeline/assets changed since export. |

- `--encoder auto` uses a probed hardware H.264 encoder (QSV/NVENC/AMF) when
  usable and falls back to `libx264`; `hardware` requires one; `software`
  forces `libx264`.
- `--renderer auto` uses the wgpu GPU compositor with CPU fallback; `gpu`
  requires wgpu initialization; `cpu` forces the deterministic CPU reference
  compositor.
- `--chunk-frames` encodes in chunks and concatenates; a failed or cancelled
  export never replaces an existing output (see [recovery.md](recovery.md)).
  Chunked exports also use a content-keyed segment cache (ADR-022): unchanged
  chunks are reused from `<bundle>/cache/segments/<sha256>.mp4` (or
  `<output folder>/.chamfer-cache/segments` when no bundle directory is known),
  keyed by encode settings, resolved encoder identity, renderer, and the
  evaluated plans and media fingerprints of every frame in the chunk. Editing
  one clip re-encodes only the affected chunks; changing CRF, encoder, media,
  or timeline content invalidates the affected entries. Cache entries are
  immutable and safe to delete at any time. JSON export output reports
  `segments_total`, `segments_reused`, and `segments_encoded` (0 for
  non-chunked exports), and human output prints a `segments:` line for chunked
  exports. Warm exports are byte-identical to cold exports with a deterministic
  encoder such as `--encoder software` (`libx264`) and `--renderer cpu`; see
  [benchmarks/m6-segments.md](benchmarks/m6-segments.md).
- Every export (CLI, agent tools, variants, quick) writes
  `export_manifest.json` beside the output: source bundle `revision`, a SHA-256
  of the rendered timeline, SHA-256 hashes of referenced asset descriptors, the
  export settings, the output size/SHA-256 and dimensions, and the QC summary
  (ADR-021). Check an output later with:

  ```powershell
  chamfer verify MyFirst.chamfer --export MyFirst.mp4
  chamfer verify MyFirst.chamfer --manifest MyFirst-dir\export_manifest.json --json
  ```

  `verify` needs no re-render and no FFmpeg. It passes when the output hash and
  size, timeline hash, and associated asset hashes match the manifest. It
  reports warnings (exit 0) when only the bundle revision advanced or the
  export's QC did not pass. It exits 1 when the output was modified, the
  timeline changed after the export, or a referenced asset descriptor changed.
  A folder holds one manifest, matching `qc_report.json`: the latest export in
  that folder owns it.
- QC threshold and finding details: [qc.md](qc.md).

## Agent tool parity, recipes, and workflow wrappers

Every tool listed by `chamfer tool list` runs through the same agent bus as
HTTP, WebSocket, and MCP, so permissions, scopes, locks, audit rows, receipts,
and undo history match. These commands accept `--actor NAME` (default `cli`)
and `--mode read_only|suggest|edit|autopilot` (default `autopilot`); `--json`
prints the `{ok, tool, revision, data}` envelope.

| Command | What it does |
|---|---|
| `tool list [--query TEXT] [--mode MODE]` | List every agent tool with its title, class, read-only/destructive hints, and (with `--mode`) whether the mode enables it plus a human reason. |
| `tool schema <TOOL>` | Print the tool's JSON Schema descriptor (`name`, `description`, `inputSchema`). |
| `tool call <BUNDLE> <TOOL> [--args JSON \| --args-file FILE]` | Call any agent tool through the shared permission and op bus. `--args-file -` reads stdin; the command prints the tool envelope. |
| `tool batch <BUNDLE> --file FILE` | Run a sequential, non-atomic batch of tool calls from a JSON request (`--file -` reads stdin). Calls run in order through the shared permission/audit/lock path; successful calls stay committed if a later call fails. Prints the batch envelope and exits 1 when any call fails or is skipped (ADR-023; see [mcp-setup.md](mcp-setup.md#batched-tool-calls)). |
| `recipe list` | List built-in skill recipes and what they do. |
| `recipe run <BUNDLE> <RECIPE> [--options JSON \| --options-file FILE] [--force] [--wait]` | Run a built-in recipe through the op bus; `--wait` polls render jobs queued by the recipe and reports them under `waited_jobs`. |
| `analysis start <BUNDLE> [--asset A] [--kinds LIST] [--engine E] [--model-path P] [--text T] [--payload JSON] [--queue-only] [--refresh]` | Run or queue content-hash-cached analysis (`transcript`, `silence`, `scenes`, `beats`, `subjects`). |
| `analysis status <BUNDLE> [--asset A] [--job-key KEY]` | List analysis jobs or show one job with its state. |
| `analysis cancel <BUNDLE> --job-key KEY` | Cancel a queued or interrupted analysis job. |
| `captions export <BUNDLE> [--format srt\|vtt] [-o FILE]` | Export timeline captions to a file, or print them to stdout when `-o` is omitted. |
| `captions import <BUNDLE> <FILE> [--append] [--style PRESET\|JSON]` | Import SRT/VTT captions as an undoable batch (replaces existing captions unless `--append`). |
| `jobs list <BUNDLE>` / `jobs status <BUNDLE> <JOB_ID>` / `jobs cancel <BUNDLE> <JOB_ID>` / `jobs wait <BUNDLE> <JOB_ID>` | Inspect, cancel, or wait for durable render jobs. |
| `variants <BUNDLE> --output-dir DIR [--basename NAME] [--presets LIST] [--scale N] [--focus-x N] [--focus-y N] [--crf N] [--preset NAME] [--target-lufs N] [--true-peak-db N] [--wait]` | Queue 16:9/9:16/1:1/4:5 exports with cover reframing; `--presets` is a comma list of ratio names. |
| `loudness <BUNDLE> [--target-lufs N] [--true-peak-db N]` | Measure EBU R128 integrated loudness, true peak, per-bus levels, and gain-to-target preview. |
| `relink <BUNDLE> [--asset ID --path FILE] [--folder DIR] [--dry-run]` | List missing media, relink one asset, or scan a folder for matching file names. |
| `reference fetch <BUNDLE> <URL> --yes [--title T] [--rating N] [--tag TAG ...] [--summary S] [--yt-dlp PATH] [--timeout-secs N]` | Opt-in reference metadata fetch: one explicit external `yt-dlp --dump-single-json` call with a hard timeout and bounded output, then stores the metadata through `add_reference`. Refuses without `--yes`; no download, no media copy, no background network. |

`recipe run` supports two additional recipes from the creator-workflow pilot:
`directing` (options `camera`, `mood`, `text`, `text_preset`; applies the
`layered-paper` presets to unlocked video clips and skips `regen_locked`
clips) and `cover` (options `time`/`time_ticks`, optional `text`,
`text_preset`, `width`, `height`, `output`; exports a deterministic still and
returns its digest in `cover_still`). `filler-cut` accepts `pacing_profile`
(`tight`, `natural`, `conversational`) and writes
`artifacts/cut-receipt-<revision>.json`. Brand kit, review notes, future
rules, references, and clip regen locks are read with `project_inspect` and
written with `op_apply` ops such as `set_brand_kit`, `add_review_note`,
`resolve_review_note`, `add_future_rule`, `add_reference`, `rate_reference`,
`set_taste_summary`, and `set_clip_regen_lock`.

```powershell
chamfer --json tool list
chamfer tool call Demo.chamfer project_summary --json
chamfer recipe run Demo.chamfer rough-cut --options '{"asset_id":"asset-1","duration":"5s"}' --json
chamfer variants Demo.chamfer --output-dir variants --presets 9:16,1:1 --wait --json
```

The desktop command palette's **Copy CLI** button emits the same
`chamfer tool call "<bundle>" <tool> --args '<json>' --actor <name> --mode <mode>`
form (and **Copy MCP** emits the matching JSON-RPC `tools/call` request) for
the action that just ran; see [command-palette.md](command-palette.md).

- Tool schemas are the same descriptors MCP exposes via `tools/list`; see
  [mcp-setup.md](mcp-setup.md) and [shortform-workflows.md](shortform-workflows.md).

### One-command short: `chamfer quick`

`quick` takes a folder of rushes plus an optional music track and brief and runs
the whole short-form pipeline in one command: import, analysis, the `shortform`
recipe, caption export, loudness, the vertical render, aspect-ratio variants,
and QC. It writes `quick_report.json` next to the outputs; `--json` prints the
same report. `--plan` is deterministic and read-only (no files, no FFmpeg).

```powershell
# Inspect the plan without touching disk
chamfer quick C:\footage\rushes --name "My Short" --plan

# Run it and print the report
chamfer quick C:\footage\rushes --name "My Short" --music C:\audio\bed.wav --json
```

| Flag | Default | Effect |
|---|---|---|
| `<RUSHES>` | (required) | Folder scanned recursively for video, audio, and `brief.txt`. |
| `--output-dir DIR` | `<rushes>/quick-output` | Output folder (bundle, renders, captions, reports). |
| `--music FILE` | first audio in rushes | Music bed; skipped when the rushes have no audio. |
| `--brief TEXT` / `--brief-file FILE` | `rushes/brief.txt` | Brief text used as the deterministic transcript when no whisper model is configured. |
| `--bundle PATH` | `<output-dir>/<slug>.chamfer` | Project bundle; an existing bundle is opened and extended. |
| `--name NAME` | `Quick Short` | Project name and file stem (slugified). |
| `--fps N` | `30` | Project frame rate. |
| `--duration TIME` | main rush (60s cap) | Cut length (`15s`, `1500ms`, `HH:MM:SS:FF`, or ticks). |
| `--scale N` | `1.0` | Output scale relative to 1080x1920. |
| `--crf N` | `28` | H.264 constant rate factor (0-51). |
| `--presets LIST` | `16:9,1:1,4:5` | Comma-separated aspect-ratio variants. |
| `--style NAME` | `karaoke` | Caption style preset. |
| `--focus-x N` / `--focus-y N` | `0.5` / `0.5` | Cover-reframe focus. |
| `--duck-db N` | `-12` | Music sidechain ducking depth. |
| `--target-lufs N` / `--true-peak-db N` | `-14` / `-1` | Loudness normalization targets. |
| `--plan` | off | Print the deterministic plan only. |
| `--actor NAME` / `--mode MODE` | `cli` / `autopilot` | Actor recorded in audit and undo history. |

Outputs: `<slug>-vertical.mp4`, `<slug>-vertical-<label>.mp4` per preset,
`<slug>-vertical.srt` / `.vtt`, `qc_report.json`, `quick_report.json`, and the
`<slug>.chamfer` bundle. The desktop app exposes the same workflow through the
always-visible **Quick** button. Details:
[shortform-workflows.md](shortform-workflows.md#one-command-chamfer-quick-m6-14).

## Version, onboarding, and diagnostics

| Command | What it does |
|---|---|
| `version [--json]` | Print name, version, build commit, model schema version, target, profile, license, and FFmpeg detection/version. |
| `setup check [--json] [--require]` | Check FFmpeg/ffprobe paths and versions, local install dir, hardware encoder probes, selected auto encoder, and hints. `--require` exits non-zero when FFmpeg is missing. |
| `setup ffmpeg [--install-dir DIR] [--url URL] [--archive FILE] [--from-dir DIR] [--use-system] [--sha256 HEX] [--force] [--json]` | Install FFmpeg/ffprobe into `%LOCALAPPDATA%\Chamfer\ffmpeg` (or `--install-dir`) by download, archive extraction, local folder copy, or copying the system install. |
| `setup mcp --client claude\|cursor\|vscode [--print] [--config-file FILE] [--project PATH] [--server PATH] [--name NAME] [--width N] [--height N] [--fps N] [--actor NAME] [--mode MODE] [--token TOKEN] [--allowlist DIR ...] [--json]` | Print (`--print`) or merge into the client's standard config a ready-to-run MCP stdio server entry for `chamferd`. Other existing servers and settings are preserved; invalid existing JSON is never overwritten. See [mcp-setup.md](mcp-setup.md#one-command-client-setup-chamfer-setup-mcp). |
| `setup agent --client claude-code\|codex\|gemini\|opencode\|cursor\|vscode\|claude-desktop [--print] [--write] [--config-file FILE] [--bin-dir DIR] [--project PATH] [--server PATH] [--name NAME] [--width N] [--height N] [--fps N] [--actor NAME] [--mode MODE] [--token TOKEN] [--allowlist DIR ...] [--json]` | Detect a CLI/desktop agent (binary, version line, credential presence), print or merge only the `chamfer` MCP entry, and report a paste-ready connect prompt plus the skill path. Print-only by default; `codex`/`opencode` are snippet-only and never written. Malformed config is refused without writing. See [mcp-setup.md](mcp-setup.md#cli-agent-onboarding-chamfer-setup-agent). |
| `setup whisper [--model NAME] [--dir DIR] [--model-path FILE] [--from-file FILE] [--download] [--url URL] [--force] [--require] [--json]` | Find an installed whisper.cpp ggml model (`--model-path`, `CHAMFER_WHISPER_MODEL`, or `%LOCALAPPDATA%\Chamfer\whisper\ggml-<model>.bin`), install a local model with `--from-file`, or download with `--download` (default model `base.en`). When missing, prints concrete setup and `CHAMFER_WHISPER_MODEL` hints; `--require` exits non-zero when missing. |
| `doctor [--json]` | Health report with pass/warn/fail checks for `ffmpeg` (required), `whisper`, `mcp_daemon`, and `environment` overrides, plus hints. Exits 0 when required checks pass (warnings allowed) and 1 with the report on stdout when FFmpeg is missing. |

### Onboarding examples

```powershell
# MCP client config: print, then write
chamfer setup mcp --client claude --print
chamfer setup mcp --client vscode --project C:\work\MyVideo.chamfer

# Whisper model: find, copy, or download, then activate
chamfer setup whisper
chamfer setup whisper --from-file C:\models\ggml-base.en.bin
chamfer setup whisper --download
$env:CHAMFER_WHISPER_MODEL = "$env:LOCALAPPDATA\Chamfer\whisper\ggml-base.en.bin"

# Environment health (exit code 0 = healthy/degraded, 1 = unhealthy)
chamfer doctor
chamfer --json doctor
```

FFmpeg lookup order and install details:
[windows-install.md](windows-install.md#ffmpeg-setup-check-and-downloader).

## Environment variables

| Variable | Effect |
|---|---|
| `CHAMFER_FFMPEG` | Explicit `ffmpeg` executable path (highest priority) |
| `CHAMFER_FFPROBE` | Explicit `ffprobe` executable path |
| `CHAMFER_FFMPEG_DIR` | Directory containing `ffmpeg` and `ffprobe` |
| `CHAMFER_WHISPER_MODEL` | Explicit whisper.cpp ggml model file used for transcript analysis |
| `CHAMFER_WHISPER_BIN` | Explicit whisper.cpp CLI binary (`whisper-cli`) |
| `CHAMFER_GIT_COMMIT` | Build-time override for the commit stamped into `version` (used by packaging) |

## End-to-end example

```powershell
chamfer init Demo.chamfer --name "Demo" --fps 30 --width 1080 --height 1920
chamfer import Demo.chamfer C:\media\clip.mp4 --kind video
chamfer add-clip Demo.chamfer --track V1 --asset asset-1 --start 0s --duration 5s --clip-id c1
chamfer add-clip Demo.chamfer --track A1 --asset asset-1 --start 0s --duration 5s --clip-id a1
chamfer caption-add Demo.chamfer --text "Hello" --start 0.5s --end 3s
chamfer render-frame Demo.chamfer --time 1s -o preview.png
chamfer export Demo.chamfer -o Demo.mp4
chamfer qc Demo.chamfer --export Demo.mp4 --fail-on-error
```

Use the same machine-readable surface with `--json`:

```powershell
chamfer --json inspect Demo.chamfer
chamfer --json export Demo.chamfer -o Demo.mp4 --encoder software --renderer cpu
```

## Related docs

- [getting-started.md](getting-started.md) — first project to first export
- [mcp-setup.md](mcp-setup.md) — agent/MCP setup and tool list
- [skills/README.md](skills/README.md) — built-in recipes
- [troubleshooting.md](troubleshooting.md) — fixes for common failures
