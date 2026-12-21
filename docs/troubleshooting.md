# Troubleshooting

Start with the two diagnostics that capture the usual environment problems:

```powershell
chamfer version --json
chamfer setup check --json
chamfer doctor --json
```

`doctor` bundles FFmpeg, whisper, `chamferd`, and environment-override checks
with hints and exits non-zero when FFmpeg is missing. `setup check` reports the
discovered `ffmpeg`/`ffprobe` paths and versions, the local install folder,
hardware H.264 probes (QSV/NVENC/AMF), the selected auto encoder, and concrete
hints. For the full environment/QA matrix:

```powershell
powershell -NoProfile -File scripts\qa-windows.ps1
```

The matrix log is written to `target\qa-windows.txt`.

## Install and packaging

**`chamfer` or `chamferd` is not recognized**
The MSI installs to `%LOCALAPPDATA%\Chamfer` but does not modify `PATH` by
default. Use the full path, add the folder to `PATH`, or use the portable ZIP
and run the executables from the extracted folder. See
[windows-install.md](windows-install.md).

**SHA256 mismatch after download**
Re-download and verify against `SHA256SUMS.txt`. The file lists ZIP and MSI
hashes side by side. Do not run an archive that fails verification.

**SmartScreen or antivirus warning**
Alpha binaries are unsigned. Confirm the SHA256 and choose "More info → Run
anyway" on Windows if you trust the release artifact. Build from source if
your organization requires it.

**MSI install/uninstall issues**
The MSI is per-user and installs to `%LOCALAPPDATA%\Chamfer`; no admin rights
are needed. For a silent install log use:

```powershell
msiexec /i chamfer-0.1.0-windows-x64.msi /qn /l*v install.log
```

Then check `install.log` for the failing property/action. To uninstall, use
Apps & settings or `msiexec /x chamfer-0.1.0-windows-x64.msi /qn`.

## FFmpeg

**"ffmpeg" / "ffprobe" not found, or setup check fails**
Run `chamfer setup ffmpeg` (downloads Gyan essentials and installs to
`%LOCALAPPDATA%\Chamfer\ffmpeg`), or use an existing copy:

```powershell
chamfer setup ffmpeg --use-system
chamfer setup ffmpeg --from-dir C:\tools\ffmpeg\bin
chamfer setup check --require
```

Lookup order: `CHAMFER_FFMPEG` / `CHAMFER_FFPROBE`, `CHAMFER_FFMPEG_DIR`,
`%LOCALAPPDATA%\Chamfer\ffmpeg` and its `bin` folder, an `ffmpeg` folder next
to the executable, then `PATH`. The MSI never bundles FFmpeg for licensing
reasons; the portable ZIP can optionally include it via
`scripts\package-windows.ps1 -FfmpegDir`.

**Downloader fails behind a proxy or firewall**
Download the official archive in a browser, then install from the archive or
extracted folder:

```powershell
chamfer setup ffmpeg --archive C:\Downloads\ffmpeg-release-essentials.zip
# or, after extracting:
chamfer setup ffmpeg --from-dir C:\tools\ffmpeg-release-essentials\bin
```

Use `--sha256 <hex>` to pin a downloaded archive if you supply `--url`
yourself. Downloads and extraction use a temporary folder that is cleaned up
on failure; `--force` reinstalls an existing local install.

**`setup check` shows no hardware encoder**
QSV/NVENC/AMF depend on the GPU, driver, and FFmpeg build. `--encoder auto`
falls back to `libx264`; to force the software path:

```powershell
chamfer export project.chamfer -o out.mp4 --encoder software
```

If `--encoder hardware` fails with "no working hardware H.264 encoder is
available", use `auto` or `software`. If hardware encoding crashes or corrupts
output, update the GPU driver and retry `--encoder software`.

## GPU, compositor, and codec errors

**GPU / wgpu initialization fails (`GPU initialization failed`)**
The default `--renderer auto` falls back to the CPU reference compositor if
wgpu cannot initialize. Force it explicitly on machines with problematic GPU
drivers:

