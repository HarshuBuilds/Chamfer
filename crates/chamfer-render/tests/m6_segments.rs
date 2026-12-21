//! M6-16 integration tests: content-keyed export segment cache.
//!
//! Covers cold/warm reuse, byte-for-byte equality with a cold export,
//! invalidation when one segment changes, CRF/media changes, hidden cache
//! fallback without a base directory, cancellation leaving the cache valid,
//! and zero stats for non-chunked exports.

use chamfer_audio::{write_wav_f32, AudioBuffer};
use chamfer_media::{EncoderChoice, FfmpegBackend, MediaBackend};
use chamfer_model::{
    Asset, AssetId, AssetKind, Clip, ClipId, Effect, EffectId, Project, Resolution,
};
use chamfer_render::{export_mp4, ExportResult, ExportSettings, FrameRenderer, RenderError};
use chamfer_time::{FrameRate, SampleRate, Tick};
use serde_json::json;
use std::f32::consts::PI;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn frames(n: i64) -> Tick {
    FrameRate::FPS_30.frame_to_ticks(n).expect("frames")
}

fn write_sine(path: &Path, seconds: f32, amplitude: f32, frequency: f32) {
    let count = (seconds * 48_000.0).round() as usize;
    let mut samples = Vec::with_capacity(count * 2);
    for frame in 0..count {
        let t = frame as f32 / 48_000.0;
        let value = (2.0 * PI * frequency * t).sin() * amplitude;
        samples.push(value);
        samples.push(value);
    }
    write_wav_f32(
        path,
        &AudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            samples,
        },
    )
    .expect("write wav");
}

fn make_video(ffmpeg: &Path, path: &Path) {
    let status = Command::new(ffmpeg)
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=30:duration=2",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(path)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success(), "ffmpeg test media generation failed");
}

fn setup_media(ffmpeg: &Path, dir: &Path) {
    std::fs::create_dir_all(dir).expect("project dir");
    make_video(ffmpeg, &dir.join("base.mp4"));
    write_sine(&dir.join("tone.wav"), 2.0, 0.4, 440.0);
}

fn build_project(backend: &FfmpegBackend, dir: &Path) -> Project {
    let video_probe = backend.probe(&dir.join("base.mp4")).expect("probe video");
    let tone_probe = backend.probe(&dir.join("tone.wav")).expect("probe tone");

    let mut project = Project::new_with_rate(
        "segment-cache",
        FrameRate::FPS_30,
        Resolution {
            width: 160,
            height: 120,
        },
    );
    let mut video = Asset::new(AssetId::new("v1"), "Base", "base.mp4");
    video.kind = AssetKind::Video;
    video.duration = video_probe.duration;
    video.frame_rate = video_probe.video.as_ref().and_then(|v| v.frame_rate);
    video.width = video_probe.video.as_ref().map(|v| v.width);
    video.height = video_probe.video.as_ref().map(|v| v.height);
    project.assets.push(video);

    let mut tone = Asset::new(AssetId::new("tone"), "Tone", "tone.wav");
    tone.kind = AssetKind::Audio;
    tone.duration = tone_probe.duration;
    tone.sample_rate = tone_probe.audio.as_ref().map(|a| SampleRate(a.sample_rate));
    tone.channels = tone_probe.audio.as_ref().map(|a| a.channels);
    project.assets.push(tone);

    // Three 10-frame clips at 30 fps: chunks of 10 frames map to one clip each.
    let clip_len = frames(10);
    for (index, clip_id) in ["c1", "c2", "c3"].iter().enumerate() {
        let at = frames(10 * index as i64);
        let mut clip = Clip::new(ClipId::new(*clip_id), *clip_id, at, clip_len);
        clip.asset_id = Some(AssetId::new("v1"));
        clip.source_start = at;
        project
            .find_track_mut("V1")
            .expect("V1 track")
            .clips
            .push(clip);
    }
    let mut music = Clip::new(ClipId::new("music"), "music", Tick::ZERO, frames(30));
    music.asset_id = Some(AssetId::new("tone"));
    project
        .find_track_mut("A1")
        .expect("A1 track")
        .clips
        .push(music);
    project.validate().expect("valid project");
    project
}

fn renderer(backend: &FfmpegBackend, base_dir: Option<PathBuf>) -> FrameRenderer {
    let backend_arc: Arc<dyn MediaBackend> = Arc::new(backend.clone());
    FrameRenderer::new_cpu(backend_arc, base_dir)
}

fn settings(output: &Path) -> ExportSettings {
    ExportSettings {
        crf: Some(28),
        chunk_frames: Some(10),
        encoder: EncoderChoice::Software,
        qc: true,
        ..ExportSettings::new(output)
    }
}

