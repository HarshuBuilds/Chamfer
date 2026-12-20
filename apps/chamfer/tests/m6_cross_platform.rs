//! M6-06 cross-platform core edit/export smoke test. Runs on Linux, macOS, and
//! Windows in CI; skips cleanly when FFmpeg is not installed locally.

use chamfer_media::FfmpegBackend;
use chamfer_model::{Asset, AssetId, AssetKind, Clip, ClipId, Project, Resolution, TrackId};
use chamfer_ops::{Op, OpBatch, OverlapPolicy};
use chamfer_render::{export_mp4, ExportSettings, FrameRenderer};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn ffmpeg_command() -> Option<Command> {
    let available = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);
    available.then(|| Command::new("ffmpeg"))
}

#[test]
fn core_edit_and_export_smoke_on_every_platform() {
    let Some(mut ffmpeg) = ffmpeg_command() else {
        eprintln!("skipping cross-platform smoke test: ffmpeg not available");
        return;
    };
    let Ok(backend) = FfmpegBackend::discover() else {
        eprintln!("skipping cross-platform smoke test: ffmpeg/ffprobe not discoverable");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.mp4");
    let status = ffmpeg
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x90:rate=30:duration=1",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
        ])
        .arg(&input)
        .status()
        .expect("ffmpeg spawns");
    assert!(status.success(), "ffmpeg should generate the smoke clip");
    assert!(
        input.is_file(),
        "generated input should exist at {}",
        input.display()
    );

    // 1. Create a bundle and register the source asset.
    let bundle_path = dir.path().join("Smoke.chamfer");
    let project = Project::new_with_rate(
        "Smoke",
        FrameRate::FPS_30,
        Resolution {
            width: 160,
            height: 90,
        },
    );
    let mut bundle = Bundle::create(&bundle_path, project).unwrap();
    let mut asset = Asset::new(
        AssetId::new("asset-1"),
        "input.mp4",
        input.display().to_string(),
    );
    asset.kind = AssetKind::Video;
    asset.duration = secs(1);
    asset.width = Some(160);
    asset.height = Some(90);
    asset.frame_rate = Some(FrameRate::FPS_30);
    let clip = {
        let mut clip = Clip::new(ClipId::new("clip-1"), "clip", Tick::ZERO, secs(1));
        clip.asset_id = Some(AssetId::new("asset-1"));
        clip
    };
    let revision = bundle.revision();
    bundle
        .apply(OpBatch::new(
            revision,
            vec![
                Op::AddAsset { asset },
                Op::AddClip {
                    track_id: TrackId::new("V1"),
                    clip,
                    overlap: OverlapPolicy::Reject,
                },
            ],
        ))
        .expect("core edit ops apply");
    assert_eq!(bundle.revision(), revision + 1);

    // 2. Export the primary sequence to MP4 through the shared evaluator.
    let sequence = bundle.project().sequence().expect("sequence").clone();
    let output = dir.path().join("smoke.mp4");
    let mut renderer = FrameRenderer::new(Arc::new(backend), Some(bundle_path.clone()));
    let settings = ExportSettings {
        output_path: output.clone(),
        crf: Some(32),
        range: None,
        chunk_frames: None,
        keep_audio_wav: false,
        target_lufs: None,
        true_peak_db: -1.0,
        qc: false,
        qc_report_path: None,
        qc_config: chamfer_render::QcConfig::default(),
        encoder: Default::default(),
        revision: bundle.revision(),
    };
    let cancel = AtomicBool::new(false);
    let result = export_mp4(
        &mut renderer,
        bundle.project(),
        &sequence,
        &settings,
        &cancel,
        |_progress| {},
    )
    .expect("export succeeds");
    let bytes = std::fs::metadata(&output)
        .expect("export output exists")
        .len();
    assert!(bytes > 1_000, "export output too small: {bytes} bytes");
    assert!(
        result.frames >= 25,
        "expected about 30 frames, got {}",
        result.frames
    );

    // 3. Reopen the bundle and confirm the edit is durable.
    let reopened = Bundle::open(&bundle_path).unwrap();
    assert_eq!(reopened.revision(), revision + 1);
    let track = reopened.project().find_track("V1").expect("V1 track");
    assert_eq!(track.clips.len(), 1);
    assert_eq!(
        track.clips[0].asset_id.as_ref().map(AssetId::as_str),
        Some("asset-1")
    );
}
