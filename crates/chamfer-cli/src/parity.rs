//! CLI parity with the shared agent tool surface (M6-13).
//!
//! `tool`, `recipe`, and the typed workflow wrappers open a
//! [`ProjectSession`] and call [`call_tool`], so permissions, scopes, locks,
//! audit records, receipts, and the op bus are identical to HTTP, WebSocket,
//! and MCP. `--actor` and `--mode` select the actor recorded for every call.

use crate::CliError;
use chamfer_agent::mcp::{recipe_description, tool_descriptors, TOOL_NAMES};
use chamfer_agent::recipes::RECIPES;
use chamfer_agent::{
    call_tool, call_tool_batch, parse_batch_request, ActorConfig, PermissionMode, ProjectSession,
    ToolOutput,
};
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long `--wait` and `jobs wait` poll a render job before failing.
const WAIT_TIMEOUT: Duration = Duration::from_secs(1800);
/// Delay between job status polls.
const WAIT_POLL: Duration = Duration::from_millis(50);

/// Shared actor flags for tool-backed commands.
#[derive(Debug, Args, Clone)]
pub struct ActorArgs {
    /// Actor name recorded in audit and undo history.
    #[arg(long, default_value = "cli")]
    pub actor: String,
    /// Permission mode: read_only, suggest, edit, or autopilot.
    #[arg(long, default_value = "autopilot")]
    pub mode: String,
}

impl ActorArgs {
    pub(crate) fn resolve(&self) -> Result<ActorConfig, CliError> {
        let name = self.actor.trim();
        if name.is_empty() {
            return Err(CliError::Usage("--actor must not be empty".into()));
        }
        let mode: PermissionMode = self
            .mode
            .parse()
            .map_err(|err: String| CliError::Usage(err))?;
        Ok(ActorConfig::new(name, format!("local-{name}-token"), mode))
    }
}

/// `chamfer tool ...`
#[derive(Debug, Args)]
pub struct ToolArgs {
    #[command(subcommand)]
    pub command: ToolCommand,
}

#[derive(Debug, Subcommand)]
pub enum ToolCommand {
    /// List every agent tool with its summary.
    List(ToolListArgs),
    /// Print the JSON Schema for one tool.
    Schema(ToolSchemaArgs),
    /// Call any agent tool through the shared permission and op bus.
    Call(ToolCallArgs),
    /// Run a sequential, non-atomic batch of tool calls from a JSON file.
    Batch(ToolBatchArgs),
}

#[derive(Debug, Args)]
pub struct ToolListArgs {
    /// Only show tools whose name or description contains this text.
    #[arg(long)]
    pub query: Option<String>,
    /// Check enabled state against this actor mode (read_only, suggest, edit, autopilot).
    #[arg(long)]
    pub mode: Option<String>,
}

#[derive(Debug, Args)]
pub struct ToolSchemaArgs {
    /// Tool name (see `chamfer tool list`).
    pub tool: String,
}

#[derive(Debug, Args)]
pub struct ToolCallArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Tool name (see `chamfer tool list`).
    pub tool: String,
    /// Tool arguments as a JSON object.
    #[arg(long, conflicts_with = "args_file")]
    pub args: Option<String>,
    /// Read tool arguments (JSON object) from a file; `-` reads stdin.
    #[arg(long)]
    pub args_file: Option<PathBuf>,
    #[command(flatten)]
    pub actor: ActorArgs,
}

#[derive(Debug, Args)]
pub struct ToolBatchArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Read a batch request JSON object from a file; `-` reads stdin.
    #[arg(long)]
    pub file: PathBuf,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// `chamfer recipe ...`
#[derive(Debug, Args)]
pub struct RecipeArgs {
    #[command(subcommand)]
    pub command: RecipeCommand,
}

#[derive(Debug, Subcommand)]
pub enum RecipeCommand {
    /// List built-in skill recipes and what they do.
    List,
    /// Run a built-in skill recipe through the op bus.
    Run(RecipeRunArgs),
}

#[derive(Debug, Args)]
pub struct RecipeRunArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Recipe name (see `chamfer recipe list`).
    pub recipe: String,
    /// Recipe options as a JSON object.
    #[arg(long, conflicts_with = "options_file")]
    pub options: Option<String>,
    /// Read recipe options (JSON object) from a file; `-` reads stdin.
    #[arg(long)]
    pub options_file: Option<PathBuf>,
    /// Override a blocking QC failure before export.
    #[arg(long)]
    pub force: bool,
    /// Wait for any render jobs queued by the recipe and report their status.
    #[arg(long)]
    pub wait: bool,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// `chamfer analysis ...`