```powershell
chamfer export project.chamfer -o out.mp4 --renderer cpu --encoder software
chamfer render-frame project.chamfer --time 1s -o frame.png --renderer cpu
```

CPU and GPU compositing are covered by golden-frame tests; CPU is slower but
deterministic. Update your GPU driver if wgpu works but renders incorrectly.

**Preview and export disagree**
Both use the same evaluator (`FrameRenderer::render_at`). Preview/export
should agree exactly on CPU and within golden tolerance on GPU. Check you are
passing the same `--time` and that the project has no offline media.

**Export is slow or hits disk limits**
Use hardware encoding (`--encoder auto`, monitored via `setup check`), avoid
unnecessary 4K sources (v1 targets 1080p), and ensure enough free disk space
for temp WAV/chunks during export. Long agent renders are durable jobs:
poll `job_status` and use `job_cancel` if needed.

## Timeline, media, and QC

**Offline / missing media after moving files**
Render/export returns a typed `MissingMedia` error naming the asset and path;
CLI/JOBS fail without creating a partial output. Relink by explicit path or
searching a folder for matching file names (dry-run first), either in the
desktop UI ("Relink all") or with the `media_relink` tool. Applies as one
undoable batch. Full guide: [relink.md](relink.md).

**QC reports `no_audio` warning**
The timeline has video clips but no audio clip on `A1`. If the source has
audio, add it on `A1` (see [getting-started.md](getting-started.md)); if the
video is intentionally silent, the warning is informational and QC still
passes.

**QC fails with `black_frames` / `frozen_frames`**
Read `qc_report.json` next to the output (or the report path you passed). QC
samples frames through the same evaluator; `black_frames` means sampled luma
is below the threshold for too long, `frozen_frames` means consecutive
sampled frames are near-identical (both thumbnail mean and peak-cell diff
within the threshold). Check for an empty/black source, a wrong source range,
an opaque layer covering the canvas, or a genuinely static frame. Thresholds
and report fields are documented in [qc.md](qc.md).

**QC fails on audio clipping, true peak, loudness, or captions**
The report lists exact findings, time ranges, and metrics. Adjust gain/fades
and loudness normalization (or `--target-lufs` / `--true-peak-db`), then
re-export. `--fail-on-error` makes `chamfer qc` return a non-zero exit code.

**Export duration / A-V drift errors**
QC checks container vs expected duration, stream presence, and audio/video
length. Ensure audio clips have the intended duration on `A1` and that the
source actually has audio. VFR sources are normalized to the sequence frame
rate; rotation metadata is applied on decode.

**Odd frame rates / VFR / rotation behavior**
Rational rates (`24000/1001`, `30000/1001`, `25/1`, `60000/1001`) are
preserved exactly in export; frame counts use exact tick math. VFR sources are
normalized onto the sequence frame grid by FFmpeg's `fps` filter. Rotation
metadata is applied during decode so the output canvas is upright with no
rotation tag. See the recorded results in
[qa/windows-alpha.md](qa/windows-alpha.md).

**Export failed or app crashed mid-render**
Exports publish atomically: a failed/killed export leaves an existing output
intact and never publishes a partial MP4. Stale hidden temp files from a dead
export are cleaned at the start of the next export to the same path. Bundle
commits replay from `history/journal.json` on the next open; see
[recovery.md](recovery.md). Do not delete `history/journal.json` manually
while diagnosing — opening the bundle repairs it.

**`--json` output or paths with spaces**
Quote paths in PowerShell (`"C:\My Projects\clip.mp4"`). In actor specs,
separate multiple allowlist folders with `;` and quote the whole spec. Prefer
forward slashes or properly escaped backslashes in MCP client JSON.

**`error: key must be a string` from `--params`, `--style`, or `--transition-params`**
Windows PowerShell 5.1 strips embedded double quotes when forwarding arguments
to native executables, so JSON can arrive mangled. Use `--param key=value` /
`--style-param key=value` flags, escape the double quotes, or use a
JSON-aware client/MCP. Example: `--style-param preset=karaoke`.

