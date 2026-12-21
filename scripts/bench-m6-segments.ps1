# M6-16 segment cache benchmark: builds and runs the release example.
# Exits non-zero if reuse counts or byte equality fail.
$ErrorActionPreference = "Stop"
cargo build --release -p chamfer --example m6_segments_bench
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& "$PSScriptRoot\..\target\release\examples\m6_segments_bench.exe"
exit $LASTEXITCODE