#[derive(Debug, Args)]
pub struct AnalysisArgs {
    #[command(subcommand)]
    pub command: AnalysisCommand,
}

#[derive(Debug, Subcommand)]
pub enum AnalysisCommand {
    /// Run content-hash-cached analysis for an asset.
    Start(AnalysisStartArgs),
    /// Show one analysis job or list stored analysis jobs.
    Status(AnalysisStatusArgs),
    /// Cancel a queued or interrupted analysis job.
    Cancel(AnalysisCancelArgs),
}

#[derive(Debug, Args)]
pub struct AnalysisStartArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Asset id, name, or path (defaults to the first video asset).
    #[arg(long)]
    pub asset: Option<String>,
    /// Comma-separated kinds (transcript, silence, scenes, beats, subjects).
    #[arg(long)]
    pub kinds: Option<String>,
    /// Transcript engine hint, for example `whisper`.
    #[arg(long)]
    pub engine: Option<String>,
    /// Whisper model path.
    #[arg(long)]
    pub model_path: Option<PathBuf>,
    /// Inline transcript text for deterministic text analysis.
    #[arg(long)]
    pub text: Option<String>,
    /// Fixture payload as a JSON object for deterministic analysis.
    #[arg(long)]
    pub payload: Option<String>,
    /// Queue the analysis jobs without running them inline.
    #[arg(long)]
    pub queue_only: bool,
    /// Recompute analyses even when a cached result exists.
    #[arg(long)]
    pub refresh: bool,
    #[command(flatten)]
    pub actor: ActorArgs,
}

#[derive(Debug, Args)]
pub struct AnalysisStatusArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Filter stored jobs to one asset.
    #[arg(long)]
    pub asset: Option<String>,
    /// Show one job by its job key.
    #[arg(long)]
    pub job_key: Option<String>,
    #[command(flatten)]
    pub actor: ActorArgs,
}

#[derive(Debug, Args)]
pub struct AnalysisCancelArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Analysis job key to cancel.
    #[arg(long)]
    pub job_key: String,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// `chamfer captions ...`
#[derive(Debug, Args)]
pub struct CaptionsArgs {
    #[command(subcommand)]
    pub command: CaptionsCommand,
}

#[derive(Debug, Subcommand)]
pub enum CaptionsCommand {
    /// Export timeline captions as SRT or WebVTT.
    Export(CaptionsExportArgs),
    /// Import SRT or WebVTT captions into the timeline.
    Import(CaptionsImportArgs),
}

#[derive(Debug, Args)]
pub struct CaptionsExportArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Output format: srt or vtt.
    #[arg(long, default_value = "srt")]
    pub format: String,
    /// Write the captions to a file instead of stdout.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    #[command(flatten)]
    pub actor: ActorArgs,
}

#[derive(Debug, Args)]
pub struct CaptionsImportArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// SRT or WebVTT file to import.
    pub file: PathBuf,
    /// Append to existing captions instead of replacing them.
    #[arg(long)]
    pub append: bool,
    /// Caption style preset or JSON object, for example `karaoke`.
    #[arg(long)]
    pub style: Option<String>,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// `chamfer jobs ...`
#[derive(Debug, Args)]
pub struct JobsArgs {
    #[command(subcommand)]
    pub command: JobsCommand,
}

#[derive(Debug, Subcommand)]
pub enum JobsCommand {
    /// List durable render jobs.
    List(JobsListArgs),
    /// Show one render job.
    Status(JobsStatusArgs),
    /// Cancel a queued or running render job.
    Cancel(JobsCancelArgs),
    /// Wait for a render job to reach a terminal state.
    Wait(JobsWaitArgs),
}

#[derive(Debug, Args)]
pub struct JobsListArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    #[command(flatten)]
    pub actor: ActorArgs,
}

#[derive(Debug, Args)]
pub struct JobsStatusArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Render job id.
    pub job_id: String,
    #[command(flatten)]
    pub actor: ActorArgs,
}

#[derive(Debug, Args)]
pub struct JobsCancelArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Render job id.
    pub job_id: String,
    #[command(flatten)]
    pub actor: ActorArgs,
}

