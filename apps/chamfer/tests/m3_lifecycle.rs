//! M3-09 forced-kill recovery through the desktop binary's headless UI script.

use serde_json::{json, Value};
use std::process::Command;

fn run_ui_script(bin: &str, args: &[&str], crash_at: Option<&str>) -> std::process::Output {
    let mut command = Command::new(bin);
    command.arg("ui-script");
    command.args(args);
    match crash_at {
        Some(point) => {
            command.env("CHAMFER_TEST_CRASH_AT", point);
        }
        None => {
            command.env_remove("CHAMFER_TEST_CRASH_AT");
        }
    }
    command.output().expect("chamfer binary must launch")
}

#[test]
fn force_kill_during_save_reopens_with_zero_lost_edits_through_the_ui() {
    let bin = env!("CARGO_BIN_EXE_chamfer");
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Lifecycle.chamfer");
    let config = dir.path().join("config");
    let bundle_s = bundle.display().to_string();
    let config_s = config.display().to_string();

    // First committed edit (no crash) is durable.
    let first = run_ui_script(
        bin,
        &[
            "--project",
            &bundle_s,
            "--name",
            "Lifecycle",
            "--add-clip",
            "committed@0",
            "--frames",
            "1",
            "--config-dir",
            &config_s,
        ],
        None,
    );
    assert!(
        first.status.success(),
        "first run failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_json: Value = serde_json::from_slice(&first.stdout).expect("first run JSON");
    assert_eq!(first_json["ok"], Value::Bool(true));
    assert_eq!(first_json["revision"], json!(1));
    assert_eq!(first_json["clip_count"], json!(1));

    // Second edit crashes after the journal write, before the snapshot commit.
    let crashed = run_ui_script(
        bin,
        &[
            "--project",
            &bundle_s,
            "--name",
            "Lifecycle",
            "--add-clip",
            "crash-clip@4",
            "--frames",
            "1",
            "--config-dir",
            &config_s,
        ],
        Some("after_journal"),
    );
    assert!(!crashed.status.success(), "child must crash mid-save");
    let code = crashed.status.code().unwrap_or(-1);
    assert!(
        code == 137 || code != 0,
        "unexpected crash exit code {code}"
    );

    // Reopen through the UI: the journal is the durable commit point, so both
    // committed edits are recovered and nothing acknowledged is lost.
    let reopened = run_ui_script(
        bin,
        &[
            "--project",
            &bundle_s,
            "--name",
            "Lifecycle",
            "--frames",
            "1",
            "--config-dir",
            &config_s,
        ],
        None,
    );
    assert!(
        reopened.status.success(),
        "reopen failed: {}",
        String::from_utf8_lossy(&reopened.stderr)
    );
    let json: Value = serde_json::from_slice(&reopened.stdout).expect("reopen JSON");
    assert_eq!(json["ok"], Value::Bool(true), "{json:#}");
    assert_eq!(json["revision"], json!(2), "journal commit recovered");
    assert_eq!(json["clip_count"], json!(2), "zero committed edits lost");
    assert_eq!(json["recovered"], Value::Bool(true));
    let recent = json["recent"].as_array().expect("recent list");
    assert!(recent
        .iter()
        .any(|entry| entry.as_str() == Some(bundle_s.as_str())));

    // A plain reopen after recovery has no journal left and stays clean.
    let clean = run_ui_script(
        bin,
        &[
            "--project",
            &bundle_s,
            "--frames",
            "1",
            "--config-dir",
            &config_s,
        ],
        None,
    );
    assert!(clean.status.success());
    let clean_json: Value = serde_json::from_slice(&clean.stdout).expect("clean JSON");
    assert_eq!(clean_json["revision"], json!(2));
    assert_eq!(clean_json["recovered"], Value::Bool(false));
}
