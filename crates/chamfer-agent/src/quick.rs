//! `chamfer quick` (M6-14): one command from a folder of rushes (plus an
//! optional music track and brief) to a verified, captioned, loudness-normalized
//! vertical short with aspect-ratio variants, a QC report, and a
//! `quick_report.json` receipt.
//!
//! The workflow is built from the public agent tool surface (`media_import`,
//! `analysis_start`, `recipe_run` with the built-in `shortform` recipe,
//! `captions_export`, `loudness_get`, `job_status`, and `qc_report`), so every
//! edit goes through the same command bus, receipts, and audit log as the UI,
//! CLI, HTTP, and MCP clients.
//!
//! `plan_quick` is deterministic and read-only: it scans the rushes folder,
//! resolves default paths, and emits the ordered steps and planned outputs
//! without creating files, probing media, or touching FFmpeg.

use crate::error::ToolError;
use crate::permissions::ActorConfig;
use crate::session::ProjectSession;
use crate::tools::call_tool;
use chamfer_model::{Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::FrameRate;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default project name when the caller does not pass one.
pub const QUICK_DEFAULT_NAME: &str = "Quick Short";
/// Default frame rate for the quick project.
pub const QUICK_DEFAULT_FPS: u32 = 30;
/// Default output scale relative to 1080x1920.
pub const QUICK_DEFAULT_SCALE: f64 = 1.0;
/// Default H.264 constant rate factor.
pub const QUICK_DEFAULT_CRF: u32 = 28;
/// Default caption style preset.
pub const QUICK_DEFAULT_STYLE: &str = "karaoke";
/// Default sidechain ducking depth for the music bus in dB.
pub const QUICK_DEFAULT_DUCK_DB: f64 = -12.0;
/// Default words per caption cue.
pub const QUICK_DEFAULT_WORDS_PER_CAPTION: u32 = 5;
/// Default EBU R128 target loudness.
pub const QUICK_DEFAULT_TARGET_LUFS: f64 = -14.0;
/// Default true-peak ceiling in dB.
pub const QUICK_DEFAULT_TRUE_PEAK_DB: f64 = -1.0;
/// How long quick waits for the vertical cut and variant renders.
const QUICK_WAIT_TIMEOUT: Duration = Duration::from_secs(1800);
/// Poll interval while waiting for render jobs.
const QUICK_WAIT_POLL: Duration = Duration::from_millis(50);

const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "m4v", "avi", "mpg", "mpeg", "mts", "m2ts",
];
const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "m4a", "aac", "flac", "ogg", "opus", "wma", "aiff", "aif",
];

/// Aspect-ratio variant preset definition.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Preset {
    name: &'static str,
    label: &'static str,
    width: u32,
    height: u32,
}

const PRESETS: &[Preset] = &[
    Preset {
        name: "16:9",
        label: "16x9",
        width: 1920,
        height: 1080,
    },
    Preset {
        name: "9:16",
        label: "9x16",
        width: 1080,
        height: 1920,
    },
    Preset {
        name: "1:1",
        label: "1x1",
        width: 1080,
        height: 1080,
    },
    Preset {
        name: "4:5",
        label: "4x5",
        width: 1080,
        height: 1350,
    },
];

/// Options for the one-command quick workflow.
#[derive(Clone, Debug)]
pub struct QuickOptions {
    /// Folder of rushes (video files, optional audio, optional `brief.txt`).
    pub rushes: PathBuf,
    /// Optional music track (defaults to the first audio file in the rushes).
    pub music: Option<PathBuf>,
    /// Inline brief text (used as the deterministic transcript when no
    /// whisper model is configured).
    pub brief: Option<String>,
    /// File containing the brief text (overrides `rushes/brief.txt`).
    pub brief_file: Option<PathBuf>,
    /// Output folder (defaults to `<rushes>/quick-output`).
    pub output_dir: Option<PathBuf>,
    /// Project bundle path (defaults to `<output_dir>/<slug>.chamfer`).
    pub bundle: Option<PathBuf>,
    /// Project name (defaults to `Quick Short`).
    pub name: Option<String>,
    /// Project frame rate.
    pub fps: u32,
    /// Optional cut length in ticks (defaults to the main rush, capped at 60s
    /// by the shortform recipe).
    pub duration_ticks: Option<i64>,
    /// Resolution multiplier relative to 1080x1920.
    pub scale: f64,
    /// H.264 constant rate factor (0-51).
    pub crf: u32,
    /// Aspect-ratio variant presets (`16:9`, `9:16`, `1:1`, `4:5`).
    pub presets: Vec<String>,
    /// Caption style preset.
    pub style: String,
    /// Cover-reframe focus x in 0..=1.
    pub focus_x: f64,
    /// Cover-reframe focus y in 0..=1.
    pub focus_y: f64,
    /// Sidechain ducking depth for the music bus in dB.
    pub duck_db: f64,
    /// Words per caption cue.
    pub words_per_caption: u32,
    /// EBU R128 target loudness.
    pub target_lufs: f64,
    /// True-peak ceiling in dB.
    pub true_peak_db: f64,
}

impl QuickOptions {
    /// Options with defaults for the given rushes folder.
    #[must_use]
    pub fn new(rushes: impl Into<PathBuf>) -> Self {
        Self {
            rushes: rushes.into(),
            music: None,
            brief: None,
            brief_file: None,
            output_dir: None,
            bundle: None,
            name: None,
            fps: QUICK_DEFAULT_FPS,
            duration_ticks: None,
            scale: QUICK_DEFAULT_SCALE,
            crf: QUICK_DEFAULT_CRF,
            presets: default_presets(),
            style: QUICK_DEFAULT_STYLE.to_owned(),
            focus_x: 0.5,
            focus_y: 0.5,
            duck_db: QUICK_DEFAULT_DUCK_DB,
            words_per_caption: QUICK_DEFAULT_WORDS_PER_CAPTION,
            target_lufs: QUICK_DEFAULT_TARGET_LUFS,
            true_peak_db: QUICK_DEFAULT_TRUE_PEAK_DB,
        }
    }
}