#[derive(Debug, Args)]
pub struct JobsWaitArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Render job id.
    pub job_id: String,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// `chamfer variants ...`
#[derive(Debug, Args)]
pub struct VariantsArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Output folder for variant MP4s.
    #[arg(long)]
    pub output_dir: PathBuf,
    /// File name stem for the variant outputs (defaults to the sequence name).
    #[arg(long)]
    pub basename: Option<String>,
    /// Comma-separated presets: 16:9, 9:16, 1:1, 4:5 (defaults to all four).
    #[arg(long)]
    pub presets: Option<String>,
    /// Override the output resolution scale.
    #[arg(long)]
    pub scale: Option<f64>,
    /// Focus x in 0..=1 for cover reframing.
    #[arg(long)]
    pub focus_x: Option<f64>,
    /// Focus y in 0..=1 for cover reframing.
    #[arg(long)]
    pub focus_y: Option<f64>,
    /// Constant rate factor (0-51).
    #[arg(long)]
    pub crf: Option<u32>,
    /// Encoder preset override.
    #[arg(long)]
    pub preset: Option<String>,
    /// EBU R128 target loudness in LUFS.
    #[arg(long, allow_hyphen_values = true)]
    pub target_lufs: Option<f32>,
    /// True-peak ceiling in dB.
    #[arg(long, allow_hyphen_values = true)]
    pub true_peak_db: Option<f32>,
    /// Wait for the queued variant render jobs and report their status.
    #[arg(long)]
    pub wait: bool,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// `chamfer loudness ...`
#[derive(Debug, Args)]
pub struct LoudnessArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// EBU R128 target loudness in LUFS for the shortfall report.
    #[arg(long, allow_hyphen_values = true)]
    pub target_lufs: Option<f32>,
    /// True-peak ceiling in dB for the shortfall report.
    #[arg(long, allow_hyphen_values = true)]
    pub true_peak_db: Option<f32>,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// `chamfer relink ...`
#[derive(Debug, Args)]
pub struct RelinkArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Offline asset id to relink (requires `--path`).
    #[arg(long)]
    pub asset: Option<String>,
    /// New media file for `--asset`.
    #[arg(long)]
    pub path: Option<PathBuf>,
    /// Folder to scan for files matching offline asset names.
    #[arg(long)]
    pub folder: Option<PathBuf>,
    /// Report what would change without applying.
    #[arg(long)]
    pub dry_run: bool,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// Execute `chamfer tool ...`.
pub fn cmd_tool(args: ToolArgs, json_output: bool) -> Result<String, CliError> {
    match args.command {
        ToolCommand::List(list) => cmd_tool_list(&list, json_output),
        ToolCommand::Schema(schema) => cmd_tool_schema(&schema),
        ToolCommand::Call(call) => cmd_tool_call(&call),
        ToolCommand::Batch(batch) => cmd_tool_batch(&batch),
    }
}

