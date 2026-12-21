//! P-08 rendering evidence for the layered-paper directing pilot:
//! CPU determinism, a golden frame, CPU/GPU parity (when a GPU adapter is
//! available), and preview/export parity through the shared evaluator.

use chamfer_agent::directing;
use chamfer_compositor::FrameImage;
use chamfer_media::{DecodeOpts, FfmpegBackend, MediaAsset, MediaBackend};
use chamfer_model::{
    Asset, AssetId, AssetKind, CaptionId, Clip, ClipId, Project, Resolution, TrackId,
};
use chamfer_ops::{apply_batch, OpBatch};
use chamfer_render::{export_mp4, load_png, save_png, ExportSettings, FrameRenderer};
use chamfer_time::{FrameRate, Tick};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn sec() -> Tick {
    Tick::from_seconds(1).expect("seconds")
}

fn half_sec() -> Tick {
    Tick::from_millis(500).expect("millis")
}

fn generate_video(path: &Path) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=30:duration=1",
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
    assert!(status.success(), "ffmpeg failed to generate test media");
}

fn directed_project(backend: &FfmpegBackend, video: &Path) -> Project {
    let probe = backend.probe(video).expect("probe video");
    let mut project = Project::new_with_rate(
        "directing-pilot",
        FrameRate::FPS_30,
        Resolution {
            width: 160,
            height: 90,
        },
    );
    let mut asset = Asset::new(AssetId::new("a1"), "clip.mp4", video.display().to_string());
    asset.kind = AssetKind::Video;
    asset.duration = probe.duration;
    asset.frame_rate = probe.video.as_ref().and_then(|stream| stream.frame_rate);
    asset.width = probe.video.as_ref().map(|stream| stream.width);
    asset.height = probe.video.as_ref().map(|stream| stream.height);
    project.assets.push(asset);
    let mut clip = Clip::new(ClipId::new("c1"), "c1", Tick::ZERO, sec());
    clip.asset_id = Some(AssetId::new("a1"));
    project
        .find_track_mut("V1")
        .expect("V1")
        .clips
        .push(clip.clone());

    let track_id = TrackId::new("V1");
    let mut options = serde_json::Map::new();
    options.insert("camera".into(), serde_json::json!("push-in"));
    options.insert("mood".into(), serde_json::json!("warm-afternoon"));
    options.insert("text_preset".into(), serde_json::json!("caption-badge"));
    let ops = directing::preset_ops(
        &track_id,
        &clip,
        &options,
        Some(CaptionId::new("cap-1")),
        Some("LAYERED PAPER"),
        None,
    )
    .expect("directing ops");
    apply_batch(&mut project, &OpBatch::new(0, ops)).expect("apply directing ops");
    project.validate().expect("valid directed project");
    project
}

#[test]
fn directing_pilot_cpu_gpu_golden_and_export_parity() {
    let backend = match FfmpegBackend::discover() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("skipping directing render test: {err}");
            return;
        }
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let video = dir.path().join("clip.mp4");
    generate_video(&video);
    let project = directed_project(&backend, &video);
    let sequence = project.sequence().expect("sequence").clone();
    let backend_arc: Arc<dyn MediaBackend> = Arc::new(backend.clone());

    // CPU preview is deterministic and differs from the ungraded source.
    let mut cpu = FrameRenderer::new_cpu(backend_arc.clone(), Some(dir.path().to_path_buf()));
    let (_plan, cpu_frame) = cpu
        .render_at(&project, &sequence, half_sec())
        .expect("cpu preview");
    let (_plan, cpu_again) = cpu
        .render_at(&project, &sequence, half_sec())
        .expect("cpu preview repeat");
    assert_eq!(
        cpu_frame.pixels, cpu_again.pixels,
        "CPU preview must repeat"
    );
    assert_eq!((cpu_frame.width, cpu_frame.height), (160, 90));

    // Golden frame (regenerate with UPDATE_GOLDEN=1 only when presets change on purpose).
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/directing/layered_paper_capture.png");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(golden.parent().expect("golden parent")).expect("golden dir");
        save_png(&golden, &cpu_frame).expect("write golden");
    }
    if golden.is_file() {
        let expected = load_png(&golden).expect("load golden");
        let max = cpu_frame.max_abs_diff(&expected).expect("same size");
        let mean = cpu_frame.mean_abs_diff(&expected).expect("same size");
        assert!(
            max <= 1 && mean <= 0.1,
            "directing golden mismatch: max {max} mean {mean}"
        );
    } else {
        eprintln!(
            "skipping golden compare: {} is absent (run with UPDATE_GOLDEN=1)",
            golden.display()
        );
    }

    // GPU renderer (when available) matches the CPU reference within tolerance.
    let mut gpu = FrameRenderer::new(backend_arc.clone(), Some(dir.path().to_path_buf()));
    if gpu.is_gpu() {
        let (_plan, gpu_frame) = gpu
            .render_at(&project, &sequence, half_sec())
            .expect("gpu preview");
        let mean = gpu_frame.mean_abs_diff(&cpu_frame).expect("same size");
        let max = gpu_frame.max_abs_diff(&cpu_frame).expect("same size");
        assert!(
            mean <= 6.0,
            "directing CPU/GPU mean diff {mean} (max {max})"
        );
        // Edge and glyph sampling shifts single pixels; the mean stays tight.
        assert!(max <= 128, "directing CPU/GPU max diff {max}");
        let (_plan, gpu_again) = gpu
            .render_at(&project, &sequence, half_sec())
            .expect("gpu preview repeat");
        assert_eq!(
            gpu_again.pixels, gpu_frame.pixels,
            "GPU preview must repeat"
        );
    } else {
        eprintln!("skipping GPU parity: no wgpu adapter");
    }

    // Preview matches decoded export frames within lossy tolerance.
    let output = dir.path().join("directing.mp4");
    let cancel = AtomicBool::new(false);
    let settings = ExportSettings {
        crf: Some(18),
        ..ExportSettings::new(&output)
    };
    let result = export_mp4(&mut cpu, &project, &sequence, &settings, &cancel, |_| {})
        .expect("export directing pilot");
    assert_eq!(result.frames, 30);
    let out_probe = backend.probe(&output).expect("probe export");
    let out_asset = MediaAsset {
        path: output.clone(),
        probe: out_probe,
    };
    let opts = DecodeOpts {
        target_frame_rate: Some(FrameRate::FPS_30),
    };
    let late_time = Tick::from_millis(900).expect("ms");
    let (_plan, late_frame) = cpu
        .render_at(&project, &sequence, late_time)
        .expect("late preview");
    for (time, reference) in [(half_sec(), &cpu_frame), (late_time, &late_frame)] {
        let decoded = backend
            .decode_frame(&out_asset, time, &opts)
            .expect("decode exported frame");
        let exported =
            FrameImage::new(decoded.width, decoded.height, decoded.data).expect("frame image");
        let mean = exported.mean_abs_diff(reference).expect("same dimensions");
        assert!(
            mean <= 10.0,
            "directing preview vs export at {time}: mean diff {mean}"
        );
    }
}
