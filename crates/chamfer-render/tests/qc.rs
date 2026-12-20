use chamfer_audio::{write_wav_f32, AudioBuffer};
use chamfer_media::probe::{AudioStreamInfo, VideoStreamInfo};
use chamfer_media::{FfmpegBackend, MediaProbe};
use chamfer_model::{
    Asset, AssetId, AssetKind, Caption, CaptionId, Clip, ClipId, Params, Project, Resolution,
};
use chamfer_render::{
    analyze_export, evaluate_qc, export_mp4, ExportExpectation, ExportSettings, FrameRenderer,
    FrameSample, QcConfig, QcEvaluation, QcReport,
};
use chamfer_time::{FrameRate, SampleRate, Tick, TimeRange, TICKS_PER_SECOND};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).expect("seconds")
}

fn ms(value: i64) -> Tick {
    Tick::from_millis(value).expect("millis")
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/qc")
}

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn write_existing_asset(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create asset dir");
    }
    std::fs::write(&path, b"placeholder").expect("write asset");
    path
}

fn add_asset(project: &mut Project, id: &str, path: &Path, kind: AssetKind, duration: Tick) {
    let mut asset = Asset::new(AssetId::new(id), id, path.display().to_string());
    asset.kind = kind;
    asset.duration = duration;
    if kind == AssetKind::Video {
        asset.frame_rate = Some(FrameRate::FPS_30);
        asset.width = Some(1920);
        asset.height = Some(1080);
    } else {
        asset.sample_rate = Some(SampleRate::HZ_48_000);
        asset.channels = Some(2);
    }
    project.assets.push(asset);
}

fn add_clip(
    project: &mut Project,
    track: &str,
    clip_id: &str,
    asset_id: &str,
    start: Tick,
    duration: Tick,
) {
    let mut clip = Clip::new(ClipId::new(clip_id), clip_id, start, duration);
    clip.asset_id = Some(AssetId::new(asset_id));
    project
        .find_track_mut(track)
        .expect("track")
        .clips
        .push(clip);
}

fn caption(id: &str, text: &str, start_ms: i64, duration_ms: i64, style: Value) -> Caption {
    let mut caption = Caption::new(
        CaptionId::new(id),
        text,
        TimeRange::new(ms(start_ms), ms(start_ms + duration_ms)).expect("range"),
    )
    .expect("caption");
    if let Some(map) = style.as_object() {
        let mut params = Params::new();
        for (key, value) in map {
            params.insert(key.clone(), value.clone());
        }
        caption.style = params;
    }
    caption
}

/// Deterministic synthetic frame sample with a unique thumbnail pattern.
fn frame_sample(index: u64, mean_luma: f32, pattern_seed: u8) -> FrameSample {
    let thumbnail = (0..(chamfer_render::qc::THUMB_WIDTH * chamfer_render::qc::THUMB_HEIGHT))
        .map(|i| (i as u8).wrapping_mul(7).wrapping_add(pattern_seed))
        .collect();
    FrameSample {
        frame_index: index,
        time_ticks: (i64::try_from(index).unwrap_or(0) * secs(1).get()) / 30,
        mean_luma,
        max_luma: (mean_luma + 40.0).min(255.0),
        thumbnail,
    }
}

fn sine_pcm(seconds: f64, amplitude: f32, frequency: f64) -> Vec<f32> {
    let sample_rate = 48_000usize;
    let frames = (seconds * sample_rate as f64) as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let t = frame as f64 / sample_rate as f64;
        let value = (2.0 * std::f64::consts::PI * frequency * t).sin() as f32 * amplitude;
        samples.push(value);
        samples.push(value);
    }
    samples
}

fn synthetic_probe(
    width: u32,
    height: u32,
    rate: FrameRate,
    video_duration: Tick,
    audio_duration: Option<Tick>,
    container_duration: Tick,
) -> MediaProbe {
    MediaProbe {
        path: "out.mp4".into(),
        container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
        format_long_name: "QuickTime / MOV".into(),
        duration: container_duration,
        bit_rate: Some(1_000_000),
        size_bytes: Some(1024),
        video: Some(VideoStreamInfo {
            index: 0,
            codec: "h264".into(),
            width,
            height,
            frame_rate: Some(rate),
            avg_frame_rate: Some(rate),
            rotation_degrees: 0,
            pixel_format: Some("yuv420p".into()),
            duration: video_duration,
            frame_count: Some(120),
            is_vfr: false,
        }),
        audio: audio_duration.map(|duration| AudioStreamInfo {
            index: 1,
            codec: "aac".into(),
            sample_rate: 48_000,
            channels: 2,
            duration,
            bit_rate: Some(160_000),
        }),
    }
}

