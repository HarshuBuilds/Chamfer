//! `chamfer-cli` — headless command-line client for the Chamfer engine.
//!
//! Every mutation opens the `.chamfer` bundle, submits a typed [`OpBatch`]
//! through the engine, and commits it crash-safely. Commands support human
//! output by default and compact machine-readable output with `--json`.

pub mod agent_setup;
pub mod interchange;
pub mod m1;
pub mod onboarding;
pub mod otio;
pub mod parity;
pub mod quick;
pub mod reference;
pub mod setup;
pub mod verify;

pub use m1::{
    CaptionAddArgs, ContactSheetArgs, EffectAddArgs, ExportArgs, KeyframeAddArgs, QcArgs,
    RenderFrameArgs, TrackAudioArgs, TransitionAddArgs,
};
pub use verify::VerifyArgs;

use chamfer_media::{FfmpegBackend, MediaBackend};
use chamfer_model::{Asset, AssetId, AssetKind, Clip, ClipId, Project, Resolution, TrackId};
use chamfer_ops::{Op, OpBatch, OpError, OverlapPolicy, Receipt};
use chamfer_store::{Bundle, StoreError};
use chamfer_time::{FrameRate, SampleRate, Tick, TimeError, Timecode};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use thiserror::Error;

/// Errors returned by CLI execution.
#[derive(Debug, Error)]
pub enum CliError {
    #[error(transparent)]
    Store(StoreError),
    #[error(transparent)]
    Ops(#[from] OpError),
    #[error(transparent)]
    Time(#[from] TimeError),
    #[error(transparent)]
    Otio(#[from] otio::OtioError),
    #[error(transparent)]
    Interchange(#[from] interchange::InterchangeError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("invalid usage: {0}")]
    Usage(String),
    #[error("invalid time or duration '{0}'")]
    InvalidTime(String),
    #[error("invalid asset kind '{0}'")]
    InvalidAssetKind(String),
    #[error("resolution width and height must be positive")]
    InvalidResolution,
    #[error("project has no sequence")]
    NoSequence,
    #[error("asset '{0}' not found")]
    AssetNotFound(String),
    #[error("track '{0}' not found")]
    TrackNotFound(String),
    #[error("clip '{0}' not found")]
    ClipNotFound(String),
    #[error("not found: '{0}'")]
    NotFound(String),
    #[error("model error: {0}")]
    Model(#[from] chamfer_model::ModelError),
    #[error(transparent)]
    Render(#[from] chamfer_render::RenderError),
    #[error(transparent)]
    Agent(#[from] chamfer_agent::ToolError),
    #[error("job '{job_id}' ended with status {status}: {message}")]
    JobFailed {
        job_id: String,
        status: String,
        message: String,
    },
    /// A command finished with an unhealthy report but still has output to print.
    #[error("command reported failure (exit code {code})")]
    Exit { code: u8, output: String },
}

impl From<StoreError> for CliError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::Engine(op_err) => Self::Ops(op_err),
            other => Self::Store(other),
        }
    }
}

/// Top-level CLI arguments.
#[derive(Debug, Parser)]
#[command(
    name = "chamfer",
    version,
    about = "Chamfer — local-first, agent-native video editing engine"
)]
pub struct Cli {
    /// Emit compact JSON instead of human-readable output.
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

/// CLI subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a new `.chamfer` project bundle.
    Init(InitArgs),
    /// Register a media file in the project as an asset.
    Import(ImportArgs),
    /// Inspect an asset in the project, or basic metadata for a file.
    Probe(ProbeArgs),
    /// Add a clip from an asset to a track.
    AddClip(AddClipArgs),
    /// Split a clip at an absolute timeline time.
    Split(SplitArgs),
    /// Trim (or slip) a clip's timeline range or source in-point.
    Trim(TrimArgs),
    /// Show the project timeline and history revision.
    Inspect(InspectArgs),
    /// Undo the latest committed batch.
    Undo(BundleArgs),
    /// Redo the latest undone batch.
    Redo(BundleArgs),
    /// Export the primary sequence as OpenTimelineIO JSON.
    ExportOtio(ExportOtioArgs),
    /// Export the primary sequence as a CMX3600 EDL.
    ExportEdl(ExportExchangeArgs),
    /// Export the primary sequence as FCPXML 1.9.
    ExportFcpxml(ExportExchangeArgs),
    /// Export the primary sequence as FCP7 XML (xmeml).
    ExportFcpxmlXml(ExportExchangeArgs),
    /// Parse a CMX3600 EDL and print tracks/clips as JSON.
    ParseEdl(ParseExchangeArgs),
    /// Parse FCPXML and print tracks/clips as JSON.
    ParseFcpxml(ParseExchangeArgs),
    /// Parse FCP7 XML (xmeml) and print tracks/clips as JSON.
    ParseFcpxmlXml(ParseExchangeArgs),
    /// Add an effect (video or audio) to a clip.
    EffectAdd(EffectAddArgs),
    /// Add a transition at a cut point on a track.
    TransitionAdd(TransitionAddArgs),
    /// Add a caption with optional style params.
    CaptionAdd(CaptionAddArgs),
    /// Add a keyframe to a clip property or effect param (time is timeline time).
    KeyframeAdd(KeyframeAddArgs),
    /// Set mute/solo on a track.
    TrackAudio(TrackAudioArgs),
    /// Render one preview frame at a timeline time to PNG.
    RenderFrame(RenderFrameArgs),
    /// Render a grid of preview frames to a PNG contact sheet.
    ContactSheet(ContactSheetArgs),
    /// Export the sequence to an MP4 (H.264/AAC) with optional chunking.
    Export(ExportArgs),
    /// Run the QC engine and write `qc_report.json`.
    Qc(QcArgs),
    /// Verify an export against `export_manifest.json` and the current bundle.
    Verify(VerifyArgs),
    /// Agent tool surface: list, describe, and call tools through the shared bus.
    Tool(parity::ToolArgs),
    /// Built-in skill recipes: list and run.
    Recipe(parity::RecipeArgs),
    /// Analysis jobs: start, status, or cancel indexed analysis.
    Analysis(parity::AnalysisArgs),
    /// Timeline captions as SRT/VTT: export or import.
    Captions(parity::CaptionsArgs),
    /// Durable render jobs: list, status, cancel, or wait.
    Jobs(parity::JobsArgs),
    /// Queue platform variants (16:9, 9:16, 1:1, 4:5) with cover reframing.
    Variants(parity::VariantsArgs),
    /// Measure EBU R128 integrated loudness and true peak of the mix.
    Loudness(parity::LoudnessArgs),
    /// List missing media or relink offline assets by path or folder.
    Relink(parity::RelinkArgs),
    /// One command from a rushes folder to a captioned, QC'd vertical short.
    Quick(quick::QuickArgs),
    /// Reference profile: opt-in URL metadata fetch with external yt-dlp.
    Reference(reference::ReferenceArgs),
    /// Print version, build, target, and FFmpeg information.
    Version,
    /// Check or install the FFmpeg sidecar, MCP client config, or whisper model.
    Setup(setup::SetupArgs),
    /// Diagnose FFmpeg, whisper, MCP daemon, and environment health.
    Doctor,
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Path of the bundle directory to create (conventionally `Name.chamfer`).
    pub bundle: PathBuf,
    /// Project name (defaults to the bundle directory stem).
    #[arg(long)]
    pub name: Option<String>,
    /// Rational frame rate, e.g. `30000/1001`, `29.97`, `23.976`, or `30`.
    #[arg(long)]
    pub fps: Option<String>,
    /// Frame width in pixels (default 1920).
    #[arg(long)]
    pub width: Option<u32>,
    /// Frame height in pixels (default 1080).
    #[arg(long)]
    pub height: Option<u32>,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    pub bundle: PathBuf,
    /// Media file path (stored on disk, never copied into the bundle).
    pub file: PathBuf,
    /// Display name (defaults to the file name).
    #[arg(long)]
    pub name: Option<String>,
    /// Media kind: video, audio, image, or unknown.
    #[arg(long)]
    pub kind: Option<String>,
    /// Known duration, e.g. `10s`, `1500ms`, `HH:MM:SS:FF`, or ticks.
    #[arg(long)]
    pub duration: Option<String>,
}

#[derive(Debug, Args)]
pub struct ProbeArgs {
    pub bundle: PathBuf,
    /// Asset id/name/path, or a file path to inspect without registering it.
    pub target: String,
}

#[derive(Debug, Args)]
pub struct AddClipArgs {
    pub bundle: PathBuf,
    /// Track id or name (for example `V1`).
    #[arg(long)]
    pub track: String,
    /// Asset id, name, or path.
    #[arg(long)]
    pub asset: String,
    /// Timeline start, e.g. `0s`, `HH:MM:SS:FF`, or ticks.
    #[arg(long)]
    pub start: String,
    /// Clip duration, e.g. `5s`, `HH:MM:SS:FF`, or ticks.
    #[arg(long)]
    pub duration: String,
    /// Display name for the clip.
    #[arg(long)]
    pub name: Option<String>,
    /// Source in-point inside the asset (defaults to 0).
    #[arg(long)]
    pub source_start: Option<String>,
    /// Explicit clip id (defaults to the next `clip-N` id).
    #[arg(long)]
    pub clip_id: Option<String>,
    /// Overlap policy: reject, override, push, split_and_insert, or fit.
    #[arg(long, default_value = "reject")]
    pub overlap: String,
}

#[derive(Debug, Args)]
pub struct SplitArgs {
    pub bundle: PathBuf,
    /// Clip id to split.
    #[arg(long)]
    pub clip: String,
    /// Absolute timeline split time.
    #[arg(long)]
    pub at: String,
    /// Explicit id for the right-hand clip.
    #[arg(long)]
    pub right_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct TrimArgs {
    pub bundle: PathBuf,
    /// Clip id to trim.
    #[arg(long)]
    pub clip: String,
    /// New timeline start (defaults to the current start).
    #[arg(long)]
    pub start: Option<String>,
    /// New duration (cannot be combined with `--end`).
    #[arg(long)]
    pub duration: Option<String>,
    /// New timeline end (cannot be combined with `--duration`).
    #[arg(long)]
    pub end: Option<String>,
    /// New source in-point (defaults to preserving the source in-point on a start trim).
    #[arg(long)]
    pub source_start: Option<String>,
}

#[derive(Debug, Args)]
pub struct InspectArgs {
    pub bundle: PathBuf,
}

#[derive(Debug, Args)]
pub struct BundleArgs {
    pub bundle: PathBuf,
}

#[derive(Debug, Args)]
pub struct ExportOtioArgs {
    pub bundle: PathBuf,
    /// Write the OTIO JSON to this file; when omitted it is printed to stdout.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ExportExchangeArgs {
    pub bundle: PathBuf,
    /// Write the interchange document to this file; when omitted it is printed to stdout.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ParseExchangeArgs {
    /// Interchange document to parse.
    pub file: PathBuf,
}

/// Parse arguments and run the CLI, returning a process exit code.
pub fn run_cli() -> ExitCode {
    let cli = Cli::parse();
    match execute(cli) {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(CliError::Exit { code, output }) => {
            print!("{output}");
            ExitCode::from(code)
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Execute arguments (including program name) and return captured stdout.
pub fn try_execute_args<I, S>(args: I) -> Result<String, CliError>
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString> + Clone,
{
    let cli = Cli::try_parse_from(args).map_err(|err| CliError::Usage(err.to_string()))?;
    execute(cli)
}

/// Execute a parsed CLI invocation and return stdout text.
pub fn execute(cli: Cli) -> Result<String, CliError> {
    let json_output = cli.json;
    match cli.command {
        Command::Init(args) => cmd_init(args, json_output),
        Command::Import(args) => cmd_import(args, json_output),
        Command::Probe(args) => cmd_probe(args, json_output),
        Command::AddClip(args) => cmd_add_clip(args, json_output),
        Command::Split(args) => cmd_split(args, json_output),
        Command::Trim(args) => cmd_trim(args, json_output),
        Command::Inspect(args) => cmd_inspect(args, json_output),
        Command::Undo(args) => cmd_undo(args, json_output),
        Command::Redo(args) => cmd_redo(args, json_output),
        Command::ExportOtio(args) => cmd_export_otio(args, json_output),
        Command::ExportEdl(args) => cmd_export_interchange("edl", args, json_output),
        Command::ExportFcpxml(args) => cmd_export_interchange("fcpxml", args, json_output),
        Command::ExportFcpxmlXml(args) => cmd_export_interchange("xmeml", args, json_output),
        Command::ParseEdl(args) => cmd_parse_interchange("edl", args, json_output),
        Command::ParseFcpxml(args) => cmd_parse_interchange("fcpxml", args, json_output),
        Command::ParseFcpxmlXml(args) => cmd_parse_interchange("xmeml", args, json_output),
        Command::EffectAdd(args) => m1::cmd_effect_add(args, json_output),
        Command::TransitionAdd(args) => m1::cmd_transition_add(args, json_output),
        Command::CaptionAdd(args) => m1::cmd_caption_add(args, json_output),
        Command::KeyframeAdd(args) => m1::cmd_keyframe_add(args, json_output),
        Command::TrackAudio(args) => m1::cmd_track_audio(args, json_output),
        Command::RenderFrame(args) => m1::cmd_render_frame(args, json_output),
        Command::ContactSheet(args) => m1::cmd_contact_sheet(args, json_output),
        Command::Export(args) => m1::cmd_export(args, json_output),
        Command::Qc(args) => m1::cmd_qc(args, json_output),
        Command::Verify(args) => verify::cmd_verify(args, json_output),
        Command::Tool(args) => parity::cmd_tool(args, json_output),
        Command::Recipe(args) => parity::cmd_recipe(args, json_output),
        Command::Analysis(args) => parity::cmd_analysis(args, json_output),
        Command::Captions(args) => parity::cmd_captions(args, json_output),
        Command::Jobs(args) => parity::cmd_jobs(args, json_output),
        Command::Variants(args) => parity::cmd_variants(args, json_output),
        Command::Loudness(args) => parity::cmd_loudness(args, json_output),
        Command::Relink(args) => parity::cmd_relink(args, json_output),
        Command::Quick(args) => quick::cmd_quick(args, json_output),
        Command::Reference(args) => reference::cmd_reference(args, json_output),
        Command::Version => setup::cmd_version(json_output),
        Command::Setup(args) => setup::cmd_setup(&args, json_output),
        Command::Doctor => onboarding::cmd_doctor(json_output),
    }
}

pub(crate) fn json_text(value: &Value) -> Result<String, CliError> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    Ok(text)
}

fn parse_asset_kind(input: &str) -> Result<AssetKind, CliError> {
    match input.trim().to_ascii_lowercase().as_str() {
        "video" => Ok(AssetKind::Video),
        "audio" => Ok(AssetKind::Audio),
        "image" => Ok(AssetKind::Image),
        "unknown" => Ok(AssetKind::Unknown),
        other => Err(CliError::InvalidAssetKind(other.to_owned())),
    }
}

fn kind_from_path(path: &Path) -> AssetKind {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => AssetKind::Video,
        "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" => AssetKind::Audio,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" => AssetKind::Image,
        _ => AssetKind::Unknown,
    }
}

/// Parse a CLI time/duration into exact ticks.
///
/// Accepted forms: `<n>s` or `<n.ns>s` (seconds), `<n>ms`, `<n>t` (ticks), a
/// bare integer (ticks), or `HH:MM:SS:FF` in the project frame rate.
pub(crate) fn parse_time(input: &str, frame_rate: FrameRate) -> Result<Tick, CliError> {
    let s = input.trim();
    if s.is_empty() {
        return Err(CliError::InvalidTime(input.to_owned()));
    }
    let tick = if s.contains(':') {
        Timecode::non_drop(frame_rate).parse(s)?
    } else if let Some(value) = s.strip_suffix("ms") {
        let millis = value
            .parse::<i64>()
            .map_err(|_| CliError::InvalidTime(input.to_owned()))?;
        Tick::from_millis(millis)?
    } else if let Some(value) = s.strip_suffix('s') {
        if let Ok(seconds) = value.parse::<i64>() {
            Tick::from_seconds(seconds)?
        } else {
            let seconds = value
                .parse::<f64>()
                .map_err(|_| CliError::InvalidTime(input.to_owned()))?;
            if !seconds.is_finite() || seconds < 0.0 {
                return Err(CliError::InvalidTime(input.to_owned()));
            }
            let ticks = (seconds * chamfer_time::TICKS_PER_SECOND as f64).round();
            if !ticks.is_finite() || ticks > i64::MAX as f64 {
                return Err(CliError::InvalidTime(input.to_owned()));
            }
            Tick::new(ticks as i64)
        }
    } else if let Some(value) = s.strip_suffix('t') {
        let ticks = value
            .parse::<i64>()
            .map_err(|_| CliError::InvalidTime(input.to_owned()))?;
        Tick::new(ticks)
    } else {
        let ticks = s
            .parse::<i64>()
            .map_err(|_| CliError::InvalidTime(input.to_owned()))?;
        Tick::new(ticks)
    };
    if tick < Tick::ZERO {
        return Err(CliError::InvalidTime(format!(
            "'{input}' must not be negative"
        )));
    }
    Ok(tick)
}

fn format_time(tick: Tick, rate: Option<FrameRate>) -> String {
    match rate {
        Some(rate) => Timecode::non_drop(rate).format(tick).map_or_else(
            |_| tick.to_string(),
            |text| format!("{text} ({}t)", tick.get()),
        ),
        None => tick.to_string(),
    }
}

fn resolve_track(project: &Project, key: &str) -> Result<TrackId, CliError> {
    project
        .find_track(key)
        .map(|track| track.id.clone())
        .ok_or_else(|| CliError::TrackNotFound(key.to_owned()))
}

fn find_clip(project: &Project, clip_id: &str) -> Result<(TrackId, Clip), CliError> {
    let sequence = project.sequence().ok_or(CliError::NoSequence)?;
    for track in &sequence.tracks {
        if let Some(clip) = track.clips.iter().find(|clip| clip.id.as_str() == clip_id) {
            return Ok((track.id.clone(), clip.clone()));
        }
    }
    Err(CliError::ClipNotFound(clip_id.to_owned()))
}

fn all_clip_ids(project: &Project) -> BTreeSet<String> {
    project
        .sequences
        .iter()
        .flat_map(|sequence| sequence.tracks.iter())
        .flat_map(|track| track.clips.iter())
        .map(|clip| clip.id.to_string())
        .collect()
}

fn next_clip_id(project: &Project) -> String {
    let used = all_clip_ids(project);
    let mut max = 0u64;
    for id in &used {
        if let Some(suffix) = id.strip_prefix("clip-") {
            if let Ok(number) = suffix.parse::<u64>() {
                max = max.max(number);
            }
        }
    }
    let mut next = max + 1;
    loop {
        let candidate = format!("clip-{next}");
        if !used.contains(&candidate) {
            return candidate;
        }
        next += 1;
    }
}

fn next_split_id(project: &Project, clip_id: &str) -> String {
    let used = all_clip_ids(project);
    let mut suffix = 2u64;
    loop {
        let candidate = format!("{clip_id}-{suffix}");
        if !used.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn next_asset_id(project: &Project) -> String {
    let used: BTreeSet<String> = project
        .assets
        .iter()
        .map(|asset| asset.id.to_string())
        .collect();
    let mut max = 0u64;
    for id in &used {
        if let Some(suffix) = id.strip_prefix("asset-") {
            if let Ok(number) = suffix.parse::<u64>() {
                max = max.max(number);
            }
        }
    }
    let mut next = max + 1;
    loop {
        let candidate = format!("asset-{next}");
        if !used.contains(&candidate) {
            return candidate;
        }
        next += 1;
    }
}

fn receipt_human(receipt: &Receipt) -> String {
    let action = match receipt.action {
        chamfer_ops::ActionKind::Apply => "applied",
        chamfer_ops::ActionKind::Undo => "undo",
        chamfer_ops::ActionKind::Redo => "redo",
    };
    let mut text = format!(
        "{action} {} op(s): revision {} -> {}\n",
        receipt.applied_ops, receipt.base_revision, receipt.revision
    );
    for line in &receipt.summary {
        text.push_str("  - ");
        text.push_str(line);
        text.push('\n');
    }
    text
}

fn cmd_init(args: InitArgs, json_output: bool) -> Result<String, CliError> {
    let name = args
        .name
        .or_else(|| {
            args.bundle
                .file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|stem| !stem.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Untitled".to_owned());
    let frame_rate = match &args.fps {
        Some(input) => input.parse::<FrameRate>()?,
        None => FrameRate::FPS_30,
    };
    let width = args.width.unwrap_or(1920);
    let height = args.height.unwrap_or(1080);
    if width == 0 || height == 0 {
        return Err(CliError::InvalidResolution);
    }
    let project = Project::new_with_rate(name.clone(), frame_rate, Resolution { width, height });
    let bundle = Bundle::create(&args.bundle, project)?;
    if json_output {
        return json_text(&json!({
            "path": bundle.path().display().to_string(),
            "revision": bundle.revision(),
            "project": bundle.project(),
        }));
    }
    Ok(format!(
        "Initialized '{}' at {}\n  sequence: Main ({} @ {}), {}x{}\n  tracks: V1, A1, C1\n  revision: {}\n",
        name,
        bundle.path().display(),
        bundle.project().sequence().map_or("Main", |s| s.name.as_str()),
        frame_rate,
        width,
        height,
        bundle.revision()
    ))
}

fn cmd_import(args: ImportArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let frame_rate = bundle
        .project()
        .sequence()
        .map(|sequence| sequence.frame_rate)
        .ok_or(CliError::NoSequence)?;
    let duration = match &args.duration {
        Some(input) => parse_time(input, frame_rate)?,
        None => Tick::ZERO,
    };
    let probed = FfmpegBackend::discover()
        .ok()
        .and_then(|backend| backend.probe(&args.file).ok());
    let kind = match &args.kind {
        Some(input) => parse_asset_kind(input)?,
        None => match &probed {
            Some(probe) if probe.video.is_some() => AssetKind::Video,
            Some(probe) if probe.audio.is_some() => AssetKind::Audio,
            _ => kind_from_path(&args.file),
        },
    };
    let name = args.name.unwrap_or_else(|| {
        args.file
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map_or_else(|| "asset".to_owned(), str::to_owned)
    });
    let size_bytes = fs::metadata(&args.file).ok().map(|meta| meta.len());
    let asset_id = AssetId::new(next_asset_id(bundle.project()));
    let mut asset = Asset::new(asset_id.clone(), name, args.file.display().to_string());
    asset.kind = kind;
    asset.duration = if duration > Tick::ZERO {
        duration
    } else {
        probed.as_ref().map_or(Tick::ZERO, |probe| probe.duration)
    };
    asset.size_bytes = size_bytes;
    if let Some(probe) = &probed {
        if let Some(video) = &probe.video {
            let (width, height) = video.display_dimensions();
            asset.width = Some(width);
            asset.height = Some(height);
            asset.frame_rate = video.frame_rate;
        }
        if let Some(audio) = &probe.audio {
            asset.sample_rate = Some(SampleRate(audio.sample_rate));
            asset.channels = Some(audio.channels);
        }
    }
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::AddAsset {
            asset: asset.clone(),
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "asset": asset,
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Imported asset '{}' ({})\n  id: {}\n  kind: {}\n  duration: {}\n  revision: {}\n",
        asset.name,
        asset.path,
        asset.id,
        asset.kind_human(),
        format_time(asset.duration, Some(frame_rate)),
        receipt.revision
    ))
}

trait AssetHuman {
    fn kind_human(&self) -> &'static str;
}

impl AssetHuman for Asset {
    fn kind_human(&self) -> &'static str {
        match self.kind {
            AssetKind::Video => "video",
            AssetKind::Audio => "audio",
            AssetKind::Image => "image",
            AssetKind::Unknown => "unknown",
        }
    }
}

fn cmd_probe(args: ProbeArgs, json_output: bool) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    if let Some(asset) = bundle.project().find_asset(&args.target) {
        if json_output {
            return json_text(&json!({
                "registered": true,
                "asset": asset,
            }));
        }
        return Ok(format!(
            "Asset '{}'\n  id: {}\n  path: {}\n  kind: {}\n  duration: {} ticks\n  frame_rate: {}\n  resolution: {}x{}\n  sample_rate: {}\n  channels: {}\n  size_bytes: {}\n",
            asset.name,
            asset.id,
            asset.path,
            asset.kind_human(),
            asset.duration.get(),
            asset.frame_rate.map_or_else(|| "-".to_owned(), |r| r.to_string()),
            asset.width.map_or_else(|| "-".to_owned(), |v| v.to_string()),
            asset.height.map_or_else(|| "-".to_owned(), |v| v.to_string()),
            asset.sample_rate.map_or_else(|| "-".to_owned(), |s| s.0.to_string()),
            asset.channels.map_or_else(|| "-".to_owned(), |c| c.to_string()),
            asset.size_bytes.map_or_else(|| "-".to_owned(), |b| b.to_string()),
        ));
    }
    let path = Path::new(&args.target);
    if path.exists() {
        let metadata = fs::metadata(path)?;
        let kind = kind_from_path(path);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&args.target);
        if json_output {
            return json_text(&json!({
                "registered": false,
                "asset": Value::Null,
                "path": path.display().to_string(),
                "name": name,
                "kind": kind,
                "size_bytes": metadata.len(),
                "duration_ticks": 0,
            }));
        }
        return Ok(format!(
            "Unregistered file\n  path: {}\n  name: {}\n  kind: {}\n  size_bytes: {}\n  (register it with `chamfer import`)\n",
            path.display(),
            name,
            parse_asset_kind_name(kind),
            metadata.len()
        ));
    }
    Err(CliError::NotFound(args.target))
}

fn parse_asset_kind_name(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Video => "video",
        AssetKind::Audio => "audio",
        AssetKind::Image => "image",
        AssetKind::Unknown => "unknown",
    }
}

fn cmd_add_clip(args: AddClipArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let overlap: OverlapPolicy = args.overlap.parse()?;
    let (start, duration, track_id, clip) = {
        let project = bundle.project();
        let frame_rate = project
            .sequence()
            .map(|sequence| sequence.frame_rate)
            .ok_or(CliError::NoSequence)?;
        let start = parse_time(&args.start, frame_rate)?;
        let duration = parse_time(&args.duration, frame_rate)?;
        let track_id = resolve_track(project, &args.track)?;
        let asset = project
            .find_asset(&args.asset)
            .ok_or_else(|| CliError::AssetNotFound(args.asset.clone()))?;
        let clip_id = args
            .clip_id
            .clone()
            .map_or_else(|| ClipId::new(next_clip_id(project)), ClipId::new);
        let name = args.name.clone().unwrap_or_else(|| clip_id.to_string());
        let mut clip = Clip::new(clip_id, name, start, duration);
        clip.asset_id = Some(asset.id.clone());
        if let Some(input) = &args.source_start {
            clip.source_start = parse_time(input, frame_rate)?;
        }
        (start, duration, track_id, clip)
    };
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::AddClip {
            clip: clip.clone(),
            track_id: track_id.clone(),
            overlap,
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "clip": clip,
            "clip_id": clip.id,
            "track_id": track_id,
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Added clip '{}' on track {} ({}, duration {}, policy {})\n{}",
        clip.name,
        track_id,
        format_time(start, bundle.project().sequence().map(|s| s.frame_rate)),
        format_time(duration, bundle.project().sequence().map(|s| s.frame_rate)),
        overlap,
        receipt_human(&receipt)
    ))
}

fn cmd_split(args: SplitArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let (frame_rate, track_id, at, right_id) = {
        let project = bundle.project();
        let frame_rate = project
            .sequence()
            .map(|sequence| sequence.frame_rate)
            .ok_or(CliError::NoSequence)?;
        let (track_id, clip) = find_clip(project, &args.clip)?;
        let at = parse_time(&args.at, frame_rate)?;
        let right_id = args.right_id.clone().map_or_else(
            || ClipId::new(next_split_id(project, clip.id.as_str())),
            ClipId::new,
        );
        (frame_rate, track_id, at, right_id)
    };
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::SplitClip {
            track_id,
            clip_id: ClipId::new(args.clip.clone()),
            at,
            right_clip_id: right_id.clone(),
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "clip_id": args.clip,
            "right_clip_id": right_id,
            "at_ticks": at.get(),
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Split clip '{}' at {} -> '{}'\n{}",
        args.clip,
        format_time(at, Some(frame_rate)),
        right_id,
        receipt_human(&receipt)
    ))
}

fn cmd_trim(args: TrimArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let (new_start, new_duration, new_source_start, track_id, clip_id) = {
        let project = bundle.project();
        let frame_rate = project
            .sequence()
            .map(|sequence| sequence.frame_rate)
            .ok_or(CliError::NoSequence)?;
        let (track_id, clip) = find_clip(project, &args.clip)?;
        let new_start = match &args.start {
            Some(input) => parse_time(input, frame_rate)?,
            None => clip.start,
        };
        if args.duration.is_some() && args.end.is_some() {
            return Err(CliError::Usage(
                "--duration and --end cannot be combined".into(),
            ));
        }
        let new_duration = if let Some(end_input) = &args.end {
            let end = parse_time(end_input, frame_rate)?;
            if end <= new_start {
                return Err(CliError::InvalidTime(format!(
                    "--end '{end_input}' must be after the clip start"
                )));
            }
            end - new_start
        } else if let Some(duration_input) = &args.duration {
            parse_time(duration_input, frame_rate)?
        } else {
            clip.end().saturating_sub(new_start)
        };
        let new_source_start = if let Some(source_input) = &args.source_start {
            parse_time(source_input, frame_rate)?
        } else if new_start != clip.start {
            let delta = new_start - clip.start;
            clip.source_start
                .checked_add(delta)
                .filter(|value| *value >= Tick::ZERO)
                .ok_or_else(|| {
                    CliError::InvalidTime(
                        "trimming the start would move source in-point before zero".into(),
                    )
                })?
        } else {
            clip.source_start
        };
        (new_start, new_duration, new_source_start, track_id, clip.id)
    };
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::TrimClip {
            track_id,
            clip_id: clip_id.clone(),
            start: new_start,
            duration: new_duration,
            source_start: new_source_start,
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "clip_id": clip_id,
            "start_ticks": new_start.get(),
            "duration_ticks": new_duration.get(),
            "source_start_ticks": new_source_start.get(),
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    let frame_rate = bundle.project().sequence().map(|s| s.frame_rate);
    Ok(format!(
        "Trimmed clip '{}': start {}, duration {}, source_in {}\n{}",
        clip_id,
        format_time(new_start, frame_rate),
        format_time(new_duration, frame_rate),
        format_time(new_source_start, frame_rate),
        receipt_human(&receipt)
    ))
}

fn cmd_inspect(args: InspectArgs, json_output: bool) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project();
    if json_output {
        return json_text(&json!({
            "revision": bundle.revision(),
            "project": project,
        }));
    }
    let rate = project.sequence().map(|sequence| sequence.frame_rate);
    let mut text = String::new();
    text.push_str(&format!(
        "Project: {} ({})\nRevision: {}\nSchema: {}\nAssets: {}\nCaptions: {}\nDuration: {}\n",
        project.name,
        project.id,
        bundle.revision(),
        project.schema_version,
        project.assets.len(),
        project.captions.len(),
        format_time(project.duration(), rate)
    ));
    for sequence in &project.sequences {
        text.push_str(&format!(
            "Sequence: {} ({}) {}x{} @ {}\n",
            sequence.name,
            sequence.id,
            sequence.resolution.width,
            sequence.resolution.height,
            sequence.frame_rate
        ));
        for track in &sequence.tracks {
            let kind = match track.kind {
                chamfer_model::TrackKind::Video => "video",
                chamfer_model::TrackKind::Audio => "audio",
                chamfer_model::TrackKind::Caption => "caption",
            };
            text.push_str(&format!(
                "  Track {} ({kind}, {}, {} clip(s))\n",
                track.name,
                if track.enabled { "enabled" } else { "disabled" },
                track.clips.len()
            ));
            for clip in &track.clips {
                text.push_str(&format!(
                    "    [{}] {}: {} .. {} ({}), source_in {}, asset {}, effects {}, keyframes {}\n",
                    clip.id,
                    clip.name,
                    format_time(clip.start, rate),
                    format_time(clip.end(), rate),
                    format_time(clip.duration, rate),
                    format_time(clip.source_start, rate),
                    clip.asset_id.as_ref().map_or("-".to_owned(), |id| id.to_string()),
                    clip.effects.len(),
                    clip.keyframes.len()
                ));
            }
        }
    }
    for asset in &project.assets {
        text.push_str(&format!(
            "Asset {}: {} ({}, duration {})\n",
            asset.id,
            asset.name,
            parse_asset_kind_name(asset.kind),
            format_time(asset.duration, rate)
        ));
    }
    for caption in &project.captions {
        text.push_str(&format!(
            "Caption {}: \"{}\" {} .. {}\n",
            caption.id,
            caption.text,
            format_time(caption.range.start, rate),
            format_time(caption.range.end, rate)
        ));
    }
    Ok(text)
}

fn cmd_undo(args: BundleArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let receipt = bundle.undo()?;
    if json_output {
        return json_text(&json!({
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(receipt_human(&receipt))
}

fn cmd_redo(args: BundleArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let receipt = bundle.redo()?;
    if json_output {
        return json_text(&json!({
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(receipt_human(&receipt))
}

fn cmd_export_otio(args: ExportOtioArgs, json_output: bool) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project();
    let sequence = project.sequence().ok_or(CliError::NoSequence)?;
    let value = otio::export_otio(project, sequence)?;
    if let Some(output) = args.output {
        if let Some(parent) = output.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut text = serde_json::to_string_pretty(&value)?;
        text.push('\n');
        fs::write(&output, text)?;
        let clip_count: usize = sequence.tracks.iter().map(|track| track.clips.len()).sum();
        if json_output {
            return json_text(&json!({
                "output": output.display().to_string(),
                "track_count": sequence.tracks.len(),
                "clip_count": clip_count,
            }));
        }
        return Ok(format!(
            "Exported OTIO to {} ({} track(s), {} clip(s))\n",
            output.display(),
            sequence.tracks.len(),
            clip_count
        ));
    }
    json_text(&value)
}

fn cmd_export_interchange(
    kind: &str,
    args: ExportExchangeArgs,
    json_output: bool,
) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project();
    let sequence = project.sequence().ok_or(CliError::NoSequence)?;
    let text = match kind {
        "edl" => interchange::export_edl(project)?,
        "fcpxml" => interchange::export_fcpxml(project)?,
        _ => interchange::export_fcpxml_xml(project)?,
    };
    let clip_count: usize = sequence.tracks.iter().map(|track| track.clips.len()).sum();
    if let Some(output) = args.output {
        if let Some(parent) = output.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(&output, &text)?;
        if json_output {
            return json_text(&json!({
                "format": kind,
                "output": output.display().to_string(),
                "track_count": sequence.tracks.len(),
                "clip_count": clip_count,
                "bytes": text.len(),
            }));
        }
        return Ok(format!(
            "Exported {kind} to {} ({} track(s), {} clip(s))\n",
            output.display(),
            sequence.tracks.len(),
            clip_count
        ));
    }
    if json_output {
        return json_text(&json!({
            "format": kind,
            "track_count": sequence.tracks.len(),
            "clip_count": clip_count,
            "document": text,
        }));
    }
    Ok(text)
}

fn parsed_timeline_json(parsed: &interchange::ParsedTimeline) -> Value {
    json!({
        "name": parsed.name,
        "fps": {"num": parsed.frame_rate.num, "den": parsed.frame_rate.den},
        "tracks": parsed.tracks.iter().map(|track| json!({
            "name": track.name,
            "kind": track.kind,
            "clips": track.clips.iter().map(|clip| json!({
                "name": clip.name,
                "start_frame": clip.start_frame,
                "duration_frames": clip.duration_frames,
                "source_start_frame": clip.source_start_frame,
                "asset_path": clip.asset_path
            })).collect::<Vec<_>>()
        })).collect::<Vec<_>>()
    })
}

fn cmd_parse_interchange(
    kind: &str,
    args: ParseExchangeArgs,
    json_output: bool,
) -> Result<String, CliError> {
    let text = fs::read_to_string(&args.file)?;
    let parsed = match kind {
        "edl" => interchange::parse_edl(&text)?,
        "fcpxml" => interchange::parse_fcpxml(&text)?,
        _ => interchange::parse_fcpxml_xml(&text)?,
    };
    let value = parsed_timeline_json(&parsed);
    if json_output {
        return json_text(&value);
    }
    let clip_count: usize = parsed.tracks.iter().map(|track| track.clips.len()).sum();
    Ok(format!(
        "Parsed {kind}: {} track(s), {} clip(s), {} fps\n{}",
        parsed.tracks.len(),
        clip_count,
        parsed.frame_rate.as_f64(),
        serde_json::to_string_pretty(&value)?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_time_forms() {
        let rate = FrameRate::FPS_30;
        assert_eq!(
            parse_time("2s", rate).unwrap(),
            Tick::from_seconds(2).unwrap()
        );
        assert_eq!(
            parse_time("1500ms", rate).unwrap(),
            Tick::from_millis(1500).unwrap()
        );
        assert_eq!(
            parse_time("254016000000t", rate).unwrap(),
            Tick::from_seconds(1).unwrap()
        );
        assert_eq!(
            parse_time("254016000000", rate).unwrap(),
            Tick::from_seconds(1).unwrap()
        );
        assert_eq!(
            parse_time("00:00:02:00", rate).unwrap(),
            Tick::from_seconds(2).unwrap()
        );
        assert!(parse_time("-1s", rate).is_err());
        assert!(parse_time("abc", rate).is_err());
        assert!(parse_time("", rate).is_err());
        assert!(parse_time("10", FrameRate::FPS_30).is_ok());
    }

    #[test]
    fn id_generators_skip_existing() {
        let mut project = Project::new("Ids");
        let track = project
            .find_track_mut("V1")
            .expect("default V1 track exists");
        track.clips.push(Clip::new(
            ClipId::new("clip-2"),
            "two",
            Tick::ZERO,
            Tick(10),
        ));
        assert_eq!(next_clip_id(&project), "clip-3");
        assert_eq!(next_split_id(&project, "clip-2"), "clip-2-2");
        project
            .assets
            .push(Asset::new(AssetId::new("asset-4"), "a", "a.mp4"));
        assert_eq!(next_asset_id(&project), "asset-5");
        assert!(matches!(
            parse_asset_kind("movie"),
            Err(CliError::InvalidAssetKind(_))
        ));
        assert_eq!(kind_from_path(Path::new("x.MP4")), AssetKind::Video);
        assert_eq!(kind_from_path(Path::new("x.wav")), AssetKind::Audio);
        assert_eq!(kind_from_path(Path::new("x.png")), AssetKind::Image);
        assert_eq!(kind_from_path(Path::new("x.bin")), AssetKind::Unknown);
    }
}