fn run_export(
    renderer: &mut FrameRenderer,
    project: &Project,
    output: &Path,
    chunk_frames: Option<u64>,
) -> ExportResult {
    let sequence = project.sequence().expect("sequence").clone();
    let mut settings = settings(output);
    settings.chunk_frames = chunk_frames;
    export_mp4(
        renderer,
        project,
        &sequence,
        &settings,
        &AtomicBool::new(false),
        |_progress| {},
    )
    .expect("export succeeds")
}

fn cache_entry_count(cache_dir: &Path) -> usize {
    std::fs::read_dir(cache_dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "mp4"))
                .count()
        })
        .unwrap_or(0)
}

fn top_level_leftovers(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains("chunk-") || name.contains("audio.tmp"))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn chunked_export_reuses_cache_and_matches_cold_bytes() {
    let backend = match FfmpegBackend::discover() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("skipping segment cache test: {err}");
            return;
        }
    };
    let root = tempfile::tempdir().expect("tempdir");
    let project_dir = root.path().join("project");
    setup_media(&backend.sidecar().ffmpeg, &project_dir);
    let project = build_project(&backend, &project_dir);
    let cache_dir = project_dir.join("cache").join("segments");
    let out_dir = root.path().join("out");
    std::fs::create_dir_all(&out_dir).expect("out dir");
    let mut render = renderer(&backend, Some(project_dir.clone()));

    // 1. Cold export: all three chunks encoded and stored in the cache.
    let cold_path = out_dir.join("cold.mp4");
    let cold = run_export(&mut render, &project, &cold_path, Some(10));
    assert_eq!(cold.segments_total, 3);
    assert_eq!(cold.segments_reused, 0);
    assert_eq!(cold.segments_encoded, 3);
    assert_eq!(cache_entry_count(&cache_dir), 3);
    assert!(top_level_leftovers(&out_dir).is_empty());

    // 2. Repeat export: every chunk reused, output bytes and QC identical.
    let warm_path = out_dir.join("warm.mp4");
    let warm = run_export(&mut render, &project, &warm_path, Some(10));
    assert_eq!(warm.segments_total, 3);
    assert_eq!(warm.segments_reused, 3);
    assert_eq!(warm.segments_encoded, 0);
    assert_eq!(cache_entry_count(&cache_dir), 3);
    assert_eq!(
        std::fs::read(&warm_path).expect("warm bytes"),
        std::fs::read(&cold_path).expect("cold bytes"),
        "warm export must be byte-identical to the cold export"
    );
    assert_eq!(warm.qc, cold.qc, "warm QC report must match cold QC");
    assert_eq!(warm.bytes, cold.bytes);

    // 3. One-segment change: only the middle chunk re-encodes.
    let mut modified = project.clone();
    let middle = modified
        .find_clip_mut(&ClipId::new("c2"))
        .expect("middle clip");
    let mut effect = Effect::new(EffectId::new("fx-grade"), "brightness_contrast_saturation");
    effect.params.insert("brightness".to_owned(), json!(0.25));
    effect.params.insert("contrast".to_owned(), json!(0.15));
    middle.effects.push(effect);
    modified.validate().expect("valid modified project");
    let modified_warm_path = out_dir.join("modified-warm.mp4");
    let modified_warm = run_export(&mut render, &modified, &modified_warm_path, Some(10));
    assert_eq!(modified_warm.segments_total, 3);
    assert_eq!(modified_warm.segments_reused, 2);
    assert_eq!(modified_warm.segments_encoded, 1);
    assert_eq!(cache_entry_count(&cache_dir), 4);
    assert_ne!(
        std::fs::read(&modified_warm_path).expect("modified warm bytes"),
        std::fs::read(&cold_path).expect("cold bytes"),
        "changing one segment must change the output"
    );
    // Repeating the modified export hits all three entries.
    let modified_repeat_path = out_dir.join("modified-repeat.mp4");
    let modified_repeat = run_export(&mut render, &modified, &modified_repeat_path, Some(10));
    assert_eq!(modified_repeat.segments_reused, 3);
    assert_eq!(modified_repeat.segments_encoded, 0);
    assert_eq!(
        std::fs::read(&modified_repeat_path).expect("repeat bytes"),
        std::fs::read(&modified_warm_path).expect("modified warm bytes")
    );

    // 4. Fresh cold export of the modified project (empty cache) matches the
    // warm output byte-for-byte.
    let fresh = tempfile::tempdir().expect("fresh tempdir");
    let fresh_project_dir = fresh.path().join("project");
    setup_media(&backend.sidecar().ffmpeg, &fresh_project_dir);
    let mut fresh_render = renderer(&backend, Some(fresh_project_dir.clone()));
    let fresh_path = fresh.path().join("fresh-cold.mp4");
    let fresh_cold = run_export(&mut fresh_render, &modified, &fresh_path, Some(10));
    assert_eq!(fresh_cold.segments_total, 3);
    assert_eq!(fresh_cold.segments_reused, 0);
    assert_eq!(fresh_cold.segments_encoded, 3);
    assert_eq!(
        std::fs::read(&modified_warm_path).expect("modified warm bytes"),
        std::fs::read(&fresh_path).expect("fresh cold bytes"),
        "warm modified export must equal a cold export byte-for-byte"
    );

    // 5. CRF change invalidates every chunk.
    let crf_path = out_dir.join("crf.mp4");
    let sequence = project.sequence().expect("sequence").clone();
    let mut crf_settings = settings(&crf_path);
    crf_settings.crf = Some(32);
    let crf_result = export_mp4(
        &mut render,
        &project,
        &sequence,
        &crf_settings,
        &AtomicBool::new(false),
        |_progress| {},
    )
    .expect("crf export");
    assert_eq!(crf_result.segments_total, 3);
    assert_eq!(crf_result.segments_reused, 0);
    assert_eq!(crf_result.segments_encoded, 3);
    assert_eq!(cache_entry_count(&cache_dir), 7);

    // 6. Media file fingerprint change (size/mtime) invalidates every chunk.
    let media_path = project_dir.join("base.mp4");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&media_path)
        .expect("open media");
    file.write_all(b"chamfer-cache-bust").expect("append bytes");
    drop(file);
    let media_path_out = out_dir.join("media-changed.mp4");
    let media_result = run_export(&mut render, &project, &media_path_out, Some(10));
    assert_eq!(media_result.segments_total, 3);
    assert_eq!(media_result.segments_reused, 0);
    assert_eq!(media_result.segments_encoded, 3);

    // 7. Non-chunked exports report zero segment stats and leave the cache
    // untouched.
    let before = cache_entry_count(&cache_dir);
    let direct_path = out_dir.join("direct.mp4");
    let direct = run_export(&mut render, &project, &direct_path, None);
    assert_eq!(direct.segments_total, 0);
    assert_eq!(direct.segments_reused, 0);
    assert_eq!(direct.segments_encoded, 0);
    assert_eq!(cache_entry_count(&cache_dir), before);
}