/// Default variant presets: landscape, square, and portrait feed crops.
#[must_use]
pub fn default_presets() -> Vec<String> {
    vec!["16:9".to_owned(), "1:1".to_owned(), "4:5".to_owned()]
}

/// Resolved, validated quick plan shared by `plan_quick` and `run_quick`.
#[derive(Clone, Debug)]
struct ResolvedQuick {
    name: String,
    slug: String,
    rushes: PathBuf,
    videos: Vec<PathBuf>,
    audio_files: Vec<PathBuf>,
    main_video: PathBuf,
    music: Option<PathBuf>,
    brief_source: &'static str,
    brief_path: Option<PathBuf>,
    brief_text: Option<String>,
    output_dir: PathBuf,
    bundle: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    duration_ticks: Option<i64>,
    scale: f64,
    crf: u32,
    presets: Vec<Preset>,
    style: String,
    focus_x: f64,
    focus_y: f64,
    duck_db: f64,
    words_per_caption: u32,
    target_lufs: f64,
    true_peak_db: f64,
    vertical_output: PathBuf,
    srt_output: PathBuf,
    vtt_output: PathBuf,
    qc_report: PathBuf,
    quick_report: PathBuf,
    warnings: Vec<String>,
}

/// Turn a project name into a filesystem-safe slug.
#[must_use]
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_dash = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let slug = out.trim_matches('-').to_owned();
    if slug.is_empty() {
        "quick-short".to_owned()
    } else {
        slug
    }
}

fn even_dimension(base: f64, scale: f64) -> u32 {
    let value = (base * scale).round().clamp(16.0, 16384.0) as u32;
    value + (value % 2)
}

/// Normalize one preset spelling to its canonical name and definition.
fn resolve_preset(input: &str) -> Result<Preset, ToolError> {
    let normalized = input.trim().to_ascii_lowercase().replace('x', ":");
    let canonical = match normalized.as_str() {
        "16:9" => "16:9",
        "9:16" => "9:16",
        "1:1" => "1:1",
        "4:5" => "4:5",
        other => {
            return Err(ToolError::invalid(format!(
                "unknown variant preset '{other}'; use 16:9, 9:16, 1:1, or 4:5"
            )))
        }
    };
    PRESETS
        .iter()
        .find(|preset| preset.name == canonical)
        .cloned()
        .ok_or_else(|| ToolError::invalid(format!("unknown variant preset '{input}'")))
}

fn parse_presets(input: &[String]) -> Result<Vec<Preset>, ToolError> {
    if input.is_empty() {
        return Err(ToolError::invalid(
            "'presets' must contain at least one preset",
        ));
    }
    let mut out: Vec<Preset> = Vec::new();
    for raw in input {
        let preset = resolve_preset(raw)?;
        if !out.iter().any(|existing| existing.name == preset.name) {
            out.push(preset);
        }
    }
    Ok(out)
}

fn absolute_path(path: &Path) -> Result<PathBuf, ToolError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        let cwd = std::env::current_dir()
            .map_err(|err| ToolError::internal(format!("cannot resolve current dir: {err}")))?;
        Ok(cwd.join(path))
    }
}

fn best_effort_canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn extension_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
}

fn is_video_file(path: &Path) -> bool {
    extension_lower(path).is_some_and(|ext| VIDEO_EXTENSIONS.contains(&ext.as_str()))
}

fn is_audio_file(path: &Path) -> bool {
    extension_lower(path).is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.as_str()))
}

fn collect_media(
    dir: &Path,
    skip: &[PathBuf],
    videos: &mut Vec<PathBuf>,
    audio: &mut Vec<PathBuf>,
) -> Result<(), ToolError> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|err| ToolError::internal(format!("cannot read '{}': {err}", dir.display())))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for entry in entries {
        let name = entry
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if skip.iter().any(|root| entry.starts_with(root)) {
            continue;
        }
        let metadata = match std::fs::metadata(&entry) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.is_dir() {
            collect_media(&entry, skip, videos, audio)?;
        } else if metadata.is_file() {
            if is_video_file(&entry) {
                videos.push(entry);
            } else if is_audio_file(&entry) {
                audio.push(entry);
            }
        }
    }
    Ok(())
}

fn read_brief_file(path: &Path) -> Result<String, ToolError> {
    let text = std::fs::read_to_string(path).map_err(|err| {
        ToolError::invalid(format!("cannot read brief '{}': {err}", path.display()))
    })?;
    Ok(text.trim().to_owned())
}

