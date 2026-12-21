//! Onboarding commands (M6-18): `chamfer setup mcp`, `chamfer setup whisper`,
//! and `chamfer doctor`.
//!
//! `setup mcp` emits (or merges into an existing config) a ready-to-run MCP
//! client entry for Claude, Cursor, or VS Code that launches `chamferd
//! --mcp-stdio`. `setup whisper` finds an installed whisper.cpp model, copies
//! a local one, or downloads one, and otherwise prints concrete hints.
//! `doctor` reports environment health with pass/warn/fail checks and exits
//! non-zero when a required check fails.

use crate::setup::check_report;
use crate::{json_text, CliError};
use chamfer_index::whisper::{find_whisper_cli, find_whisper_model};
use chamfer_media::local_install_dir;
use clap::{Args, ValueEnum};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Default whisper.cpp model installed by `chamfer setup whisper`.
pub const DEFAULT_WHISPER_MODEL: &str = "base.en";
/// Base URL for whisper.cpp ggml models on Hugging Face.
pub const WHISPER_MODEL_URL_BASE: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

/// Supported MCP clients for `chamfer setup mcp --client`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum McpClient {
    /// Claude Desktop config (`claude_desktop_config.json`, `mcpServers`).
    Claude,
    /// Cursor config (`~/.cursor/mcp.json`, `mcpServers`).
    Cursor,
    /// VS Code workspace config (`.vscode/mcp.json`, `servers`).
    Vscode,
}

impl McpClient {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Cursor => "cursor",
            Self::Vscode => "vscode",
        }
    }

    #[must_use]
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Cursor => "Cursor",
            Self::Vscode => "VS Code",
        }
    }

    #[must_use]
    pub fn section(self) -> &'static str {
        match self {
            Self::Claude | Self::Cursor => "mcpServers",
            Self::Vscode => "servers",
        }
    }
}

/// `chamfer setup mcp`
#[derive(Debug, Args)]
pub struct SetupMcpArgs {
    /// MCP client to configure: claude, cursor, or vscode.
    #[arg(long, value_enum)]
    pub client: McpClient,
    /// Print the client config JSON to stdout without reading or writing files.
    #[arg(long)]
    pub print: bool,
    /// Override the client config file path (default: the client's standard path).
    #[arg(long)]
    pub config_file: Option<PathBuf>,
    /// Project bundle the MCP server opens or creates (default `./MyVideo.chamfer`).
    #[arg(long)]
    pub project: Option<PathBuf>,
    /// Path to `chamferd` (default: next to `chamfer`, its parent, or the install folder).
    #[arg(long)]
    pub server: Option<PathBuf>,
    /// Project name when creating the bundle (default: the project file stem).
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

pub(crate) struct McpSetup {
    pub(crate) client: McpClient,
    pub(crate) section: &'static str,
    pub(crate) entry: Value,
    pub(crate) config: Value,
}

/// `chamfer setup whisper`
#[derive(Debug, Args)]
pub struct SetupWhisperArgs {
    /// Whisper model name (default `base.en` -> `ggml-base.en.bin`).
    #[arg(long, default_value = DEFAULT_WHISPER_MODEL)]
    pub model: String,
    /// Folder to look in / install into (default: user-local Chamfer whisper folder).
    #[arg(long)]
    pub dir: Option<PathBuf>,
    /// Explicit model file to check instead of the default locations.
    #[arg(long)]
    pub model_path: Option<PathBuf>,
    /// Copy an existing local ggml model file into the whisper folder.
    #[arg(long)]
    pub from_file: Option<PathBuf>,
    /// Download `ggml-<model>.bin` from the whisper.cpp Hugging Face repository.
    #[arg(long)]
    pub download: bool,
    /// Override the model download URL (implies `--download`).
    #[arg(long)]
    pub url: Option<String>,
    /// Replace an already installed model.
    #[arg(long)]
    pub force: bool,
    /// Exit non-zero when no model is found.
    #[arg(long)]
    pub require: bool,
}

pub(crate) fn absolute_path(path: &Path) -> Result<PathBuf, CliError> {
    std::path::absolute(path)
        .map_err(|err| CliError::Usage(format!("cannot resolve path '{}': {err}", path.display())))
}

pub(crate) fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn chamferd_exe_name() -> &'static str {
    if cfg!(windows) {
        "chamferd.exe"
    } else {
        "chamferd"
    }
}

