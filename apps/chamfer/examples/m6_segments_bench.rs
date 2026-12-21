//! M6-16 segment cache benchmark: cold chunked export, repeat export reusing
//! every chunk, a one-segment edit reusing the unchanged chunks, and byte
//! equality of the warm export against a fresh cold export.
//!
//! Run with: `cargo run --release -p chamfer --example m6_segments_bench`
//! Prints markdown rows and exits non-zero if reuse counts or byte equality
//! fail.

use chamfer_media::{resolve_video_encoder, EncoderChoice, FfmpegBackend, MediaBackend};
use chamfer_model::{
    Asset, AssetId, AssetKind, Clip, ClipId, Effect, EffectId, Project, Resolution,
};
use chamfer_ops::{Op, OpBatch, OverlapPolicy};
use chamfer_render::{export_mp4, ExportResult, ExportSettings, FrameRenderer};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick};
use serde_json::json;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).expect("valid seconds")
}

fn ms_secs(ms: f64) -> Tick {
    Tick((ms / 1000.0 * chamfer_time::TICKS_PER_SECOND as f64).round() as i64)
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn generate_source(path: &Path, width: u32, height: u32, seconds: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={width}x{height}:rate=30:duration={seconds}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "28",
            "-g",
            "30",
            "-pix_fmt",
            "yuv420p",
            path_str(path),
        ])
        .status()
        .expect("ffmpeg");
    assert!(status.success(), "ffmpeg failed generating {path:?}");
}

fn add_clip_op(id: &str, asset_id: &str, start: Tick, duration: Tick, source: Tick) -> Op {
    let mut clip = Clip::new(ClipId::new(id), id, start, duration);
    clip.asset_id = Some(AssetId::new(asset_id));
    clip.source_start = source;
    Op::AddClip {
        track_id: chamfer_model::TrackId::new("V1"),
        clip,
        overlap: OverlapPolicy::Reject,
    }
}

fn build_project(bundle_dir: &Path, media: &Path) -> Project {
    let backend = FfmpegBackend::discover().expect("ffmpeg");
    let probe = backend.probe(media).expect("probe bench media");
    let mut initial = Project::new("M6 Segment Bench");
    if let Some(sequence) = initial.sequences.first_mut() {
        sequence.resolution = Resolution {
            width: 1920,
            height: 1080,
        };
        sequence.frame_rate = FrameRate::FPS_30;
    }
    let bundle = Bundle::create(bundle_dir, initial).expect("bundle");
    let mut asset = Asset::new(AssetId::new("a1"), "bench-1080.mp4", path_str(media));
    asset.kind = AssetKind::Video;
    asset.duration = probe.duration;
    asset.width = probe.video.as_ref().map(|video| video.width);
    asset.height = probe.video.as_ref().map(|video| video.height);
    asset.frame_rate = probe.video.as_ref().and_then(|video| video.frame_rate);
    let batch = OpBatch::new(
        bundle.revision(),
        vec![
            Op::AddAsset { asset },
            add_clip_op("c1", "a1", Tick::ZERO, secs(2), Tick::ZERO),
            add_clip_op("c2", "a1", secs(2), secs(2), ms_secs(500.0)),
            add_clip_op("c3", "a1", secs(4), secs(2), ms_secs(1000.0)),
        ],
    );
    let mut bundle = bundle;
    bundle.apply(batch).expect("setup bench project");
    bundle.project().clone()
}

fn export(
    backend: &FfmpegBackend,
    base_dir: &Path,
    project: &Project,
    output: &Path,
) -> (ExportResult, f64) {
    let sequence = project.sequence().expect("sequence").clone();
    let backend_arc: Arc<dyn MediaBackend> = Arc::new(backend.clone());
    let mut renderer = FrameRenderer::new_cpu(backend_arc, Some(base_dir.to_path_buf()));
    let settings = ExportSettings {
        crf: Some(28),
        chunk_frames: Some(60),
        encoder: EncoderChoice::Software,
        // QC, audio mix, concat, and manifest writing are outside the segment
        // cache and are not cached (ADR-022); disable QC to isolate cache cost.
        qc: false,
        ..ExportSettings::new(output)
    };
    let started = Instant::now();
    let result = export_mp4(
        &mut renderer,
        project,
        &sequence,
        &settings,
        &AtomicBool::new(false),
        |_progress| {},
    )
    .expect("export succeeds");
    (result, started.elapsed().as_secs_f64() * 1000.0)
}

fn same_bytes(left: &Path, right: &Path) -> bool {
    std::fs::read(left).ok() == std::fs::read(right).ok()
}

