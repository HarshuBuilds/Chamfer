//! M4 north-star gate demo: a folder of rushes, a brief, and a music track
//! become a captioned vertical cut plus three aspect-ratio variants in one
//! session, driven only through the public tool surface.
//!
//! The demo is deterministic and uses FFmpeg to generate its inputs. When no
//! whisper model is configured, the brief text is timed over the clip with
//! word-level tick boundaries (the same transcript schema whisper fills).

use crate::error::ToolError;
use crate::permissions::{ActorConfig, PermissionMode};
use crate::session::ProjectSession;
use crate::tools::call_tool;
use chamfer_model::{Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::FrameRate;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Options for the reproducible M4 gate demo.
#[derive(Clone, Debug)]
pub struct GateDemoOptions {
    /// Root folder for the generated workspace.
    pub root: PathBuf,
    /// Scale multiplier for the vertical output resolution (1.0 = 1080x1920).
    pub scale: f64,
    /// Length of the rush take and the vertical cut in seconds.
    pub duration_secs: i64,
    /// Output frame rate for the demo project (the CPU gate profile uses a
    /// lower rate so a 60-second cut plus three variants renders quickly).
    pub fps: u32,
}

impl GateDemoOptions {
    /// Full 60-second gate profile with proxy-resolution outputs (0.2 scale,
    /// 5 fps so the CPU-only export finishes in a couple of minutes).
    #[must_use]
    pub fn gate(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            scale: 0.2,
            duration_secs: 60,
            fps: 5,
        }
    }
}

fn even_dimension(base: f64, scale: f64) -> u32 {
    let value = (base * scale).round().max(16.0) as u32;
    value + (value % 2)
}

fn run_ffmpeg(ffmpeg: &Path, args: &[String]) -> Result<(), String> {
    let output = Command::new(ffmpeg)
        .args(args)
        .output()
        .map_err(|err| format!("cannot start ffmpeg: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn brief_text(duration_secs: i64) -> String {
    let words = [
        "Um,",
        "making",
        "a",
        "short",
        "video",
        "is",
        "about",
        "one",
        "clear",
        "idea,",
        "uh,",
        "one",
        "strong",
        "opening,",
        "and",
        "captions",
        "that",
        "keep",
        "people",
        "watching.",
        "Start",
        "with",
        "the",
        "best",
        "shot,",
        "cut",
        "the",
        "dead",
        "air,",
        "um,",
        "duck",
        "the",
        "music",
        "under",
        "the",
        "voice,",
        "and",
        "deliver",
        "one",
        "vertical",
        "cut",
        "plus",
        "three",
        "variants.",
        "This",
        "is",
        "the",
        "Chamfer",
        "short-form",
        "workflow:",
        "rushes,",
        "a",
        "brief,",
        "and",
        "a",
        "music",
        "track",
        "in,",
        "a",
        "captioned",
        "vertical",
        "cut",
        "and",
        "three",
        "variants",
        "out.",
        "Keep",
        "the",
        "crop",
        "on",
        "the",
        "subject,",
        "check",
        "safe",
        "areas,",
        "and",
        "export",
        "at",
        "a",
        "loudness",
        "that",
        "works",
        "everywhere.",
    ];
    // Scale the word count with the duration so reading speed stays sane.
    let target = ((duration_secs.max(1) * 2) as usize).clamp(8, 700);
    let mut out = Vec::with_capacity(target);
    let mut index = 0usize;
    while out.len() < target {
        out.push(words[index % words.len()]);
        index += 1;
    }
    out.join(" ")
}

fn generate_rushes(
    ffmpeg: &Path,
    rushes_dir: &Path,
    duration_secs: i64,
    fps: u32,
) -> Result<(), String> {
    std::fs::create_dir_all(rushes_dir).map_err(|err| format!("mkdir failed: {err}"))?;
    let segment = (duration_secs as f64 / 4.0).max(0.25);
    let colors = ["0xB33A3A", "0x3AB3A3", "0x3A5AB3", "0xB3A03A"];
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    for color in colors {
        args.extend([
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("color=c={color}:s=320x180:r=30:d={segment:.3}"),
        ]);
    }
    args.extend([
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("sine=frequency=440:sample_rate=48000:duration={duration_secs}"),
        "-filter_complex".into(),
        "[0:v][1:v][2:v][3:v]concat=n=4:v=1:a=0[v]".into(),
        "-map".into(),
        "[v]".into(),
        "-map".into(),
        "4:a".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "ultrafast".into(),
        "-crf".into(),
        "30".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "96k".into(),
        "-shortest".into(),
        rushes_dir.join("take-01.mp4").display().to_string(),
    ]);
    run_ffmpeg(ffmpeg, &args)?;
    for (name, color, tone, seconds) in [
        (
            "take-02.mp4",
            "0x2266AA",
            330u32,
            6.0f64.min(duration_secs as f64),
        ),
        (
            "take-03.mp4",
            "0xAA6622",
            550u32,
            4.0f64.min(duration_secs as f64),
        ),
    ] {
        let args: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("color=c={color}:s=320x180:r=30:d={seconds}"),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("sine=frequency={tone}:sample_rate=48000:duration={seconds}"),
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "ultrafast".into(),
            "-crf".into(),
            "30".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "96k".into(),
            "-shortest".into(),
            rushes_dir.join(name).display().to_string(),
        ];
        run_ffmpeg(ffmpeg, &args)?;
    }
    let _ = fps;
    Ok(())
}

fn generate_music(ffmpeg: &Path, path: &Path, duration_secs: i64) -> Result<(), String> {
    let args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("sine=frequency=220:sample_rate=48000:duration={duration_secs}"),
        "-af".into(),
        "volume=0.5,aecho=0.8:0.7:120:0.3".into(),
        "-ac".into(),
        "2".into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        path.display().to_string(),
    ];
    run_ffmpeg(ffmpeg, &args)
}

