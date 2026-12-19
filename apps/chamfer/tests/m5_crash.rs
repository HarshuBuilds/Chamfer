//! M5-02 forced-kill tests for export: the published output must never be a
//! partial file, previous outputs survive, and a clean re-export works after a
//! crash mid-encode or mid-mux.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_chamfer");

fn run(args: &[&str], crash_export_at: Option<&str>) -> Output {
    let mut command = Command::new(BIN);
    command.args(args);
    command.env_remove("CHAMFER_TEST_CRASH_EXPORT_AT");
    command.env_remove("CHAMFER_TEST_CRASH_AT");
    if let Some(point) = crash_export_at {
        command.env("CHAMFER_TEST_CRASH_EXPORT_AT", point);
    }
    command.output().expect("chamfer binary should launch")
}

fn run_ok_json(args: &[&str]) -> Value {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let output = run(&full, None);
    assert!(
        output.status.success(),
        "command {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("stdout is valid JSON")
}

fn run_ok(args: &[&str]) {
    let output = run(args, None);
    assert!(
        output.status.success(),
        "command {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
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

fn setup_bundle(dir: &tempfile::TempDir, source: &Path) -> PathBuf {
    let bundle = dir.path().join("CrashExport.chamfer");
    run_ok(&[
        "init",
        path_str(&bundle),
        "--name",
        "CrashExport",
        "--fps",
        "10",
        "--width",
        "160",
        "--height",
        "90",
    ]);
    let imported = run_ok_json(&[
        "import",
        path_str(&bundle),
        path_str(source),
        "--duration",
        "1s",
        "--kind",
        "video",
    ]);
    let asset_id = imported["asset"]["id"]
        .as_str()
        .expect("asset id")
        .to_owned();
    run_ok(&[
        "add-clip",
        path_str(&bundle),
        "--track",
        "V1",
        "--asset",
        &asset_id,
        "--start",
        "0s",
        "--duration",
        "1s",
        "--clip-id",
        "c1",
    ]);
    bundle
}

fn hidden_temp_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("read dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with('.') && name.contains(".tmp."))
        .collect()
}

#[test]
fn forced_kill_during_export_never_publishes_partial_output() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg/ffprobe not on PATH");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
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
    let bundle = setup_bundle(&dir, &source);

    // Fresh output: every kill point before publication must leave no output at
    // the final path.
    for point in ["after_audio_mix", "mid_encode", "before_rename"] {
        let fresh = dir.path().join(format!("fresh-{point}.mp4"));
        let crashed = run(
            &["export", path_str(&bundle), "--output", path_str(&fresh)],
            Some(point),
        );
        assert!(
            !crashed.status.success(),
            "export should be killed at {point}: {crashed:?}"
        );
        assert!(
            !fresh.exists(),
            "partial output published at {point}: {}",
            fresh.display()
        );
        assert!(
            hidden_temp_files(dir.path())
                .iter()
                .any(|name| name.contains("fresh-")),
            "expected hidden temp artifact after kill at {point}"
        );
    }

    // Existing output: kills before publication preserve the previous file
    // byte-for-byte; a kill after publication leaves a complete new file.
    let output = dir.path().join("out.mp4");
    let first = run_ok_json(&["export", path_str(&bundle), "--output", path_str(&output)]);
    assert_eq!(first["qc"]["passed"], true, "first export: {first}");
    let previous = std::fs::read(&output).expect("previous output");
    assert!(!previous.is_empty());

    for point in ["after_audio_mix", "mid_encode", "before_rename"] {
        let crashed = run(
            &["export", path_str(&bundle), "--output", path_str(&output)],
            Some(point),
        );
        assert!(
            !crashed.status.success(),
            "export should be killed at {point}: {crashed:?}"
        );
        assert_eq!(
            std::fs::read(&output).expect("previous output intact"),
            previous,
            "previous output must be preserved after kill at {point}"
        );
    }

    let crashed = run(
        &["export", path_str(&bundle), "--output", path_str(&output)],
        Some("after_rename"),
    );
    assert!(
        !crashed.status.success(),
        "export should be killed at after_rename: {crashed:?}"
    );
    // The renamed file is complete and probeable even though QC writing was
    // interrupted.
    assert!(std::fs::metadata(&output).expect("renamed output").len() > 0);
    let qc = run_ok_json(&[
        "qc",
        path_str(&bundle),
        "--export",
        path_str(&output),
        "--report",
        path_str(&dir.path().join("after-rename-qc.json")),
    ]);
    assert_eq!(qc["passed"], true, "after_rename output qc: {qc}");

    // A clean re-export cleans stale hidden temp files and succeeds.
    let report = run_ok_json(&["export", path_str(&bundle), "--output", path_str(&output)]);
    assert_eq!(report["qc"]["passed"], true, "re-export: {report}");
    let leftovers: Vec<String> = hidden_temp_files(dir.path())
        .into_iter()
        .filter(|name| name.contains("out.mp4"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "stale temp files remain after clean export: {leftovers:?}"
    );
    assert!(output.is_file());
    assert!(dir.path().join("qc_report.json").is_file());
}