fn main() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let media = root.join("bench-1080.mp4");
    generate_source(&media, 1920, 1080, "3");

    let project_bundle = root.join("Project.chamfer");
    let project = build_project(&project_bundle, &media);
    let backend = FfmpegBackend::discover().expect("ffmpeg");
    let ffmpeg = backend.sidecar().ffmpeg.clone();
    let encoder = resolve_video_encoder(&ffmpeg, EncoderChoice::Software)
        .unwrap_or_else(|_| "libx264".to_owned());
    let out_dir = root.join("out");
    std::fs::create_dir_all(&out_dir).expect("out dir");

    let mut all_passed = true;
    println!(
        "encoder: {encoder} (software), renderer: cpu, 3 chunks x 60 frames, 1920x1080@30, crf 28"
    );
    println!();
    println!("| Benchmark | Result | Target | Status |");
    println!("|---|---|---|---|");

    let cold_path = out_dir.join("cold.mp4");
    let (cold, cold_ms) = export(&backend, &project_bundle, &project, &cold_path);
    let cold_ok =
        cold.segments_total == 3 && cold.segments_encoded == 3 && cold.segments_reused == 0;
    all_passed &= cold_ok;
    println!(
        "| cold export (3 chunks) | {cold_ms:.0} ms ({} encoded, {} reused) | 3 encoded, 3 total | {} |",
        cold.segments_encoded,
        cold.segments_reused,
        if cold_ok { "PASS" } else { "FAIL" }
    );

    let repeat_path = out_dir.join("repeat.mp4");
    let (repeat, repeat_ms) = export(&backend, &project_bundle, &project, &repeat_path);
    let repeat_bytes_ok = same_bytes(&repeat_path, &cold_path);
    let repeat_ok = repeat.segments_total == 3
        && repeat.segments_reused == 3
        && repeat.segments_encoded == 0
        && repeat_bytes_ok;
    all_passed &= repeat_ok;
    println!(
        "| repeat export | {repeat_ms:.0} ms ({} encoded, {} reused, byte-identical: {}) | 3 reused, 0 encoded, byte-identical | {} |",
        repeat.segments_encoded,
        repeat.segments_reused,
        if repeat_bytes_ok { "yes" } else { "NO" },
        if repeat_ok { "PASS" } else { "FAIL" }
    );

    // One-segment change: grade only the middle clip.
    let mut modified = project.clone();
    {
        let middle = modified
            .find_clip_mut(&ClipId::new("c2"))
            .expect("middle clip");
        let mut effect = Effect::new(EffectId::new("fx-grade"), "brightness_contrast_saturation");
        effect.params.insert("brightness".to_owned(), json!(0.25));
        effect.params.insert("contrast".to_owned(), json!(0.15));
        middle.effects.push(effect);
    }
    modified.validate().expect("valid modified project");
    let modified_path = out_dir.join("modified-warm.mp4");
    let (modified_warm, modified_ms) = export(&backend, &project_bundle, &modified, &modified_path);
    let modified_stats_ok = modified_warm.segments_total == 3
        && modified_warm.segments_reused == 2
        && modified_warm.segments_encoded == 1;
    let modified_changed = !same_bytes(&modified_path, &cold_path);
    let modified_ok = modified_stats_ok && modified_changed;
    all_passed &= modified_ok;
    println!(
        "| one-segment change export | {modified_ms:.0} ms ({} encoded, {} reused) | 2 reused, 1 encoded | {} |",
        modified_warm.segments_encoded,
        modified_warm.segments_reused,
        if modified_ok { "PASS" } else { "FAIL" }
    );

    // Fresh cold export of the modified project in an empty cache directory.
    let fresh_dir = root.join("fresh");
    std::fs::create_dir_all(&fresh_dir).expect("fresh dir");
    let fresh_path = out_dir.join("modified-fresh-cold.mp4");
    let (fresh_cold, fresh_ms) = export(&backend, &fresh_dir, &modified, &fresh_path);
    let fresh_bytes_ok = same_bytes(&fresh_path, &modified_path);
    let fresh_ok = fresh_cold.segments_total == 3
        && fresh_cold.segments_encoded == 3
        && fresh_cold.segments_reused == 0
        && fresh_bytes_ok;
    all_passed &= fresh_ok;
    println!(
        "| fresh cold export (modified) | {fresh_ms:.0} ms ({} encoded, {} reused, equal: {}) | byte-identical to warm modified | {} |",
        fresh_cold.segments_encoded,
        fresh_cold.segments_reused,
        if fresh_bytes_ok { "yes" } else { "NO" },
        if fresh_ok { "PASS" } else { "FAIL" }
    );

    if !all_passed {
        std::process::exit(1);
    }
}