fn tool_error(err: ToolError) -> String {
    format!("{}: {} ({})", err.code, err.message, err.details)
}

fn wait_for_jobs(
    session: &std::sync::Arc<ProjectSession>,
    actor: &ActorConfig,
    job_ids: &[String],
    timeout: Duration,
) -> Result<Vec<Value>, String> {
    let started = Instant::now();
    let mut finished: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    while finished.len() < job_ids.len() {
        for job_id in job_ids {
            if finished.contains_key(job_id) {
                continue;
            }
            let status = call_tool(session, actor, "job_status", json!({"job_id": job_id}))
                .map_err(tool_error)?;
            let job = status.data["job"].clone();
            let state = job["status"].as_str().unwrap_or_default();
            if matches!(state, "done" | "failed" | "cancelled") {
                if state != "done" {
                    return Err(format!(
                        "render job {job_id} ended as {state}: {}",
                        job["error"].as_str().unwrap_or("unknown error")
                    ));
                }
                finished.insert(job_id.clone(), job);
            }
        }
        if finished.len() >= job_ids.len() {
            break;
        }
        if started.elapsed() > timeout {
            return Err(format!(
                "render jobs did not finish within {} seconds ({} of {} done)",
                timeout.as_secs(),
                finished.len(),
                job_ids.len()
            ));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    Ok(job_ids
        .iter()
        .filter_map(|id| finished.get(id).cloned())
        .collect())
}

/// Run the full M4 gate demo and write real artifacts under `root`.
///
/// Output layout:
/// - `rushes/take-01.mp4`, `rushes/take-02.mp4`, `rushes/take-03.mp4`
/// - `brief.txt`, `music.wav`
/// - `Shortform.chamfer/` project bundle
/// - `output/shortform-vertical.mp4` plus `-16x9`, `-1x1`, `-4x5` variants
/// - `output/shortform-vertical.srt` and `.vtt`
/// - `output/manifest.json` with the tool results, jobs, loudness, and QC data
pub fn run_m4_gate_demo(options: &GateDemoOptions) -> Result<Value, String> {
    let root = options.root.clone();
    std::fs::create_dir_all(&root).map_err(|err| format!("cannot create demo root: {err}"))?;
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    let rushes_dir = root.join("rushes");
    let brief_path = root.join("brief.txt");
    let music_path = root.join("music.wav");
    let output_dir = root.join("output");
    let bundle_path = root.join("Shortform.chamfer");
    std::fs::create_dir_all(&output_dir).map_err(|err| format!("cannot create output: {err}"))?;
    if bundle_path.exists() {
        std::fs::remove_dir_all(&bundle_path)
            .map_err(|err| format!("cannot reset old bundle: {err}"))?;
    }

    // 1. Generate rushes, brief, and music.
    let backend = chamfer_media::FfmpegBackend::discover()
        .map_err(|err| format!("ffmpeg/ffprobe unavailable: {err}"))?;
    let ffmpeg = backend.sidecar().ffmpeg.clone();
    generate_rushes(&ffmpeg, &rushes_dir, options.duration_secs, options.fps)?;
    let brief = brief_text(options.duration_secs);
    std::fs::write(&brief_path, format!("{brief}\n"))
        .map_err(|err| format!("cannot write brief: {err}"))?;
    generate_music(&ffmpeg, &music_path, options.duration_secs)?;

    // 2. Create the vertical project bundle.
    let width = even_dimension(1080.0, options.scale);
    let height = even_dimension(1920.0, options.scale);
    let frame_rate =
        FrameRate::new(options.fps.max(1), 1).map_err(|err| format!("invalid fps: {err}"))?;
    Bundle::create(
        &bundle_path,
        Project::new_with_rate(
            "M4 Shortform Gate",
            frame_rate,
            Resolution { width, height },
        ),
    )
    .map_err(|err| format!("cannot create bundle: {err}"))?;
    let session = ProjectSession::open(&bundle_path).map_err(tool_error)?;
    let mut actor = ActorConfig::new("m4-gate", "gate-token", PermissionMode::Autopilot);
    actor.allowlist = vec![root.clone()];

    // 3. Import rushes from a folder and the music track.
    let imported = call_tool(
        &session,
        &actor,
        "media_import",
        json!({"folder": rushes_dir.display().to_string(), "recursive": true}),
    )
    .map_err(tool_error)?;
    let video_assets = imported.data["assets"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let main_asset = video_assets
        .iter()
        .find(|asset| {
            asset["name"]
                .as_str()
                .is_some_and(|name| name.contains("take-01"))
                || asset["path"]
                    .as_str()
                    .is_some_and(|path| path.contains("take-01"))
        })
        .or_else(|| video_assets.first())
        .ok_or_else(|| "media_import returned no video assets".to_owned())?;
    let main_asset_id = main_asset["id"]
        .as_str()
        .ok_or_else(|| "main asset has no id".to_owned())?
        .to_owned();
    let main_duration = main_asset["duration"].as_i64().unwrap_or(0);
    let imported_music = call_tool(
        &session,
        &actor,
        "media_import",
        json!({"paths": [music_path.display().to_string()]}),
    )
    .map_err(tool_error)?;
    let music_asset_id = imported_music.data["assets"][0]["id"]
        .as_str()
        .ok_or_else(|| "music import returned no asset id".to_owned())?
        .to_owned();

    // 4. Analyze the main rush: transcript from the brief, scene cuts with
    // thumbnails, beat grid, silence/VAD, and subject hints.
    let analysis = call_tool(
        &session,
        &actor,
        "analysis_start",
        json!({
            "asset_id": main_asset_id,
            "kinds": ["transcript", "scenes", "beats", "silence"],
            "text": brief,
            "sample_seconds": 1.0,
            "min_scene_gap_ms": 1000
        }),
    )
    .map_err(tool_error)?;
    let duration_ticks = main_duration.max(1);
    let subjects = call_tool(
        &session,
        &actor,
        "analysis_start",
        json!({
            "asset_id": main_asset_id,
            "kinds": ["subjects"],
            "payload": {"hints": [{
                "label": "host",
                "start_ticks": 0,
                "end_ticks": duration_ticks,
                "focus_x": 0.56,
                "focus_y": 0.5
            }]}
        }),
    )
    .map_err(tool_error)?;
    let music_analysis = call_tool(
        &session,
        &actor,
        "analysis_start",
        json!({"asset_id": music_asset_id, "kinds": ["beats", "silence"]}),
    )
    .map_err(tool_error)?;

    // 5. One shortform action: assembly, captions, reframe, sidechain music
    // ducking, loudness-normalized vertical render, and three variants.
    let vertical_output = output_dir.join("shortform-vertical.mp4");
    let shortform = call_tool(
        &session,
        &actor,
        "recipe_run",
        json!({
            "recipe": "shortform",
            "options": {
                "asset_id": main_asset_id,
                "music_asset_id": music_asset_id,
                "duration": duration_ticks,
                "output": vertical_output.display().to_string(),
                "variants": true,
                "scale": options.scale,
                "variant_presets": ["16:9", "1:1", "4:5"],
                "crf": 28,
                "style": "karaoke",
                "focus_x": 0.55,
                "duck_db": -12.0,
                "target_lufs": -14.0,
                "true_peak_db": -1.0
            }
        }),
    )
    .map_err(tool_error)?;
    let main_job_id = shortform.data["render_job"]["job_id"]
        .as_str()
        .ok_or_else(|| "shortform did not queue a render job".to_owned())?
        .to_owned();
    let variant_jobs = shortform.data["variants"]["jobs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if variant_jobs.len() != 3 {
        return Err(format!(
            "expected three variant jobs, got {}",
            variant_jobs.len()
        ));
    }
    let mut job_ids = vec![main_job_id.clone()];
    for job in &variant_jobs {
        if let Some(id) = job["job_id"].as_str() {
            job_ids.push(id.to_owned());
        }
    }

    // 6. Caption export and loudness QC while the jobs render.
    let srt_path = output_dir.join("shortform-vertical.srt");
    let vtt_path = output_dir.join("shortform-vertical.vtt");
    let captions_srt = call_tool(
        &session,
        &actor,
        "captions_export",
        json!({"format": "srt", "output": srt_path.display().to_string()}),
    )
    .map_err(tool_error)?;
    let captions_vtt = call_tool(
        &session,
        &actor,
        "captions_export",
        json!({"format": "vtt", "output": vtt_path.display().to_string()}),
    )
    .map_err(tool_error)?;
    let loudness = call_tool(
        &session,
        &actor,
        "loudness_get",
        json!({"target_lufs": -14.0, "true_peak_db": -1.0}),
    )
    .map_err(tool_error)?;

    // 7. Wait for the vertical cut and three variants.
    let timeout = Duration::from_secs(if options.duration_secs > 20 { 600 } else { 120 });
    let finished_jobs = wait_for_jobs(&session, &actor, &job_ids, timeout)?;
    let mut outputs = Vec::new();
    for job in &finished_jobs {
        let path = PathBuf::from(job["output"].as_str().unwrap_or_default());
        if !path.is_file() {
            return Err(format!(
                "render job finished without file {}",
                path.display()
            ));
        }
        let bytes = std::fs::metadata(&path)
            .map_err(|err| format!("cannot stat {}: {err}", path.display()))?
            .len();
        let result = job["result"].clone();
        outputs.push(json!({
            "job_id": job["id"],
            "path": path.display().to_string(),
            "bytes": bytes,
            "width": result["width"],
            "height": result["height"],
            "frames": result["frames"],
            "duration_ticks": result["duration_ticks"],
            "integrated_lufs": result["integrated_lufs"],
            "true_peak_db": result["true_peak_db"],
            "loudness_before_lufs": result["loudness_before_lufs"],
            "loudness_gain_db": result["loudness_gain_db"]
        }));
    }

    let report = json!({
        "gate": "M4 short-form workflows",
        "root": root.display().to_string(),
        "project": {
            "bundle": bundle_path.display().to_string(),
            "width": width,
            "height": height,
            "fps": options.fps,
            "scale": options.scale,
            "duration_seconds": options.duration_secs,
            "revision": session.revision()
        },
        "inputs": {
            "rushes": rushes_dir.display().to_string(),
            "brief": brief_path.display().to_string(),
            "music": music_path.display().to_string()
        },
        "analysis": {
            "main": analysis.data,
            "subjects": subjects.data,
            "music": music_analysis.data
        },
        "captions": {
            "srt": srt_path.display().to_string(),
            "vtt": vtt_path.display().to_string(),
            "cue_count": captions_srt.data["cue_count"],
            "srt_warnings": captions_srt.data["warnings"],
            "vtt_warnings": captions_vtt.data["warnings"]
        },
        "loudness": loudness.data,
        "shortform": {
            "summary": shortform.data["summary"],
            "warnings": shortform.data["warnings"],
            "vertical_job_id": main_job_id,
            "variant_job_ids": job_ids.iter().skip(1).cloned().collect::<Vec<_>>()
        },
        "outputs": outputs
    });
    let manifest_path = output_dir.join("manifest.json");
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&report).unwrap_or_default(),
    )
    .map_err(|err| format!("cannot write manifest: {err}"))?;
    let mut report = report;
    report["manifest"] = json!(manifest_path.display().to_string());
    Ok(report)
}
