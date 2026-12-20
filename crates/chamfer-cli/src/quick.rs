//! `chamfer quick` (M6-14): one command from a folder of rushes (plus an
//! optional music track and brief) to a captioned, loudness-normalized vertical
//! short with aspect-ratio variants, a QC report, and a `quick_report.json`
//! receipt.
//!
//! The work runs in the engine's [`chamfer_agent::quick`] workflow, which
//! drives the public agent tool surface so every edit shares the command bus,
//! receipts, and audit log with the desktop UI, HTTP, and MCP clients. `--plan`
//! is deterministic and read-only.

use crate::parity::ActorArgs;
use crate::{json_text, parse_time, CliError};
use chamfer_agent::quick::{plan_quick, run_quick, QuickOptions};
use chamfer_time::FrameRate;
use clap::Args;
use serde_json::Value;
use std::path::PathBuf;

/// `chamfer quick <rushes>`
#[derive(Debug, Args)]
pub struct QuickArgs {
    /// Folder of rushes (video files, optional audio, optional `brief.txt`).
    pub rushes: PathBuf,
    /// Output folder (default `<rushes>/quick-output`).
    #[arg(long)]
    pub output_dir: Option<PathBuf>,
    /// Music track (default: first audio file in the rushes folder).
    #[arg(long)]
    pub music: Option<PathBuf>,
    /// Inline brief text (used as the deterministic transcript when no whisper
    /// model is configured).
    #[arg(long, conflicts_with = "brief_file")]
    pub brief: Option<String>,
    /// Read the brief text from a file.
    #[arg(long)]
    pub brief_file: Option<PathBuf>,
    /// Project bundle path (default `<output_dir>/<slug>.chamfer`).
    #[arg(long)]
    pub bundle: Option<PathBuf>,
    /// Project name (default `Quick Short`).
    #[arg(long)]
    pub name: Option<String>,
    /// Project frame rate (default 30).
    #[arg(long, default_value_t = 30)]
    pub fps: u32,
    /// Cut length, e.g. `15s`, `1500ms`, `HH:MM:SS:FF`, or ticks (default: the
    /// main rush, capped at 60s by the shortform recipe).
    #[arg(long)]
    pub duration: Option<String>,
    /// Output resolution multiplier relative to 1080x1920 (default 1.0).
    #[arg(long, default_value_t = 1.0)]
    pub scale: f64,
    /// H.264 constant rate factor, 0-51 (default 28).
    #[arg(long, default_value_t = 28)]
    pub crf: u32,
    /// Comma-separated aspect-ratio variants, e.g. `16:9,1:1,4:5`
    /// (default `16:9,1:1,4:5`).
    #[arg(long, value_delimiter = ',')]
    pub presets: Option<Vec<String>>,
    /// Caption style preset (default `karaoke`).
    #[arg(long)]
    pub style: Option<String>,
    /// Cover-reframe focus x in 0..=1 (default 0.5).
    #[arg(long)]
    pub focus_x: Option<f64>,
    /// Cover-reframe focus y in 0..=1 (default 0.5).
    #[arg(long)]
    pub focus_y: Option<f64>,
    /// Sidechain ducking depth for the music bus in dB (default -12).
    #[arg(long, allow_hyphen_values = true)]
    pub duck_db: Option<f64>,
    /// EBU R128 target loudness (default -14).
    #[arg(long, allow_hyphen_values = true)]
    pub target_lufs: Option<f64>,
    /// True-peak ceiling in dB (default -1).
    #[arg(long, allow_hyphen_values = true)]
    pub true_peak_db: Option<f64>,
    /// Print the deterministic plan without creating files or rendering.
    #[arg(long)]
    pub plan: bool,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// Execute `chamfer quick`.
pub fn cmd_quick(args: QuickArgs, json_output: bool) -> Result<String, CliError> {
    let actor = args.actor.resolve()?;
    let mut options = QuickOptions::new(args.rushes);
    options.music = args.music;
    options.brief = args.brief;
    options.brief_file = args.brief_file;
    options.output_dir = args.output_dir;
    options.bundle = args.bundle;
    options.name = args.name;
    options.fps = args.fps;
    if let Some(input) = &args.duration {
        let tick = parse_time(input, FrameRate::FPS_30)?;
        options.duration_ticks = Some(tick.get());
    }
    options.scale = args.scale;
    options.crf = args.crf;
    if let Some(presets) = args.presets {
        options.presets = presets
            .into_iter()
            .map(|preset| preset.trim().to_owned())
            .filter(|preset| !preset.is_empty())
            .collect();
    }
    if let Some(style) = args.style {
        options.style = style;
    }
    if let Some(focus_x) = args.focus_x {
        options.focus_x = focus_x;
    }
    if let Some(focus_y) = args.focus_y {
        options.focus_y = focus_y;
    }
    if let Some(duck_db) = args.duck_db {
        options.duck_db = duck_db;
    }
    if let Some(target_lufs) = args.target_lufs {
        options.target_lufs = target_lufs;
    }
    if let Some(true_peak_db) = args.true_peak_db {
        options.true_peak_db = true_peak_db;
    }

    if args.plan {
        let plan = plan_quick(&options)?;
        return json_text(&plan);
    }
    let report = run_quick(&options, &actor)?;
    if json_output {
        json_text(&report)
    } else {
        Ok(human_quick_text(&report))
    }
}

fn human_quick_text(report: &Value) -> String {
    let text = |value: &Value, path: &[&str]| -> String {
        let mut current = value;
        for key in path {
            current = &current[*key];
        }
        current.as_str().unwrap_or_default().to_owned()
    };
    let mut lines = Vec::new();
    lines.push(format!("Quick short complete: {}", text(report, &["name"])));
    lines.push(format!(
        "  project:  {}",
        text(report, &["project", "bundle"])
    ));
    let vertical = &report["outputs"]["vertical"];
    lines.push(format!(
        "  vertical: {} ({}x{}, {} bytes, {} frame(s))",
        vertical["path"].as_str().unwrap_or_default(),
        vertical["width"],
        vertical["height"],
        vertical["bytes"],
        vertical["frames"]
    ));
    let variants = report["outputs"]["variants"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    lines.push(format!("  variants: {}", variants.len()));
    for variant in &variants {
        lines.push(format!(
            "    - {} [{}] {} ({}x{})",
            variant["path"].as_str().unwrap_or_default(),
            variant["preset"].as_str().unwrap_or_default(),
            variant["bytes"],
            variant["width"],
            variant["height"]
        ));
    }
    let captions = &report["outputs"]["captions"];
    lines.push(format!("  captions: {} cue(s)", captions["cue_count"]));
    lines.push(format!(
        "    - {}",
        captions["srt"].as_str().unwrap_or_default()
    ));
    lines.push(format!(
        "    - {}",
        captions["vtt"].as_str().unwrap_or_default()
    ));
    let qc = &report["outputs"]["qc"];
    lines.push(format!(
        "  qc:       passed={} ({} error(s), {} warning(s)) -> {}",
        qc["passed"],
        qc["summary"]["errors"],
        qc["summary"]["warnings"],
        text(report, &["outputs", "qc", "report_path"])
    ));
    lines.push(format!(
        "  report:   {}",
        text(report, &["outputs", "report"])
    ));
    if let Some(warnings) = report["warnings"].as_array() {
        for warning in warnings {
            if let Some(warning) = warning.as_str() {
                lines.push(format!("  warning:  {warning}"));
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}