#[test]
fn chunked_export_uses_hidden_cache_without_base_dir_and_survives_cancel() {
    let backend = match FfmpegBackend::discover() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("skipping segment cache cancel test: {err}");
            return;
        }
    };
    let root = tempfile::tempdir().expect("tempdir");
    setup_media(&backend.sidecar().ffmpeg, root.path());
    let project = build_project(&backend, root.path());
    let sequence = project.sequence().expect("sequence").clone();
    let out_dir = root.path().join("out");
    std::fs::create_dir_all(&out_dir).expect("out dir");
    let hidden_cache = out_dir.join(".chamfer-cache").join("segments");
    // Without a base dir, asset paths resolve relative to the process CWD, so
    // use absolute asset paths in this project.
    let mut project = project;
    for asset in &mut project.assets {
        asset.path = root.path().join(&asset.path).display().to_string();
    }
    let mut render = renderer(&backend, None);

    // Cancel after the first chunk has been encoded and stored.
    let cancel_out = out_dir.join("cancelled.mp4");
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel_flag);
    let cancel_settings = settings(&cancel_out);
    let result = export_mp4(
        &mut render,
        &project,
        &sequence,
        &cancel_settings,
        &cancel_flag,
        |progress| {
            if progress.stage == chamfer_render::ExportStage::Video && progress.frames_done >= 12 {
                flag.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(
        matches!(result, Err(RenderError::Cancelled)),
        "expected cancel, got {result:?}"
    );
    assert!(!cancel_out.exists(), "cancelled export kept output");
    assert!(
        top_level_leftovers(&out_dir).is_empty(),
        "leftover temps: {:?}",
        top_level_leftovers(&out_dir)
    );
    assert_eq!(
        cache_entry_count(&hidden_cache),
        1,
        "the finished chunk stays in the hidden cache"
    );
    let staging: Vec<String> = std::fs::read_dir(&hidden_cache)
        .expect("cache dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp"))
        .collect();
    assert!(staging.is_empty(), "staging leftovers: {staging:?}");

    // A follow-up export reuses the one finished chunk and encodes the rest.
    let resumed = run_export(
        &mut render,
        &project,
        &out_dir.join("resumed.mp4"),
        Some(10),
    );
    assert_eq!(resumed.segments_total, 3);
    assert_eq!(resumed.segments_reused, 1);
    assert_eq!(resumed.segments_encoded, 2);
    assert_eq!(cache_entry_count(&hidden_cache), 3);
}
