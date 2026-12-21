# M6-16 export segment cache benchmark

Measured on Windows 11 (date 2026-12-21) with a release build of the benchmark
example, FFmpeg `libx264` (software encoder), and the CPU compositor:

```powershell
powershell -NoProfile -File scripts\bench-m6-segments.ps1
# or: cargo run --release -p chamfer --example m6_segments_bench
```

Fixture: 1920x1080 at 30 fps, 6 seconds (180 frames) split into three 60-frame
clips from one 3-second generated source, exported with `--chunk-frames 60`,
CRF 28, software encoder, CPU renderer. QC is disabled in the benchmark so the
numbers isolate the segment cache; audio mixing, concatenation, QC, and manifest
writing are not cached (ADR-022).

| Benchmark | Result | Target | Status |
|---|---|---|---|
| cold export (3 chunks) | 8460 ms (3 encoded, 0 reused) | 3 encoded, 3 total | PASS |
| repeat export | 520 ms (0 encoded, 3 reused, byte-identical: yes) | 3 reused, 0 encoded, byte-identical | PASS |
| one-segment change export | 16489 ms (1 encoded, 2 reused) | 2 reused, 1 encoded | PASS |
| fresh cold export (modified) | 19255 ms (3 encoded, 0 reused, equal: yes) | byte-identical to warm modified | PASS |

A one-segment change (grading only the middle clip) re-encodes one chunk and
reuses the other two; its output is byte-identical to a fresh cold export of
the modified project. Wall-clock on this host varied between runs; the
`scripts/bench-m6-segments.ps1` verdict is based on reuse counts and byte
equality, not on a fixed millisecond target.

## Verification

- `cargo run --release -p chamfer --example m6_segments_bench` — all four rows
  PASS.
- `cargo test -p chamfer-render --test m6_segments` — 2 passed (cold/warm byte
  equality and QC equality, one-segment reuse, CRF and media invalidation,
  non-chunked zero stats, hidden cache fallback, cancellation leaving finished
  chunks cached and no temp files).
- `cargo test -p chamfer-render --lib segment_cache` — 3 passed (plan hashing,
  key invalidation, cache directory selection).
- `cargo test -p chamfer-cli --test m6_segments` — 1 passed (CLI chunked export
  reuses `<bundle>/cache/segments` and reports segment stats).