fn resolve_quick(options: &QuickOptions) -> Result<ResolvedQuick, ToolError> {
    // --- validate options -------------------------------------------------
    let name = options
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(QUICK_DEFAULT_NAME)
        .to_owned();
    let slug = slugify(&name);
    if options.fps == 0 {
        return Err(ToolError::invalid("fps must be at least 1"));
    }
    if !options.scale.is_finite() || options.scale <= 0.0 {
        return Err(ToolError::invalid("scale must be a positive number"));
    }
    if options.crf > 51 {
        return Err(ToolError::invalid("crf must be between 0 and 51"));
    }
    if let Some(ticks) = options.duration_ticks {
        if ticks <= 0 {
            return Err(ToolError::invalid("duration must be positive"));
        }
    }
    if !options.focus_x.is_finite() || !(0.0..=1.0).contains(&options.focus_x) {
        return Err(ToolError::invalid("focus_x must be between 0 and 1"));
    }
    if !options.focus_y.is_finite() || !(0.0..=1.0).contains(&options.focus_y) {
        return Err(ToolError::invalid("focus_y must be between 0 and 1"));
    }
    if !options.duck_db.is_finite() {
        return Err(ToolError::invalid("duck_db must be a finite number"));
    }
    if options.words_per_caption == 0 || options.words_per_caption > 12 {
        return Err(ToolError::invalid(
            "words_per_caption must be between 1 and 12",
        ));
    }
    if !options.target_lufs.is_finite() || !(-70.0..=0.0).contains(&options.target_lufs) {
        return Err(ToolError::invalid("target_lufs must be between -70 and 0"));
    }
    if !options.true_peak_db.is_finite() {
        return Err(ToolError::invalid("true_peak_db must be a finite number"));
    }
    let style = options.style.trim();
    let style = if style.is_empty() {
        QUICK_DEFAULT_STYLE.to_owned()
    } else {
        style.to_owned()
    };
    let presets = parse_presets(&options.presets)?;

    // --- resolve paths ----------------------------------------------------
    let rushes = best_effort_canonical(&absolute_path(&options.rushes)?);
    if !rushes.is_dir() {
        return Err(ToolError::not_found(format!(
            "rushes folder '{}' does not exist or is not a directory",
            rushes.display()
        )));
    }
    let output_dir = match &options.output_dir {
        Some(path) => best_effort_canonical(&absolute_path(path)?),
        None => rushes.join("quick-output"),
    };
    let bundle = match &options.bundle {
        Some(path) => best_effort_canonical(&absolute_path(path)?),
        None => output_dir.join(format!("{slug}.chamfer")),
    };
    if bundle.exists() && !bundle.is_dir() {
        return Err(ToolError::invalid(format!(
            "bundle path '{}' exists and is not a folder",
            bundle.display()
        )));
    }
    let music = match &options.music {
        Some(path) => {
            let absolute = best_effort_canonical(&absolute_path(path)?);
            if !absolute.is_file() {
                return Err(ToolError::not_found(format!(
                    "music file '{}' does not exist",
                    absolute.display()
                )));
            }
            Some(absolute)
        }
        None => None,
    };

    // --- scan rushes ------------------------------------------------------
    // Only skip paths strictly inside the rushes folder (output folder,
    // bundle folder, explicit music file) so reruns never ingest previous
    // outputs while a sibling or ancestor folder never hides the rushes.
    let mut skip: Vec<PathBuf> = Vec::new();
    let mut push_skip = |path: &Path| {
        if path != rushes && path.starts_with(&rushes) && !skip.contains(&path.to_path_buf()) {
            skip.push(path.to_path_buf());
        }
    };
    push_skip(&output_dir);
    if let Some(parent) = bundle.parent() {
        push_skip(parent);
    }
    push_skip(&bundle);
    if let Some(file) = music.as_deref() {
        // A music file inside the rushes is listed explicitly; only skip its
        // exact path so sibling media is still discovered.
        push_skip(file);
    }
    let mut videos = Vec::new();
    let mut audio_files = Vec::new();
    collect_media(&rushes, &skip, &mut videos, &mut audio_files)?;
    videos.sort();
    audio_files.sort();
    let main_video = videos
        .iter()
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().contains("take-01"))
        })
        .or_else(|| videos.first())
        .cloned()
        .ok_or_else(|| {
            ToolError::invalid(format!(
                "no video files found in rushes folder '{}'",
                rushes.display()
            ))
        })?;
    let music = music.or_else(|| audio_files.first().cloned());

    // --- brief ------------------------------------------------------------
    let mut warnings = Vec::new();
    let (brief_source, brief_path, brief_text) = if let Some(text) = options
        .brief
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        ("inline", None, Some(text.to_owned()))
    } else if let Some(path) = &options.brief_file {
        let absolute = best_effort_canonical(&absolute_path(path)?);
        if !absolute.is_file() {
            return Err(ToolError::not_found(format!(
                "brief file '{}' does not exist",
                absolute.display()
            )));
        }
        let text = read_brief_file(&absolute)?;
        ("file", Some(absolute), (!text.is_empty()).then_some(text))
    } else {
        let candidate = rushes.join("brief.txt");
        if candidate.is_file() {
            let text = read_brief_file(&candidate)?;
            (
                "rushes/brief.txt",
                Some(candidate),
                (!text.is_empty()).then_some(text),
            )
        } else {
            ("none", None, None)
        }
    };
    if brief_text.is_none() {
        warnings.push(
            "no brief text found (pass --brief/--brief-file or add rushes/brief.txt); captions will be empty"
                .to_owned(),
        );
    }
    if music.is_none() {
        warnings.push("no music track found; the vertical cut will be voice-only".to_owned());
    }

    let width = even_dimension(1080.0, options.scale);
    let height = even_dimension(1920.0, options.scale);
    let vertical_output = output_dir.join(format!("{slug}-vertical.mp4"));
    let srt_output = output_dir.join(format!("{slug}-vertical.srt"));
    let vtt_output = output_dir.join(format!("{slug}-vertical.vtt"));
    let qc_report = output_dir.join("qc_report.json");
    let quick_report = output_dir.join("quick_report.json");

    Ok(ResolvedQuick {
        name,
        slug,
        rushes,
        videos,
        audio_files,
        main_video,
        music,
        brief_source,
        brief_path,
        brief_text,
        output_dir,
        bundle,
        width,
        height,
        fps: options.fps,
        duration_ticks: options.duration_ticks,
        scale: options.scale,
        crf: options.crf,
        presets,
        style,
        focus_x: options.focus_x,
        focus_y: options.focus_y,
        duck_db: options.duck_db,
        words_per_caption: options.words_per_caption,
        target_lufs: options.target_lufs,
        true_peak_db: options.true_peak_db,
        vertical_output,
        srt_output,
        vtt_output,
        qc_report,
        quick_report,
        warnings,
    })
}

impl ResolvedQuick {
    fn brief_json(&self) -> Value {
        json!({
            "source": self.brief_source,
            "path": self.brief_path.as_ref().map(|path| path.display().to_string()),
            "chars": self.brief_text.as_deref().map_or(0, |text| text.chars().count())
        })
    }

