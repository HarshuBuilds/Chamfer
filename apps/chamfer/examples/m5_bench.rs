//! M5-03 performance benchmark: open 100 clips, cached scrub, 1080p30
//! two-track playback, hardware-encoder export, and peak memory.
//!
//! Run with: `cargo run --release -p chamfer --example m5_bench`
//! Prints a markdown table row per benchmark and exits non-zero if a target is
//! missed.

use chamfer_media::{resolve_video_encoder, EncoderChoice, FfmpegBackend, MediaBackend};
use chamfer_model::{
    Asset, AssetId, AssetKind, Clip, ClipId, Project, Resolution, Track, TrackId, TrackKind,
};
use chamfer_ops::{Op, OpBatch, OverlapPolicy};
use chamfer_render::{export_mp4, ExportSettings, FrameRenderer};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick, TICKS_PER_SECOND};
use chamfer_ui::desktop::HeadlessUi;
use chamfer_ui::state::ChamferApp;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).expect("valid seconds")
}

fn ms_secs(ms: f64) -> Tick {
    Tick((ms / 1000.0 * TICKS_PER_SECOND as f64).round() as i64)
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn generate_source(path: &Path, width: u32, height: u32, seconds: f64, color: &str) {
    let duration = format!("{seconds}");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c={color}:size={width}x{height}:rate=30:duration={duration}"),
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

fn open_app(bundle: &Path, width: u32, height: u32) -> ChamferApp {
    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = bundle
        .parent()
        .map(|parent| parent.join("config"))
        .unwrap_or_else(|| PathBuf::from("config"));
    app.lifecycle.recent.clear();
    app.open_project(bundle, "Bench", width, height, FrameRate::FPS_30, None)
        .expect("open project");
    app
}

fn add_clip_op(track: &str, id: &str, asset_id: Option<&str>, start: Tick, duration: Tick) -> Op {
    let mut clip = Clip::new(ClipId::new(id), id, start, duration);
    clip.asset_id = asset_id.map(AssetId::new);
    Op::AddClip {
        track_id: TrackId::new(track),
        clip,
        overlap: OverlapPolicy::Reject,
    }
}

fn peak_memory_mb() -> f64 {
    #[cfg(target_os = "windows")]
    {
        let pid = std::process::id();
        let script = format!("$p = Get-Process -Id {pid}; Write-Output $p.PeakWorkingSet64");
        let output = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output();
        if let Ok(output) = output {
            if let Ok(text) = String::from_utf8(output.stdout) {
                if let Ok(bytes) = text.trim().parse::<f64>() {
                    return bytes / (1024.0 * 1024.0);
                }
            }
        }
        0.0
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmHWM:") {
                    let kb = rest
                        .split_whitespace()
                        .next()
                        .and_then(|value| value.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    return kb / 1024.0;
                }
            }
        }
        0.0
    }
}

fn print_row(name: &str, measurement: String, target: &str, passed: bool) {
    println!(
        "| {name} | {measurement} | {target} | {} |",
        if passed { "PASS" } else { "FAIL" }
    );
}