/// Locate `chamferd` next to the current executable, its parent (for test
/// harnesses in `target/debug/deps`), or the Chamfer install folder.
fn resolve_chamferd() -> Option<PathBuf> {
    let exe_name = chamferd_exe_name();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join(exe_name));
                candidates.push(parent.join("chamferd").join(exe_name));
            }
        }
    }
    if let Some(parent) = local_install_dir().parent() {
        candidates.push(parent.join(exe_name));
    }
    candidates.push(local_install_dir().join(exe_name));
    candidates.into_iter().find(|candidate| candidate.is_file())
}

fn default_mcp_config_path(client: McpClient) -> PathBuf {
    match client {
        McpClient::Claude => {
            if cfg!(windows) {
                std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"))
                    .join("Claude")
                    .join("claude_desktop_config.json")
            } else if cfg!(target_os = "macos") {
                home_dir()
                    .join("Library")
                    .join("Application Support")
                    .join("Claude")
                    .join("claude_desktop_config.json")
            } else {
                home_dir()
                    .join(".config")
                    .join("Claude")
                    .join("claude_desktop_config.json")
            }
        }
        McpClient::Cursor => home_dir().join(".cursor").join("mcp.json"),
        McpClient::Vscode => std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".vscode")
            .join("mcp.json"),
    }
}