    fn settings_json(&self) -> Value {
        json!({
            "fps": self.fps,
            "duration_ticks": self.duration_ticks,
            "scale": self.scale,
            "width": self.width,
            "height": self.height,
            "crf": self.crf,
            "style": self.style,
            "presets": self.presets.iter().map(|preset| preset.name).collect::<Vec<_>>(),
            "focus_x": self.focus_x,
            "focus_y": self.focus_y,
            "duck_db": self.duck_db,
            "words_per_caption": self.words_per_caption,
            "target_lufs": self.target_lufs,
            "true_peak_db": self.true_peak_db
        })
    }

    fn outputs_json(&self) -> Value {
        let variants: Vec<Value> = self
            .presets
            .iter()
            .map(|preset| {
                let scale = self.scale;
                let width = even_dimension(f64::from(preset.width), scale);
                let height = even_dimension(f64::from(preset.height), scale);
                json!({
                    "preset": preset.name,
                    "label": preset.label,
                    "path": self
                        .output_dir
                        .join(format!("{}-{}.mp4", self.vertical_stem(), preset.label))
                        .display()
                        .to_string(),
                    "width": width,
                    "height": height
                })
            })
            .collect();
        json!({
            "output_dir": self.output_dir.display().to_string(),
            "vertical": self.vertical_output.display().to_string(),
            "captions": {
                "srt": self.srt_output.display().to_string(),
                "vtt": self.vtt_output.display().to_string()
            },
            "variants": variants,
            "qc_report": self.qc_report.display().to_string(),
            "bundle": self.bundle.display().to_string(),
            "report": self.quick_report.display().to_string()
        })
    }

    fn vertical_stem(&self) -> String {
        format!("{}-vertical", self.slug)
    }

    fn import_paths(&self) -> Vec<String> {
        let mut paths = vec![self.rushes.display().to_string()];
        if let Some(music) = &self.music {
            let inside_rushes =
                best_effort_canonical(music).starts_with(best_effort_canonical(&self.rushes));
            if !inside_rushes {
                paths.push(music.display().to_string());
            }
        }
        paths
    }

    fn plan_json(&self) -> Value {
        let recipe_options = self.recipe_options(None, None, None);
        let steps = json!([
            {
                "step": "create_bundle",
                "tool": Value::Null,
                "path": self.bundle.display().to_string(),
                "width": self.width,
                "height": self.height,
                "fps": self.fps
            },
            {
                "step": "import_media",
                "tool": "media_import",
                "paths": self.import_paths(),
                "recursive": true
            },
            {
                "step": "analyze_rush",
                "tool": "analysis_start",
                "asset": self.main_video.display().to_string(),
                "kinds": ["transcript", "scenes", "beats", "silence"],
                "brief": self.brief_text.is_some()
            },
            {
                "step": "build_shortform",
                "tool": "recipe_run",
                "recipe": "shortform",
                "options": Value::Object(recipe_options)
            },
            {
                "step": "export_captions",
                "tool": "captions_export",
                "formats": ["srt", "vtt"],
                "outputs": {
                    "srt": self.srt_output.display().to_string(),
                    "vtt": self.vtt_output.display().to_string()
                }
            },
            {
                "step": "measure_loudness",
                "tool": "loudness_get",
                "target_lufs": self.target_lufs,
                "true_peak_db": self.true_peak_db
            },
            {
                "step": "wait_for_renders",
                "tool": "job_status",
                "jobs": ["vertical", "variant:*"]
            },
            {
                "step": "run_qc",
                "tool": "qc_report",
                "export": self.vertical_output.display().to_string(),
                "report": self.qc_report.display().to_string(),
                "target_lufs": self.target_lufs,
                "true_peak_db": self.true_peak_db
            },
            {
                "step": "write_report",
                "tool": Value::Null,
                "path": self.quick_report.display().to_string()
            }
        ]);
        json!({
            "quick": true,
            "plan": true,
            "name": self.name,
            "slug": self.slug,
            "project": {
                "bundle": self.bundle.display().to_string(),
                "exists": self.bundle.exists(),
                "width": self.width,
                "height": self.height,
                "fps": self.fps,
                "scale": self.scale
            },
            "inputs": {
                "rushes": self.rushes.display().to_string(),
                "main_video": self.main_video.display().to_string(),
                "videos": self.videos.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                "audio": self.audio_files.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                "music": self.music.as_ref().map(|path| path.display().to_string()),
                "brief": self.brief_json()
            },
            "outputs": self.outputs_json(),
            "settings": self.settings_json(),
            "warnings": self.warnings,
            "steps": steps
        })
    }

    fn recipe_options(
        &self,
        main_asset_id: Option<&str>,
        music_asset_id: Option<&str>,
        brief: Option<&str>,
    ) -> serde_json::Map<String, Value> {
        let mut options = serde_json::Map::new();
        if let Some(id) = main_asset_id {
            options.insert("asset_id".into(), json!(id));
        }
        if let Some(id) = music_asset_id {
            options.insert("music_asset_id".into(), json!(id));
        }
        if let Some(ticks) = self.duration_ticks {
            options.insert("duration".into(), json!(ticks));
        }
        if let Some(text) = brief {
            options.insert("brief".into(), json!(text));
        }
        options.insert(
            "output".into(),
            json!(self.vertical_output.display().to_string()),
        );
        options.insert("variants".into(), json!(true));
        options.insert(
            "variant_presets".into(),
            json!(self
                .presets
                .iter()
                .map(|preset| preset.name)
                .collect::<Vec<_>>()),
        );
        options.insert("scale".into(), json!(self.scale));
        options.insert("crf".into(), json!(self.crf));
        options.insert("style".into(), json!(self.style));
        options.insert("focus_x".into(), json!(self.focus_x));
        options.insert("focus_y".into(), json!(self.focus_y));
        options.insert("duck_db".into(), json!(self.duck_db));
        options.insert("words_per_caption".into(), json!(self.words_per_caption));
        options.insert("target_lufs".into(), json!(self.target_lufs));
        options.insert("true_peak_db".into(), json!(self.true_peak_db));
        options
    }
}

