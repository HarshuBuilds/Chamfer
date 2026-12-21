//! M6-18 onboarding: `setup mcp --client ... [--print]`, `doctor [--json]`,
//! and `setup whisper` find/copy/hint behavior.

use chamfer_cli::{try_execute_args, CliError};
use serde_json::Value;
use std::path::{Path, PathBuf};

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

fn arg_value<'a>(args: &'a [Value], flag: &str) -> &'a Value {
    let index = args
        .iter()
        .position(|value| value.as_str() == Some(flag))
        .unwrap_or_else(|| panic!("missing flag {flag} in {args:?}"));
    args.get(index + 1)
        .unwrap_or_else(|| panic!("flag {flag} has no value in {args:?}"))
}

#[test]
fn setup_mcp_print_emits_valid_config_for_each_client() {
    let dir = tempfile::tempdir().expect("tempdir");
    let project = dir.path().join("Demo.chamfer");
    let server = dir.path().join("chamferd.exe");
    let media = dir.path().join("media");
    let untouched = dir.path().join("configs").join("should-not-exist.json");

    for client in ["claude", "cursor", "vscode"] {
        let print = run(&[
            "setup",
            "mcp",
            "--client",
            client,
            "--print",
            "--config-file",
            path_str(&untouched),
            "--project",
            path_str(&project),
            "--server",
            path_str(&server),
            "--name",
            "Demo",
            "--width",
            "1280",
            "--height",
            "720",
            "--fps",
            "30",
            "--actor",
            "agent",
            "--mode",
            "edit",
            "--token",
            "tok",
            "--allowlist",
            path_str(&media),
        ])
        .unwrap_or_else(|err| panic!("setup mcp --print {client} failed: {err}"));
        let config: Value = serde_json::from_str(&print)
            .unwrap_or_else(|err| panic!("{client} config JSON: {err}"));
        assert!(
            !untouched.exists(),
            "--print must not write the config file"
        );

        let section = if client == "vscode" {
            "servers"
        } else {
            "mcpServers"
        };
        let entry = &config[section]["chamfer"];
        assert!(
            entry.is_object(),
            "{client} config missing chamfer entry: {config}"
        );
        assert_eq!(entry["command"], path_str(&server));
        if client == "vscode" {
            assert_eq!(entry["type"], "stdio");
        } else {
            assert!(entry.get("type").is_none());
        }
        let args = entry["args"].as_array().expect("args array");
        assert_eq!(args.first().and_then(Value::as_str), Some("--mcp-stdio"));
        assert_eq!(arg_value(args, "--project"), path_str(&project));
        assert!(args.iter().any(|value| value == "--create"));
        assert_eq!(arg_value(args, "--name"), "Demo");
        assert_eq!(arg_value(args, "--width"), "1280");
        assert_eq!(arg_value(args, "--height"), "720");
        assert_eq!(arg_value(args, "--fps"), "30");
        let actor_spec = arg_value(args, "--actor").as_str().expect("actor spec");
        assert_eq!(
            actor_spec,
            format!("agent:edit:tok:{}", media.display()),
            "unexpected actor spec for {client}"
        );
    }

    // Defaults: project ./MyVideo.chamfer and allowlist = project folder.
    let printed = run(&["setup", "mcp", "--client", "claude", "--print"]).expect("default print");
    let config: Value = serde_json::from_str(&printed).expect("default config JSON");
    let args = config["mcpServers"]["chamfer"]["args"]
        .as_array()
        .expect("args");
    let project = PathBuf::from(arg_value(args, "--project").as_str().expect("project path"));
    assert_eq!(
        project.file_name().and_then(|name| name.to_str()),
        Some("MyVideo.chamfer")
    );
    let actor_spec = arg_value(args, "--actor").as_str().expect("actor spec");
    let allowlist = actor_spec
        .splitn(4, ':')
        .nth(3)
        .expect("allowlist in actor spec");
    assert_eq!(
        PathBuf::from(allowlist),
        project.parent().expect("project parent").to_path_buf()
    );

    // Invalid inputs are rejected before any file is written.
    assert!(matches!(
        run(&["setup", "mcp", "--client", "claude", "--print", "--mode", "bogus"]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&["setup", "mcp", "--client", "claude", "--print", "--width", "0"]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&["setup", "mcp", "--print", "--client", "unknown"]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&["setup", "mcp", "--client", "claude", "--print", "--token", "a:b"]),
        Err(CliError::Usage(_))
    ));
}

