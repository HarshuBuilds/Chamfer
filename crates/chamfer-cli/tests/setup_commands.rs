use chamfer_cli::{try_execute_args, CliError};
use chamfer_media::Sidecar;
use serde_json::Value;
use std::path::Path;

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

#[test]
fn version_reports_build_and_runtime_info() {
    let info = run_json(&["version"]);
    assert_eq!(info["name"], "chamfer");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        info["model_schema_version"],
        chamfer_model::MODEL_SCHEMA_VERSION
    );
    assert!(info["target"]
        .as_str()
        .is_some_and(|target| !target.is_empty()));
    assert!(!info["commit"].as_str().unwrap_or_default().is_empty());
    assert_eq!(info["license"], "MIT OR Apache-2.0");
    let human = run(&["version"]).expect("version text");
    assert!(human.contains("chamfer "));
    assert!(human.contains("model schema:"));
}

#[test]
fn setup_check_reports_ffmpeg_paths_or_actionable_hints() {
    let report = run_json(&["setup", "check"]);
    assert!(report["install_dir"]
        .as_str()
        .is_some_and(|dir| !dir.is_empty()));
    assert_eq!(report["download_url"], chamfer_media::DEFAULT_FFMPEG_URL);
    if report["ok"] == true {
        assert!(report["ffmpeg"]["ffmpeg_path"].as_str().is_some());
        assert!(report["ffmpeg"]["ffprobe_path"].as_str().is_some());
        assert!(report["ffmpeg"]["auto_encoder"].as_str().is_some());
        assert!(report["ffmpeg"]["hardware_candidates"].is_array());
        assert!(run(&["setup", "check", "--require"]).is_ok());
    } else {
        assert_eq!(report["ffmpeg"]["found"], false);
        assert!(report["hints"]
            .as_array()
            .is_some_and(|hints| !hints.is_empty()));
        assert!(matches!(
            run(&["setup", "check", "--require"]),
            Err(CliError::Usage(_))
        ));
    }
}

#[test]
fn setup_ffmpeg_installs_from_folder_and_detects_existing_install() {
    let sidecar = match Sidecar::discover() {
        Ok(sidecar) => sidecar,
        Err(err) => {
            eprintln!("skipping setup install test: {err}");
            return;
        }
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let source_dir = if sidecar.ffmpeg.parent() == sidecar.ffprobe.parent() {
        sidecar
            .ffmpeg
            .parent()
            .expect("ffmpeg parent")
            .to_path_buf()
    } else {
        let source = dir.path().join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::copy(&sidecar.ffmpeg, source.join("ffmpeg.exe")).unwrap();
        std::fs::copy(&sidecar.ffprobe, source.join("ffprobe.exe")).unwrap();
        source
    };
    let install_dir = dir.path().join("installed");
    let installed = run_json(&[
        "setup",
        "ffmpeg",
        "--from-dir",
        source_dir.to_str().unwrap(),
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert_eq!(installed["ok"], true);
    assert_eq!(installed["already_installed"], false);
    assert!(installed["ffmpeg_version"]
        .as_str()
        .is_some_and(|version| version.contains("ffmpeg")));
    assert!(install_dir.join("ffmpeg.exe").is_file());
    assert!(install_dir.join("ffprobe.exe").is_file());

    let again = run_json(&[
        "setup",
        "ffmpeg",
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert_eq!(again["ok"], true);
    assert_eq!(again["already_installed"], true);

    let missing = run(&[
        "setup",
        "ffmpeg",
        "--from-dir",
        dir.path().join("nope").to_str().unwrap(),
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert!(matches!(missing, Err(CliError::Usage(_))));

    let conflicting = run(&[
        "setup",
        "ffmpeg",
        "--from-dir",
        source_dir.to_str().unwrap(),
        "--use-system",
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert!(matches!(conflicting, Err(CliError::Usage(_))));
    assert!(Path::new(source_dir.to_str().unwrap()).is_dir());
}
