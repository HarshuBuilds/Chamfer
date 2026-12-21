//! M6-17 CLI `tool batch`: file input, per-call results, stop-on-error vs
//! continue, read-only denials, malformed requests, and exit code 1 when the
//! envelope is unhealthy (ADR-023).

use chamfer_cli::{try_execute_args, CliError};
use serde_json::{json, Value};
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
    let bundle = dir.path().join("BatchCli.chamfer");
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "BatchCli",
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

fn write_request(dir: &tempfile::TempDir, name: &str, body: Value) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, serde_json::to_string_pretty(&body).unwrap()).expect("write request");
    path
}

fn run_batch(bundle: &Path, file: &Path) -> Result<String, CliError> {
    run(&["tool", "batch", path_str(bundle), "--file", path_str(file)])
}

fn exit_envelope(result: Result<String, CliError>) -> Value {
    match result {
        Err(CliError::Exit { code, output }) => {
            assert_eq!(code, 1);
            serde_json::from_str(&output).expect("exit output should be the batch envelope JSON")
        }
        Ok(output) => panic!("expected exit code 1, got success: {output}"),
        Err(other) => panic!("expected CliError::Exit, got {other}"),
    }
}

fn clip_op(id: &str) -> Value {
    json!({
        "type": "add_clip",
        "track_id": "V1",
        "clip": {"id": id, "name": id, "start": 0, "duration": 10_000_000_000i64}
    })
}

#[test]
fn tool_batch_file_stops_on_error_and_reports_partial_success() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let request = write_request(
        &dir,
        "batch.json",
        json!({
            "calls": [
                {
                    "tool": "op_apply",
                    "arguments": {"base_revision": 0, "ops": [clip_op("c1")]}
                },
                {"tool": "no_such_tool", "arguments": {}},
                {"tool": "project_summary", "arguments": {}}
            ]
        }),
    );

    let batch = exit_envelope(run_batch(&bundle, &request));
    assert_eq!(batch["ok"], false);
    assert_eq!(batch["tool"], "batch");
    assert_eq!(batch["count"], 3);
    assert_eq!(batch["executed"], 2);
    assert_eq!(batch["succeeded"], 1);
    assert_eq!(batch["failed"], 1);
    assert_eq!(batch["skipped"], 1);
    assert_eq!(batch["stop_on_error"], true);
    assert_eq!(batch["revision"], 1);
    let results = batch["results"].as_array().expect("results");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["index"], 0);
    assert_eq!(results[0]["tool"], "op_apply");
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["revision"], 1);
    assert_eq!(results[0]["data"]["verified"], true);
    assert_eq!(results[1]["index"], 1);
    assert_eq!(results[1]["tool"], "no_such_tool");
    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["error"]["code"], "invalid_request");
    assert_eq!(results[1]["revision"], 1);
    assert_eq!(results[2]["index"], 2);
    assert_eq!(results[2]["tool"], "project_summary");
    assert_eq!(results[2]["ok"], false);
    assert_eq!(results[2]["skipped"], true);
    assert_eq!(results[2]["reason"], "stopped_after_error");
    assert_eq!(results[2]["revision"], 1);

    // The successful call stays committed even though the batch exited 1.
    let timeline = run(&[
        "--json",
        "tool",
        "call",
        path_str(&bundle),
        "timeline_get",
        "--args",
        r#"{"detail":"compact"}"#,
    ])
    .expect("timeline_get");
    let timeline: Value = serde_json::from_str(&timeline).expect("timeline JSON");
    let tracks = timeline["data"]["tracks"].as_array().expect("tracks");
    let clips: Vec<&Value> = tracks
        .iter()
        .filter(|track| track["id"] == "V1")
        .flat_map(|track| track["clips"].as_array().expect("track clips").iter())
        .collect();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0]["id"], "c1");
}