fn cmd_tool_list(args: &ToolListArgs, json_output: bool) -> Result<String, CliError> {
    let descriptors = tool_descriptors();
    let query = args.query.as_deref().map(str::to_ascii_lowercase);
    let mode = args
        .mode
        .as_deref()
        .map(|value| value.parse::<PermissionMode>().map_err(CliError::Usage))
        .transpose()?;
    let mut tools = Vec::new();
    for name in TOOL_NAMES {
        let Some(descriptor) = descriptors
            .iter()
            .find(|descriptor| descriptor["name"].as_str() == Some(*name))
        else {
            continue;
        };
        let description = descriptor["description"].as_str().unwrap_or_default();
        if let Some(needle) = query.as_deref() {
            let matches = name.to_ascii_lowercase().contains(needle)
                || description.to_ascii_lowercase().contains(needle)
                || descriptor["title"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(needle);
            if !matches {
                continue;
            }
        }
        let class = chamfer_agent::permissions::tool_class(name);
        let (enabled, reason) = match (class, mode) {
            (Some(class), Some(mode)) => {
                match chamfer_agent::permissions::mode_denial(mode, name, class) {
                    None => (true, format!("enabled: allowed in {} mode", mode.as_str())),
                    Some(reason) => (false, format!("disabled: {reason}")),
                }
            }
            (Some(chamfer_agent::ToolClass::Read | chamfer_agent::ToolClass::Preview), None) => (
                true,
                "enabled: read-only tool; allowed in every mode".to_owned(),
            ),
            (Some(class), None) => (
                true,
                format!(
                    "enabled in edit and autopilot modes; requires {} access",
                    class.as_str()
                ),
            ),
            (None, _) => (false, "disabled: tool has no permission class".to_owned()),
        };
        tools.push(json!({
            "name": name,
            "title": descriptor["title"],
            "class": class.map(chamfer_agent::ToolClass::as_str),
            "read_only": descriptor["annotations"]["readOnlyHint"],
            "destructive": descriptor["annotations"]["destructiveHint"],
            "enabled": enabled,
            "reason": reason,
            "description": description
        }));
    }
    if json_output {
        return crate::json_text(&json!({
            "count": tools.len(),
            "mode": mode.map(PermissionMode::as_str),
            "tools": tools
        }));
    }
    let mut text = String::new();
    for tool in &tools {
        text.push_str(&format!(
            "{} - {} [{}]\n",
            tool["name"].as_str().unwrap_or_default(),
            tool["description"].as_str().unwrap_or_default(),
            tool["reason"].as_str().unwrap_or_default()
        ));
    }
    Ok(text)
}

fn cmd_tool_schema(args: &ToolSchemaArgs) -> Result<String, CliError> {
    let descriptors = tool_descriptors();
    let descriptor = descriptors
        .into_iter()
        .find(|descriptor| descriptor["name"].as_str() == Some(args.tool.as_str()))
        .ok_or_else(|| CliError::NotFound(format!("tool '{}'", args.tool)))?;
    crate::json_text(&descriptor)
}

fn cmd_tool_call(args: &ToolCallArgs) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let tool_args = read_json_object(args.args.as_deref(), args.args_file.as_ref(), "tool args")?;
    let session = open_session(&args.bundle)?;
    let output = call_tool(&session, &actor, &args.tool, Value::Object(tool_args))?;
    emit_envelope(&output)
}

fn cmd_tool_batch(args: &ToolBatchArgs) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let raw = if args.file.to_str() == Some("-") {
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        buffer
    } else {
        fs::read_to_string(&args.file)?
    };
    let value: Value = serde_json::from_str(&raw)?;
    let request = parse_batch_request(&value)
        .map_err(|err| CliError::Usage(format!("invalid batch request: {}", err.message)))?;
    let session = open_session(&args.bundle)?;
    let envelope = call_tool_batch(&session, &actor, &request);
    let output = crate::json_text(&envelope)?;
    if envelope.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(output)
    } else {
        Err(CliError::Exit { code: 1, output })
    }
}

/// Execute `chamfer recipe ...`.
pub fn cmd_recipe(args: RecipeArgs, json_output: bool) -> Result<String, CliError> {
    match args.command {
        RecipeCommand::List => cmd_recipe_list(json_output),
        RecipeCommand::Run(run) => cmd_recipe_run(&run, json_output),
    }
}

fn cmd_recipe_list(json_output: bool) -> Result<String, CliError> {
    let recipes: Vec<Value> = RECIPES
        .iter()
        .map(|name| json!({"name": name, "description": recipe_description(name)}))
        .collect();
    if json_output {
        return crate::json_text(&json!({"count": recipes.len(), "recipes": recipes}));
    }
    let mut text = String::new();
    for recipe in &recipes {
        text.push_str(&format!(
            "{} - {}\n",
            recipe["name"].as_str().unwrap_or_default(),
            recipe["description"].as_str().unwrap_or_default()
        ));
    }
    Ok(text)
}

fn cmd_recipe_run(args: &RecipeRunArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let options = read_json_object(
        args.options.as_deref(),
        args.options_file.as_ref(),
        "recipe options",
    )?;
    let session = open_session(&args.bundle)?;
    let mut output = call_tool(
        &session,
        &actor,
        "recipe_run",
        json!({"recipe": args.recipe.as_str(), "options": options, "force": args.force}),
    )?;
    if args.wait {
        let waited = wait_for_queued_jobs(&session, &actor, &mut output.data)?;
        output.data["waited_jobs"] = Value::Array(waited);
    }
    emit_output(&output, json_output)
}