pub(crate) fn validate_actor_field(label: &str, value: &str) -> Result<String, CliError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CliError::Usage(format!("--{label} must not be empty")));
    }
    if trimmed.contains(':') || trimmed.contains(';') {
        return Err(CliError::Usage(format!(
            "--{label} must not contain ':' or ';'"
        )));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn build_mcp_setup(args: &SetupMcpArgs) -> Result<McpSetup, CliError> {
    if args.width == 0 || args.height == 0 {
        return Err(CliError::Usage(
            "--width and --height must be positive".into(),
        ));
    }
    if args.fps == 0 {
        return Err(CliError::Usage("--fps must be positive".into()));
    }
    let actor = validate_actor_field("actor", &args.actor)?;
    let token = validate_actor_field("token", &args.token)?;
    let mode = args.mode.trim();
    if !matches!(mode, "read_only" | "suggest" | "edit" | "autopilot") {
        return Err(CliError::Usage(format!(
            "invalid --mode '{mode}'; use read_only, suggest, edit, or autopilot"
        )));
    }
    let project = absolute_path(
        args.project
            .as_deref()
            .unwrap_or_else(|| Path::new("MyVideo.chamfer")),
    )?;
    let project_parent = project
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let allowlist: Vec<PathBuf> = if args.allowlist.is_empty() {
        vec![project_parent]
    } else {
        args.allowlist
            .iter()
            .map(|path| absolute_path(path))
            .collect::<Result<Vec<_>, _>>()?
    };
    let allowlist_spec = allowlist
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(";");
    let actor_spec = format!("{actor}:{mode}:{token}:{allowlist_spec}");
    let server = match &args.server {
        Some(path) => absolute_path(path)?,
        None => resolve_chamferd().unwrap_or_else(|| PathBuf::from(chamferd_exe_name())),
    };
    let name = match &args.name {
        Some(name) => name.trim().to_owned(),
        None => project
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Chamfer Project")
            .to_owned(),
    };
    if name.is_empty() {
        return Err(CliError::Usage("--name must not be empty".into()));
    }
    let server_args = vec![
        "--mcp-stdio".to_owned(),
        "--project".to_owned(),
        project.display().to_string(),
        "--create".to_owned(),
        "--name".to_owned(),
        name,
        "--width".to_owned(),
        args.width.to_string(),
        "--height".to_owned(),
        args.height.to_string(),
        "--fps".to_owned(),
        args.fps.to_string(),
        "--actor".to_owned(),
        actor_spec,
    ];
    let section = args.client.section();
    let mut entry = Map::new();
    if matches!(args.client, McpClient::Vscode) {
        entry.insert("type".to_owned(), json!("stdio"));
    }
    entry.insert("command".to_owned(), json!(server.display().to_string()));
    entry.insert("args".to_owned(), json!(server_args));
    let entry = Value::Object(entry);
    let mut servers = Map::new();
    servers.insert("chamfer".to_owned(), entry.clone());
    let mut config = Map::new();
    config.insert(section.to_owned(), Value::Object(servers));
    Ok(McpSetup {
        client: args.client,
        section,
        entry,
        config: Value::Object(config),
    })
}

/// Merge the Chamfer server entry into a client config file without clobbering
/// other servers or settings. Returns `(created, replaced)`.
pub(crate) fn write_mcp_config(
    path: &Path,
    section: &str,
    entry: &Value,
) -> Result<(bool, bool), CliError> {
    let existed = path.exists();
    let mut root: Map<String, Value> = if existed {
        let text = std::fs::read_to_string(path)?;
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                return Err(CliError::Usage(format!(
                    "existing MCP config '{}' is not a JSON object; not overwriting",
                    path.display()
                )))
            }
            Err(err) => {
                return Err(CliError::Usage(format!(
                    "existing MCP config '{}' is not valid JSON ({err}); not overwriting",
                    path.display()
                )))
            }
        }
    } else {
        Map::new()
    };
    let servers = root
        .entry(section.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(servers_map) = servers.as_object_mut() else {
        return Err(CliError::Usage(format!(
            "existing MCP config '{}' has a non-object '{section}' entry; not overwriting",
            path.display()
        )));
    };
    let replaced = servers_map.contains_key("chamfer");
    servers_map.insert("chamfer".to_owned(), entry.clone());
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(root))?;
    text.push('\n');
    std::fs::write(path, text)?;
    Ok((!existed, replaced))
}

/// Execute `chamfer setup mcp`.
pub fn cmd_setup_mcp(args: &SetupMcpArgs, json_output: bool) -> Result<String, CliError> {
    let setup = build_mcp_setup(args)?;
    if args.print {
        return json_text(&setup.config);
    }
    let config_path = match &args.config_file {
        Some(path) => absolute_path(path)?,
        None => absolute_path(&default_mcp_config_path(args.client))?,
    };
    let (created, replaced) = write_mcp_config(&config_path, setup.section, &setup.entry)?;
    let hint = format!(
        "Restart {} to load the Chamfer MCP server (see docs/mcp-setup.md).",
        setup.client.display_name()
    );
    let report = json!({
        "ok": true,
        "client": setup.client.as_str(),
        "config_path": config_path.display().to_string(),
        "section": setup.section,
        "written": true,
        "created": created,
        "replaced": replaced,
        "entry": setup.entry.clone(),
        "config": setup.config.clone(),
        "hint": hint,
    });
    if json_output {
        return json_text(&report);
    }
    let mut text = format!(
        "Wrote Chamfer MCP config for {} to {}\n",
        setup.client.as_str(),
        config_path.display()
    );
    text.push_str(&format!("  section: {}\n", setup.section));
    text.push_str(&format!(
        "  command: {}\n",
        setup.entry["command"].as_str().unwrap_or_default()
    ));
    text.push_str(&format!("  hint: {hint}\n"));
    Ok(text)
}

