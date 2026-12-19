# M5-03 performance gate: builds and runs the release benchmark example.
# Exits non-zero if any recorded target misses.
$ErrorActionPreference = "Stop"
cargo build --release -p chamfer --example m5_bench
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& "$PSScriptRoot\..\target\release\examples\m5_bench.exe"
exit $LASTEXITCODE