fn main() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path();
    let mut all_passed = true;

    // --- open 100 clips + first UI frame (< 2 s) ---
    let hundred_bundle = dir.join("Hundred.chamfer");
    {
        let mut setup = open_app(&hundred_bundle, 1920, 1080);
        let mut ops = Vec::new();
        for index in 0..50 {
            ops.push(add_clip_op(
                "V1",
                &format!("v-{index}"),
                None,
                secs(index * 2),
                secs(2),
            ));
            ops.push(add_clip_op(
                "A1",
                &format!("a-{index}"),
                None,
                secs(index * 2),
                secs(2),
            ));
        }
        assert!(setup.submit("add 100 clips", ops));
        setup.save();
    }
    let started = Instant::now();
    let mut app = open_app(&hundred_bundle, 1920, 1080);
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.frame(&mut app, Vec::new());
    let open_ms = started.elapsed().as_secs_f64() * 1000.0;
    let open_ok = open_ms < 2000.0;
    all_passed &= open_ok;
    print_row(
        "open 100 clips + first frame",
        format!("{open_ms:.1} ms"),
        "< 2000 ms",
        open_ok,
    );

    // --- cached scrub (< 100 ms) and 1080p30 two-track playback ---
    let media_1080 = dir.join("bench-1080.mp4");
    generate_source(&media_1080, 1920, 1080, 2.5, "navy");
    let preview_bundle = dir.join("Preview.chamfer");
    let mut preview = open_app(&preview_bundle, 1920, 1080);
    let backend = preview.backend.clone().expect("backend");
    backend
        .import_media(&[media_1080.display().to_string()], "bench import")
        .expect("import media");
    preview.refresh_from_bundle();
    let asset_id = preview
        .doc
        .project
        .assets
        .first()
        .expect("asset")
        .id
        .to_string();
    let mut clip_ops = vec![add_clip_op(
        "V1",
        "v1",
        Some(&asset_id),
        Tick::ZERO,
        ms_secs(2500.0),
    )];
    // Second track: a trimmed clip offset by half a second with reduced opacity.
    let mut clip_v2 = Clip::new(ClipId::new("v2"), "v2", Tick::ZERO, ms_secs(2000.0));
    clip_v2.asset_id = Some(AssetId::new(&asset_id));
    clip_v2.source_start = ms_secs(400.0);
    if !preview
        .doc
        .project
        .sequence()
        .is_some_and(|seq| seq.tracks.iter().any(|track| track.id.as_str() == "V2"))
    {
        clip_ops.insert(
            0,
            Op::AddTrack {
                track: Track::new(TrackId::new("V2"), "V2", TrackKind::Video),
            },
        );
    }
    clip_ops.push(Op::AddClip {
        track_id: TrackId::new("V2"),
        clip: clip_v2,
        overlap: OverlapPolicy::Reject,
    });
    assert!(preview.submit("bench clips", clip_ops));
    preview.preview.use_proxy = true;
    preview.seek(Tick::ZERO);
    let mut preview_ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    preview_ui.idle(&mut preview, 2);
    // Warm both 0 ms and 500 ms frames in the renderer cache.
    preview.seek(Tick::ZERO);
    preview_ui.frame(&mut preview, Vec::new());
    preview.seek(ms_secs(500.0));
    preview_ui.frame(&mut preview, Vec::new());
    preview.seek(Tick::ZERO);
    preview_ui.frame(&mut preview, Vec::new());
    let started = Instant::now();
    preview.seek(ms_secs(500.0));
    preview_ui.frame(&mut preview, Vec::new());
    let scrub_ms = started.elapsed().as_secs_f64() * 1000.0;
    let scrub_ok = scrub_ms < 100.0;
    all_passed &= scrub_ok;
    print_row(
        "cached scrub 1080p two-track",
        format!("{scrub_ms:.1} ms"),
        "< 100 ms",
        scrub_ok,
    );

    // Playback: advance 30 frames (1 s of 1080p30) and measure per-frame cost.
    preview.seek(Tick::ZERO);
    preview_ui.frame(&mut preview, Vec::new());
    let frames_before = preview.preview.render_count;
    let started = Instant::now();
    for index in 1..=30 {
        preview.seek(ms_secs(f64::from(index) * 1000.0 / 30.0));
        preview_ui.frame(&mut preview, Vec::new());
    }
    let playback_elapsed = started.elapsed().as_secs_f64();
    let playback_frames = preview.preview.render_count - frames_before;
    let playback_avg_ms = playback_elapsed * 1000.0 / 30.0;
    let achieved_fps = 30.0 / playback_elapsed.max(0.001);
    let playback_ok = playback_avg_ms <= 33.34 && playback_frames >= 30;
    all_passed &= playback_ok;
    print_row(
        "1080p30 two-track playback (30 frames)",
        format!(
            "{playback_avg_ms:.1} ms/frame, {achieved_fps:.1} fps ({} frames rendered)",
            playback_frames
        ),
        "<= 33.3 ms/frame (30 fps)",
        playback_ok,
    );

    // --- hardware-encoder export >= 1x realtime (1080p30, 2 video tracks, 5 s) ---
    let export_dir = dir.join("export");
    std::fs::create_dir_all(&export_dir).expect("export dir");
    let export_bundle_path = export_dir.join("Export.chamfer");
    let mut bundle =
        Bundle::create(&export_bundle_path, Project::new("Export Bench")).expect("create bundle");
    let mut project = bundle.project().clone();
    if let Some(sequence) = project.sequences.first_mut() {
        sequence.resolution = Resolution {
            width: 1920,
            height: 1080,
        };
        sequence.frame_rate = FrameRate::FPS_30;
    }
    let mut asset = Asset::new(AssetId::new("a1"), "a1", path_str(&media_1080));
    asset.kind = AssetKind::Video;
    asset.duration = ms_secs(2500.0);
    asset.width = Some(1920);
    asset.height = Some(1080);
    asset.frame_rate = Some(FrameRate::FPS_30);
    let mut clip1 = Clip::new(ClipId::new("v1"), "v1", Tick::ZERO, secs(5));
    clip1.asset_id = Some(AssetId::new("a1"));
    let mut clip2 = Clip::new(ClipId::new("v2"), "v2", Tick::ZERO, secs(5));
    clip2.asset_id = Some(AssetId::new("a1"));
    clip2.source_start = ms_secs(400.0);
    let mut ops = vec![
        Op::AddAsset { asset },
        Op::AddClip {
            track_id: TrackId::new("V1"),
            clip: clip1,
            overlap: OverlapPolicy::Reject,
        },
    ];
    // Add V2 track if missing.
    if !project
        .sequence()
        .is_some_and(|seq| seq.tracks.iter().any(|track| track.id.as_str() == "V2"))
    {
        ops.insert(
            1,
            Op::AddTrack {
                track: Track::new(TrackId::new("V2"), "V2", TrackKind::Video),
            },
        );
    }
    ops.push(Op::AddClip {
        track_id: TrackId::new("V2"),
        clip: clip2,
        overlap: OverlapPolicy::Reject,
    });
    bundle
        .apply(OpBatch::new(bundle.revision(), ops))
        .expect("setup export project");
    let project = bundle.project().clone();
    let sequence = project.sequence().expect("sequence").clone();
    let ffmpeg = FfmpegBackend::discover()
        .expect("ffmpeg")
        .sidecar()
        .ffmpeg
        .clone();
    let encoder_name = resolve_video_encoder(&ffmpeg, EncoderChoice::Hardware)
        .unwrap_or_else(|_| "libx264".into());
    let hardware_ok = encoder_name != "libx264";
    let mut renderer = FrameRenderer::new(
        Arc::new(FfmpegBackend::discover().expect("ffmpeg")) as Arc<dyn MediaBackend>,
        Some(export_bundle_path.clone()),
    );
    let output = export_dir.join("bench-export.mp4");
    let settings = ExportSettings {
        encoder: if hardware_ok {
            EncoderChoice::Hardware
        } else {
            EncoderChoice::Software
        },
        qc: false,
        ..ExportSettings::new(&output)
    };
    let started = Instant::now();
    let result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &settings,
        &AtomicBool::new(false),
        |_progress| {},
    );
    let export_elapsed = started.elapsed();
    let export_ok = match result {
        Ok(result) => {
            let realtime = 5.0 / export_elapsed.as_secs_f64().max(0.001);
            let ok = realtime >= 1.0 && hardware_ok;
            all_passed &= ok;
            print_row(
                "export 1080p30 2-track 5 s",
                format!(
                    "{:.2} s wall, {:.2}x realtime, {:.1} MB, encoder {}",
                    export_elapsed.as_secs_f64(),
                    realtime,
                    result.bytes as f64 / (1024.0 * 1024.0),
                    encoder_name
                ),
                ">= 1.0x realtime hardware",
                ok,
            );
            ok
        }
        Err(err) => {
            all_passed = false;
            print_row(
                "export 1080p30 2-track 5 s",
                format!("ERROR: {err}"),
                ">= 1.0x realtime hardware",
                false,
            );
            false
        }
    };
    let _ = export_ok;

    // --- peak memory (< 2 GB) ---
    let peak_mb = peak_memory_mb();
    let memory_ok = peak_mb > 0.0 && peak_mb < 2048.0;
    all_passed &= memory_ok;
    print_row(
        "peak working set",
        format!("{peak_mb:.1} MB"),
        "< 2048 MB",
        memory_ok,
    );

    // --- summary ---
    println!("\nOverall: {}", if all_passed { "PASS" } else { "FAIL" });
    if !all_passed {
        std::process::exit(1);
    }
}