/// User-local folder where `chamfer setup whisper` installs models.
#[must_use]
pub fn local_whisper_dir() -> PathBuf {
    local_install_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("chamfer"))
        .join("whisper")
}

fn validate_model_name(name: &str) -> Result<String, CliError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
    {
        return Err(CliError::Usage(format!(
            "invalid whisper model name '{name}'; use letters, digits, '.', '-', or '_' (for example `base.en` or `tiny`)"
        )));
    }
    Ok(trimmed.to_owned())
}

fn model_file_name(model: &str) -> String {
    format!("ggml-{model}.bin")
}

fn local_whisper_models(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut models: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("bin"))
        })
        .collect();
    models.sort();
    models
}

fn whisper_binary_json() -> Value {
    match find_whisper_cli() {
        Some(path) => json!({"found": true, "path": path.display().to_string()}),
        None => json!({"found": false, "path": Value::Null}),
    }
}

/// Execute `chamfer setup whisper`.
pub fn cmd_setup_whisper(args: &SetupWhisperArgs, json_output: bool) -> Result<String, CliError> {
    let model = validate_model_name(&args.model)?;
    let install_dir = match &args.dir {
        Some(dir) => absolute_path(dir)?,
        None => absolute_path(&local_whisper_dir())?,
    };
    let target = install_dir.join(model_file_name(&model));
    let downloading = args.download || args.url.is_some();
    if args.from_file.is_some() && downloading {
        return Err(CliError::Usage(
            "choose only one of --from-file or --download/--url".into(),
        ));
    }
    let mut copied = false;
    let mut downloaded = false;
    let mut already_present = false;
    let mut source: Option<String> = None;

    if let Some(source_file) = &args.from_file {
        let source_file = absolute_path(source_file)?;
        if !source_file.is_file() {
            return Err(CliError::Usage(format!(
                "--from-file '{}' is not a file",
                source_file.display()
            )));
        }
        if std::fs::metadata(&source_file)?.len() == 0 {
            return Err(CliError::Usage(format!(
                "--from-file '{}' is empty",
                source_file.display()
            )));
        }
        if target.is_file() && !args.force {
            already_present = true;
        } else {
            std::fs::create_dir_all(&install_dir)?;
            let temp = target.with_extension("bin.part");
            std::fs::copy(&source_file, &temp).map_err(|err| {
                CliError::Usage(format!(
                    "cannot copy whisper model '{}' to '{}': {err}",
                    source_file.display(),
                    target.display()
                ))
            })?;
            if target.exists() {
                std::fs::remove_file(&target)?;
            }
            std::fs::rename(&temp, &target)?;
            copied = true;
            source = Some(format!("file {}", source_file.display()));
        }
    } else if downloading {
        let url = args.url.clone().unwrap_or_else(|| {
            format!(
                "{WHISPER_MODEL_URL_BASE}/{}",
                model_file_name(model.as_str())
            )
        });
        if target.is_file() && !args.force {
            already_present = true;
        } else {
            std::fs::create_dir_all(&install_dir)?;
            let temp = install_dir.join(format!(
                "{}.part-{}",
                model_file_name(&model),
                std::process::id()
            ));
            let _ = std::fs::remove_file(&temp);
            crate::setup::download_file(&url, &temp).map_err(|err| {
                CliError::Usage(format!(
                    "{err}; check your network connection or use `chamfer setup whisper --from-file <local ggml model>`"
                ))
            })?;
            let len = std::fs::metadata(&temp).map(|meta| meta.len()).unwrap_or(0);
            if len == 0 {
                let _ = std::fs::remove_file(&temp);
                return Err(CliError::Usage(format!(
                    "downloaded whisper model from {url} is empty"
                )));
            }
            if target.exists() {
                std::fs::remove_file(&target)?;
            }
            std::fs::rename(&temp, &target)?;
            downloaded = true;
            source = Some(format!("download {url}"));
        }
    }

    let explicit = match &args.model_path {
        Some(path) => {
            let path = absolute_path(path)?;
            if !path.is_file() {
                return Err(CliError::Usage(format!(
                    "--model-path '{}' is not a file",
                    path.display()
                )));
            }
            Some(path)
        }
        None => None,
    };
    let env_model = std::env::var_os("CHAMFER_WHISPER_MODEL")
        .map(PathBuf::from)
        .filter(|path| path.is_file());
    let found_path: Option<PathBuf> = if copied || downloaded || already_present {
        Some(target.clone())
    } else if let Some(path) = explicit {
        Some(path)
    } else if let Some(path) = env_model.clone() {
        Some(path)
    } else if target.is_file() {
        Some(target.clone())
    } else {
        None
    };
    let found = found_path.is_some();
    let binary = whisper_binary_json();
    let binary_found = binary["found"].as_bool().unwrap_or(false);
    let mut hints: Vec<String> = Vec::new();
    if !found {
        hints.push(format!("No whisper model found at '{}'.", target.display()));
        hints.push(format!(
            "Run `chamfer setup whisper --download` to fetch {} (~75-150 MB), or `chamfer setup whisper --from-file <path-to-ggml-model.bin>` to install a local model.",
            model_file_name(&model)
        ));
        hints.push(format!(
            "Point Chamfer at the model with CHAMFER_WHISPER_MODEL (PowerShell: $env:CHAMFER_WHISPER_MODEL = '{}').",
            target.display()
        ));
    } else if let Some(path) = &found_path {
        if env_model.as_deref() != Some(path.as_path()) {
            hints.push(format!(
                "Activate the model with CHAMFER_WHISPER_MODEL (PowerShell: $env:CHAMFER_WHISPER_MODEL = '{}').",
                path.display()
            ));
        }
    }
    if !binary_found {
        hints.push(
            "No whisper.cpp CLI found: install whisper.cpp (`whisper-cli`), put it on PATH or set CHAMFER_WHISPER_BIN, or build with the `whisper-rs` feature. Without it Chamfer uses deterministic word timing from the brief text.".to_owned(),
        );
    }
    if args.require && !found {
        return Err(CliError::Usage(format!(
            "whisper model '{}' is not installed; run `chamfer setup whisper --download` or pass --from-file",
            model
        )));
    }
    let report = json!({
        "ok": found,
        "found": found,
        "downloaded": downloaded,
        "copied": copied,
        "already_present": already_present,
        "model": model,
        "install_dir": install_dir.display().to_string(),
        "path": found_path.as_ref().map(|path| path.display().to_string()),
        "source": source,
        "env": {
            "CHAMFER_WHISPER_MODEL": found_path.as_ref().map(|path| path.display().to_string())
        },
        "binary": binary,
        "hints": hints,
    });
    if json_output {
        return json_text(&report);
    }
    let mut text = String::new();
    if found {
        let status = if downloaded {
            "downloaded"
        } else if copied {
            "installed"
        } else if already_present {
            "already installed"
        } else {
            "OK"
        };
        text.push_str(&format!("Whisper model: {status}\n"));
        text.push_str(&format!("model: {model}\n"));
        if let Some(path) = &found_path {
            text.push_str(&format!("path: {}\n", path.display()));
        }
    } else {
        text.push_str("Whisper model: NOT FOUND\n");
        text.push_str(&format!("model: {model}\n"));
        text.push_str(&format!("expected: {}\n", target.display()));
    }
    match binary["path"].as_str() {
        Some(path) => text.push_str(&format!("whisper cli: {path}\n")),
        None => text.push_str("whisper cli: not found\n"),
    }
    if let Some(source) = &source {
        text.push_str(&format!("source: {source}\n"));
    }
    for hint in &hints {
        text.push_str(&format!("hint: {hint}\n"));
    }
    Ok(text)
}