/// Execute `chamfer analysis ...`.
pub fn cmd_analysis(args: AnalysisArgs, json_output: bool) -> Result<String, CliError> {
    match args.command {
        AnalysisCommand::Start(start) => cmd_analysis_start(&start, json_output),
        AnalysisCommand::Status(status) => cmd_analysis_status(&status, json_output),
        AnalysisCommand::Cancel(cancel) => cmd_analysis_cancel(&cancel, json_output),
    }
}

fn cmd_analysis_start(args: &AnalysisStartArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let mut tool_args = Map::new();
    if let Some(asset) = &args.asset {
        tool_args.insert("asset_id".into(), json!(asset));
    }
    if let Some(kinds) = &args.kinds {
        let list: Vec<Value> = kinds
            .split(',')
            .map(str::trim)
            .filter(|kind| !kind.is_empty())
            .map(|kind| json!(kind))
            .collect();
        if list.is_empty() {
            return Err(CliError::Usage(
                "--kinds must list at least one analysis kind".into(),
            ));
        }
        tool_args.insert("kinds".into(), Value::Array(list));
    }
    if let Some(engine) = &args.engine {
        tool_args.insert("engine".into(), json!(engine));
    }
    if let Some(model_path) = &args.model_path {
        tool_args.insert(
            "model_path".into(),
            json!(absolute_path(model_path)?.display().to_string()),
        );
    }
    if let Some(text) = &args.text {
        tool_args.insert("text".into(), json!(text));
    }
    if let Some(payload) = &args.payload {
        tool_args.insert("payload".into(), serde_json::from_str(payload)?);
    }
    if args.queue_only {
        tool_args.insert("queue_only".into(), json!(true));
    }
    if args.refresh {
        tool_args.insert("refresh".into(), json!(true));
    }
    let session = open_session(&args.bundle)?;
    let output = call_tool(&session, &actor, "analysis_start", Value::Object(tool_args))?;
    emit_output(&output, json_output)
}

fn cmd_analysis_status(args: &AnalysisStatusArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let mut tool_args = Map::new();
    if let Some(asset) = &args.asset {
        tool_args.insert("asset_id".into(), json!(asset));
    }
    if let Some(job_key) = &args.job_key {
        tool_args.insert("job_key".into(), json!(job_key));
    }
    let session = open_session(&args.bundle)?;
    let output = call_tool(
        &session,
        &actor,
        "analysis_status",
        Value::Object(tool_args),
    )?;
    emit_output(&output, json_output)
}

fn cmd_analysis_cancel(args: &AnalysisCancelArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let session = open_session(&args.bundle)?;
    let output = call_tool(
        &session,
        &actor,
        "analysis_cancel",
        json!({"job_key": args.job_key}),
    )?;
    emit_output(&output, json_output)
}

/// Execute `chamfer captions ...`.
pub fn cmd_captions(args: CaptionsArgs, json_output: bool) -> Result<String, CliError> {
    match args.command {
        CaptionsCommand::Export(export) => cmd_captions_export(&export, json_output),
        CaptionsCommand::Import(import) => cmd_captions_import(&import, json_output),
    }
}

fn cmd_captions_export(args: &CaptionsExportArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let mut tool_args = Map::new();
    tool_args.insert(
        "format".into(),
        json!(args.format.trim().to_ascii_lowercase()),
    );
    if let Some(output) = &args.output {
        tool_args.insert(
            "output".into(),
            json!(absolute_path(output)?.display().to_string()),
        );
    }
    let session = open_session(&args.bundle)?;
    let output = call_tool(
        &session,
        &actor,
        "captions_export",
        Value::Object(tool_args),
    )?;
    if json_output {
        return emit_envelope(&output);
    }
    if args.output.is_none() {
        return Ok(output
            .data
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned());
    }
    human_tool_text(&output)
}

fn cmd_captions_import(args: &CaptionsImportArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let path = absolute_path(&args.file)?;
    let mut tool_args = Map::new();
    tool_args.insert("path".into(), json!(path.display().to_string()));
    tool_args.insert("replace".into(), json!(!args.append));
    if let Some(style) = &args.style {
        let value =
            serde_json::from_str::<Value>(style).unwrap_or_else(|_| Value::String(style.clone()));
        tool_args.insert("style".into(), value);
    }
    let session = open_session(&args.bundle)?;
    let output = call_tool(
        &session,
        &actor,
        "captions_import",
        Value::Object(tool_args),
    )?;
    emit_output(&output, json_output)
}