/// Build the deterministic quick plan without writing files or probing media.
///
/// The plan scans the rushes folder (sorted), resolves default paths, and
/// returns the ordered steps, tool arguments, and planned outputs. Running it
/// twice with the same options returns the same JSON.
pub fn plan_quick(options: &QuickOptions) -> Result<Value, ToolError> {
    let resolved = resolve_quick(options)?;
    Ok(resolved.plan_json())
}

fn with_allowlist(actor: &ActorConfig, resolved: &ResolvedQuick) -> ActorConfig {
    let mut actor = actor.clone();
    let mut roots = vec![resolved.rushes.clone(), resolved.output_dir.clone()];
    if let Some(parent) = resolved.bundle.parent() {
        roots.push(parent.to_path_buf());
    }
    if let Some(parent) = resolved.music.as_deref().and_then(Path::parent) {
        roots.push(parent.to_path_buf());
    }
    if let Some(parent) = resolved.brief_path.as_deref().and_then(Path::parent) {
        roots.push(parent.to_path_buf());
    }
    for root in roots {
        let root = best_effort_canonical(&root);
        if !actor.allowlist.iter().any(|existing| existing == &root) {
            actor.allowlist.push(root);
        }
    }
    actor
}

fn wait_for_jobs(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    job_ids: &[String],
) -> Result<Vec<Value>, ToolError> {
    let started = Instant::now();
    let mut finished: BTreeMap<String, Value> = BTreeMap::new();
    while finished.len() < job_ids.len() {
        for job_id in job_ids {
            if finished.contains_key(job_id) {
                continue;
            }
            let status = call_tool(session, actor, "job_status", json!({"job_id": job_id}))?;
            let job = status.data.get("job").cloned().unwrap_or(Value::Null);
            let state = job["status"].as_str().unwrap_or_default();
            if matches!(state, "done" | "failed" | "cancelled" | "interrupted") {
                if state != "done" {
                    let message = job["error"]
                        .as_str()
                        .unwrap_or("render job did not finish")
                        .to_owned();
                    return Err(ToolError::with_details(
                        "job_failed",
                        format!("render job '{job_id}' ended as {state}: {message}"),
                        json!({"job": job}),
                    ));
                }
                finished.insert(job_id.clone(), job);
            }
        }
        if finished.len() >= job_ids.len() {
            break;
        }
        if started.elapsed() > QUICK_WAIT_TIMEOUT {
            return Err(ToolError::new(
                "timeout",
                format!(
                    "render jobs did not finish within {} seconds ({} of {} done)",
                    QUICK_WAIT_TIMEOUT.as_secs(),
                    finished.len(),
                    job_ids.len()
                ),
            ));
        }
        std::thread::sleep(QUICK_WAIT_POLL);
    }
    Ok(job_ids
        .iter()
        .filter_map(|id| finished.get(id).cloned())
        .collect())
}

fn asset_id_for_path(assets: &[Value], path: &Path, base_dir: &Path) -> Option<String> {
    let wanted = best_effort_canonical(path);
    assets.iter().find_map(|asset| {
        let raw = asset["path"].as_str()?;
        let raw_path = Path::new(raw);
        let resolved = if raw_path.is_relative() {
            base_dir.join(raw_path)
        } else {
            raw_path.to_path_buf()
        };
        let candidate = best_effort_canonical(&resolved);
        if candidate == wanted {
            asset["id"].as_str().map(str::to_owned)
        } else {
            None
        }
    })
}

fn output_entry(job: &Value, extra: Value) -> Result<Value, ToolError> {
    let raw = job["output"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::internal("render job finished without an output path"))?;
    let path = PathBuf::from(raw);
    let metadata = std::fs::metadata(&path).map_err(|err| {
        ToolError::internal(format!(
            "render job finished without file '{}': {err}",
            path.display()
        ))
    })?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(ToolError::internal(format!(
            "render job produced an empty or missing file '{}'",
            path.display()
        )));
    }
    let result = &job["result"];
    let mut entry = json!({
        "job_id": job["id"],
        "path": path.display().to_string(),
        "bytes": metadata.len(),
        "width": result["width"],
        "height": result["height"],
        "frames": result["frames"],
        "duration_ticks": result["duration_ticks"],
        "integrated_lufs": result["integrated_lufs"],
        "true_peak_db": result["true_peak_db"],
        "loudness_before_lufs": result["loudness_before_lufs"],
        "loudness_gain_db": result["loudness_gain_db"]
    });
    if let (Some(entry), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            entry.insert(key.clone(), value.clone());
        }
    }
    Ok(entry)
}

