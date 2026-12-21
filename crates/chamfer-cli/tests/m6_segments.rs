//! M6-16 CLI integration test: chunked exports reuse the bundle segment cache
//! and report segment stats in JSON and human output.

use chamfer_cli::{try_execute_args, CliError};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;

fn run(args: &[&str]) -> Result<String, CliError> {
    let mut full = vec!["chamfer".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    try_execute_args(full)
}

fn run_json(args: &[&str]) -> Value {
    let mut full = vec!["chamfer".to_owned(), "--json".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    let output = try_execute_args(full).expect("command should succeed");
    serde_json::from_str(&output).expect("output should be valid JSON")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn cache_entries(bundle: &Path) -> usize {
    fs::read_dir(bundle.join("cache").join("segments"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "mp4"))
                .count()
        })
        .unwrap_or(0)
}

#[test]
fn cli_chunked_export_reuses_segment_cache_under_bundle() {
    if !ffmpeg_available() {
        eprintln!("skipping CLI segment cache test: ffmpeg not found");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let video = dir.path().join("clip.mp4");
    let status = Command::new("ffmpeg")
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
        .arg(&video)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success());
    let tone = dir.path().join("tone.wav");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=3",
            "-ac",
            "2",
        ])
        .arg(&tone)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success());

    let bundle = dir.path().join("M6.chamfer");
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "M6",
        "--fps",
        "30",
        "--width",
        "160",
        "--height",
        "120",
    ])
    .expect("init");
    let bundle_s = path_str(&bundle);
    run(&["import", bundle_s, path_str(&video)]).expect("import video");
    run(&["import", bundle_s, path_str(&tone)]).expect("import audio");

    // Three 1 s clips with distinct source offsets map to three 30-frame chunks.
    for (start, source, id) in [("0s", "0s", "c1"), ("1s", "1s", "c2"), ("2s", "0.5s", "c3")] {
        run(&[
            "add-clip",
            bundle_s,
            "--track",
            "V1",
            "--asset",
            "asset-1",
            "--start",
            start,
            "--duration",
            "1s",
            "--source-start",
            source,
            "--clip-id",
            id,
        ])
        .expect("add video clip");
    }
    run(&[
        "add-clip",
        bundle_s,
        "--track",
        "A1",
        "--asset",
        "asset-2",
        "--start",
        "0s",
        "--duration",
        "3s",
        "--clip-id",
        "music",
    ])
    .expect("add audio clip");

    let out_dir = dir.path().join("out");
    fs::create_dir_all(&out_dir).expect("out dir");
    let cold_path = out_dir.join("cold.mp4");
    let warm_path = out_dir.join("warm.mp4");
    let cold = run_json(&[
        "export",
        bundle_s,
        "--output",
        path_str(&cold_path),
        "--chunk-frames",
        "30",
        "--crf",
        "28",
        "--encoder",
        "software",
        "--renderer",
        "cpu",
    ]);
    assert_eq!(cold["frames"], 90);
    assert_eq!(cold["segments_total"], 3);
    assert_eq!(cold["segments_reused"], 0);
    assert_eq!(cold["segments_encoded"], 3);
    assert_eq!(cache_entries(&bundle), 3);

    let warm = run_json(&[
        "export",
        bundle_s,
        "--output",
        path_str(&warm_path),
        "--chunk-frames",
        "30",
        "--crf",
        "28",
        "--encoder",
        "software",
        "--renderer",
        "cpu",
    ]);
    assert_eq!(warm["segments_total"], 3);
    assert_eq!(warm["segments_reused"], 3);
    assert_eq!(warm["segments_encoded"], 0);
    assert_eq!(
        fs::read(&warm_path).expect("warm bytes"),
        fs::read(&cold_path).expect("cold bytes"),
        "warm CLI export must be byte-identical to cold"
    );

    // Human output reports the segment stats for chunked exports.
    let human_path = out_dir.join("human.mp4");
    let human = run(&[
        "export",
        bundle_s,
        "--output",
        path_str(&human_path),
        "--chunk-frames",
        "30",
        "--crf",
        "28",
        "--encoder",
        "software",
        "--renderer",
        "cpu",
    ])
    .expect("human export");
    assert!(
        human.contains("segments: 3 total, 3 reused, 0 encoded"),
        "human output missing segment stats: {human}"
    );

    // Change only the middle clip: two chunks reuse, one re-encodes.
    run(&[
        "effect-add",
        bundle_s,
        "--clip",
        "c2",
        "--kind",
        "brightness_contrast_saturation",
        "--param",
        "brightness=0.25",
    ])
    .expect("effect");
    let modified_path = out_dir.join("modified.mp4");
    let modified = run_json(&[
        "export",
        bundle_s,
        "--output",
        path_str(&modified_path),
        "--chunk-frames",
        "30",
        "--crf",
        "28",
        "--encoder",
        "software",
        "--renderer",
        "cpu",
    ]);
    assert_eq!(modified["segments_total"], 3);
    assert_eq!(modified["segments_reused"], 2);
    assert_eq!(modified["segments_encoded"], 1);
    assert_eq!(cache_entries(&bundle), 4);
    assert_ne!(
        fs::read(&modified_path).expect("modified bytes"),
        fs::read(&cold_path).expect("cold bytes")
    );

    // Non-chunked exports report zero segment stats and do not touch the cache.
    let direct_path = out_dir.join("direct.mp4");
    let direct = run_json(&[
        "export",
        bundle_s,
        "--output",
        path_str(&direct_path),
        "--encoder",
        "software",
        "--renderer",
        "cpu",
    ]);
    assert_eq!(direct["segments_total"], 0);
    assert_eq!(direct["segments_reused"], 0);
    assert_eq!(direct["segments_encoded"], 0);
    assert_eq!(cache_entries(&bundle), 4);
}
