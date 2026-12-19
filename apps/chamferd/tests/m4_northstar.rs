//! M4 north-star acceptance: rushes + brief + music become a captioned vertical
//! cut plus three aspect-ratio variants in one session.
//!
//! The 60-second gate profile is run by `scripts/demo-m4.ps1`. This automated
//! test uses the same code path with a short proxy duration and low scale so
//! the CPU export runs quickly in CI.

use chamfer_agent::demo::{run_m4_gate_demo, GateDemoOptions};
use serde_json::Value;
use std::process::Command;

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn probe_duration_seconds(path: &str) -> f64 {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            path,
        ])
        .output()
        .expect("ffprobe");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .expect("duration")
}

#[test]
fn m4_northstar_rushes_brief_music_to_vertical_cut_and_three_variants() {
    if !ffmpeg_available() {
        eprintln!("skipping M4 north-star test: ffmpeg/ffprobe not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let options = GateDemoOptions {
        root: dir.path().join("gate"),
        scale: 0.1,
        duration_secs: 2,
        fps: 5,
    };
    let report = run_m4_gate_demo(&options).expect("gate demo");

    // Inputs: a folder of rushes, a brief, and a music track.
    for rel in [
        "rushes/take-01.mp4",
        "rushes/take-02.mp4",
        "rushes/take-03.mp4",
        "brief.txt",
        "music.wav",
    ] {
        let path = options.root.join(rel);
        assert!(path.is_file(), "missing input {}", path.display());
    }
    assert_eq!(report["gate"], "M4 short-form workflows");

    // Analysis produced a transcript from the brief, scene cuts with thumbnails,
    // a beat grid, silence ranges, and stored subject hints.
    let main = &report["analysis"]["main"]["analyses"];
    assert_eq!(main["transcript"]["stored"], true);
    assert!(
        main["transcript"]["summary"]["word_count"]
            .as_u64()
            .unwrap_or(0)
            >= 8
    );
    assert_eq!(main["scenes"]["stored"], true);
    assert!(main["scenes"]["summary"]["cut_count"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(main["beats"]["stored"], true);
    assert_eq!(main["silence"]["stored"], true);
    assert_eq!(
        report["analysis"]["subjects"]["analyses"]["subjects"]["summary"]["hint_count"],
        1
    );
    assert_eq!(
        report["analysis"]["music"]["analyses"]["beats"]["stored"],
        true
    );

    // Captions: cues exported as both SRT and VTT with no reading-speed warnings.
    assert!(report["captions"]["cue_count"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(report["captions"]["srt_warnings"], Value::Array(vec![]));
    let srt =
        std::fs::read_to_string(options.root.join("output/shortform-vertical.srt")).expect("srt");
    let vtt =
        std::fs::read_to_string(options.root.join("output/shortform-vertical.vtt")).expect("vtt");
    assert!(srt.contains("-->"));
    assert!(vtt.starts_with("WEBVTT"));

    // One vertical cut plus exactly three aspect-ratio variants.
    let outputs = report["outputs"].as_array().expect("outputs");
    assert_eq!(
        outputs.len(),
        4,
        "vertical cut + three variants: {outputs:?}"
    );
    let expected = [
        ("shortform-vertical.mp4", 108u64, 192u64, "9:16"),
        ("shortform-vertical-16x9.mp4", 192, 108, "16:9"),
        ("shortform-vertical-1x1.mp4", 108, 108, "1:1"),
        ("shortform-vertical-4x5.mp4", 108, 136, "4:5"),
    ];
    for (name, width, height, label) in expected {
        let path = options.root.join("output").join(name);
        assert!(path.is_file(), "missing output {label}: {}", path.display());
        let output = outputs
            .iter()
            .find(|output| output["path"].as_str().is_some_and(|p| p.ends_with(name)))
            .unwrap_or_else(|| panic!("missing manifest output {name}"));
        assert_eq!(output["width"], width, "{label} width");
        assert_eq!(output["height"], height, "{label} height");
        assert!(output["bytes"].as_u64().unwrap_or(0) > 500, "{label} bytes");
        // Export normalized the audio to -14 LUFS with true peak under -1 dBTP.
        let lufs = output["integrated_lufs"].as_f64().unwrap();
        assert!((lufs + 14.0).abs() < 0.5, "{label} lufs {lufs}");
        let peak = output["true_peak_db"].as_f64().unwrap();
        assert!(peak <= -0.85, "{label} true peak {peak}");
        // Real container: ffprobe reports about two seconds for every output.
        let duration = probe_duration_seconds(path.to_str().unwrap());
        assert!((duration - 2.0).abs() < 0.35, "{label} duration {duration}");
    }

    // Project bundle is persisted with the shortform edits and music ducking.
    let bundle_project = chamfer_store::Bundle::open(options.root.join("Shortform.chamfer"))
        .expect("bundle")
        .project()
        .clone();
    let sequence = bundle_project.sequence().expect("sequence");
    let audio_tracks = sequence
        .tracks
        .iter()
        .filter(|track| track.kind == chamfer_model::TrackKind::Audio)
        .count();
    assert_eq!(audio_tracks, 2, "voice bus + music bus");
    let has_duck = sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .flat_map(|clip| clip.effects.iter())
        .any(|effect| effect.kind == "audio.duck");
    assert!(has_duck, "shortform must add sidechain ducking");
    assert!(!bundle_project.captions.is_empty());
    let manifest = options.root.join("output/manifest.json");
    assert!(manifest.is_file());
    let manifest_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest).expect("manifest")).expect("json");
    assert_eq!(manifest_json["outputs"].as_array().unwrap().len(), 4);
}