#[test]
fn tool_batch_continues_when_stop_on_error_is_false() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let request = write_request(
        &dir,
        "continue.json",
        json!({
            "stop_on_error": false,
            "calls": [
                {"tool": "project_summary", "arguments": {}},
                {"tool": "no_such_tool", "arguments": {}},
                {"tool": "capabilities", "arguments": {}}
            ]
        }),
    );
    let batch = exit_envelope(run_batch(&bundle, &request));
    assert_eq!(batch["ok"], false);
    assert_eq!(batch["executed"], 3);
    assert_eq!(batch["succeeded"], 2);
    assert_eq!(batch["failed"], 1);
    assert_eq!(batch["skipped"], 0);
    assert_eq!(batch["stop_on_error"], false);
    let results = batch["results"].as_array().expect("results");
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["tool"], "project_summary");
    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["error"]["code"], "invalid_request");
    assert_eq!(results[2]["ok"], true);
    assert_eq!(results[2]["tool"], "capabilities");

    // A healthy batch succeeds (exit 0) and still prints the JSON envelope.
    let ok_request = write_request(
        &dir,
        "ok.json",
        json!({
            "calls": [
                {"tool": "project_summary", "arguments": {}},
                {"tool": "capabilities", "arguments": {}}
            ]
        }),
    );
    let output = run_batch(&bundle, &ok_request).expect("healthy batch exits 0");
    let envelope: Value = serde_json::from_str(&output).expect("envelope JSON");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["executed"], 2);
    assert_eq!(envelope["succeeded"], 2);
    assert_eq!(envelope["failed"], 0);
    assert_eq!(envelope["skipped"], 0);
}

#[test]
fn tool_batch_read_only_denies_writes_per_call() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let request = write_request(
        &dir,
        "denied.json",
        json!({
            "calls": [
                {
                    "tool": "op_apply",
                    "arguments": {"base_revision": 0, "ops": [clip_op("denied")]}
                },
                {"tool": "project_summary", "arguments": {}}
            ]
        }),
    );
    let output = run(&[
        "tool",
        "batch",
        path_str(&bundle),
        "--file",
        path_str(&request),
        "--mode",
        "read-only",
    ])
    .expect_err("read-only batch must exit 1");
    let CliError::Exit { code, output } = output else {
        panic!("expected CliError::Exit, got {output}");
    };
    assert_eq!(code, 1);
    let batch: Value = serde_json::from_str(&output).expect("envelope JSON");
    assert_eq!(batch["ok"], false);
    assert_eq!(batch["executed"], 1);
    assert_eq!(batch["failed"], 1);
    assert_eq!(batch["skipped"], 1);
    assert_eq!(batch["revision"], 0);
    let results = batch["results"].as_array().expect("results");
    assert_eq!(results[0]["ok"], false);
    assert_eq!(results[0]["error"]["code"], "forbidden");
    assert_eq!(results[1]["skipped"], true);

    // The bundle revision is unchanged after the denied batch.
    let summary = run(&[
        "--json",
        "tool",
        "call",
        path_str(&bundle),
        "project_summary",
        "--args",
        "{}",
    ])
    .expect("project_summary");
    let summary: Value = serde_json::from_str(&summary).expect("summary JSON");
    assert_eq!(summary["revision"], 0);
}

#[test]
fn tool_batch_rejects_malformed_and_missing_files_before_running() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    for (name, body) in [
        ("empty-calls.json", json!({"calls": []})),
        (
            "bad-arguments.json",
            json!({"calls": [{"tool": "capabilities", "arguments": []}]}),
        ),
        (
            "bad-flag.json",
            json!({"calls": [{"tool": "capabilities"}], "stop_on_error": "yes"}),
        ),
    ] {
        let request = write_request(&dir, name, body);
        let err = run_batch(&bundle, &request).expect_err("malformed batch must fail");
        assert!(
            matches!(err, CliError::Usage(_)),
            "{name}: expected Usage error, got {err}"
        );
        assert!(
            err.to_string().contains("invalid batch request"),
            "{name}: unexpected message: {err}"
        );
    }

    let invalid_json = dir.path().join("invalid.json");
    std::fs::write(&invalid_json, "{not json").expect("write invalid JSON");
    let err = run_batch(&bundle, &invalid_json).expect_err("invalid JSON must fail");
    assert!(
        matches!(err, CliError::Json(_)),
        "expected Json error, got {err}"
    );

    let missing = dir.path().join("absent.json");
    let err = run_batch(&bundle, &missing).expect_err("missing file must fail");
    assert!(
        matches!(err, CliError::Io(_)),
        "expected Io error, got {err}"
    );

    // Nothing above touched the bundle.
    let summary = run(&[
        "--json",
        "tool",
        "call",
        path_str(&bundle),
        "project_summary",
        "--args",
        "{}",
    ])
    .expect("project_summary");
    let summary: Value = serde_json::from_str(&summary).expect("summary JSON");
    assert_eq!(summary["revision"], 0);
}