/// Run the one-command quick workflow and write `quick_report.json`.
///
/// Returns the same JSON document that is written to `<output_dir>/quick_report.json`.
pub fn run_quick(options: &QuickOptions, actor: &ActorConfig) -> Result<Value, ToolError> {
    let resolved = resolve_quick(options)?;
    let actor = with_allowlist(actor, &resolved);
    let mut steps: Vec<Value> = Vec::new();
    let mut warnings = resolved.warnings.clone();

    // 1. Create or open the vertical project bundle.
    std::fs::create_dir_all(&resolved.output_dir).map_err(|err| {
        ToolError::internal(format!(
            "cannot create output folder '{}': {err}",
            resolved.output_dir.display()
        ))
    })?;
    let created = if resolved.bundle.exists() {
        false
    } else {
        if let Some(parent) = resolved.bundle.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                ToolError::internal(format!(
                    "cannot create bundle parent '{}': {err}",
                    parent.display()
                ))
            })?;
        }
        let frame_rate = FrameRate::new(resolved.fps, 1)
            .map_err(|err| ToolError::invalid(format!("invalid fps '{}': {err}", resolved.fps)))?;
        Bundle::create(
            &resolved.bundle,
            Project::new_with_rate(
                resolved.name.clone(),
                frame_rate,
                Resolution {
                    width: resolved.width,
                    height: resolved.height,
                },
            ),
        )
        .map_err(|err| {
            ToolError::internal(format!(
                "cannot create bundle '{}': {err}",
                resolved.bundle.display()
            ))
        })?;
        true
    };
    let session = ProjectSession::open(&resolved.bundle)?;
    steps.push(json!({
        "step": "create_bundle",
        "tool": Value::Null,
        "status": "done",
        "created": created,
        "path": resolved.bundle.display().to_string(),
        "width": resolved.width,
        "height": resolved.height,
        "fps": resolved.fps
    }));

    // 2. Import the rushes folder and the music track.
    let imported = call_tool(
        &session,
        &actor,
        "media_import",
        json!({
            "paths": resolved.import_paths(),
            "recursive": true,
            "intent": "quick: import rushes and music"
        }),
    )?;
    let listed = call_tool(&session, &actor, "media_list", json!({}))?;
    let assets = listed
        .data
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let main_asset_id = asset_id_for_path(&assets, &resolved.main_video, &session.path)
        .or_else(|| {
            assets.iter().find_map(|asset| {
                (asset["kind"].as_str() == Some("video")
                    && asset["name"].as_str()
                        == resolved
                            .main_video
                            .file_name()
                            .and_then(|name| name.to_str()))
                .then(|| asset["id"].as_str().map(str::to_owned))
                .flatten()
            })
        })
        .or_else(|| {
            assets
                .iter()
                .find(|asset| asset["kind"].as_str() == Some("video"))
                .and_then(|asset| asset["id"].as_str().map(str::to_owned))
        })
        .ok_or_else(|| {
            ToolError::internal("media_import did not register a video asset for the main rush")
        })?;
    let music_asset_id = resolved.music.as_deref().and_then(|music| {
        asset_id_for_path(&assets, music, &session.path).or_else(|| {
            assets
                .iter()
                .find(|asset| asset["kind"].as_str() == Some("audio"))
                .and_then(|asset| asset["id"].as_str().map(str::to_owned))
        })
    });
    let main_duration = assets
        .iter()
        .find(|asset| asset["id"].as_str() == Some(main_asset_id.as_str()))
        .and_then(|asset| asset["duration_ticks"].as_i64())
        .unwrap_or(0);
    steps.push(json!({
        "step": "import_media",
        "tool": "media_import",
        "status": "done",
        "imported": imported.data["assets"].as_array().map_or(0, Vec::len),
        "asset_count": assets.len(),
        "main_asset_id": main_asset_id,
        "music_asset_id": music_asset_id
    }));

    // 3. Analyze the main rush. The brief text becomes the deterministic
    // transcript when no whisper model is configured.
    let mut analysis_args = serde_json::Map::new();
    analysis_args.insert("asset_id".into(), json!(main_asset_id));
    analysis_args.insert(
        "kinds".into(),
        json!(["transcript", "scenes", "beats", "silence"]),
    );
    analysis_args.insert("sample_seconds".into(), json!(1.0));
    analysis_args.insert("min_scene_gap_ms".into(), json!(1000));
    if let Some(text) = resolved.brief_text.as_deref() {
        analysis_args.insert("text".into(), json!(text));
    }
    let analysis = call_tool(
        &session,
        &actor,
        "analysis_start",
        Value::Object(analysis_args),
    )?;
    if analysis.data["status"].as_str() != Some("done") {
        return Err(ToolError::internal(format!(
            "analysis did not complete: {}",
            analysis.data
        )));
    }
    let analysis_summaries = analysis.data["analyses"].clone();
    steps.push(json!({
        "step": "analyze_rush",
        "tool": "analysis_start",
        "status": "done",
        "asset_id": main_asset_id,
        "kinds": analysis.data["kinds"],
        "analyses": analysis_summaries
    }));

    // 4. One shortform action: assembly, captions, reframe, ducked music,
    // loudness-normalized vertical render, and aspect-ratio variants.
    let recipe_options = resolved.recipe_options(
        Some(&main_asset_id),
        music_asset_id.as_deref(),
        resolved.brief_text.as_deref(),
    );
    let shortform = call_tool(
        &session,
        &actor,
        "recipe_run",
        json!({
            "recipe": "shortform",
            "options": Value::Object(recipe_options),
            "intent": "quick: build shortform cut with captions, reframe, and variants"
        }),
    )?;
    if shortform.data["applied"].as_bool() != Some(true) {
        return Err(ToolError::internal("shortform recipe did not apply"));
    }
    if shortform.data["verified"].as_bool() != Some(true) {
        return Err(ToolError::internal("shortform recipe edits did not verify"));
    }
    if let Some(recipe_warnings) = shortform.data["warnings"].as_array() {
        for warning in recipe_warnings {
            if let Some(text) = warning.as_str() {
                warnings.push(text.to_owned());
            }
        }
    }
    let main_job_id = shortform.data["render_job"]["job_id"]
        .as_str()
        .ok_or_else(|| ToolError::internal("shortform recipe did not queue a vertical render"))?
        .to_owned();
    let variant_jobs: Vec<Value> = shortform.data["variants"]["jobs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if variant_jobs.len() != resolved.presets.len() {
        return Err(ToolError::internal(format!(
            "expected {} variant job(s), got {}",
            resolved.presets.len(),
            variant_jobs.len()
        )));
    }
    let mut job_ids = vec![main_job_id.clone()];
    let mut variant_labels: BTreeMap<String, String> = BTreeMap::new();
    for entry in &variant_jobs {
        let job_id = entry["job_id"]
            .as_str()
            .ok_or_else(|| ToolError::internal("variant job is missing a job_id"))?
            .to_owned();
        let label = entry["variant"].as_str().unwrap_or("variant").to_owned();
        variant_labels.insert(job_id.clone(), label);
        job_ids.push(job_id);
    }
    steps.push(json!({
        "step": "build_shortform",
        "tool": "recipe_run",
        "status": "done",
        "recipe": "shortform",
        "vertical_job_id": main_job_id,
        "variant_job_ids": job_ids.iter().skip(1).cloned().collect::<Vec<_>>(),
        "summary": shortform.data["summary"],
        "revision": shortform.revision
    }));

    // 5. Export captions (while the renders run).
    let srt = call_tool(
        &session,
        &actor,
        "captions_export",
        json!({
            "format": "srt",
            "output": resolved.srt_output.display().to_string()
        }),
    )?;
    let vtt = call_tool(
        &session,
        &actor,
        "captions_export",
        json!({
            "format": "vtt",
            "output": resolved.vtt_output.display().to_string()
        }),
    )?;
    let cue_count = srt.data["cue_count"].as_u64().unwrap_or(0);
    for path in [&resolved.srt_output, &resolved.vtt_output] {
        if !path.is_file() {
            return Err(ToolError::internal(format!(
                "caption export did not write '{}'",
                path.display()
            )));
        }
    }
    if cue_count == 0 {
        warnings.push("caption export produced no cues".to_owned());
    }
    steps.push(json!({
        "step": "export_captions",
        "tool": "captions_export",
        "status": "done",
        "cue_count": cue_count,
        "srt": resolved.srt_output.display().to_string(),
        "vtt": resolved.vtt_output.display().to_string(),
        "srt_warnings": srt.data["warnings"],
        "vtt_warnings": vtt.data["warnings"]
    }));

    // 6. Measure loudness of the mix (best effort: a silent timeline has no
    // audio clips to measure but should not abort the whole quick run).
    let loudness = match call_tool(
        &session,
        &actor,
        "loudness_get",
        json!({
            "target_lufs": resolved.target_lufs,
            "true_peak_db": resolved.true_peak_db
        }),
    ) {
        Ok(output) => output.data,
        Err(err) => {
            warnings.push(format!("loudness measurement unavailable: {}", err.message));
            json!({"error": err.to_json()})
        }
    };
    steps.push(json!({
        "step": "measure_loudness",
        "tool": "loudness_get",
        "status": "done",
        "target_lufs": resolved.target_lufs,
        "true_peak_db": resolved.true_peak_db
    }));

    // 7. Wait for the vertical cut and every variant.
    let finished = wait_for_jobs(&session, &actor, &job_ids)?;
    let mut finished_by_id: BTreeMap<String, Value> = BTreeMap::new();
    for job in finished {
        if let Some(id) = job["id"].as_str() {
            finished_by_id.insert(id.to_owned(), job);
        }
    }
    let vertical_job = finished_by_id
        .get(&main_job_id)
        .ok_or_else(|| ToolError::internal("vertical render job finished but was not returned"))?;
    let vertical = output_entry(vertical_job, json!({"role": "vertical"}))?;
    let mut variants = Vec::new();
    for preset in &resolved.presets {
        let job_id = variant_labels
            .iter()
            .find_map(|(job_id, label)| (label == preset.label).then_some(job_id.clone()))
            .or_else(|| {
                variant_labels.iter().find_map(|(job_id, label)| {
                    (label == preset.name || label.replace(':', "x") == preset.label)
                        .then_some(job_id.clone())
                })
            })
            .ok_or_else(|| {
                ToolError::internal(format!(
                    "variant job for preset '{}' was not queued",
                    preset.name
                ))
            })?;
        let job = finished_by_id.get(&job_id).ok_or_else(|| {
            ToolError::internal(format!("variant job '{job_id}' was not returned"))
        })?;
        variants.push(output_entry(
            job,
            json!({"role": "variant", "preset": preset.name, "label": preset.label}),
        )?);
    }
    steps.push(json!({
        "step": "wait_for_renders",
        "tool": "job_status",
        "status": "done",
        "jobs": job_ids.len(),
        "vertical": vertical["path"],
        "variants": variants.iter().map(|variant| variant["path"].clone()).collect::<Vec<_>>()
    }));

    // 8. Run QC on the vertical export and write qc_report.json.
    let qc = call_tool(
        &session,
        &actor,
        "qc_report",
        json!({
            "export": resolved.vertical_output.display().to_string(),
            "report": resolved.qc_report.display().to_string(),
            "target_lufs": resolved.target_lufs,
            "true_peak_db": resolved.true_peak_db,
            "deep": true
        }),
    )?;
    let qc_errors = qc.data["summary"]["errors"].as_u64().unwrap_or(0);
    let qc_passed = qc.data["passed"].as_bool().unwrap_or(false) && qc_errors == 0;
    let qc_summary = json!({
        "passed": qc.data["passed"],
        "summary": qc.data["summary"],
        "report_path": qc.data["report_path"],
        "human_summary": qc.data["human_summary"]
    });
    if !resolved.qc_report.is_file() {
        return Err(ToolError::internal(format!(
            "QC report was not written to '{}'",
            resolved.qc_report.display()
        )));
    }
    if !qc_passed {
        return Err(ToolError::with_details(
            "qc_failed",
            format!("QC found {qc_errors} blocking error(s) in the vertical export"),
            json!({
                "qc": qc_summary,
                "vertical": vertical,
                "variants": variants
            }),
        ));
    }
    steps.push(json!({
        "step": "run_qc",
        "tool": "qc_report",
        "status": "done",
        "passed": qc.data["passed"],
        "errors": qc_errors,
        "warnings": qc.data["summary"]["warnings"],
        "report": resolved.qc_report.display().to_string()
    }));

    let report_path = resolved.quick_report.display().to_string();
    steps.push(json!({
        "step": "write_report",
        "tool": Value::Null,
        "status": "done",
        "path": report_path
    }));

    let report = json!({
        "quick": true,
        "plan": false,
        "ok": true,
        "name": resolved.name,
        "slug": resolved.slug,
        "project": {
            "bundle": resolved.bundle.display().to_string(),
            "created": created,
            "width": resolved.width,
            "height": resolved.height,
            "fps": resolved.fps,
            "scale": resolved.scale,
            "revision": session.revision(),
            "duration_ticks": resolved.duration_ticks,
            "main_asset_id": main_asset_id,
            "music_asset_id": music_asset_id,
            "main_asset_duration_ticks": main_duration
        },
        "inputs": {
            "rushes": resolved.rushes.display().to_string(),
            "main_video": resolved.main_video.display().to_string(),
            "videos": resolved.videos.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "audio": resolved.audio_files.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "music": resolved.music.as_ref().map(|path| path.display().to_string()),
            "brief": resolved.brief_json()
        },
        "outputs": {
            "output_dir": resolved.output_dir.display().to_string(),
            "vertical": vertical,
            "captions": {
                "srt": resolved.srt_output.display().to_string(),
                "vtt": resolved.vtt_output.display().to_string(),
                "cue_count": cue_count,
                "warnings": srt.data["warnings"]
            },
            "variants": variants,
            "qc": {
                "passed": qc.data["passed"],
                "summary": qc.data["summary"],
                "report_path": resolved.qc_report.display().to_string(),
                "human_summary": qc.data["human_summary"]
            },
            "bundle": resolved.bundle.display().to_string(),
            "report": report_path
        },
        "settings": resolved.settings_json(),
        "loudness": loudness,
        "analysis": analysis_summaries,
        "warnings": warnings,
        "steps": steps
    });
    let mut text = serde_json::to_string_pretty(&report)?;
    text.push('\n');
    std::fs::write(&resolved.quick_report, text).map_err(|err| {
        ToolError::internal(format!(
            "cannot write quick report '{}': {err}",
            resolved.quick_report.display()
        ))
    })?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_turns_names_into_file_stems() {
        assert_eq!(slugify("Quick Short"), "quick-short");
        assert_eq!(slugify("  My_Film: v2!! "), "my-film-v2");
        assert_eq!(slugify("!!!"), "quick-short");
    }

    #[test]
    fn even_dimension_rounds_and_keeps_minimum() {
        assert_eq!(even_dimension(1080.0, 1.0), 1080);
        assert_eq!(even_dimension(1920.0, 0.2), 384);
        assert_eq!(even_dimension(1080.0, 0.01), 16);
        assert_eq!(even_dimension(1080.0, 0.15), 162);
    }

    #[test]
    fn preset_parsing_normalizes_and_rejects_unknown() {
        let presets = parse_presets(&["16:9".into(), "1x1".into(), "4:5".into(), "16:9".into()])
            .expect("presets");
        assert_eq!(
            presets.iter().map(|preset| preset.name).collect::<Vec<_>>(),
            vec!["16:9", "1:1", "4:5"]
        );
        assert!(parse_presets(&["bad".into()]).is_err());
        assert!(parse_presets(&[]).is_err());
    }

    #[test]
    fn plan_is_deterministic_and_writes_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rushes = dir.path().join("rushes");
        std::fs::create_dir_all(&rushes).expect("mkdir");
        std::fs::write(rushes.join("take-02.mp4"), b"second").expect("write");
        std::fs::write(rushes.join("take-01.mp4"), b"first").expect("write");
        std::fs::write(rushes.join("music.wav"), b"music").expect("write");
        std::fs::write(rushes.join("brief.txt"), "hello quick world").expect("write");
        std::fs::create_dir_all(rushes.join("quick-output")).expect("mkdir output");
        std::fs::write(rushes.join("quick-output/stale.mp4"), b"old output").expect("write");

        let mut options = QuickOptions::new(&rushes);
        options.name = Some("My Short".into());
        options.scale = 0.2;
        let first = plan_quick(&options).expect("plan");
        let second = plan_quick(&options).expect("plan again");
        assert_eq!(first, second);
        assert_eq!(first["plan"], true);
        assert_eq!(first["project"]["width"], 216);
        assert_eq!(first["project"]["height"], 384);
        assert!(first["inputs"]["main_video"]
            .as_str()
            .expect("main")
            .ends_with("take-01.mp4"));
        assert!(first["inputs"]["music"]
            .as_str()
            .expect("music")
            .ends_with("music.wav"));
        assert_eq!(first["inputs"]["brief"]["source"], "rushes/brief.txt");
        let videos = first["inputs"]["videos"].as_array().expect("videos");
        assert_eq!(
            videos.len(),
            2,
            "stale quick-output files must be skipped: {videos:?}"
        );
        let import_paths = first["steps"][1]["paths"].as_array().expect("paths");
        assert_eq!(
            import_paths.len(),
            1,
            "music inside rushes is covered by the folder import"
        );
        let tools: Vec<&str> = first["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .filter_map(|step| step["tool"].as_str())
            .collect();
        assert_eq!(
            tools,
            vec![
                "media_import",
                "analysis_start",
                "recipe_run",
                "captions_export",
                "loudness_get",
                "job_status",
                "qc_report"
            ]
        );
        let output_entries: Vec<String> = std::fs::read_dir(rushes.join("quick-output"))
            .expect("output dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(output_entries, vec!["stale.mp4".to_owned()]);
        assert!(!rushes.join("quick-output/my-short.chamfer").exists());
        assert!(!rushes.join("quick-output/quick_report.json").exists());
    }

    #[test]
    fn plan_rejects_empty_or_missing_rushes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("nope");
        let err = plan_quick(&QuickOptions::new(&missing)).expect_err("missing rushes");
        assert_eq!(err.code, "not_found");

        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).expect("mkdir");
        let err = plan_quick(&QuickOptions::new(&empty)).expect_err("empty rushes");
        assert_eq!(err.code, "invalid_request");
    }
}