## Agent / MCP issues

**`--mcp-stdio requires --project` or `MCP stdio needs an actor`**
Pass both:

```powershell
chamferd.exe --mcp-stdio --project My.chamfer --actor "agent:edit:dev-token:C:/work"
```

**`forbidden` or permission errors**
Check the actor mode (`read_only`, `suggest`, `edit`, `autopilot`), folder
allowlist, track/sequence restrictions, and scopes. In `suggest` mode only
`op_apply`/`recipe_run` are accepted as proposals; other writes are rejected.
See [mcp-setup.md](mcp-setup.md).

**MCP client cannot start the server / closes stdout**
Generate or repair the client entry with
`chamfer setup mcp --client claude|cursor|vscode --project C:\work\My.chamfer`
(or `--print` to inspect the JSON first; `--config-file` for a custom path).
Verify `chamferd.exe` path in the client config and run the same command
manually. Stderr carries startup errors (missing FFmpeg, invalid `--fps`,
unopenable project). JSON config needs escaped backslashes or forward slashes.
`chamfer doctor --json` reports whether `chamferd` was found next to `chamfer`
or in `%LOCALAPPDATA%\Chamfer`.

**Whisper model not found / captions fall back to brief text**
Run `chamfer setup whisper` to see where a model is expected and the exact
hints, `chamfer setup whisper --from-file C:\models\ggml-base.en.bin` to copy a
local ggml model (or `--download` to fetch `ggml-base.en.bin`), then set
`CHAMFER_WHISPER_MODEL` to the printed path (PowerShell:
`$env:CHAMFER_WHISPER_MODEL = "..."`). A whisper.cpp CLI (`whisper-cli`) must be
on `PATH` or set via `CHAMFER_WHISPER_BIN`; without either, transcript analysis
uses deterministic word timing from the `text` hint/brief.

**Agent edits are missing**
Check that the tool receipt is verified and inspect `<bundle>/logs/audit.jsonl`
for call results and revisions. A stale `base_revision` is rejected with
conflict details; re-read `timeline_get`/`project_summary` and retry. Use
`undo` to reverse the latest batch.

**`locked` (HTTP 409) or lease conflicts**
Another actor holds an active lease on the project, timeline, track, or clip.
Call `lock_list` to inspect owners and expiry, wait for the TTL to expire, or
have the owner call `lock_release`. Leases are released automatically when the
owning WebSocket disconnects. See [locks.md](locks.md).

**Branch merge rejected**
Branches replay their batches through the normal op bus against the current
main revision, so a merge can fail on stale revisions, overlapping ops, or
permissions just like `op_apply`. Re-read the timeline, refresh the branch with
`branch_apply`, and retry — there is no automatic conflict resolution. See
[branches.md](branches.md).

**Plugin or skill package not listed**
`plugin_list` only reports manifests that validated against schema version 1
from `<bundle>/plugins` and `./plugins`; check the manifest's `effects` and
`processor` names against [plugin-sdk.md](plugin-sdk.md). `skill_list` reads
packages from `<bundle>/skills`.

**Missing media in agent jobs**
Run `media_relink` with no arguments to list missing assets, then a dry-run
folder scan (`{"folder": "D:/rushes", "dry_run": true}`) before applying. See
[relink.md](relink.md).

## Collecting a bug report

Include:

1. Output of `chamfer version --json`, `chamfer setup check --json`, and
   `chamfer doctor --json`.
2. The command (or MCP tool call) and its exact error text / JSON output.
3. For export/QC issues: `qc_report.json` and the relevant ffprobe output.
4. For crashes/recovery: bundle structure and whether `history/journal.json`
   was present; do not attach private media or tokens.
5. For Windows issues: GPU driver version and `target\qa-windows.txt` when
   available.

Open an issue with these details at
<https://github.com/HarshuBuilds/Chamfer/issues> or use the feedback channel
in the alpha release notes.
