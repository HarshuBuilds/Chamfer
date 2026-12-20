//! M6-15 export manifest and `chamfer verify` coverage.
//!
//! Every export writes `export_manifest.json` beside the output; `verify`
//! accepts an intact export, rejects a tampered output (exit 1) and rejects a
//! timeline changed after the export (exit 1).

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

/// Run a command that may exit non-zero with a printed report (`CliError::Exit`).
fn run_with_exit(args: &[&str]) -> (u8, String) {
    let mut full = vec!["chamfer".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    match try_execute_args(full) {
        Ok(output) => (0, output),
        Err(CliError::Exit { code, output }) => (code, output),
        Err(other) => panic!("unexpected error: {other}"),
    }
}

fn run_json_with_exit(args: &[&str]) -> (u8, Value) {
    let mut full = vec!["chamfer".to_owned(), "--json".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    match try_execute_args(full) {
        Ok(output) => (
            0,
            serde_json::from_str(&output).expect("exit-0 output should be JSON"),
        ),
        Err(CliError::Exit { code, output }) => (
            code,
            serde_json::from_str(&output).expect("exit output should be JSON"),
        ),
        Err(other) => panic!("unexpected error: {other}"),
    }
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

fn is_sha256_hex(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.len() == 64 && text.chars().all(|ch| ch.is_ascii_hexdigit()))
}

fn init_and_populate(dir: &tempfile::TempDir) -> (PathBuf, PathBuf, String) {
    let bundle = dir.path().join("Manifest.chamfer");
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "Manifest",
        "--fps",
        "10",
        "--width",
        "160",
        "--height",
        "90",
    ])
    .expect("init");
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
    let asset_id = imported["asset"]["id"]
        .as_str()
        .expect("asset id")
        .to_owned();
    run(&[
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
    ])
    .expect("add-clip");
    (bundle, source, asset_id)
}

