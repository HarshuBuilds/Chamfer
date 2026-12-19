use chamfer_cli::{try_execute_args, CliError};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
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

fn init_project(dir: &tempfile::TempDir, width: &str, height: &str) -> PathBuf {
    let bundle = dir.path().join("M1.chamfer");
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "M1",
        "--fps",
        "30",
        "--width",
        width,
        "--height",
        height,
    ])
    .expect("init");
    bundle
}

fn import_fake(dir: &tempfile::TempDir, bundle: &Path, name: &str, kind: &str) -> String {
    let file = dir.path().join(name);
    fs::write(&file, b"fake media bytes").expect("write");
    let json = run_json(&[
        "import",
        path_str(bundle),
        path_str(&file),
        "--duration",
        "20s",
        "--kind",
        kind,
    ]);
    json["asset"]["id"].as_str().expect("asset id").to_owned()
}

#[test]
fn m1_edit_commands_validate_and_update_project() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_project(&dir, "1920", "1080");
    let bundle_s = path_str(&bundle);
    let video = import_fake(&dir, &bundle, "one.mp4", "video");
    let audio = import_fake(&dir, &bundle, "music.wav", "audio");
    for (asset, start, duration, id) in [(&video, "0s", "10s", "c1"), (&video, "10s", "10s", "c2")]
    {
        run(&[
            "add-clip",
            bundle_s,
            "--track",
            "V1",
            "--asset",
            asset,
            "--start",
            start,
            "--duration",
            duration,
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
        &audio,
        "--start",
        "0s",
        "--duration",
        "20s",
        "--clip-id",
        "m1",
    ])
    .expect("add audio clip");

    // Effects: JSON params and key=value params.
    let fx = run_json(&[
        "effect-add",
        bundle_s,
        "--clip",
        "c1",
        "--kind",
        "brightness_contrast_saturation",
        "--params",
        r#"{"brightness":0.1,"contrast":0.2}"#,
    ]);
    assert_eq!(fx["effect"]["id"], "fx-1");
    assert_eq!(fx["effect"]["kind"], "brightness_contrast_saturation");
    assert_eq!(fx["effect"]["params"]["brightness"], 0.1);
    let fx = run_json(&[
        "effect-add",
        bundle_s,
        "--clip",
        "c1",
        "--kind",
        "transform",
        "--param",
        "scale=0.9",
        "--param",
        "translate_x=12",
    ]);
    assert_eq!(fx["effect"]["id"], "fx-2");
    assert_eq!(fx["effect"]["params"]["scale"], 0.9);
    let fx = run_json(&[
        "effect-add",
        bundle_s,
        "--clip",
        "m1",
        "--kind",
        "audio.gain",
        "--param",
        "gain_db=-6",
    ]);
    assert_eq!(fx["effect"]["kind"], "audio.gain");
    assert_eq!(fx["effect"]["params"]["gain_db"], -6.0);
    let fx = run_json(&[
        "effect-add",
        bundle_s,
        "--clip",
        "m1",
        "--kind",
        "audio.fades",
        "--param",
        "fade_in=1",
        "--param",
        "fade_out=2",
    ]);
    assert_eq!(fx["effect"]["kind"], "audio.fades");

    // Unknown kinds and invalid params are rejected before any op is applied.
    let revision_before = run_json(&["inspect", bundle_s])["revision"].clone();
    assert!(matches!(
        run(&["effect-add", bundle_s, "--clip", "c1", "--kind", "sparkle"]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&[
            "effect-add",
            bundle_s,
            "--clip",
            "c1",
            "--kind",
            "blur",
            "--param",
            "sigma=not-a-number"
        ]),
        Err(CliError::Usage(_))
    ));
    assert_eq!(
        run_json(&["inspect", bundle_s])["revision"],
        revision_before
    );

    // Transitions must sit at a cut between two clips.
    assert!(matches!(
        run(&[
            "transition-add",
            bundle_s,
            "--track",
            "V1",
            "--kind",
            "crossfade",
            "--at",
            "5s",
            "--duration",
            "1s"
        ]),
        Err(CliError::Usage(_))
    ));
    let tr = run_json(&[
        "transition-add",
        bundle_s,
        "--track",
        "V1",
        "--kind",
        "crossfade",
        "--at",
        "10s",
        "--duration",
        "1s",
        "--param",
        "direction=left",
    ]);
    assert_eq!(tr["transition"]["id"], "transition-1");
    assert_eq!(tr["transition"]["kind"], "crossfade");
    assert_eq!(tr["transition"]["at"], 10 * 254_016_000_000i64);
    assert_eq!(tr["transition"]["params"]["direction"], "left");
    assert!(matches!(
        run(&[
            "transition-add",
            bundle_s,
            "--track",
            "V1",
            "--kind",
            "wipe",
            "--at",
            "10s",
            "--duration",
            "1s"
        ]),
        Err(CliError::Usage(_))
    ));

    // Captions with karaoke style params.
    let cap = run_json(&[
        "caption-add",
        bundle_s,
        "--text",
        "HELLO WORLD",
        "--start",
        "0s",
        "--end",
        "20s",
        "--style",
        r#"{"preset":"karaoke"}"#,
        "--style-param",
        "font_size=0.07",
    ]);
    assert_eq!(cap["caption"]["id"], "cap-1");
    assert_eq!(cap["caption"]["style"]["preset"], "karaoke");
    assert_eq!(cap["caption"]["style"]["font_size"], 0.07);
    assert!(matches!(
        run(&[
            "caption-add",
            bundle_s,
            "--text",
            "bad",
            "--start",
            "5s",
            "--end",
            "2s"
        ]),
        Err(CliError::Usage(_))
    ));

    // Keyframes: timeline times are converted to clip-local times.
    let kf = run_json(&[
        "keyframe-add",
        bundle_s,
        "--clip",
        "c1",
        "--property",
        "opacity",
        "--time",
        "0s",
        "--value",
        "0",
        "--interpolation",
        "ease",
    ]);
    assert_eq!(kf["keyframe"]["id"], "key-1");
    assert_eq!(kf["keyframe"]["time"], 0);
    let kf = run_json(&[
        "keyframe-add",
        bundle_s,
        "--clip",
        "c1",
        "--property",
        "opacity",
        "--time",
        "10s",
        "--value",
        "1",
        "--interpolation",
        "bezier",
        "--bezier",
        "0.25,0.1,0.25,1",
    ]);
    assert_eq!(kf["keyframe"]["time"], 10 * 254_016_000_000i64);
    assert_eq!(kf["keyframe"]["interpolation"], "bezier");
    assert!(matches!(
        run(&[
            "keyframe-add",
            bundle_s,
            "--clip",
            "c1",
            "--property",
            "opacity",
            "--time",
            "11s",
            "--value",
            "1"
        ]),
        Err(CliError::Usage(_))
    ));

    // Track audio mute/solo.
    let muted = run_json(&["track-audio", bundle_s, "--track", "A1", "--mute"]);
    assert_eq!(muted["muted"], true);
    assert!(muted["solo"].is_null());
    let unmuted = run_json(&[
        "track-audio",
        bundle_s,
        "--track",
        "A1",
        "--unmute",
        "--solo",
    ]);
    assert_eq!(unmuted["muted"], false);
    assert_eq!(unmuted["solo"], true);
    assert!(matches!(
        run(&[
            "track-audio",
            bundle_s,
            "--track",
            "A1",
            "--mute",
            "--unmute"
        ]),
        Err(CliError::Usage(_))
    ));

    let inspect = run_json(&["inspect", bundle_s]);
    let project = &inspect["project"];
    assert_eq!(
        project["sequences"][0]["tracks"][0]["transitions"][0]["id"],
        "transition-1"
    );
    assert_eq!(project["captions"][0]["text"], "HELLO WORLD");
    assert_eq!(project["sequences"][0]["tracks"][1]["solo"], true);
    assert_eq!(
        project["sequences"][0]["tracks"][0]["clips"][0]["keyframes"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|output| output.status.success())
}

#[test]
fn m1_render_and_export_commands_work_with_real_media() {
    if !ffmpeg_available() {
        eprintln!("skipping CLI render/export test: ffmpeg not found");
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
            "sine=frequency=440:sample_rate=48000:duration=2",
            "-ac",
            "2",
        ])
        .arg(&tone)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success());

    let bundle = init_project(&dir, "160", "120");
    let bundle_s = path_str(&bundle);
    // Import probes real metadata automatically.
    let imported = run_json(&["import", bundle_s, path_str(&video)]);
    assert_eq!(imported["asset"]["kind"], "video");
    assert_eq!(imported["asset"]["duration"], 2 * 254_016_000_000i64);
    assert_eq!(imported["asset"]["width"], 160);
    assert_eq!(imported["asset"]["height"], 120);
    assert_eq!(imported["asset"]["frame_rate"]["num"], 30);
    assert_eq!(imported["asset"]["frame_rate"]["den"], 1);
    let imported_audio = run_json(&["import", bundle_s, path_str(&tone)]);
    assert_eq!(imported_audio["asset"]["kind"], "audio");
    assert_eq!(imported_audio["asset"]["sample_rate"], 48_000);
    assert_eq!(imported_audio["asset"]["channels"], 2);

    for (asset, start, duration, id) in
        [("asset-1", "0s", "1s", "c1"), ("asset-1", "1s", "1s", "c2")]
    {
        run(&[
            "add-clip",
            bundle_s,
            "--track",
            "V1",
            "--asset",
            asset,
            "--start",
            start,
            "--duration",
            duration,
            "--clip-id",
            id,
        ])
        .expect("add clip");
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
        "2s",
        "--clip-id",
        "music",
    ])
    .expect("add audio clip");
    run(&[
        "effect-add",
        bundle_s,
        "--clip",
        "c1",
        "--kind",
        "transform",
        "--param",
        "scale=0.9",
    ])
    .expect("effect");
    run(&[
        "effect-add",
        bundle_s,
        "--clip",
        "c1",
        "--kind",
        "brightness_contrast_saturation",
        "--param",
        "brightness=0.05",
    ])
    .expect("effect");
    run(&[
        "effect-add",
        bundle_s,
        "--clip",
        "music",
        "--kind",
        "audio.gain",
        "--param",
        "gain_db=-6",
    ])
    .expect("audio effect");
    run(&[
        "transition-add",
        bundle_s,
        "--track",
        "V1",
        "--kind",
        "crossfade",
        "--at",
        "1s",
        "--duration",
        "0.4s",
    ])
    .expect("transition");
    run(&[
        "caption-add",
        bundle_s,
        "--text",
        "HELLO WORLD",
        "--start",
        "0s",
        "--end",
        "2s",
        "--style-param",
        "preset=karaoke",
    ])
    .expect("caption");

    let frame_path = dir.path().join("frame.png");
    let frame = run_json(&[
        "render-frame",
        bundle_s,
        "--time",
        "0.5s",
        "--output",
        path_str(&frame_path),
    ]);
    assert_eq!(frame["width"], 160);
    assert_eq!(frame["height"], 120);
    assert_eq!(frame["ops"], 1);
    assert_eq!(frame["captions"], 1);
    let png_bytes = fs::read(&frame_path).expect("png");
    assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");

    let sheet_path = dir.path().join("sheet.png");
    let sheet = run_json(&[
        "contact-sheet",
        bundle_s,
        "--output",
        path_str(&sheet_path),
        "--count",
        "4",
        "--columns",
        "2",
        "--cell-width",
        "80",
    ]);
    assert_eq!(sheet["width"], 2 * 80 + 3 * 6);
    assert_eq!(sheet["height"], 2 * 60 + 3 * 6);
    assert!(sheet_path.exists());

    let out_path = dir.path().join("out.mp4");
    let export = run_json(&[
        "export",
        bundle_s,
        "--output",
        path_str(&out_path),
        "--crf",
        "20",
    ]);
    assert_eq!(export["frames"], 60);
    assert_eq!(export["width"], 160);
    assert_eq!(export["height"], 120);
    assert!(export["bytes"].as_u64().unwrap_or(0) > 1000);
    assert!(export["progress_events"].as_u64().unwrap_or(0) >= 60);
    assert!(out_path.exists());

    let chunk_path = dir.path().join("chunked.mp4");
    let export = run_json(&[
        "export",
        bundle_s,
        "--output",
        path_str(&chunk_path),
        "--chunk-frames",
        "25",
    ]);
    assert_eq!(export["frames"], 60);
    assert!(chunk_path.exists());

    // Range export plus kept audio WAV.
    let range_path = dir.path().join("range.mp4");
    let export = run_json(&[
        "export",
        bundle_s,
        "--output",
        path_str(&range_path),
        "--start",
        "0.5s",
        "--end",
        "1.5s",
        "--keep-audio",
    ]);
    assert_eq!(export["frames"], 30);
    assert!(range_path.exists());
    assert!(dir.path().join("range.wav").exists());
}
