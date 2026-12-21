//! CLI agent onboarding (M7 P-01): `chamfer setup agent`.
//!
//! Detects local CLI coding agents (Claude Code, Codex, Gemini/Antigravity,
//! OpenCode) and editor clients, checks for credentials where possible, and
//! prints or merges only the `chamfer` MCP server entry. The default is
//! print-only; pass `--write` to change a JSON client config. Chamfer stays
//! the MCP server and never passes permissive flags to another agent.

use crate::onboarding::{
    absolute_path, build_mcp_setup, home_dir, write_mcp_config, McpClient, SetupMcpArgs,
};
use crate::{json_text, CliError};
use clap::{Args, ValueEnum};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Supported agent/editor clients for `chamfer setup agent --client`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AgentClient {
    /// Claude Code CLI (`claude`).
    ClaudeCode,
    /// Codex CLI (`codex`); TOML config, print-only.
    Codex,
    /// Gemini CLI / Antigravity (`gemini` or `agy`).
    Gemini,
    /// OpenCode CLI (`opencode`); print-only.
    Opencode,
    /// Cursor editor (`~/.cursor/mcp.json`).
    Cursor,
    /// VS Code workspace (`.vscode/mcp.json`).
    Vscode,
    /// Claude Desktop (`claude_desktop_config.json`).
    ClaudeDesktop,
}

impl AgentClient {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Opencode => "opencode",
            Self::Cursor => "cursor",
            Self::Vscode => "vscode",
            Self::ClaudeDesktop => "claude-desktop",
        }
    }

    #[must_use]
    pub fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini",
            Self::Opencode => "OpenCode",
            Self::Cursor => "Cursor",
            Self::Vscode => "VS Code",
            Self::ClaudeDesktop => "Claude Desktop",
        }
    }

    /// Executables to look for; empty for editor/desktop clients.
    #[must_use]
    pub fn binaries(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &["claude"],
            Self::Codex => &["codex"],
            Self::Gemini => &["gemini", "agy"],
            Self::Opencode => &["opencode"],
            _ => &[],
        }
    }

    /// JSON MCP client family for this target, or `None` for print-only
    /// clients whose config is not a `mcpServers` JSON file.
    #[must_use]
    pub fn mcp_client(self) -> Option<McpClient> {
        match self {
            Self::ClaudeCode | Self::Gemini | Self::Codex | Self::Opencode | Self::Cursor => {
                Some(McpClient::Cursor)
            }
            Self::Vscode => Some(McpClient::Vscode),
            Self::ClaudeDesktop => Some(McpClient::Claude),
        }
    }

    /// True when `--write` may merge a JSON config for this client.
    #[must_use]
    pub fn supports_json_write(self) -> bool {
        !matches!(self, Self::Codex | Self::Opencode)
    }

    /// Environment variables that indicate stored credentials.
    #[must_use]
    pub fn credential_env(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode | Self::ClaudeDesktop => {
                &["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"]
            }
            Self::Codex => &["OPENAI_API_KEY"],
            Self::Gemini => &["GOOGLE_API_KEY", "GEMINI_API_KEY"],
            Self::Opencode => &["OPENCODE_API_KEY"],
            Self::Cursor | Self::Vscode => &[],
        }
    }

    /// Files whose presence suggests a previous sign-in (never read).
    #[must_use]
    pub fn credential_paths(self) -> Vec<PathBuf> {
        let home = home_dir();
        match self {
            Self::ClaudeCode => vec![home.join(".claude.json")],
            Self::Codex => vec![home.join(".codex").join("auth.json")],
            Self::Gemini => vec![home.join(".gemini").join("oauth_creds.json")],
            Self::Opencode => vec![home
                .join(".local")
                .join("share")
                .join("opencode")
                .join("auth.json")],
            _ => Vec::new(),
        }
    }
}