#[test]
fn setup_mcp_writes_and_merges_client_configs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let project = dir.path().join("Demo.chamfer");
    let server = dir.path().join("chamferd.exe");

    // Claude: merge into an existing config without clobbering other entries.
    let claude_config = dir.path().join("claude").join("claude_desktop_config.json");
    std::fs::create_dir_all(claude_config.parent().expect("parent")).expect("mkdir");
    let original = serde_json::json!({
        "mcpServers": {"other": {"command": "other-server", "args": []}},
        "theme": "dark"
    });
    std::fs::write(
        &claude_config,
        serde_json::to_string(&original).expect("json"),
    )
    .expect("seed config");
    let report = run_json(&[
        "setup",
        "mcp",
        "--client",
        "claude",
        "--config-file",
        path_str(&claude_config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(report["ok"], true);
    assert_eq!(report["client"], "claude");
    assert_eq!(report["section"], "mcpServers");
    assert_eq!(report["written"], true);
    assert_eq!(report["created"], false);
    assert_eq!(report["replaced"], false);
    assert_eq!(report["entry"]["command"], path_str(&server));
    assert_eq!(
        PathBuf::from(report["config_path"].as_str().expect("config path")),
        std::path::absolute(&claude_config).expect("absolute")
    );
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&claude_config).expect("read"))
            .expect("json");
    assert_eq!(written["theme"], "dark");
    assert_eq!(written["mcpServers"]["other"]["command"], "other-server");
    assert_eq!(
        written["mcpServers"]["chamfer"]["command"],
        path_str(&server)
    );
    assert_eq!(written["mcpServers"]["chamfer"]["args"][0], "--mcp-stdio");

    // Second run replaces only the chamfer entry.
    let again = run_json(&[
        "setup",
        "mcp",
        "--client",
        "claude",
        "--config-file",
        path_str(&claude_config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(again["created"], false);
    assert_eq!(again["replaced"], true);
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&claude_config).expect("read"))
            .expect("json");
    assert_eq!(written["mcpServers"]["other"]["command"], "other-server");

    // Cursor: creates a fresh `mcpServers` config file.
    let cursor_config = dir.path().join("cursor").join("mcp.json");
    let cursor = run_json(&[
        "setup",
        "mcp",
        "--client",
        "cursor",
        "--config-file",
        path_str(&cursor_config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(cursor["section"], "mcpServers");
    assert_eq!(cursor["created"], true);
    assert_eq!(cursor["replaced"], false);
    assert!(cursor_config.is_file());
    let cursor_doc: Value =
        serde_json::from_str(&std::fs::read_to_string(&cursor_config).expect("read"))
            .expect("json");
    assert!(cursor_doc["mcpServers"]["chamfer"].is_object());

    // VS Code: uses `servers` with type stdio.
    let vscode_config = dir.path().join("vscode").join("mcp.json");
    let vscode = run_json(&[
        "setup",
        "mcp",
        "--client",
        "vscode",
        "--config-file",
        path_str(&vscode_config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(vscode["section"], "servers");
    assert_eq!(vscode["created"], true);
    let vscode_doc: Value =
        serde_json::from_str(&std::fs::read_to_string(&vscode_config).expect("read"))
            .expect("json");
    assert_eq!(vscode_doc["servers"]["chamfer"]["type"], "stdio");
    assert!(vscode_doc.get("mcpServers").is_none());

    // Human output summarizes the written file.
    let human = run(&[
        "setup",
        "mcp",
        "--client",
        "cursor",
        "--config-file",
        path_str(&cursor_config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ])
    .expect("human setup mcp");
    assert!(
        human.contains("Wrote Chamfer MCP config for cursor to"),
        "{human}"
    );
    assert!(human.contains("section: mcpServers"), "{human}");
    assert!(human.contains("Restart Cursor"), "{human}");

    // Invalid existing JSON is refused without overwriting the file.
    let bad = dir.path().join("bad").join("mcp.json");
    std::fs::create_dir_all(bad.parent().expect("parent")).expect("mkdir");
    std::fs::write(&bad, "{not json").expect("write bad");
    let err = run(&[
        "setup",
        "mcp",
        "--client",
        "claude",
        "--config-file",
        path_str(&bad),
        "--project",
        path_str(&project),
    ])
    .expect_err("invalid JSON must fail");
    assert!(matches!(err, CliError::Usage(_)));
    assert_eq!(
        std::fs::read_to_string(&bad).expect("read bad"),
        "{not json"
    );

    // A non-object section is also refused.
    let wrong = dir.path().join("wrong.json");
    std::fs::write(&wrong, r#"{"mcpServers": []}"#).expect("write wrong");
    let err = run(&[
        "setup",
        "mcp",
        "--client",
        "claude",
        "--config-file",
        path_str(&wrong),
        "--project",
        path_str(&project),
    ])
    .expect_err("non-object section must fail");
    assert!(matches!(err, CliError::Usage(_)));
    assert_eq!(
        std::fs::read_to_string(&wrong).expect("read wrong"),
        r#"{"mcpServers": []}"#
    );
}

#[test]
fn doctor_reports_health_checks_and_exit_codes() {
    let (report, json_exit_code) = match run(&["--json", "doctor"]) {
        Ok(output) => (
            serde_json::from_str::<Value>(&output).expect("doctor json"),
            0,
        ),
        Err(CliError::Exit { code, output }) => (
            serde_json::from_str::<Value>(&output).expect("doctor exit json"),
            code,
        ),
        Err(other) => panic!("unexpected doctor error: {other}"),
    };
    assert_eq!(
        json_exit_code,
        if report["ok"] == true { 0 } else { 1 },
        "doctor JSON exit code must reflect ok: {report}"
    );

    let checks = report["checks"].as_array().expect("checks");
    let names: Vec<&str> = checks
        .iter()
        .map(|check| check["name"].as_str().expect("check name"))
        .collect();
    assert_eq!(
        names,
        vec!["ffmpeg", "whisper", "mcp_daemon", "environment"]
    );
    for check in checks {
        let status = check["status"].as_str().expect("status");
        assert!(
            matches!(status, "pass" | "warn" | "fail"),
            "unexpected status {status}"
        );
        assert!(check["summary"]
            .as_str()
            .is_some_and(|summary| !summary.is_empty()));
        assert!(check["hints"].is_array());
    }
    let ffmpeg = &checks[0];
    assert_eq!(ffmpeg["required"], true);
    assert!(matches!(ffmpeg["status"].as_str(), Some("pass" | "fail")));
    let ffmpeg_failed = ffmpeg["status"] == "fail";
    assert_eq!(report["ok"] == false, ffmpeg_failed);
    if ffmpeg_failed {
        assert_eq!(report["health"], "unhealthy");
        assert_eq!(report["failed"], serde_json::json!(["ffmpeg"]));
        assert!(!report["hints"].as_array().expect("hints").is_empty());
    } else {
        assert!(report["health"] == "ok" || report["health"] == "degraded");
        assert!(report["failed"].as_array().expect("failed").is_empty());
    }
    assert_eq!(report["version"]["name"], "chamfer");
    let whisper = &checks[1];
    assert!(whisper["details"]["local_dir"].is_string());
    assert!(whisper["details"]["local_models"].is_array());
    assert_eq!(whisper["required"], false);
    assert!(matches!(whisper["status"].as_str(), Some("pass" | "warn")));
    assert!(report["warnings"].is_array());

    // `--json` also works after the subcommand.
    let after = match run(&["doctor", "--json"]) {
        Ok(output) => output,
        Err(CliError::Exit { output, .. }) => output,
        Err(other) => panic!("unexpected doctor error: {other}"),
    };
    let after: Value = serde_json::from_str(&after).expect("doctor json after subcommand");
    assert_eq!(after["checks"].as_array().map(Vec::len), Some(4));

    // Human output summarizes the same report and exit code.
    let human = match run(&["doctor"]) {
        Ok(output) => (output, 0),
        Err(CliError::Exit { code, output }) => (output, code),
        Err(other) => panic!("unexpected doctor error: {other}"),
    };
    assert_eq!(human.1, json_exit_code);
    assert!(human.0.starts_with("Chamfer doctor: "), "{}", human.0);
    assert!(human.0.contains("[PASS] ffmpeg") || human.0.contains("[FAIL] ffmpeg"));
    assert!(human.0.contains("[WARN] whisper") || human.0.contains("[PASS] whisper"));
    assert!(human.0.contains("[PASS] environment"));
}

#[test]
fn setup_whisper_copies_finds_and_hints() {
    let dir = tempfile::tempdir().expect("tempdir");
    let whisper_dir = dir.path().join("whisper");
    let source = dir.path().join("local-tiny.bin");
    std::fs::write(&source, b"fake-ggml-model-bytes").expect("write source");

    // Missing model: reports not found with concrete hints and a human message.
    let missing = run_json(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "tiny.en",
    ]);
    assert_eq!(missing["ok"], false);
    assert_eq!(missing["found"], false);
    assert_eq!(missing["downloaded"], false);
    assert_eq!(missing["copied"], false);
    assert_eq!(missing["model"], "tiny.en");
    assert!(missing["path"].is_null());
    assert!(missing["env"]["CHAMFER_WHISPER_MODEL"].is_null());
    let hints: Vec<&str> = missing["hints"]
        .as_array()
        .expect("hints")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        hints
            .iter()
            .any(|hint| hint.contains("setup whisper --download")),
        "missing hints: {hints:?}"
    );
    assert!(
        hints
            .iter()
            .any(|hint| hint.contains("CHAMFER_WHISPER_MODEL")),
        "missing hints: {hints:?}"
    );
    let human = run(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "tiny.en",
    ])
    .expect("human whisper hint");
    assert!(human.contains("Whisper model: NOT FOUND"), "{human}");
    assert!(human.contains("hint:"), "{human}");
    assert!(human.contains("setup whisper --download"), "{human}");

    // --require turns a missing model into a usage error.
    let required = run(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "tiny.en",
        "--require",
    ])
    .expect_err("--require must fail when missing");
    assert!(matches!(required, CliError::Usage(_)));

    // Install from a local ggml model file into the whisper folder.
    let installed = run_json(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "tiny.en",
        "--from-file",
        path_str(&source),
    ]);
    let target = std::path::absolute(whisper_dir.join("ggml-tiny.en.bin")).expect("absolute");
    assert_eq!(installed["ok"], true);
    assert_eq!(installed["found"], true);
    assert_eq!(installed["copied"], true);
    assert_eq!(installed["downloaded"], false);
    assert_eq!(installed["already_present"], false);
    assert_eq!(PathBuf::from(installed["path"].as_str().unwrap()), target);
    assert_eq!(
        installed["env"]["CHAMFER_WHISPER_MODEL"],
        target.display().to_string()
    );
    assert_eq!(
        std::fs::read(&target).expect("read installed"),
        b"fake-ggml-model-bytes"
    );
    assert!(
        installed["hints"]
            .as_array()
            .expect("hints")
            .iter()
            .any(|hint| hint
                .as_str()
                .is_some_and(|hint| hint.contains("CHAMFER_WHISPER_MODEL"))),
        "installed hints: {}",
        installed["hints"]
    );

    // Installing again detects the existing model; --force overwrites it.
    let again = run_json(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "tiny.en",
        "--from-file",
        path_str(&source),
    ]);
    assert_eq!(again["found"], true);
    assert_eq!(again["copied"], false);
    assert_eq!(again["already_present"], true);
    let forced = run_json(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "tiny.en",
        "--from-file",
        path_str(&source),
        "--force",
    ]);
    assert_eq!(forced["copied"], true);
    assert_eq!(forced["already_present"], false);

    // The local folder and an explicit --model-path are both discovered.
    let found_local = run_json(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "tiny.en",
    ]);
    assert_eq!(found_local["found"], true);
    assert_eq!(found_local["copied"], false);
    assert_eq!(PathBuf::from(found_local["path"].as_str().unwrap()), target);

    let custom = dir.path().join("custom-model.bin");
    std::fs::write(&custom, b"custom-model").expect("write custom");
    let explicit = run_json(&[
        "setup",
        "whisper",
        "--dir",
        path_str(&whisper_dir),
        "--model",
        "base.en",
        "--model-path",
        path_str(&custom),
    ]);
    assert_eq!(explicit["found"], true);
    assert_eq!(
        PathBuf::from(explicit["path"].as_str().unwrap()),
        std::path::absolute(&custom).expect("absolute")
    );

    // Invalid inputs and conflicting sources are rejected.
    let empty = dir.path().join("empty.bin");
    std::fs::write(&empty, b"").expect("write empty");
    assert!(matches!(
        run(&[
            "setup",
            "whisper",
            "--dir",
            path_str(&whisper_dir),
            "--model",
            "tiny.en",
            "--from-file",
            path_str(&empty),
        ]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&[
            "setup",
            "whisper",
            "--dir",
            path_str(&whisper_dir),
            "--from-file",
            path_str(&dir.path().join("missing.bin")),
        ]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&[
            "setup",
            "whisper",
            "--from-file",
            path_str(&source),
            "--download",
        ]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&["setup", "whisper", "--model", "../escape"]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&[
            "setup",
            "whisper",
            "--model-path",
            path_str(&dir.path().join("nope.bin")),
        ]),
        Err(CliError::Usage(_))
    ));
}