fn doctor_report() -> Value {
    let ffmpeg = check_report();
    let ffmpeg_ok = ffmpeg["ok"].as_bool().unwrap_or(false);
    let ffmpeg_hints: Vec<String> = ffmpeg["hints"]
        .as_array()
        .map(|hints| {
            hints
                .iter()
                .filter_map(|hint| hint.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let ffmpeg_summary = if ffmpeg_ok {
        format!(
            "ffmpeg at {} (auto encoder {})",
            ffmpeg["ffmpeg"]["ffmpeg_path"]
                .as_str()
                .unwrap_or("unknown"),
            ffmpeg["ffmpeg"]["auto_encoder"]
                .as_str()
                .unwrap_or("unknown")
        )
    } else {
        format!(
            "ffmpeg not found: {}",
            ffmpeg["ffmpeg"]["error"].as_str().unwrap_or("not located")
        )
    };
    let ffmpeg_check = json!({
        "name": "ffmpeg",
        "status": if ffmpeg_ok { "pass" } else { "fail" },
        "required": true,
        "summary": ffmpeg_summary,
        "details": ffmpeg["ffmpeg"].clone(),
        "hints": ffmpeg_hints,
    });

    let whisper_dir = local_whisper_dir();
    let local_models = local_whisper_models(&whisper_dir);
    let env_model = find_whisper_model(None);
    let model = env_model.clone().or_else(|| local_models.first().cloned());
    let binary = find_whisper_cli();
    let whisper_pass = model.is_some() && binary.is_some();
    let whisper_summary = match (&binary, &model) {
        (Some(binary), Some(model)) => format!(
            "whisper-cli at {} and model {}",
            binary.display(),
            model.display()
        ),
        (None, Some(model)) => format!(
            "model {} found but no whisper.cpp CLI on PATH or CHAMFER_WHISPER_BIN",
            model.display()
        ),
        (Some(binary), None) => format!("whisper-cli at {} but no model found", binary.display()),
        (None, None) => {
            "no whisper.cpp CLI and no model found (captions fall back to brief text timing)"
                .to_owned()
        }
    };
    let mut whisper_hints: Vec<String> = Vec::new();
    if binary.is_none() {
        whisper_hints.push(
            "Install whisper.cpp (`whisper-cli`), put it on PATH or set CHAMFER_WHISPER_BIN, or build with the `whisper-rs` feature."
                .to_owned(),
        );
    }
    if model.is_none() {
        whisper_hints.push(
            "Run `chamfer setup whisper --download` or `chamfer setup whisper --from-file <path>`."
                .to_owned(),
        );
    }
    if env_model.is_none() {
        if let Some(model) = &model {
            whisper_hints.push(format!(
                "Set CHAMFER_WHISPER_MODEL='{}' so analysis uses the installed model.",
                model.display()
            ));
        }
    }
    let whisper_check = json!({
        "name": "whisper",
        "status": if whisper_pass { "pass" } else { "warn" },
        "required": false,
        "summary": whisper_summary,
        "details": {
            "binary": binary.as_ref().map(|path| path.display().to_string()),
            "model": model.as_ref().map(|path| path.display().to_string()),
            "env_model": env_model.as_ref().map(|path| path.display().to_string()),
            "local_dir": whisper_dir.display().to_string(),
            "local_models": local_models.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
        },
        "hints": whisper_hints,
    });

    let chamferd = resolve_chamferd();
    let mcp_pass = chamferd.is_some();
    let mcp_summary = match &chamferd {
        Some(path) => format!("chamferd at {}", path.display()),
        None => "chamferd not found next to chamfer or in the Chamfer install folder; pass --server to `chamfer setup mcp`".to_owned(),
    };
    let mcp_hints = if mcp_pass {
        Vec::new()
    } else {
        vec!["Build or install chamferd, or pass --server <path-to-chamferd> to `chamfer setup mcp`.".to_owned()]
    };
    let mcp_check = json!({
        "name": "mcp_daemon",
        "status": if mcp_pass { "pass" } else { "warn" },
        "required": false,
        "summary": mcp_summary,
        "details": {"path": chamferd.as_ref().map(|path| path.display().to_string())},
        "hints": mcp_hints,
    });

    let env_names = [
        "CHAMFER_FFMPEG",
        "CHAMFER_FFPROBE",
        "CHAMFER_FFMPEG_DIR",
        "CHAMFER_WHISPER_MODEL",
        "CHAMFER_WHISPER_BIN",
    ];
    let env_overrides: Vec<&str> = env_names
        .into_iter()
        .filter(|name| std::env::var_os(name).is_some())
        .collect();
    let environment_summary = if env_overrides.is_empty() {
        "no Chamfer environment overrides set".to_owned()
    } else {
        format!("overrides: {}", env_overrides.join(", "))
    };
    let environment_check = json!({
        "name": "environment",
        "status": "pass",
        "required": false,
        "summary": environment_summary,
        "details": {
            "overrides": env_overrides,
            "local_install_dir": local_install_dir().display().to_string(),
            "local_whisper_dir": whisper_dir.display().to_string(),
        },
        "hints": [],
    });

    let checks = vec![ffmpeg_check, whisper_check, mcp_check, environment_check];
    let failed: Vec<String> = checks
        .iter()
        .filter(|check| check["status"] == "fail")
        .filter_map(|check| check["name"].as_str().map(str::to_owned))
        .collect();
    let warnings: Vec<String> = checks
        .iter()
        .filter(|check| check["status"] == "warn")
        .filter_map(|check| check["name"].as_str().map(str::to_owned))
        .collect();
    let ok = failed.is_empty();
    let health = if !ok {
        "unhealthy"
    } else if !warnings.is_empty() {
        "degraded"
    } else {
        "ok"
    };
    let hints: Vec<String> = checks
        .iter()
        .flat_map(|check| check["hints"].as_array().cloned().unwrap_or_default())
        .filter_map(|hint| hint.as_str().map(str::to_owned))
        .collect();
    json!({
        "ok": ok,
        "health": health,
        "version": ffmpeg["version"].clone(),
        "checks": checks,
        "failed": failed,
        "warnings": warnings,
        "hints": hints,
    })
}

fn doctor_human_text(report: &Value) -> String {
    let health = report["health"]
        .as_str()
        .unwrap_or("unknown")
        .to_ascii_uppercase();
    let failed = report["failed"].as_array().map_or(0, Vec::len);
    let warnings = report["warnings"].as_array().map_or(0, Vec::len);
    let mut text = format!("Chamfer doctor: {health} ({failed} failed, {warnings} warning(s))\n");
    if let Some(checks) = report["checks"].as_array() {
        for check in checks {
            let status = check["status"]
                .as_str()
                .unwrap_or("unknown")
                .to_ascii_uppercase();
            text.push_str(&format!(
                "[{status}] {}: {}\n",
                check["name"].as_str().unwrap_or("unknown"),
                check["summary"].as_str().unwrap_or_default()
            ));
        }
    }
    if let Some(hints) = report["hints"].as_array() {
        if !hints.is_empty() {
            text.push_str("hints:\n");
            for hint in hints {
                if let Some(hint) = hint.as_str() {
                    text.push_str(&format!("  - {hint}\n"));
                }
            }
        }
    }
    text
}

/// Execute `chamfer doctor`. Exits non-zero (via [`CliError::Exit`]) when a
/// required check fails while still emitting the report on stdout.
pub fn cmd_doctor(json_output: bool) -> Result<String, CliError> {
    let report = doctor_report();
    let ok = report["ok"].as_bool().unwrap_or(false);
    let output = if json_output {
        json_text(&report)?
    } else {
        doctor_human_text(&report)
    };
    if ok {
        Ok(output)
    } else {
        Err(CliError::Exit { code: 1, output })
    }
}