fn normalize_for_golden(value: &Value) -> Value {
    match value {
        Value::Number(number) => {
            if let Some(float) = number.as_f64() {
                let rounded = (float * 10.0).round() / 10.0;
                if rounded == 0.0 {
                    json!(0.0)
                } else {
                    json!(rounded)
                }
            } else {
                value.clone()
            }
        }
        Value::Array(items) => Value::Array(items.iter().map(normalize_for_golden).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                out.insert(key.clone(), normalize_for_golden(item));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn assert_golden(name: &str, report: &QcReport) {
    let dir = fixtures_dir();
    std::fs::create_dir_all(&dir).expect("fixtures dir");
    let path = dir.join(format!("{name}.json"));
    let actual = normalize_for_golden(&serde_json::to_value(report).expect("report json"));
    if std::env::var("UPDATE_GOLDEN").is_ok() || !path.exists() {
        let mut text = serde_json::to_string_pretty(&actual).expect("pretty");
        text.push('\n');
        std::fs::write(&path, text).expect("write golden");
    }
    let expected_text = std::fs::read_to_string(&path).expect("read golden");
    let expected: Value = serde_json::from_str(&expected_text).expect("golden json");
    assert_eq!(
        actual,
        expected,
        "QC report for '{name}' differs from golden fixture {}",
        path.display()
    );
}

fn clean_scenario() -> QcReport {
    let dir = tempfile::tempdir().expect("tempdir");
    let video_path = write_existing_asset(dir.path(), "clip.mp4");
    let audio_path = write_existing_asset(dir.path(), "tone.wav");
    let mut project = Project::new_with_rate(
        "qc-clean",
        FrameRate::FPS_30,
        Resolution {
            width: 1920,
            height: 1080,
        },
    );
    add_asset(&mut project, "v1", &video_path, AssetKind::Video, secs(10));
    add_asset(&mut project, "a1", &audio_path, AssetKind::Audio, secs(10));
    add_clip(&mut project, "V1", "c1", "v1", Tick::ZERO, secs(4));
    add_clip(&mut project, "A1", "a-clip", "a1", Tick::ZERO, secs(4));
    project.captions.push(caption(
        "cap-1",
        "Hello world",
        0,
        1500,
        json!({"preset": "clean"}),
    ));
    let samples: Vec<FrameSample> = (0..8)
        .map(|i| frame_sample(i * 15, 90.0 + (i as f32 * 15.0), (i * 37) as u8))
        .collect();
    let pcm = sine_pcm(4.0, 0.1, 440.0);
    let probe = synthetic_probe(
        1920,
        1080,
        FrameRate::FPS_30,
        secs(4),
        Some(secs(4)),
        secs(4),
    );
    let expected = ExportExpectation {
        width: 1920,
        height: 1080,
        frame_rate: FrameRate::FPS_30,
        duration_ticks: secs(4),
        expects_audio: true,
    };
    let inputs = QcEvaluation {
        frame_samples: Some(&samples),
        total_frames: 120,
        pcm: Some((&pcm, 2, 48_000)),
        export: Some((&probe, &expected)),
    };
    let report = evaluate_qc(
        &project,
        project.sequence(),
        Some(dir.path()),
        &QcConfig::default(),
        &inputs,
    );
    assert!(report.passed, "clean scenario should pass: {report:?}");
    report
}

fn issues_scenario() -> QcReport {
    let dir = tempfile::tempdir().expect("tempdir");
    let audio_path = write_existing_asset(dir.path(), "tone.wav");
    let missing_video = PathBuf::from("offline/missing.mp4");
    let mut project = Project::new_with_rate(
        "qc-issues",
        FrameRate::FPS_30,
        Resolution {
            width: 1920,
            height: 1080,
        },
    );
    add_asset(
        &mut project,
        "v1",
        &missing_video,
        AssetKind::Video,
        secs(3),
    );
    add_asset(&mut project, "a1", &audio_path, AssetKind::Audio, secs(10));
    add_clip(&mut project, "V1", "c1", "v1", Tick::ZERO, secs(4));
    add_clip(&mut project, "A1", "a-clip", "a1", Tick::ZERO, secs(4));
    project.captions.push(caption(
        "cap-fast",
        "This caption is far too long to read comfortably in one second flat",
        0,
        1000,
        json!({"preset": "clean"}),
    ));
    project.captions.push(caption(
        "cap-overlap",
        "Overlapping caption",
        800,
        3700,
        json!({"preset": "bold"}),
    ));
    project.captions.push(caption(
        "cap-safe",
        "Edge",
        1000,
        1000,
        json!({"font_size_fraction": 0.2, "position": [0.01, 0.02]}),
    ));
    let samples = vec![
        frame_sample(0, 2.0, 10),
        frame_sample(15, 2.0, 10),
        frame_sample(30, 200.0, 20),
        frame_sample(45, 100.0, 77),
        frame_sample(60, 100.0, 77),
        frame_sample(75, 100.0, 77),
        frame_sample(90, 100.0, 77),
        frame_sample(105, 100.0, 77),
    ];
    // 2.5 s silence, 1 s clipped full-scale tone, 0.5 s silence.
    let mut pcm = vec![0.0f32; (2.5 * 48_000.0) as usize * 2];
    let burst = sine_pcm(1.0, 1.0, 1000.0);
    pcm.extend_from_slice(&burst);
    pcm.extend(std::iter::repeat_n(0.0f32, (0.5 * 48_000.0) as usize * 2));
    let probe = synthetic_probe(1280, 720, FrameRate::FPS_25, ms(3500), None, ms(3500));
    let expected = ExportExpectation {
        width: 1920,
        height: 1080,
        frame_rate: FrameRate::FPS_30,
        duration_ticks: secs(4),
        expects_audio: true,
    };
    let config = QcConfig {
        target_lufs: Some(-14.0),
        ..QcConfig::default()
    };
    let inputs = QcEvaluation {
        frame_samples: Some(&samples),
        total_frames: 120,
        pcm: Some((&pcm, 2, 48_000)),
        export: Some((&probe, &expected)),
    };
    let report = evaluate_qc(&project, project.sequence(), None, &config, &inputs);
    assert!(!report.passed, "issues scenario must fail");
    let codes: Vec<&str> = report.findings.iter().map(|f| f.code.as_str()).collect();
    for code in [
        "missing_media",
        "source_range_exceeds_asset",
        "black_frames",
        "frozen_frames",
        "audio_clipping",
        "audio_silence",
        "true_peak_exceeded",
        "loudness_out_of_range",
        "caption_reading_speed",
        "caption_line_length",
        "caption_safe_area",
        "caption_overlap",
        "caption_outside_timeline",
        "stream_mismatch",
        "duration_mismatch",
    ] {
        assert!(codes.contains(&code), "missing finding {code}: {codes:?}");
    }
    report
}

fn av_drift_scenario() -> QcReport {
    let mut project = Project::new_with_rate(
        "qc-drift",
        FrameRate::FPS_30,
        Resolution {
            width: 320,
            height: 180,
        },
    );
    let probe = synthetic_probe(320, 180, FrameRate::FPS_30, secs(4), Some(ms(500)), secs(4));
    let expected = ExportExpectation {
        width: 320,
        height: 180,
        frame_rate: FrameRate::FPS_30,
        duration_ticks: secs(4),
        expects_audio: true,
    };
    let (findings, metrics) = analyze_export(&probe, &expected, &QcConfig::default());
    assert!(findings.iter().any(|f| f.code == "av_drift"));
    let mut report = QcReport {
        schema_version: chamfer_render::QC_SCHEMA_VERSION,
        passed: false,
        summary: chamfer_render::QcSummary {
            errors: findings.len(),
            warnings: 0,
            passed: false,
            checks_run: vec!["export".into()],
        },
        findings,
        metrics: chamfer_render::QcMetrics {
            export: Some(metrics),
            ..Default::default()
        },
        duration_ticks: secs(4).get(),
    };
    report.finalize();
    let _ = &mut project;
    report
}

#[test]
fn qc_golden_fixtures_match() {
    assert_golden("clean", &clean_scenario());
    assert_golden("issues", &issues_scenario());
    assert_golden("av_drift", &av_drift_scenario());
}

#[test]
fn qc_frame_checks_cover_black_and_frozen_runs() {
    let config = QcConfig {
        black_error_duration_ticks: ms(500).get(),
        frozen_error_duration_ticks: ms(500).get(),
        ..QcConfig::default()
    };
    let samples = vec![
        frame_sample(0, 1.0, 5),
        frame_sample(15, 1.0, 45),
        frame_sample(30, 120.0, 9),
        frame_sample(45, 60.0, 33),
        frame_sample(60, 60.0, 33),
        frame_sample(75, 60.0, 33),
    ];
    let frame_duration = secs(1).get() / 30;
    let (findings, metrics) =
        chamfer_render::analyze_frames(&samples, frame_duration, secs(3).get(), &config);
    assert_eq!(metrics.black_ranges.len(), 1);
    assert_eq!(metrics.frozen_ranges.len(), 1);
    let black = findings
        .iter()
        .find(|f| f.code == "black_frames")
        .expect("black");
    assert_eq!(black.severity, "error");
    let frozen = findings
        .iter()
        .find(|f| f.code == "frozen_frames")
        .expect("frozen");
    assert_eq!(frozen.severity, "error");
}

#[test]
fn qc_frozen_check_detects_small_localized_change() {
    let config = QcConfig {
        frozen_min_duration_ticks: ms(50).get(),
        frozen_error_duration_ticks: ms(50).get(),
        ..QcConfig::default()
    };
    // Alternating frames differ in one thumbnail cell by 4/255. The mean
    // thumbnail difference is 4/576 (< 1/255), so the average alone would
    // falsely report the whole run as frozen; the peak-cell check catches the
    // moving element.
    let base = frame_sample(0, 60.0, 33);
    let mut changed = frame_sample(1, 60.0, 33);
    changed.thumbnail[0] = changed.thumbnail[0].saturating_add(4);
    let mut samples = Vec::new();
    for index in 0..8 {
        let mut sample = if index % 2 == 0 {
            base.clone()
        } else {
            changed.clone()
        };
        sample.frame_index = index;
        sample.time_ticks = i64::try_from(index).unwrap_or(0) * secs(1).get() / 30;
        samples.push(sample);
    }
    let (findings, metrics) =
        chamfer_render::analyze_frames(&samples, secs(1).get() / 30, secs(1).get(), &config);
    assert!(
        metrics.frozen_ranges.is_empty(),
        "localized change must not be reported frozen: {metrics:?}"
    );
    assert!(findings.iter().all(|f| f.code != "frozen_frames"));
}

#[test]
fn qc_pcm_checks_clean_tone_and_clipping() {
    let config = QcConfig::default();
    let tone = sine_pcm(3.0, 0.25, 440.0);
    let (findings, metrics) = chamfer_render::analyze_pcm(&tone, 2, 48_000, secs(3), &config);
    assert!(
        findings.is_empty(),
        "clean tone should have no findings: {findings:?}"
    );
    assert_eq!(metrics.clipping_samples, 0);
    assert!(metrics.integrated_lufs.is_finite());
    assert!(metrics.integrated_lufs < 0.0);

    let clipped = sine_pcm(2.0, 1.0, 1000.0);
    let (findings, metrics) = chamfer_render::analyze_pcm(&clipped, 2, 48_000, secs(2), &config);
    assert!(metrics.clipping_samples > 0);
    assert!(findings.iter().any(|f| f.code == "audio_clipping"));
    assert!(findings.iter().any(|f| f.code == "true_peak_exceeded"));
}

fn generate_source_video(
    path: &Path,
    width: u32,
    height: u32,
    rate: &str,
    source: &str,
    seconds: &str,
) {
    let graph = match source {
        "black" => format!("color=c=black:size={width}x{height}:rate={rate}:duration={seconds}"),
        other => format!("{other}=size={width}x{height}:rate={rate}:duration={seconds}"),
    };
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &graph,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            path.to_str().expect("path"),
        ])
        .status()
        .expect("ffmpeg must be installed for QC export tests");
    assert!(status.success(), "ffmpeg failed to generate source video");
}

#[test]
fn qc_runs_on_export_and_writes_report_json() {
    if !ffmpeg_available() {
        eprintln!("skipping QC export test: ffmpeg/ffprobe not found");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    // Clean export: bright testsrc2 video with a clean audio tone.
    let source_video = dir.path().join("clean.mp4");
    generate_source_video(&source_video, 160, 90, "10", "testsrc2", "1");
    let wav_path = dir.path().join("tone.wav");
    let tone = sine_pcm(1.0, 0.2, 440.0);
    write_wav_f32(
        &wav_path,
        &AudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            samples: tone,
        },
    )
    .expect("wav");

    let mut project = Project::new_with_rate(
        "qc-export-clean",
        FrameRate::new(10, 1).expect("rate"),
        Resolution {
            width: 160,
            height: 90,
        },
    );
    add_asset(&mut project, "v1", &source_video, AssetKind::Video, secs(1));
    add_asset(&mut project, "a1", &wav_path, AssetKind::Audio, secs(1));
    add_clip(&mut project, "V1", "c1", "v1", Tick::ZERO, secs(1));
    add_clip(&mut project, "A1", "a-clip", "a1", Tick::ZERO, secs(1));
    let sequence = project.sequence().expect("sequence").clone();
    let backend = Arc::new(FfmpegBackend::discover().expect("ffmpeg"));
    let mut renderer = FrameRenderer::new(backend, Some(dir.path().to_path_buf()));
    let output = dir.path().join("clean_out.mp4");
    let settings = ExportSettings::new(&output);
    let cancel = AtomicBool::new(false);
    let result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &settings,
        &cancel,
        |_| {},
    )
    .expect("export");
    assert!(
        result.qc.passed,
        "clean export QC should pass: {:?}",
        result.qc
    );
    let report_path = dir.path().join("qc_report.json");
    assert_eq!(result.qc_report_path, report_path);
    let report_text = std::fs::read_to_string(&report_path).expect("qc_report.json");
    let report: QcReport = serde_json::from_str(&report_text).expect("report json");
    assert_eq!(report, result.qc);
    assert!(report.summary.checks_run.iter().any(|c| c == "frames"));
    assert!(report.summary.checks_run.iter().any(|c| c == "audio"));
    assert!(report.summary.checks_run.iter().any(|c| c == "export"));
    let export_metrics = report.metrics.export.as_ref().expect("export metrics");
    assert_eq!(export_metrics.width, 160);
    assert_eq!(export_metrics.height, 90);
    assert_eq!(export_metrics.video_duration_ticks, secs(1).get());
    assert!(export_metrics.av_drift_ticks <= ms(100).get());

    // Problem export: black 3 s video plus a clipped-then-silent audio track.
    let black_video = dir.path().join("black.mp4");
    generate_source_video(&black_video, 160, 90, "10", "black", "3");
    let bad_wav = dir.path().join("bad.wav");
    let mut samples = sine_pcm(0.5, 1.0, 1000.0);
    samples.extend(std::iter::repeat_n(0.0f32, (2.5 * 48_000.0) as usize * 2));
    write_wav_f32(
        &bad_wav,
        &AudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            samples,
        },
    )
    .expect("wav");
    let mut bad_project = Project::new_with_rate(
        "qc-export-bad",
        FrameRate::new(10, 1).expect("rate"),
        Resolution {
            width: 160,
            height: 90,
        },
    );
    add_asset(
        &mut bad_project,
        "v1",
        &black_video,
        AssetKind::Video,
        secs(3),
    );
    add_asset(&mut bad_project, "a1", &bad_wav, AssetKind::Audio, secs(3));
    add_clip(&mut bad_project, "V1", "c1", "v1", Tick::ZERO, secs(3));
    add_clip(&mut bad_project, "A1", "a-clip", "a1", Tick::ZERO, secs(3));
    let bad_sequence = bad_project.sequence().expect("sequence").clone();
    let bad_output = dir.path().join("bad_out.mp4");
    let mut bad_settings = ExportSettings::new(&bad_output);
    let bad_report_path = dir.path().join("bad-report/qc_report.json");
    bad_settings.qc_report_path = Some(bad_report_path.clone());
    let mut bad_renderer = FrameRenderer::new(
        Arc::new(FfmpegBackend::discover().expect("ffmpeg")),
        Some(dir.path().to_path_buf()),
    );
    let bad_result = export_mp4(
        &mut bad_renderer,
        &bad_project,
        &bad_sequence,
        &bad_settings,
        &cancel,
        |_| {},
    )
    .expect("export with findings still completes");
    assert!(!bad_result.qc.passed, "problem export must fail QC");
    let codes: Vec<&str> = bad_result
        .qc
        .findings
        .iter()
        .map(|f| f.code.as_str())
        .collect();
    for code in ["black_frames", "frozen_frames", "audio_silence"] {
        assert!(codes.contains(&code), "missing {code}: {codes:?}");
    }
    let written: QcReport =
        serde_json::from_str(&std::fs::read_to_string(&bad_report_path).expect("bad report"))
            .expect("bad report json");
    assert_eq!(written, bad_result.qc);
    // The color source in the test is pure black with no grain, so the frozen
    // detector also flags it; both findings are expected on this fixture.
    assert!(!bad_report_path.exists() || bad_report_path.is_file());
    let _ = TICKS_PER_SECOND;
}
