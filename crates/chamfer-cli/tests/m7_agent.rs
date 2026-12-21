//! P-01 CLI-agent onboarding: `chamfer setup agent`.
//! Covers the non-destructive default, `--print`, `--write` merge,
//! malformed-config refusal, and print-only snippet clients.

use chamfer_cli::{try_execute_args, CliError};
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

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

#[test]
fn setup_agent_default_is_print_only_and_detects_client() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("configs").join("claude.json");
    let project = dir.path().join("Demo.chamfer");
    let server = dir.path().join("chamferd.exe");
    let report = run_json(&[
        "setup",
        "agent",
        "--client",
        "claude-code",
        "--config-file",
        path_str(&config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(report["ok"], true);
    assert_eq!(report["client"], "claude-code");
    assert_eq!(report["mode"], "print_only");
    assert_eq!(report["written"], false);
    assert!(!config.exists(), "default must not write the config file");
    // Detection depends on the host: it reports facts and never blocks setup.
    assert!(report["detected"]["installed"].is_boolean());
    assert!(report["detected"]["credentials_found"].is_boolean());
    if report["detected"]["installed"] == true {
        assert!(report["detected"]["binary"].is_string());
    } else {
        assert!(report["detected"]["binary"].is_null());
        assert!(report["detected"]["version"].is_null());
    }
    assert_eq!(report["section"], "mcpServers");
    assert_eq!(report["config"]["mcpServers"]["chamfer"], report["entry"]);
    let prompt = report["connect_prompt"].as_str().expect("prompt");
    assert!(prompt.contains("claude-code"), "prompt: {prompt}");
    assert!(prompt.contains("docs/skills/README.md"), "prompt: {prompt}");
    assert!(!prompt.contains("--dangerously-skip-permissions"));
    assert!(!prompt.contains("--allow-all-tools"));
    assert!(report["hint"].as_str().expect("hint").contains("--write"));
    assert_eq!(report["skill"], "docs/skills/README.md");
}

#[test]
fn setup_agent_print_emits_config_json_or_snippet() {
    let dir = tempfile::tempdir().expect("tempdir");
    let project = dir.path().join("Demo.chamfer");
    let server = dir.path().join("chamferd.exe");
    for client in [
        "claude-code",
        "gemini",
        "cursor",
        "vscode",
        "claude-desktop",
    ] {
        let output = run(&[
            "setup",
            "agent",
            "--client",
            client,
            "--print",
            "--project",
            path_str(&project),
            "--server",
            path_str(&server),
        ])
        .unwrap_or_else(|err| panic!("print failed for {client}: {err}"));
        let value: Value = serde_json::from_str(&output)
            .unwrap_or_else(|err| panic!("print for {client} is not JSON: {err}"));
        assert!(
            value.get("mcpServers").is_some() || value.get("servers").is_some(),
            "no MCP section for {client}: {value}"
        );
    }
    let snippet = run(&[
        "setup",
        "agent",
        "--client",
        "codex",
        "--print",
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ])
    .expect("codex snippet");
    assert!(snippet.contains("[mcp_servers.chamfer]"), "{snippet}");
    let opencode = run(&[
        "setup",
        "agent",
        "--client",
        "opencode",
        "--print",
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ])
    .expect("opencode snippet");
    assert!(opencode.contains("\"mcp\""), "{opencode}");
}

#[test]
fn setup_agent_write_merges_only_the_chamfer_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("mcp.json");
    std::fs::write(
        &config,
        r#"{"theme":"dark","mcpServers":{"other":{"command":"other-mcp"}}}"#,
    )
    .expect("seed config");
    let project = dir.path().join("Demo.chamfer");
    let server = dir.path().join("chamferd.exe");
    let report = run_json(&[
        "setup",
        "agent",
        "--client",
        "cursor",
        "--write",
        "--config-file",
        path_str(&config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(report["written"], true);
    assert_eq!(report["mode"], "merged");
    assert_eq!(report["created"], false);
    assert_eq!(report["replaced"], false);
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&config).expect("read config"))
            .expect("json");
    assert_eq!(saved["theme"], "dark");
    assert_eq!(saved["mcpServers"]["other"]["command"], "other-mcp");
    assert_eq!(saved["mcpServers"]["chamfer"], report["entry"]);

    // A second write replaces only the chamfer entry.
    let again = run_json(&[
        "setup",
        "agent",
        "--client",
        "cursor",
        "--write",
        "--config-file",
        path_str(&config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(again["replaced"], true);
    assert_eq!(again["created"], false);
}

#[test]
fn setup_agent_refuses_malformed_config_without_writing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("broken.json");
    let original = "not valid json {{{";
    std::fs::write(&config, original).expect("seed config");
    let project = dir.path().join("Demo.chamfer");
    let server = dir.path().join("chamferd.exe");
    let result = run(&[
        "setup",
        "agent",
        "--client",
        "claude-code",
        "--write",
        "--config-file",
        path_str(&config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert!(matches!(result, Err(CliError::Usage(_))), "got: {result:?}");
    assert_eq!(
        std::fs::read_to_string(&config).expect("read config"),
        original,
        "malformed config must not be changed"
    );
}

#[test]
fn setup_agent_snippet_clients_never_write_even_with_write_flag() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("config.toml");
    let project = dir.path().join("Demo.chamfer");
    let server = dir.path().join("chamferd.exe");
    let report = run_json(&[
        "setup",
        "agent",
        "--client",
        "codex",
        "--write",
        "--config-file",
        path_str(&config),
        "--project",
        path_str(&project),
        "--server",
        path_str(&server),
    ]);
    assert_eq!(report["written"], false);
    assert_eq!(report["mode"], "snippet_only");
    assert!(!config.exists(), "codex config file must not be created");
    assert!(report["snippet"]
        .as_str()
        .expect("snippet")
        .contains("[mcp_servers.chamfer]"));
    assert_eq!(report["config_path"], Value::Null);
}
