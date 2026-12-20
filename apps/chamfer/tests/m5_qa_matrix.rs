//! M5-06 Windows QA matrix: GPU/hardware encoding, CPU fallback, VFR,
//! rotation metadata, portrait canvases, and rational/odd frame rates.
//!
//! The matrix drives the real `chamfer` binary and validates exported files
//! with ffprobe, so it exercises probe → decode → evaluate → compositor →
//! encode → QC end to end.

use chamfer_media::{FfmpegBackend, MediaAsset, Sidecar};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_chamfer");

fn run(args: &[&str]) -> Output {
    let mut command = Command::new(BIN);
    command.args(args);
    command.env_remove("CHAMFER_TEST_CRASH_EXPORT_AT");
    command.env_remove("CHAMFER_TEST_CRASH_AT");
    command.output().expect("chamfer binary should launch")
}

fn run_ok(args: &[&str]) -> Output {
    let output = run(args);
    assert!(
        output.status.success(),
        "command {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn run_ok_json(args: &[&str]) -> Value {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let output = run_ok(&full);
    serde_json::from_slice(&output.stdout).expect("stdout is valid JSON")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn sidecar_or_skip() -> Option<Sidecar> {
    match Sidecar::discover() {
        Ok(sidecar) => Some(sidecar),
        Err(err) => {
            eprintln!("skipping M5-06 QA matrix: {err}");
            None
        }
    }
}

fn ffmpeg(sidecar: &Sidecar, args: &[&str]) {
    let output = Command::new(&sidecar.ffmpeg)
        .args(args)
        .output()
        .expect("spawn ffmpeg");
    assert!(
        output.status.success(),
        "ffmpeg {:?} failed:\n{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn ffprobe(sidecar: &Sidecar, path: &Path) -> Value {
    let output = Command::new(&sidecar.ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
            path_str(path),
        ])
        .output()
        .expect("spawn ffprobe");
    assert!(
        output.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("ffprobe JSON")
}

fn video_stream(probe: &Value) -> &Value {
    probe["streams"]
        .as_array()
        .and_then(|streams| {
            streams
                .iter()
                .find(|stream| stream["codec_type"] == Value::String("video".into()))
        })
        .expect("video stream")
}

fn make_source(sidecar: &Sidecar, path: &Path, rate: &str, size: &str, duration: &str) {
    ffmpeg(
        sidecar,
        &[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={size}:rate={rate}:duration={duration}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            path_str(path),
        ],
    );
}

fn make_source_with_audio(sidecar: &Sidecar, path: &Path, rate: &str, size: &str, duration: &str) {
    ffmpeg(
        sidecar,
        &[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={size}:rate={rate}:duration={duration}"),
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=440:sample_rate=48000:duration={duration}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-shortest",
            path_str(path),
        ],
    );
}

fn setup_bundle(
    bundle: &Path,
    fps: &str,
    width: u32,
    height: u32,
    source: &Path,
    duration: &str,
    include_audio: bool,
) {
    run_ok(&[
        "init",
        path_str(bundle),
        "--name",
        "QaMatrix",
        "--fps",
        fps,
        "--width",
        &width.to_string(),
        "--height",
        &height.to_string(),
    ]);
    let imported = run_ok_json(&[
        "import",
        path_str(bundle),
        path_str(source),
        "--duration",
        duration,
        "--kind",
        "video",
    ]);
    let asset_id = imported["asset"]["id"]
        .as_str()
        .expect("asset id")
        .to_owned();
    run_ok(&[
        "add-clip",
        path_str(bundle),
        "--track",
        "V1",
        "--asset",
        &asset_id,
        "--start",
        "0s",
        "--duration",
        duration,
        "--clip-id",
        "c1",
    ]);
    if include_audio {
        run_ok(&[
            "add-clip",
            path_str(bundle),
            "--track",
            "A1",
            "--asset",
            &asset_id,
            "--start",
            "0s",
            "--duration",
            duration,
            "--clip-id",
            "a1",
        ]);
    }
}

fn export_json(bundle: &Path, output: &Path, extra: &[&str]) -> Value {
    let mut args = vec![
        "export",
        path_str(bundle),
        "--output",
        path_str(output),
        "--crf",
        "28",
    ];
    args.extend_from_slice(extra);
    run_ok_json(&args)
}

fn assert_export(
    sidecar: &Sidecar,
    output: &Path,
    width: u32,
    height: u32,
    frames: u64,
    fps: &str,
) {
    let probe = ffprobe(sidecar, output);
    let video = video_stream(&probe);
    assert_eq!(video["codec_name"], "h264");
    assert_eq!(video["width"].as_u64(), Some(u64::from(width)));
    assert_eq!(video["height"].as_u64(), Some(u64::from(height)));
    assert_eq!(video["avg_frame_rate"].as_str(), Some(fps));
    assert_eq!(
        video["nb_frames"]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok()),
        Some(frames)
    );
}

#[test]
fn windows_qa_matrix_exports_all_source_and_hardware_cases() {
    let Some(sidecar) = sidecar_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");

    // Setup diagnostics: report actual encoder availability so the QA record
    // captures which branch ran on this machine.
    let check = run_ok_json(&["setup", "check"]);
    assert_eq!(check["ok"], true, "setup check: {check}");
    let auto_encoder = check["ffmpeg"]["auto_encoder"]
        .as_str()
        .expect("auto encoder")
        .to_owned();
    let hardware: Vec<String> = check["ffmpeg"]["hardware_candidates"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| item["available"] == true)
                .filter_map(|item| item["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    eprintln!(
        "qa-matrix: ffmpeg={} auto_encoder={} hardware={:?}",
        check["ffmpeg"]["ffmpeg_version"]
            .as_str()
            .unwrap_or("unknown"),
        auto_encoder,
        hardware
    );

    // 1. Standard 16:9 clip with audio: auto GPU compositor + auto encoder,
    // explicit GPU compositor, CPU compositor + software encoder, and hardware
    // encoder when the machine exposes one.
    let standard = dir.path().join("standard.mp4");
    make_source_with_audio(&sidecar, &standard, "30", "160x90", "1");
    let standard_bundle = dir.path().join("standard.chamfer");
    setup_bundle(&standard_bundle, "30", 160, 90, &standard, "1s", true);

    let auto_out = dir.path().join("auto.mp4");
    let auto = export_json(&standard_bundle, &auto_out, &["--renderer", "auto"]);
    assert_eq!(auto["frames"], 30, "auto export: {auto}");
    assert_eq!(auto["qc"]["passed"], true, "auto export QC: {auto}");
    assert!(
        auto["audio_peak_db"].is_number(),
        "auto export should mix linked audio: {auto}"
    );
    let auto_renderer = auto["renderer"].as_str().expect("renderer field");
    assert!(
        auto_renderer == "gpu" || auto_renderer == "cpu",
        "unexpected renderer {auto_renderer}"
    );
    assert_export(&sidecar, &auto_out, 160, 90, 30, "30/1");
    let auto_probe = ffprobe(&sidecar, &auto_out);
    assert!(
        auto_probe["streams"]
            .as_array()
            .expect("streams")
            .iter()
            .any(|stream| stream["codec_type"] == "audio" && stream["codec_name"] == "aac"),
        "auto export should mux AAC audio"
    );
    eprintln!("qa-matrix: auto renderer={auto_renderer}");

    let gpu_frame = dir.path().join("gpu.png");
    let gpu_output = run(&[
        "--json",
        "render-frame",
        path_str(&standard_bundle),
        "--time",
        "0.5s",
        "--output",
        path_str(&gpu_frame),
        "--renderer",
        "gpu",
    ]);
    if gpu_output.status.success() {
        let frame: Value = serde_json::from_slice(&gpu_output.stdout).expect("render-frame JSON");
        assert_eq!(frame["renderer"], "gpu");
        assert_eq!(frame["width"], 160);
        assert_eq!(frame["height"], 90);
        eprintln!("qa-matrix: explicit gpu render-frame PASS");
    } else {
        let stderr = String::from_utf8_lossy(&gpu_output.stderr);
        assert!(
            stderr.contains("GPU initialization failed"),
            "explicit gpu render failed unexpectedly: {stderr}"
        );
        eprintln!("qa-matrix: explicit gpu skipped (no adapter): {stderr}");
    }

    let cpu_out = dir.path().join("cpu.mp4");
    let cpu = export_json(
        &standard_bundle,
        &cpu_out,
        &["--renderer", "cpu", "--encoder", "software"],
    );
    assert_eq!(cpu["renderer"], "cpu", "cpu export: {cpu}");
    assert_eq!(cpu["qc"]["passed"], true, "cpu export QC: {cpu}");
    assert_export(&sidecar, &cpu_out, 160, 90, 30, "30/1");
    eprintln!("qa-matrix: cpu compositor + libx264 PASS");

    let hardware_out = dir.path().join("hardware.mp4");
    if hardware.is_empty() {
        let failed = run(&[
            "export",
            path_str(&standard_bundle),
            "--output",
            path_str(&hardware_out),
            "--encoder",
            "hardware",
        ]);
        assert!(!failed.status.success());
        assert!(
            String::from_utf8_lossy(&failed.stderr)
                .contains("no working hardware H.264 encoder is available"),
            "unexpected hardware error: {}",
            String::from_utf8_lossy(&failed.stderr)
        );
        eprintln!("qa-matrix: no hardware encoder, clear error PASS");
    } else {
        let hw = export_json(
            &standard_bundle,
            &hardware_out,
            &["--renderer", "auto", "--encoder", "hardware"],
        );
        assert_eq!(hw["frames"], 30, "hardware export: {hw}");
        assert_eq!(hw["qc"]["passed"], true, "hardware export QC: {hw}");
        assert_export(&sidecar, &hardware_out, 160, 90, 30, "30/1");
        let hw_probe = ffprobe(&sidecar, &hardware_out);
        assert_eq!(video_stream(&hw_probe)["codec_name"], "h264");
        eprintln!("qa-matrix: hardware encoder ({auto_encoder}) PASS");
    }

    // 2. VFR source: probe flags it, always-on normalization keeps frame
    // indices exact, and export completes at the sequence frame rate.
    let vfr = dir.path().join("vfr.mp4");
    ffmpeg(
        &sidecar,
        &[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=10:duration=2",
            "-vf",
            "setpts='if(eq(N,0),0,N*N*0.01/TB)'",
            "-fps_mode",
            "vfr",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            path_str(&vfr),
        ],
    );
    let backend = FfmpegBackend::discover().expect("backend");
    let vfr_asset = MediaAsset::open(&backend, &vfr).expect("vfr probe");
    assert!(
        vfr_asset.probe.video.as_ref().expect("video").is_vfr,
        "fixture must be VFR"
    );
    let vfr_bundle = dir.path().join("vfr.chamfer");
    setup_bundle(&vfr_bundle, "30", 160, 90, &vfr, "1s", false);
    let vfr_out = dir.path().join("vfr-export.mp4");
    let vfr_export = export_json(&vfr_bundle, &vfr_out, &["--renderer", "cpu"]);
    assert_eq!(vfr_export["frames"], 30, "vfr export: {vfr_export}");
    assert_eq!(vfr_export["qc"]["passed"], true, "vfr QC: {vfr_export}");
    assert_export(&sidecar, &vfr_out, 160, 90, 30, "30/1");
    eprintln!("qa-matrix: VFR normalization export PASS");

    // 3. Rotation metadata: a landscape file flagged rotate=90 must render into
    // a portrait canvas with display dimensions 180x320.
    let landscape = dir.path().join("landscape.mp4");
    make_source(&sidecar, &landscape, "30", "320x180", "1");
    let rotated = dir.path().join("rotated.mp4");
    ffmpeg(
        &sidecar,
        &[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-display_rotation",
            "90",
            "-i",
            path_str(&landscape),
            "-t",
            "1",
            "-c",
            "copy",
            path_str(&rotated),
        ],
    );
    let rotated_asset = MediaAsset::open(&backend, &rotated).expect("rotated probe");
    let rotated_video = rotated_asset.probe.video.as_ref().expect("video");
    assert_eq!(rotated_video.rotation_degrees, 90);
    assert_eq!(rotated_video.display_dimensions(), (180, 320));
    let rotated_bundle = dir.path().join("rotated.chamfer");
    setup_bundle(&rotated_bundle, "30", 180, 320, &rotated, "1s", false);
    let rotated_out = dir.path().join("rotated-export.mp4");
    let rotated_export = export_json(&rotated_bundle, &rotated_out, &["--renderer", "cpu"]);
    assert_eq!(
        rotated_export["width"], 180,
        "rotated export: {rotated_export}"
    );
    assert_eq!(
        rotated_export["height"], 320,
        "rotated export: {rotated_export}"
    );
    assert_eq!(
        rotated_export["frames"], 30,
        "rotated export: {rotated_export}"
    );
    assert_eq!(
        rotated_export["qc"]["passed"], true,
        "rotated QC: {rotated_export}"
    );
    assert_export(&sidecar, &rotated_out, 180, 320, 30, "30/1");
    eprintln!("qa-matrix: rotation metadata export PASS");

    // 4. Portrait 9:16 1080x1920 source with audio (short-form target).
    let portrait = dir.path().join("portrait.mp4");
    make_source_with_audio(&sidecar, &portrait, "30", "1080x1920", "1");
    let portrait_bundle = dir.path().join("portrait.chamfer");
    setup_bundle(&portrait_bundle, "30", 1080, 1920, &portrait, "1s", true);
    let portrait_out = dir.path().join("portrait-export.mp4");
    let portrait_export = export_json(&portrait_bundle, &portrait_out, &["--renderer", "auto"]);
    assert_eq!(
        portrait_export["width"], 1080,
        "portrait export: {portrait_export}"
    );
    assert_eq!(
        portrait_export["height"], 1920,
        "portrait export: {portrait_export}"
    );
    assert_eq!(
        portrait_export["frames"], 30,
        "portrait export: {portrait_export}"
    );
    assert_eq!(
        portrait_export["qc"]["passed"], true,
        "portrait QC: {portrait_export}"
    );
    assert!(
        portrait_export["audio_peak_db"].is_number(),
        "portrait export should mix linked audio: {portrait_export}"
    );
    assert_export(&sidecar, &portrait_out, 1080, 1920, 30, "30/1");
    eprintln!("qa-matrix: portrait 1080x1920 9:16 export PASS");

    // 5. Odd / rational frame rates, including NTSC drop-style rates.
    for (fps, rate_label, duration, expected_frames) in [
        ("24000/1001", "24000/1001", "1001ms", 24u64),
        ("30000/1001", "30000/1001", "1001ms", 30u64),
        ("25/1", "25", "1000ms", 25u64),
        ("60000/1001", "60000/1001", "1001ms", 60u64),
    ] {
        let source = dir
            .path()
            .join(format!("odd-{}.mp4", rate_label.replace('/', "-")));
        make_source(&sidecar, &source, rate_label, "160x90", "1.001");
        let bundle = dir
            .path()
            .join(format!("odd-{}.chamfer", rate_label.replace('/', "-")));
        setup_bundle(&bundle, fps, 160, 90, &source, duration, false);
        let output = dir
            .path()
            .join(format!("odd-{}.mp4", rate_label.replace('/', "-")));
        let exported = export_json(
            &bundle,
            &output,
            &["--renderer", "cpu", "--encoder", "software"],
        );
        assert_eq!(
            exported["frames"], expected_frames,
            "fps {fps} export: {exported}"
        );
        assert_eq!(exported["qc"]["passed"], true, "fps {fps} QC: {exported}");
        assert_export(&sidecar, &output, 160, 90, expected_frames, fps);
        eprintln!("qa-matrix: fps {fps} export PASS ({expected_frames} frames)");
    }
}
