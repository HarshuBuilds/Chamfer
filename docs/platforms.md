# Platform builds and parity (M6-06)

## CI matrix

`.github/workflows/ci.yml` runs the `test` job on three operating systems:

- `ubuntu-latest` — FFmpeg installed with `apt-get install -y ffmpeg`.
- `macos-latest` — FFmpeg installed with `brew install ffmpeg`.
- `windows-latest` — FFmpeg installed with `choco install ffmpeg -y --no-progress`.

Each job installs the stable Rust toolchain, runs the cross-platform smoke test
(`cargo test -p chamfer --test m6_cross_platform`), then `cargo test --workspace`.
`fmt`, `clippy`, and `cargo-deny` jobs run on `ubuntu-latest`.

## Core edit/export smoke test

`apps/chamfer/tests/m6_cross_platform.rs` exercises the engine directly on
every OS:

1. Generates a 1 s 160x90 30 fps H.264 clip with FFmpeg (`testsrc`).
2. Creates a `.chamfer` bundle, applies `AddAsset` + `AddClip` through the op
   bus, and checks the revision advanced.
3. Exports the sequence with the shared `FrameRenderer`/`export_mp4` path and
   checks the output exists, is larger than 1 KB, and contains about 30 frames.
4. Reopens the bundle and verifies the clip is durable.

The test skips cleanly when `ffmpeg`/`ffprobe` are absent locally; CI installs
FFmpeg so the test runs for real on Linux, macOS, and Windows.

## Notes

- Media paths use `resolve_asset_path`: relative paths resolve against the
  bundle directory, absolute paths are used as-is. Both separators are handled
  by `std::path`, and tests compare path fragments in a separator-agnostic way.
- Desktop shell (`eframe`/wgpu) compiles on all three platforms; CI runs the
  workspace library and integration tests on each OS.
- FFmpeg sidecar discovery checks local app-data folders, next to the binary,
  and `PATH`; `chamfer setup check --require` reports what is missing.
