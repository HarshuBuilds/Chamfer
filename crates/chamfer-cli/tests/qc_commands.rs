use chamfer_cli::{try_execute_args, CliError};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(args: &[&str]) -> Result<String, CliError> {
    let mut full = vec!["chamfer".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    try_execute_args(full)
}

fn run_json(args: &[&str]) -> Value {
    let mut full = vec!["chamfer".to_owned(), "--json".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    let output = try_execute_args(full).expect("command should succeed");
    serde_json::from_str(&output).expect("output should be valid JSON")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn init_small(dir: &tempfile::TempDir) -> PathBuf {
    let bundle = dir.path().join("Qc.chamfer");
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "Qc",
        "--fps",
        "10",
        "--width",
        "160",
        "--height",
        "90",
    ])
    .expect("init");
    bundle
}

#[test]
fn qc_command_reports_empty_timeline_and_writes_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let report = dir.path().join("report.json");
    let json = run_json(&[
        "qc",
        path_str(&bundle),
        "--report",
        path_str(&report),
        "--no-frames",
        "--no-audio",
    ]);
    assert_eq!(json["passed"], false);
    assert_eq!(json["summary"]["errors"], 1);
    assert_eq!(json["report_path"], path_str(&report));
    assert!(json["human_summary"]
        .as_str()
        .unwrap_or_default()
        .contains("QC FAIL"));
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&report).expect("report")).expect("json");
    assert_eq!(written["findings"][0]["code"], "empty_timeline");
    assert_eq!(written["schema_version"], 1);

    let err = run(&[
        "qc",
        path_str(&bundle),
        "--report",
        path_str(&report),
        "--no-frames",
        "--no-audio",
        "--fail-on-error",
    ])
    .expect_err("fail-on-error must fail on an empty timeline");
    assert!(err.to_string().contains("QC failed"));
}

#[test]
fn export_runs_qc_and_writes_report_on_cli() {
    if !ffmpeg_available() {
        eprintln!("skipping CLI QC export test: ffmpeg/ffprobe not found");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let source = dir.path().join("source.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=10:duration=1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            path_str(&source),
        ])
        .status()
        .expect("ffmpeg");
    assert!(status.success());
    let imported = run_json(&[
        "import",
        path_str(&bundle),
        path_str(&source),
        "--duration",
        "1s",
        "--kind",
        "video",
    ]);
    let asset_id = imported["asset"]["id"].as_str().expect("asset id");
    run(&[
        "add-clip",
        path_str(&bundle),
        "--track",
        "V1",
        "--asset",
        asset_id,
        "--start",
        "0s",
        "--duration",
        "1s",
        "--clip-id",
        "c1",
    ])
    .expect("add-clip");

    let output = dir.path().join("out.mp4");
    let exported = run_json(&["export", path_str(&bundle), "--output", path_str(&output)]);
    assert_eq!(exported["qc"]["passed"], true, "export qc: {exported}");
    let report_path = dir.path().join("qc_report.json");
    assert_eq!(exported["qc_report"], path_str(&report_path));
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(&report_path).expect("qc_report.json"))
            .expect("report json");
    assert_eq!(report["passed"], true);
    let checks = report["summary"]["checks_run"].as_array().expect("checks");
    for check in ["timeline", "captions", "frames", "export"] {
        assert!(
            checks.iter().any(|c| c == check),
            "missing check {check}: {checks:?}"
        );
    }

    // Verify the exported file explicitly through the qc command.
    let explicit = dir.path().join("explicit-qc.json");
    let qc = run_json(&[
        "qc",
        path_str(&bundle),
        "--export",
        path_str(&output),
        "--report",
        path_str(&explicit),
    ]);
    assert_eq!(qc["passed"], true, "explicit qc: {qc}");
    assert_eq!(qc["report_path"], path_str(&explicit));
    assert_eq!(qc["metrics"]["export"]["width"], 160);
    assert_eq!(qc["metrics"]["export"]["height"], 90);
    assert!(explicit.is_file());

    // Human-readable output contains the summary line.
    let human = run(&[
        "qc",
        path_str(&bundle),
        "--export",
        path_str(&output),
        "--report",
        path_str(&explicit),
    ])
    .expect("human qc");
    assert!(human.contains("QC PASS"));
    assert!(human.contains("report:"));
}