/// Execute `chamfer jobs ...`.
pub fn cmd_jobs(args: JobsArgs, json_output: bool) -> Result<String, CliError> {
    match args.command {
        JobsCommand::List(list) => {
            let actor = list.actor.resolve()?;
            let session = open_session(&list.bundle)?;
            let output = call_tool(&session, &actor, "job_status", json!({}))?;
            emit_output(&output, json_output)
        }
        JobsCommand::Status(status) => {
            let actor = status.actor.resolve()?;
            let session = open_session(&status.bundle)?;
            let output = call_tool(
                &session,
                &actor,
                "job_status",
                json!({"job_id": status.job_id}),
            )?;
            emit_output(&output, json_output)
        }
        JobsCommand::Cancel(cancel) => {
            let actor = cancel.actor.resolve()?;
            let session = open_session(&cancel.bundle)?;
            let output = call_tool(
                &session,
                &actor,
                "job_cancel",
                json!({"job_id": cancel.job_id}),
            )?;
            emit_output(&output, json_output)
        }
        JobsCommand::Wait(wait) => {
            let actor = wait.actor.resolve()?;
            let session = open_session(&wait.bundle)?;
            let job = wait_for_job(&session, &actor, &wait.job_id)?;
            let output = ToolOutput {
                tool: "job_status".into(),
                revision: session.revision(),
                data: json!({"job": job}),
            };
            emit_output(&output, json_output)
        }
    }
}

/// Execute `chamfer variants ...`.
pub fn cmd_variants(args: VariantsArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let mut tool_args = Map::new();
    tool_args.insert(
        "output_dir".into(),
        json!(absolute_path(&args.output_dir)?.display().to_string()),
    );
    if let Some(basename) = &args.basename {
        tool_args.insert("basename".into(), json!(basename));
    }
    if let Some(presets) = &args.presets {
        let list: Vec<Value> = presets
            .split(',')
            .map(str::trim)
            .filter(|preset| !preset.is_empty())
            .map(|preset| json!(preset))
            .collect();
        if list.is_empty() {
            return Err(CliError::Usage(
                "--presets must list at least one preset".into(),
            ));
        }
        tool_args.insert("presets".into(), Value::Array(list));
    }
    if let Some(scale) = args.scale {
        tool_args.insert("scale".into(), json!(scale));
    }
    if let Some(focus_x) = args.focus_x {
        tool_args.insert("focus_x".into(), json!(focus_x));
    }
    if let Some(focus_y) = args.focus_y {
        tool_args.insert("focus_y".into(), json!(focus_y));
    }
    if let Some(crf) = args.crf {
        tool_args.insert("crf".into(), json!(crf));
    }
    if let Some(preset) = &args.preset {
        tool_args.insert("preset".into(), json!(preset));
    }
    if let Some(target_lufs) = args.target_lufs {
        tool_args.insert("target_lufs".into(), json!(target_lufs));
    }
    if let Some(true_peak_db) = args.true_peak_db {
        tool_args.insert("true_peak_db".into(), json!(true_peak_db));
    }
    let session = open_session(&args.bundle)?;
    let mut output = call_tool(
        &session,
        &actor,
        "render_variants",
        Value::Object(tool_args),
    )?;
    if args.wait {
        let waited = wait_for_queued_jobs(&session, &actor, &mut output.data)?;
        output.data["waited_jobs"] = Value::Array(waited);
    }
    emit_output(&output, json_output)
}

/// Execute `chamfer loudness ...`.
pub fn cmd_loudness(args: LoudnessArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let mut tool_args = Map::new();
    if let Some(target_lufs) = args.target_lufs {
        tool_args.insert("target_lufs".into(), json!(target_lufs));
    }
    if let Some(true_peak_db) = args.true_peak_db {
        tool_args.insert("true_peak_db".into(), json!(true_peak_db));
    }
    let session = open_session(&args.bundle)?;
    let output = call_tool(&session, &actor, "loudness_get", Value::Object(tool_args))?;
    emit_output(&output, json_output)
}

