//! M6-17 CLI stdin batch: `tool batch <bundle> --file -` reads the request
//! from stdin, prints the envelope, and exits 1 when a call fails.

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_chamfer");

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn run_batch_stdin(bundle: &Path, request: &str) -> std::process::Output {
    let mut child = Command::new(BIN)
        .args(["tool", "batch", path_str(bundle), "--file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn chamfer");
    child
        .stdin
        .take()
        .expect("stdin pipe")
        .write_all(request.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait for chamfer")
}

#[test]
fn stdin_batch_prints_envelope_and_exits_one_on_failure() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = dir.path().join("StdinBatch.chamfer");
    let init = Command::new(BIN)
        .args([
            "init",
            path_str(&bundle),
            "--name",
            "StdinBatch",
            "--fps",
            "10",
            "--width",
            "160",
            "--height",
            "90",
        ])
        .output()
        .expect("init");
    assert!(
        init.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init.stderr)
    );

    // Healthy batch reads stdin and exits 0 with the JSON envelope.
    let ok_request = json!({
        "calls": [
            {"tool": "project_summary", "arguments": {}},
            {"tool": "capabilities", "arguments": {}}
        ]
    })
    .to_string();
    let output = run_batch_stdin(&bundle, &ok_request);
    assert!(
        output.status.success(),
        "healthy stdin batch failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope: Value =
        serde_json::from_slice(&output.stdout).expect("stdout should be the envelope JSON");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["count"], 2);
    assert_eq!(envelope["executed"], 2);
    assert_eq!(envelope["succeeded"], 2);
    assert_eq!(envelope["failed"], 0);
    assert_eq!(envelope["skipped"], 0);

    // Failing batch reads stdin, prints the partial-success envelope, and
    // exits 1.
    let failing_request = json!({
        "calls": [
            {"tool": "project_summary", "arguments": {}},
            {"tool": "no_such_tool", "arguments": {}},
            {"tool": "capabilities", "arguments": {}}
        ]
    })
    .to_string();
    let output = run_batch_stdin(&bundle, &failing_request);
    assert_eq!(output.status.code(), Some(1));
    let envelope: Value =
        serde_json::from_slice(&output.stdout).expect("stdout should be the envelope JSON");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["count"], 3);
    assert_eq!(envelope["executed"], 2);
    assert_eq!(envelope["succeeded"], 1);
    assert_eq!(envelope["failed"], 1);
    assert_eq!(envelope["skipped"], 1);
    assert_eq!(envelope["results"][1]["error"]["code"], "invalid_request");
    assert_eq!(envelope["results"][2]["skipped"], true);
    assert_eq!(envelope["results"][2]["reason"], "stopped_after_error");

    // Malformed stdin is a usage failure: nothing prints to stdout, the
    // error goes to stderr, and the exit code is non-zero.
    let output = run_batch_stdin(&bundle, r#"{"calls": []}"#);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid batch request"),
        "unexpected stderr: {stderr}"
    );
}