/// `chamfer setup agent`
#[derive(Debug, Args)]
pub struct SetupAgentArgs {
    /// Agent or editor client: claude-code, codex, gemini, opencode, cursor, vscode, claude-desktop.
    #[arg(long, value_enum)]
    pub client: AgentClient,
    /// Print the client MCP config JSON and write nothing (default behaviour).
    #[arg(long)]
    pub print: bool,
    /// Merge the chamfer entry into the client config (JSON clients only).
    #[arg(long)]
    pub write: bool,
    /// Override the client config file path (default: the client's standard path).
    #[arg(long)]
    pub config_file: Option<PathBuf>,
    /// Extra folder to search for the agent executable before PATH.
    #[arg(long)]
    pub bin_dir: Option<PathBuf>,
    /// Project bundle the MCP server opens or creates (default `./MyVideo.chamfer`).
    #[arg(long)]
    pub project: Option<PathBuf>,
    /// Path to `chamferd` (default: next to `chamfer`, its parent, or the install folder).
    #[arg(long)]
    pub server: Option<PathBuf>,
    /// Project name when creating the bundle.
    #[arg(long)]
    pub name: Option<String>,
    /// Project width when creating the bundle.
    #[arg(long, default_value_t = 1080)]
    pub width: u32,
    /// Project height when creating the bundle.
    #[arg(long, default_value_t = 1920)]
    pub height: u32,
    /// Project frame rate when creating the bundle.
    #[arg(long, default_value_t = 30)]
    pub fps: u32,
    /// Actor name passed to `chamferd`.
    #[arg(long, default_value = "agent")]
    pub actor: String,
    /// Actor permission mode: read_only, suggest, edit, or autopilot.
    #[arg(long, default_value = "edit")]
    pub mode: String,
    /// Actor token passed to `chamferd` (change it for anything beyond local experiments).
    #[arg(long, default_value = "dev-token")]
    pub token: String,
    /// Extra folder allowlist entry for media access (repeatable; default: project folder).
    #[arg(long = "allowlist")]
    pub allowlist: Vec<PathBuf>,
}

fn default_agent_config_path(client: AgentClient) -> Option<PathBuf> {
    let home = home_dir();
    match client {
        AgentClient::ClaudeCode => Some(home.join(".claude.json")),
        AgentClient::Gemini => Some(home.join(".gemini").join("settings.json")),
        AgentClient::Cursor => Some(home.join(".cursor").join("mcp.json")),
        AgentClient::Vscode => Some(
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(".vscode")
                .join("mcp.json"),
        ),
        AgentClient::ClaudeDesktop => {
            if cfg!(target_os = "windows") {
                Some(
                    std::env::var_os("APPDATA")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| home.join("AppData").join("Roaming"))
                        .join("Claude")
                        .join("claude_desktop_config.json"),
                )
            } else if cfg!(target_os = "macos") {
                Some(
                    home.join("Library")
                        .join("Application Support")
                        .join("Claude")
                        .join("claude_desktop_config.json"),
                )
            } else {
                Some(
                    home.join(".config")
                        .join("Claude")
                        .join("claude_desktop_config.json"),
                )
            }
        }
        AgentClient::Codex | AgentClient::Opencode => None,
    }
}

fn path_extensions() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    let mut out: Vec<String> = raw
        .split(';')
        .map(str::trim)
        .filter(|ext| !ext.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    out.push(String::new());
    out
}