#[test]
fn export_writes_manifest_and_verify_accepts_it() {
    if !ffmpeg_available() {
        eprintln!("skipping M6-15 manifest test: ffmpeg/ffprobe not found");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let (bundle, source, asset_id) = init_and_populate(&dir);
    let output = dir.path().join("out.mp4");
    let exported = run_json(&[
        "export",
        path_str(&bundle),
        "--output",
        path_str(&output),
        "--crf",
        "28",
    ]);
    let manifest_path = dir.path().join("export_manifest.json");
    assert_eq!(exported["manifest"], path_str(&manifest_path));
    assert!(
        manifest_path.is_file(),
        "export must write export_manifest.json"
    );
    assert!(output.is_file());

    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).expect("manifest"))
            .expect("manifest JSON");
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["kind"], "chamfer.export_manifest");
    assert!(manifest["revision"].as_u64().is_some_and(|rev| rev > 0));
    assert!(is_sha256_hex(&manifest["timeline"]["hash"]));
    assert_eq!(manifest["timeline"]["sequence_id"], "seq-1");
    assert_eq!(manifest["timeline"]["width"], 160);
    assert_eq!(manifest["timeline"]["height"], 90);
    assert_eq!(manifest["timeline"]["frame_rate"], "10/1");

    let assets = manifest["assets"].as_array().expect("assets");
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0]["id"], asset_id.as_str());
    assert_eq!(assets[0]["kind"], "video");
    assert!(is_sha256_hex(&assets[0]["hash"]));
    assert!(assets[0]["path"]
        .as_str()
        .is_some_and(|path| path.ends_with("source.mp4")));

    assert_eq!(manifest["settings"]["crf"], 28);
    assert_eq!(manifest["settings"]["encoder"], "auto");
    assert!(matches!(
        manifest["settings"]["renderer"].as_str(),
        Some("cpu" | "gpu")
    ));
    assert_eq!(manifest["settings"]["qc"], true);
    assert!(manifest["settings"]["range"].is_null());

    assert_eq!(manifest["output"]["file"], "out.mp4");
    assert_eq!(manifest["output"]["width"], 160);
    assert_eq!(manifest["output"]["height"], 90);
    assert_eq!(manifest["output"]["frames"], 10);
    assert!(is_sha256_hex(&manifest["output"]["sha256"]));
    let output_len = std::fs::metadata(&output).expect("output metadata").len();
    assert_eq!(manifest["output"]["bytes"], output_len);
    assert_eq!(manifest["qc"]["passed"], true);
    assert_eq!(manifest["qc"]["errors"], 0);
    let checks = manifest["qc"]["checks_run"].as_array().expect("checks_run");
    assert!(checks.iter().any(|check| check == "export"));

    // Verify by export path (manifest defaults beside it).
    let verify = run_json(&["verify", path_str(&bundle), "--export", path_str(&output)]);
    assert_eq!(verify["ok"], true, "verify: {verify}");
    assert!(verify["failures"].as_array().expect("failures").is_empty());
    assert!(verify["warnings"].as_array().expect("warnings").is_empty());
    assert_eq!(verify["exported_revision"], manifest["revision"]);
    assert_eq!(verify["current_revision"], manifest["revision"]);
    let names: Vec<&str> = verify["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .map(|check| check["name"].as_str().expect("check name"))
        .collect();
    assert_eq!(
        names,
        vec![
            "output_exists",
            "output_bytes",
            "output_sha256",
            "timeline_hash",
            "revision",
            "assets",
            "qc"
        ]
    );
    assert!(verify["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .all(|check| check["status"] == "pass"));

    // Human output and explicit manifest path (output resolved from manifest).
    let (code, human) =
        run_with_exit(&["verify", path_str(&bundle), "--export", path_str(&output)]);
    assert_eq!(code, 0);
    assert!(human.starts_with("Export verify: OK"), "{human}");
    assert!(human.contains("[PASS] output_sha256"), "{human}");
    assert!(human.contains("[PASS] timeline_hash"), "{human}");
    let by_manifest = run_json(&[
        "verify",
        path_str(&bundle),
        "--manifest",
        path_str(&manifest_path),
    ]);
    assert_eq!(by_manifest["ok"], true, "verify by manifest: {by_manifest}");

    // Neither --export nor --manifest is a usage error.
    let missing_target = run(&["verify", path_str(&bundle)]).expect_err("needs a target");
    assert!(
        matches!(missing_target, CliError::Usage(_)),
        "unexpected error: {missing_target}"
    );

    // Overwriting the output with other bytes (the source MP4) is detected.
    let original_output = std::fs::read(&output).expect("read output");
    std::fs::copy(&source, &output).expect("tamper output");
    assert_ne!(
        std::fs::read(&output).expect("read tampered"),
        original_output
    );
    let (code, tampered) =
        run_json_with_exit(&["verify", path_str(&bundle), "--export", path_str(&output)]);
    assert_eq!(code, 1, "tampered output must exit 1: {tampered}");
    assert_eq!(tampered["ok"], false);
    let failures: Vec<&str> = tampered["failures"]
        .as_array()
        .expect("failures")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        failures.contains(&"output_sha256"),
        "missing output_sha256 failure: {failures:?}"
    );
    assert!(
        failures.contains(&"output_bytes"),
        "missing output_bytes failure: {failures:?}"
    );
    let (_, human_failed) =
        run_with_exit(&["verify", path_str(&bundle), "--export", path_str(&output)]);
    assert!(
        human_failed.starts_with("Export verify: FAILED"),
        "{human_failed}"
    );
    assert!(
        human_failed.contains("[FAIL] output_sha256"),
        "{human_failed}"
    );

    // Re-exporting writes a fresh manifest that verifies, then a timeline edit
    // (trimming the clip) makes the previous output fail the timeline check.
    let exported_again = run_json(&["export", path_str(&bundle), "--output", path_str(&output)]);
    assert_eq!(exported_again["manifest"], path_str(&manifest_path));
    let ok_again = run_json(&["verify", path_str(&bundle), "--export", path_str(&output)]);
    assert_eq!(ok_again["ok"], true, "fresh export: {ok_again}");

    run(&[
        "trim",
        path_str(&bundle),
        "--clip",
        "c1",
        "--duration",
        "500ms",
    ])
    .expect("trim clip");
    let (code, drifted) =
        run_json_with_exit(&["verify", path_str(&bundle), "--export", path_str(&output)]);
    assert_eq!(code, 1, "changed timeline must exit 1: {drifted}");
    assert_eq!(drifted["ok"], false);
    let failures: Vec<&str> = drifted["failures"]
        .as_array()
        .expect("failures")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        failures.contains(&"timeline_hash"),
        "missing timeline_hash failure: {failures:?}"
    );
    assert!(
        drifted["current_revision"].as_u64().unwrap_or(0)
            > drifted["exported_revision"].as_u64().unwrap_or(0)
    );
    let warnings: Vec<&str> = drifted["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(warnings.contains(&"revision"), "warnings: {warnings:?}");
    let timeline_check = drifted["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["name"] == "timeline_hash")
        .expect("timeline_hash check");
    assert_eq!(timeline_check["status"], "fail");
    assert!(timeline_check["detail"]
        .as_str()
        .unwrap_or_default()
        .contains("timeline changed since export"));
    // The output file itself is untouched, so the hash check still passes.
    let sha_check = drifted["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["name"] == "output_sha256")
        .expect("output_sha256 check");
    assert_eq!(sha_check["status"], "pass");
}
