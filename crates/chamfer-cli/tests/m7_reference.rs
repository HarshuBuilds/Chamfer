//! P-07 reference/taste profile CLI: opt-in guard, URL check, missing yt-dlp
//! refusal, and metadata fetch without touching the bundle on failure.

use chamfer_cli::{try_execute_args, CliError};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn run(args: &[&str]) -> Result<String, CliError> {
    let mut full = vec!["chamfer".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    try_execute_args(full)
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn init_small(dir: &tempfile::TempDir) -> PathBuf {
    let bundle = dir.path().join("Refs.chamfer");
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "Refs",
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

fn references(bundle: &Path) -> Vec<Value> {
    let project: Value = serde_json::from_str(
        &std::fs::read_to_string(bundle.join("project.json")).expect("read project.json"),
    )
    .expect("project json");
    project["taste"]["references"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn reference_fetch_requires_opt_in_yes_flag() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let error = run(&[
        "reference",
        "fetch",
        path_str(&bundle),
        "https://example.test/clip",
    ])
    .unwrap_err();
    match error {
        CliError::Usage(message) => assert!(message.contains("--yes"), "{message}"),
        other => panic!("expected usage error, got {other:?}"),
    }
    assert!(references(&bundle).is_empty());
}

#[test]
fn reference_fetch_validates_url_and_rating_before_running_ytdlp() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let bad_url = run(&[
        "reference",
        "fetch",
        path_str(&bundle),
        "file:///etc/passwd",
        "--yes",
    ])
    .unwrap_err();
    assert!(
        matches!(bad_url, CliError::Usage(ref message) if message.contains("http")),
        "{bad_url:?}"
    );
    let bad_rating = run(&[
        "reference",
        "fetch",
        path_str(&bundle),
        "https://example.test/clip",
        "--yes",
        "--rating",
        "9",
    ])
    .unwrap_err();
    assert!(
        matches!(bad_rating, CliError::Usage(ref message) if message.contains("rating")),
        "{bad_rating:?}"
    );
    assert!(references(&bundle).is_empty());
}

#[test]
fn reference_fetch_without_yt_dlp_fails_cleanly_and_leaves_bundle_unchanged() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let before = std::fs::read(bundle.join("project.json")).expect("read project");
    let error = run(&[
        "reference",
        "fetch",
        path_str(&bundle),
        "https://example.test/clip",
        "--yes",
        "--yt-dlp",
        "definitely-not-a-real-yt-dlp-binary-xyz",
    ])
    .unwrap_err();
    match error {
        CliError::Usage(message) => {
            assert!(message.contains("optional external tool"), "{message}");
        }
        other => panic!("expected usage error, got {other:?}"),
    }
    let after = std::fs::read(bundle.join("project.json")).expect("read project");
    assert_eq!(before, after, "failed fetch must not change the project");
    assert!(references(&bundle).is_empty());
}