/// Execute `chamfer relink ...`.
pub fn cmd_relink(args: RelinkArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let mut tool_args = Map::new();
    match (&args.asset, &args.path) {
        (Some(asset), Some(path)) => {
            tool_args.insert("asset_id".into(), json!(asset));
            tool_args.insert(
                "path".into(),
                json!(absolute_path(path)?.display().to_string()),
            );
        }
        (Some(_), None) => {
            return Err(CliError::Usage(
                "--path is required when --asset is provided".into(),
            ));
        }
        (None, Some(_)) => {
            return Err(CliError::Usage(
                "--asset is required when --path is provided".into(),
            ));
        }
        (None, None) => {}
    }
    if let Some(folder) = &args.folder {
        tool_args.insert(
            "folder".into(),
            json!(absolute_path(folder)?.display().to_string()),
        );
    }
    if args.dry_run {
        tool_args.insert("dry_run".into(), json!(true));
    }
    let session = open_session(&args.bundle)?;
    let output = call_tool(&session, &actor, "media_relink", Value::Object(tool_args))?;
    emit_output(&output, json_output)
}

pub(crate) fn open_session(bundle: &Path) -> Result<Arc<ProjectSession>, CliError> {
    Ok(ProjectSession::open(bundle)?)
}

fn read_json_object(
    inline: Option<&str>,
    file: Option<&PathBuf>,
    label: &str,
) -> Result<Map<String, Value>, CliError> {
    let raw = if let Some(text) = inline {
        Some(text.to_owned())
    } else if let Some(path) = file {
        if path.to_str() == Some("-") {
            let mut buffer = String::new();
            std::io::stdin().read_to_string(&mut buffer)?;
            Some(buffer)
        } else {
            Some(fs::read_to_string(path)?)
        }
    } else {
        None
    };
    let Some(raw) = raw else {
        return Ok(Map::new());
    };
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_str(&raw)?;
    match value {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(Map::new()),
        _ => Err(CliError::Usage(format!("{label} must be a JSON object"))),
    }
}

fn absolute_path(path: &Path) -> Result<PathBuf, CliError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

fn emit_envelope(output: &ToolOutput) -> Result<String, CliError> {
    crate::json_text(&output.to_json())
}

pub(crate) fn emit_output(output: &ToolOutput, json_output: bool) -> Result<String, CliError> {
    if json_output {
        emit_envelope(output)
    } else {
        human_tool_text(output)
    }
}

fn human_tool_text(output: &ToolOutput) -> Result<String, CliError> {
    Ok(format!(
        "{} ok (revision {})\n{}\n",
        output.tool,
        output.revision,
        serde_json::to_string_pretty(&output.data)?
    ))
}

fn queued_job_ids(data: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    let mut push = |value: Option<&str>| {
        if let Some(id) = value {
            if !id.is_empty() && !ids.iter().any(|existing| existing == id) {
                ids.push(id.to_owned());
            }
        }
    };
    push(
        data.get("render_job")
            .and_then(|job| job.get("job_id"))
            .and_then(Value::as_str),
    );
    push(data.get("job_id").and_then(Value::as_str));
    if let Some(jobs) = data
        .get("variants")
        .and_then(|variants| variants.get("jobs"))
        .and_then(Value::as_array)
    {
        for job in jobs {
            push(job.get("job_id").and_then(Value::as_str));
        }
    }
    if let Some(jobs) = data.get("jobs").and_then(Value::as_array) {
        for job in jobs {
            push(job.get("job_id").and_then(Value::as_str));
        }
    }
    ids
}

fn wait_for_queued_jobs(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    data: &mut Value,
) -> Result<Vec<Value>, CliError> {
    let ids = queued_job_ids(data);
    let mut statuses = Vec::with_capacity(ids.len());
    for id in ids {
        statuses.push(wait_for_job(session, actor, &id)?);
    }
    Ok(statuses)
}

fn wait_for_job(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    job_id: &str,
) -> Result<Value, CliError> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let output = call_tool(session, actor, "job_status", json!({"job_id": job_id}))?;
        let job = output.data.get("job").cloned().unwrap_or(Value::Null);
        let status = job
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if matches!(status, "done" | "failed" | "cancelled" | "interrupted") {
            if status == "done" {
                return Ok(job);
            }
            let message = job
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("render job did not finish")
                .to_owned();
            return Err(CliError::JobFailed {
                job_id: job_id.to_owned(),
                status: status.to_owned(),
                message,
            });
        }
        if Instant::now() >= deadline {
            return Err(CliError::JobFailed {
                job_id: job_id.to_owned(),
                status: status.to_owned(),
                message: format!(
                    "timed out after {}s waiting for job",
                    WAIT_TIMEOUT.as_secs()
                ),
            });
        }
        std::thread::sleep(WAIT_POLL);
    }
}
