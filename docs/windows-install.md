# Windows packaging and FFmpeg setup (M5-05)

Chamfer for Windows ships as a portable ZIP and a per-user MSI. Both contain
`chamfer.exe` (desktop UI + CLI) and `chamferd.exe` (headless daemon). FFmpeg
is **not** bundled by default because FFmpeg builds have their own license
terms; use the built-in setup check and downloader instead.

## Install

### Portable ZIP

1. Download `chamfer-<version>-windows-x64.zip` and the sibling
   `SHA256SUMS.txt`.
2. Verify: `certutil -hashfile chamfer-<version>-windows-x64.zip SHA256` and
   compare with `SHA256SUMS.txt`.
3. Extract anywhere (for example `C:\Tools\Chamfer`).
4. Run `setup-ffmpeg.cmd` once. It checks for FFmpeg and, when missing, runs
   `chamfer.exe setup ffmpeg` to install FFmpeg into
   `%LOCALAPPDATA%\Chamfer\ffmpeg`. The app discovers that folder automatically
   (no PATH changes or admin rights required).
5. Launch `chamfer.exe` for the desktop UI, or run `chamfer.exe version` /
   `chamfer.exe setup check` from a terminal.

### MSI (per-user, no admin required)

```powershell
msiexec /i chamfer-<version>-windows-x64.msi /qn
# or double-click the MSI; installs to %LOCALAPPDATA%\Chamfer
```

The MSI installs the executables, docs, licenses, version files,
`setup-ffmpeg.cmd`, and a Start-menu shortcut. After install:

```powershell
& "$env:LOCALAPPDATA\Chamfer\chamfer.exe" setup ffmpeg
& "$env:LOCALAPPDATA\Chamfer\chamfer.exe" setup check --require
```

Uninstall from Settings → Apps → Chamfer, or
`msiexec /x chamfer-<version>-windows-x64.msi /qn`.

## FFmpeg setup check and downloader

```powershell
chamfer setup check            # human summary; exits 0 even when missing
chamfer setup check --require  # exits non-zero when FFmpeg is missing
chamfer --json setup check     # machine-readable report
chamfer setup ffmpeg           # download Gyan essentials ZIP and install locally
chamfer setup ffmpeg --install-dir D:\Tools\ChamferFfmpeg
chamfer setup ffmpeg --from-dir C:\ffmpeg\bin      # copy local binaries instead
chamfer setup ffmpeg --archive C:\Downloads\ffmpeg.zip --sha256 <hex>
chamfer setup ffmpeg --url https://mirror.example/ffmpeg.zip --sha256 <hex>
chamfer setup ffmpeg --use-system                  # copy ffmpeg/ffprobe from PATH
chamfer setup ffmpeg --force                       # reinstall/overwrite
```

- `setup check` reports `ffmpeg_path`, `ffprobe_path`, versions, the auto
  H.264 encoder (`h264_qsv`/`h264_nvenc`/`h264_amf` hardware when usable,
  otherwise `libx264`), and per-candidate hardware probe results.
- Discovery order: `CHAMFER_FFMPEG`/`CHAMFER_FFPROBE`, `CHAMFER_FFMPEG_DIR`,
  user-local `%LOCALAPPDATA%\Chamfer\ffmpeg` (and `bin`), portable
  `ffmpeg\bin` / `ffmpeg` next to the executable, then `PATH`.
- The downloader accepts zip/tarballs extractable by Windows `tar` or
  PowerShell `Expand-Archive`, verifies optional `--sha256`, copies
  `ffmpeg.exe` and `ffprobe.exe` into the install folder, and validates them by
  running `-version`.
- `-FfmpegDir` on `scripts/package-windows.ps1` optionally embeds FFmpeg
  binaries in a custom portable ZIP (packager is responsible for FFmpeg license
  compliance). The MSI never bundles FFmpeg.

## Version info

```powershell
chamfer --version
chamfer version
chamfer --json version
chamferd --version
```

`chamfer version --json` includes app version, embedded build commit, model
schema version, target, build profile, license, and detected FFmpeg version.
Packages also contain `VERSION.txt` and `version.json`.

## Building the artifacts

Prerequisites: Rust stable, PowerShell, and WiX v5 for the MSI:

```powershell
dotnet tool install --global wix --version 5.0.2
powershell -NoProfile -File scripts\package-windows.ps1
```

Outputs in `dist/`:

- `chamfer-<version>-windows-x64.zip` (portable; optionally `-FfmpegDir`)
- `chamfer-<version>-windows-x64.msi` (per-user MSI from
  `packaging/windows/chamfer.wxs`)
- `SHA256SUMS.txt`

Useful flags: `-SkipBuild`, `-SkipZip`, `-SkipMsi`, `-Version <semver>`,
`-OutDir <dir>`, `-KeepStage`.

## Troubleshooting and QA

- Getting started (first project to first export): [getting-started.md](getting-started.md)
- CLI reference: [cli-reference.md](cli-reference.md)
- Common failures and diagnostics: [troubleshooting.md](troubleshooting.md)
- Recorded Windows QA matrix (GPU/QSV, CPU fallback, VFR, rotation, portrait,
  odd frame rates): [qa/windows-alpha.md](qa/windows-alpha.md)

## Clean Windows acceptance test

On a clean Windows machine (or a fresh user profile with no FFmpeg on PATH):

1. Verify the ZIP/MSI SHA-256 against `SHA256SUMS.txt`.
2. Install the MSI (`msiexec /i ... /qn`) or extract the portable ZIP.
3. Run `chamfer setup check` — reports `MISSING` with actionable hints.
4. Run `setup-ffmpeg.cmd` (or `chamfer setup ffmpeg`) — downloads and
   installs FFmpeg locally.
5. Run `chamfer setup check --require` — exit code 0 and an H.264 encoder shown.
6. Create and export a small project:

```powershell
chamfer init Demo.chamfer --width 320 --height 180 --fps 10
chamfer import Demo.chamfer clip.mp4
chamfer add-clip Demo.chamfer --track V1 --asset clip.mp4 --start 0s --duration 1s
chamfer export Demo.chamfer --output demo.mp4
chamfer setup check
```

Installing the MSI and running the packaged CLI/export flow is exercised by
`scripts/test-package-windows.ps1` (records the artifact hashes, MSI install,
version output, and setup check).
