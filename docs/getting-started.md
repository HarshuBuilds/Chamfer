# Getting started — first project to first export

This guide takes a new Windows user from a clean machine to a playable MP4
using the headless CLI, with the desktop app and agent surfaces linked along
the way. The same walkthrough is used by the alpha onboarding check.

## 1. Install Chamfer

Choose one:

- **Portable ZIP** — download `chamfer-<version>-windows-x64.zip`, verify
  `SHA256SUMS.txt`, extract it anywhere, and run `chamfer.exe` or
  `chamferd.exe` from that folder. See
  [windows-install.md](windows-install.md#portable-zip).
- **MSI (per-user, no admin)** — install `chamfer-<version>-windows-x64.msi`;
  binaries land in `%LOCALAPPDATA%\Chamfer`. See
  [windows-install.md](windows-install.md#msi-per-user-no-admin-required).
- **From source** — Rust stable + FFmpeg/ffprobe on `PATH`:

  ```powershell
  cargo build --release -p chamfer -p chamferd
  ```

  The binaries are `target\release\chamfer.exe` and
  `target\release\chamferd.exe`.

## 2. Make sure FFmpeg is available

Chamfer drives FFmpeg/ffprobe as sidecars and never requires an account.

```powershell
chamfer setup check
```

If it reports `ffmpeg` missing, run the built-in downloader (Gyan.dev
essentials build, installed to `%LOCALAPPDATA%\Chamfer\ffmpeg`):

```powershell
chamfer setup ffmpeg
chamfer setup check --require
```

Offline or behind a firewall? Copy an existing FFmpeg install or use an
archive you already downloaded:

```powershell
chamfer setup ffmpeg --use-system
chamfer setup ffmpeg --from-dir C:\tools\ffmpeg\bin
chamfer setup ffmpeg --archive C:\Downloads\ffmpeg-release-essentials.zip
```

Chamfer searches, in order: `CHAMFER_FFMPEG` / `CHAMFER_FFPROBE` overrides,
`CHAMFER_FFMPEG_DIR`, `%LOCALAPPDATA%\Chamfer\ffmpeg` (and its `bin` folder),
an `ffmpeg` folder next to the executable, then `PATH`. Details and options:
[windows-install.md](windows-install.md#ffmpeg-setup-check-and-downloader).

Already have a folder of rushes, a music track, and a brief? Skip ahead:

```powershell
chamfer quick C:\footage\rushes --name "My Short"
```

`quick` imports, analyzes, cuts, captions, ducks, normalizes, reframes, renders
variants, runs QC, and writes `quick_report.json` in one command. See
[shortform-workflows.md](shortform-workflows.md#one-command-chamfer-quick-m6-14).

Confirm the build and environment health:

```powershell
chamfer version --json
chamfer doctor
```

`chamfer doctor` checks FFmpeg (required), whisper, the `chamferd` MCP daemon,
and environment overrides, printing hints for anything missing; it exits
non-zero when FFmpeg is unavailable. If you want local speech-to-text instead
of brief-text word timing, install a whisper model with
`chamfer setup whisper --download` and set `CHAMFER_WHISPER_MODEL` as the
hint shows.

## 3. Create a project and import media

```powershell
# Create a 1080x1920 (9:16) 30 fps project bundle
chamfer init MyFirst.chamfer --name "My First Cut" --fps 30 --width 1080 --height 1920

# Import a video file (stored by reference; never copied into the bundle)
chamfer import MyFirst.chamfer C:\media\clip.mp4 --kind video
```

`import` prints the new asset id (for example `asset-1`). Use that id in the
next commands (or use `--json` and read `asset.id`).

## 4. Build a timeline

Add a video clip on `V1`. If the source has audio, add an audio clip on `A1`
pointing at the same asset so the audio is mixed into the export:

```powershell
chamfer add-clip MyFirst.chamfer --track V1 --asset asset-1 --start 0s --duration 5s --clip-id clip-1
chamfer add-clip MyFirst.chamfer --track A1 --asset asset-1 --start 0s --duration 5s --clip-id audio-1
```

Optional polish on the same timeline:

```powershell
# Caption over 0.5s..3.5s (key=value style pairs avoid JSON quoting issues in PowerShell 5.1)
chamfer caption-add MyFirst.chamfer --text "My first Chamfer cut" --start 0.5s --end 3.5s --style-param preset=karaoke

# Fade/slide a clip or add an effect
chamfer effect-add MyFirst.chamfer --clip clip-1 --kind opacity --param opacity=1.0
```

Check what the timeline contains at any point:

```powershell
chamfer inspect MyFirst.chamfer
```

Every edit is an undoable batch: `chamfer undo MyFirst.chamfer` and
`chamfer redo MyFirst.chamfer`.

## 5. Preview and export

```powershell
# One PNG preview frame through the same evaluator used by export
chamfer render-frame MyFirst.chamfer --time 1s --output preview.png

# Export H.264/AAC MP4 (runs QC and writes qc_report.json + export_manifest.json next to the output)
chamfer export MyFirst.chamfer --output MyFirst.mp4
```

`export` prints frame count, dimensions, bytes, and the QC summary. Verify the
result independently if you want:

```powershell
chamfer qc MyFirst.chamfer --export MyFirst.mp4 --fail-on-error
chamfer verify MyFirst.chamfer --export MyFirst.mp4
```

`verify` checks the output's size and SHA-256, the timeline and asset hashes,
and the recorded QC against `export_manifest.json` without re-rendering; it
exits 1 if the MP4 was modified or the timeline changed after the export
(ADR-021).

If FFmpeg or the GPU driver gives you trouble, the explicit fallbacks are:

```powershell
chamfer export MyFirst.chamfer --output MyFirst.mp4 --encoder software
chamfer export MyFirst.chamfer --output MyFirst.mp4 --renderer cpu --encoder software
```

Output is published atomically: a failed or cancelled export never leaves a
partial MP4 at the output path.

## 6. Open the desktop app (optional)

`chamfer.exe` with no arguments launches the egui desktop app. You can point
it at a project and let it create one if needed:

```powershell
chamfer.exe --gui --project MyFirst.chamfer --name "My First Cut" --width 1080 --height 1920 --fps 30 --create
```

The desktop app uses the same engine, command bus, op history, and export
pipeline as the CLI. The top bar's **Quick** button runs the one-command
short-form workflow from a rushes folder (see
[shortform-workflows.md](shortform-workflows.md#one-command-chamfer-quick-m6-14)).
It can also start an embedded local server for an agent
(`--port`, `--agent name:mode:token:allowlist`), and the M3 demo
([docs/demos/m3-gate.md](demos/m3-gate.md)) shows human + agent co-editing.

## 7. Let an agent drive the same project (optional)

Start the headless daemon in MCP stdio mode:

```powershell
chamferd.exe --mcp-stdio --project MyFirst.chamfer --actor my-agent:edit:dev-token:C:\media
```

Point an MCP client at that command (see [mcp-setup.md](mcp-setup.md), or
generate the client entry with
`chamfer setup mcp --client claude --project MyFirst.chamfer`), then call
tools such as `project_summary`, `media_import`, `op_preview`,
`op_apply`, `recipe_run`, `render_start`, and `job_status`. Every tool call
goes through the same typed op bus, receipts, permissions, audit log, and undo
history as the CLI.

## 8. Use a built-in skill (optional)

Recipes are deterministic plans of typed ops exposed as MCP `prompts` and the
`recipe_run` tool. For example, `caption`, `vertical-reframe`, `music-duck`,
`rough-cut`, `silence-cut`, `beat-sync`, `filler-cut`, `qc-deliver`, and the
end-to-end `shortform` recipe. See [docs/skills/README.md](skills/README.md)
and the short-form guide [shortform-workflows.md](shortform-workflows.md).

## What next?

- **CLI reference:** [cli-reference.md](cli-reference.md)
- **MCP setup for agents:** [mcp-setup.md](mcp-setup.md)
- **Built-in skills:** [docs/skills/README.md](skills/README.md)
- **Short-form workflows:** [shortform-workflows.md](shortform-workflows.md)
- **Quality control and `qc_report.json`:** [qc.md](qc.md)
- **Offline media / relink:** [relink.md](relink.md)
- **Crash recovery and atomic export:** [recovery.md](recovery.md)
- **Depth (M6):** [branches](branches.md) · [locks](locks.md) · [keyframe curves](keyframe-curves.md) · [color grading](color-grading.md) · [audio DSP](audio-dsp.md) · [interchange](interchange.md) · [plugin SDK](plugin-sdk.md) · [visual search](visual-search.md) · [platforms](platforms.md) · [alternate frontend](alternate-frontend.md)
- **Windows packaging / FFmpeg setup:** [windows-install.md](windows-install.md)
- **Troubleshooting:** [troubleshooting.md](troubleshooting.md)
- **Windows QA matrix (alpha):** [qa/windows-alpha.md](qa/windows-alpha.md)