fn find_in_dir(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    for name in names {
        for ext in path_extensions() {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate an agent executable in `extra_dir` then on `PATH`.
fn find_binary(names: &[&str], extra_dir: Option<&Path>) -> Option<PathBuf> {
    if names.is_empty() {
        return None;
    }
    if let Some(dir) = extra_dir {
        if let Some(found) = find_in_dir(dir, names) {
            return Some(found);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if let Some(found) = find_in_dir(&dir, names) {
            return Some(found);
        }
    }
    None
}

fn binary_version(binary: &Path) -> Option<String> {
    let output = Command::new(binary).arg("--version").output().ok()?;
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr).to_string()
    } else {
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.chars().take(120).collect())
}

fn detect_client(client: AgentClient, bin_dir: Option<&Path>) -> Value {
    let binary = find_binary(client.binaries(), bin_dir);
    let version = binary.as_deref().and_then(binary_version);
    let mut credential_source: Option<String> = None;
    for key in client.credential_env() {
        if std::env::var_os(key).is_some_and(|value| !value.is_empty()) {
            credential_source = Some(format!("env:{key}"));
            break;
        }
    }
    if credential_source.is_none() {
        for path in client.credential_paths() {
            if path.is_file() {
                credential_source = Some(format!("file:{}", path.display()));
                break;
            }
        }
    }
    json!({
        "binary": binary.as_ref().map(|path| path.display().to_string()),
        "installed": binary.is_some(),
        "version": version,
        "credentials_found": credential_source.is_some(),
        "credential_source": credential_source,
    })
}

fn connect_prompt(
    client: AgentClient,
    project: &Path,
    mode: &str,
    skill: &str,
    written: bool,
) -> String {
    let mut prompt = format!(
        "Connect {} to Chamfer. Chamfer is the MCP server; {} is the client. ",
        client.display_name(),
        client.display_name()
    );
    if let Some(binary) = client.binaries().first() {
        prompt.push_str(&format!(
            "1) In a terminal, run `{binary} --version` and sign in with the vendor's own login command if needed. "
        ));
    } else {
        prompt.push_str("1) Open the client and confirm it starts. ");
    }
    if written {
        prompt.push_str(&format!(
            "2) Chamfer's `chamfer` MCP entry is already in your config for project {}. ",
            project.display()
        ));
    } else {
        prompt.push_str(&format!(
            "2) Run `chamfer setup agent --client {} --project {} --write` to add the `chamfer` entry (or copy the printed snippet). ",
            client.as_str(),
            project.display()
        ));
    }
    prompt.push_str(&format!(
        "3) Restart {} and call the `capabilities` and `tool list` tools. ",
        client.display_name()
    ));
    prompt.push_str(&format!(
        "4) Read the Chamfer skill docs at {skill}. The actor runs in `{mode}` mode; it can use only the tools that mode allows."
    ));
    prompt
}

fn print_only_snippet(client: AgentClient) -> String {
    match client {
        AgentClient::Codex => "# ~/.codex/config.toml\n[mcp_servers.chamfer]\ncommand = \"chamferd\"\nargs = [\"--mcp-stdio\", \"--project\", \"<project.chamfer>\", \"--create\", \"--actor\", \"agent:edit:dev-token:<project dir>\"]\n".to_owned(),
        AgentClient::Opencode => "# opencode.json\n{\n  \"mcp\": {\n    \"chamfer\": {\n      \"type\": \"local\",\n      \"command\": [\"chamferd\", \"--mcp-stdio\", \"--project\", \"<project.chamfer>\", \"--create\", \"--actor\", \"agent:edit:dev-token:<project dir>\"],\n      \"enabled\": true\n    }\n  }\n}\n".to_owned(),
        _ => String::new(),
    }
}

/// Execute `chamfer setup agent`.
pub fn cmd_setup_agent(args: &SetupAgentArgs, json_output: bool) -> Result<String, CliError> {
    let client = args.client;
    // Build the shared MCP server args once for all clients (print-only clients
    // reuse the mcpServers shape only to derive the command and args).
    let mcp_args = SetupMcpArgs {
        client: client.mcp_client().unwrap_or(McpClient::Cursor),
        print: false,
        config_file: None,
        project: args.project.clone(),
        server: args.server.clone(),
        name: args.name.clone(),
        width: args.width,
        height: args.height,
        fps: args.fps,
        actor: args.actor.clone(),
        mode: args.mode.clone(),
        token: args.token.clone(),
        allowlist: args.allowlist.clone(),
    };
    let setup = build_mcp_setup(&mcp_args)?;
    let project = absolute_path(
        args.project
            .as_deref()
            .unwrap_or_else(|| Path::new("MyVideo.chamfer")),
    )?;
    let detected = detect_client(client, args.bin_dir.as_deref());
    let skill = "docs/skills/README.md";
    let mut written = false;
    let mut created = false;
    let mut replaced = false;
    let mut config_path: Option<PathBuf> = None;
    let snippet = if client.supports_json_write() {
        String::new()
    } else {
        print_only_snippet(client)
    };

    if args.print {
        if client.supports_json_write() {
            return json_text(&setup.config);
        }
        return Ok(snippet);
    }

    let mut mode_note = "print_only";
    if args.write && client.supports_json_write() {
        let path = match &args.config_file {
            Some(path) => absolute_path(path)?,
            None => absolute_path(&default_agent_config_path(client).ok_or_else(|| {
                CliError::Usage(format!("no default config path for {}", client.as_str()))
            })?)?,
        };
        let (was_created, was_replaced) = write_mcp_config(&path, setup.section, &setup.entry)?;
        written = true;
        created = was_created;
        replaced = was_replaced;
        config_path = Some(path);
        mode_note = "merged";
    } else if args.write && !client.supports_json_write() {
        mode_note = "snippet_only";
    }

    let prompt = connect_prompt(client, &project, args.mode.trim(), skill, written);
    let hint = if written {
        format!(
            "Restart {} to load the Chamfer MCP server.",
            client.display_name()
        )
    } else if client.supports_json_write() {
        "Nothing was written. Re-run with --write to merge the chamfer entry, or --print to show the config JSON."
            .to_owned()
    } else {
        format!(
            "--client {} uses a non-JSON config; add the printed snippet by hand, then restart {}.",
            client.as_str(),
            client.display_name()
        )
    };
    let report = json!({
        "ok": true,
        "client": client.as_str(),
        "display_name": client.display_name(),
        "mode": mode_note,
        "written": written,
        "created": created,
        "replaced": replaced,
        "config_path": config_path.as_ref().map(|path| path.display().to_string()),
        "config_file_requested": args.config_file.as_ref().map(|path| path.display().to_string()),
        "section": setup.section,
        "entry": setup.entry.clone(),
        "config": setup.config.clone(),
        "snippet": if snippet.is_empty() { Value::Null } else { json!(snippet) },
        "detected": detected,
        "connect_prompt": prompt,
        "skill": skill,
        "hint": hint,
        "project": project.display().to_string(),
    });
    if json_output {
        return json_text(&report);
    }
    let mut text = format!(
        "Chamfer agent setup: {} ({})\n",
        client.display_name(),
        client.as_str()
    );
    text.push_str(&format!(
        "  installed: {}  credentials: {}\n",
        if detected["installed"] == true {
            "yes"
        } else {
            "no"
        },
        if detected["credentials_found"] == true {
            "found"
        } else {
            "not found"
        }
    ));
    if let Some(version) = detected["version"].as_str() {
        text.push_str(&format!("  version: {version}\n"));
    }
    if let Some(path) = &config_path {
        text.push_str(&format!(
            "  wrote chamfer MCP entry ({}) to {}\n",
            if created {
                "created"
            } else if replaced {
                "replaced"
            } else {
                "merged"
            },
            path.display()
        ));
    } else {
        text.push_str(&format!("  config: nothing written ({mode_note})\n"));
    }
    if !snippet.is_empty() {
        text.push_str("  snippet:\n");
        for line in snippet.lines() {
            text.push_str("    ");
            text.push_str(line);
            text.push('\n');
        }
    }
    text.push_str(&format!("  skill: {skill}\n"));
    text.push_str(&format!("  hint: {hint}\n"));
    text.push_str(&format!("  prompt: {prompt}\n"));
    Ok(text)
}
