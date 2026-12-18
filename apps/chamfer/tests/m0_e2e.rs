use chamfer_cli::otio::parse_otio;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn chamfer(bin: &str, args: &[&str], crash_at: Option<&str>) -> Output {
    let mut command = Command::new(bin);
    command.args(args);
    match crash_at {
        Some(point) => {
            command.env("CHAMFER_TEST_CRASH_AT", point);
        }
        None => {
            command.env_remove("CHAMFER_TEST_CRASH_AT");
        }
    }
    command.output().expect("chamfer binary should launch")
}

fn run_ok(bin: &str, args: &[&str]) -> String {
    let output = chamfer(bin, args, None);
    assert!(
        output.status.success(),
        "command {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("stdout is UTF-8")
}

fn run_json(bin: &str, args: &[&str]) -> Value {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let stdout = run_ok(bin, &full);
    serde_json::from_str(&stdout).expect("stdout is valid JSON")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("UTF-8 path")
}

#[test]
fn m0_cli_scenario_three_clips_split_trim_undo_redo_kill_reopen_otio() {
    let bin = env!("CARGO_BIN_EXE_chamfer");
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Gate.chamfer");
    let bundle_s = path_str(&bundle);
    let otio_path = dir.path().join("gate.otio");

    // Three dummy media files; M0 stores references only.
    let mut media = Vec::new();
    for name in ["one.mp4", "two.mp4", "three.mp4"] {
        let file = dir.path().join(name);
        fs::write(&file, format!("fake bytes for {name}")).unwrap();
        media.push(file);
    }

    // 1. Init and import.
    let init = run_ok(
        bin,
        &[
            "init", bundle_s, "--name", "M0 Gate", "--fps", "30", "--width", "1920", "--height",
            "1080",
        ],
    );
    assert!(init.contains("Initialized 'M0 Gate'"));
    for (index, file) in media.iter().enumerate() {
        let imported = run_json(
            bin,
            &[
                "import",
                bundle_s,
                path_str(file),
                "--duration",
                "20s",
                "--kind",
                "video",
                "--name",
                &format!("Source {}", index + 1),
            ],
        );
        assert_eq!(imported["asset"]["id"], format!("asset-{}", index + 1));
    }
    let probe = run_ok(bin, &["probe", bundle_s, "asset-1"]);
    assert!(probe.contains("Source 1"));

    // 2. Script a 3-clip cut on V1.
    let adds = [
        ("asset-1", "0s", "5s", "clip-1", "Clip One"),
        ("asset-2", "5s", "6s", "clip-2", "Clip Two"),
        ("asset-3", "11s", "4s", "clip-3", "Clip Three"),
    ];
    for (asset, start, duration, id, name) in adds {
        run_ok(
            bin,
            &[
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
                "--name",
                name,
            ],
        );
    }
    let three_clips = run_json(bin, &["inspect", bundle_s]);
    assert_eq!(three_clips["revision"], 6);
    assert_eq!(
        three_clips["project"]["sequences"][0]["tracks"][0]["clips"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // 3. Split clip-2 at 8s and trim clip-1 (in) and clip-3 (out).
    let split = run_json(bin, &["split", bundle_s, "--clip", "clip-2", "--at", "8s"]);
    assert_eq!(split["right_clip_id"], "clip-2-2");
    assert_eq!(split["revision"], 7);

    let trim_in = run_ok(
        bin,
        &["trim", bundle_s, "--clip", "clip-1", "--start", "1s"],
    );
    assert!(trim_in.contains("Trimmed clip 'clip-1'"));
    let trim_out = run_json(
        bin,
        &["trim", bundle_s, "--clip", "clip-3", "--duration", "3s"],
    );
    assert_eq!(trim_out["revision"], 9);

    let edited = run_json(bin, &["inspect", bundle_s]);
    assert_eq!(edited["revision"], 9);
    let edited_project = edited["project"].clone();
    let clips = edited["project"]["sequences"][0]["tracks"][0]["clips"]
        .as_array()
        .unwrap();
    assert_eq!(clips.len(), 4);
    let summary: Vec<(&str, i64, i64, i64)> = clips
        .iter()
        .map(|clip| {
            (
                clip["id"].as_str().unwrap(),
                clip["start"].as_i64().unwrap(),
                clip["duration"].as_i64().unwrap(),
                clip["source_start"].as_i64().unwrap(),
            )
        })
        .collect();
    let sec = 254_016_000_000i64;
    assert_eq!(
        summary,
        vec![
            ("clip-1", sec, 4 * sec, sec),
            ("clip-2", 5 * sec, 3 * sec, 0),
            ("clip-2-2", 8 * sec, 3 * sec, 3 * sec),
            ("clip-3", 11 * sec, 3 * sec, 0),
        ]
    );

    // 4. Undo both trims, then redo both.
    let undo_trim_out = run_json(bin, &["undo", bundle_s]);
    assert_eq!(undo_trim_out["receipt"]["action"], "undo");
    assert_eq!(undo_trim_out["revision"], 10);
    let undo_trim_in = run_json(bin, &["undo", bundle_s]);
    assert_eq!(undo_trim_in["revision"], 11);
    let after_undo = run_json(bin, &["inspect", bundle_s]);
    let after_undo_clips = after_undo["project"]["sequences"][0]["tracks"][0]["clips"]
        .as_array()
        .unwrap();
    assert_eq!(after_undo_clips[0]["start"], 0);
    assert_eq!(after_undo_clips[0]["duration"], 5 * sec);
    assert_eq!(after_undo_clips[3]["duration"], 4 * sec);

    let redo_trim_in = run_json(bin, &["redo", bundle_s]);
    assert_eq!(redo_trim_in["receipt"]["action"], "redo");
    assert_eq!(redo_trim_in["revision"], 12);
    let redo_trim_out = run_json(bin, &["redo", bundle_s]);
    assert_eq!(redo_trim_out["revision"], 13);
    let after_redo = run_json(bin, &["inspect", bundle_s]);
    assert_eq!(after_redo["project"], edited_project);

    // 5. Forced kill during the next save: the CLI process is killed after the
    // journal commit point, before the snapshot/oplog are finalized.
    let add_args = vec![
        "add-clip",
        bundle_s,
        "--track",
        "V1",
        "--asset",
        "asset-1",
        "--start",
        "20s",
        "--duration",
        "2s",
        "--name",
        "Crash Survivor",
        "--clip-id",
        "clip-4",
    ];
    let killed = chamfer(bin, &add_args, Some("after_journal"));
    assert!(
        !killed.status.success(),
        "process should be killed during save"
    );
    assert!(
        bundle.join("history/journal.json").is_file(),
        "crash journal should be present after the kill"
    );

    // Reopen through the CLI: journal replay must recover the committed batch.
    let recovered = run_json(bin, &["inspect", bundle_s]);
    assert_eq!(recovered["revision"], 14);
    let recovered_clips = recovered["project"]["sequences"][0]["tracks"][0]["clips"]
        .as_array()
        .unwrap();
    assert_eq!(recovered_clips.len(), 5);
    assert_eq!(recovered_clips[4]["id"], "clip-4");
    assert_eq!(recovered_clips[4]["name"], "Crash Survivor");
    assert_eq!(recovered_clips[4]["start"], 20 * sec);
    assert_eq!(recovered_clips[4]["duration"], 2 * sec);
    assert!(
        !bundle.join("history/journal.json").exists(),
        "recovery should clear the journal"
    );

    // History still works after recovery.
    let undo_crash = run_json(bin, &["undo", bundle_s]);
    assert_eq!(undo_crash["revision"], 15);
    let after_undo_crash = run_json(bin, &["inspect", bundle_s]);
    assert_eq!(
        after_undo_crash["project"]["sequences"][0]["tracks"][0]["clips"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let redo_crash = run_json(bin, &["redo", bundle_s]);
    assert_eq!(redo_crash["revision"], 16);
    let final_state = run_json(bin, &["inspect", bundle_s]);
    assert_eq!(final_state["project"], recovered["project"]);

    // 6. Export OTIO and verify tracks, clips, gaps, and ranges.
    let export_summary = run_json(
        bin,
        &["export-otio", bundle_s, "--output", path_str(&otio_path)],
    );
    assert_eq!(export_summary["track_count"], 3);
    assert_eq!(export_summary["clip_count"], 5);
    let otio_text = fs::read_to_string(&otio_path).unwrap();
    let otio_value: Value = serde_json::from_str(&otio_text).unwrap();
    assert_eq!(otio_value["OTIO_SCHEMA"], "Timeline.1");
    let parsed = parse_otio(&otio_value).expect("exported OTIO parses");
    assert_eq!(parsed.name, "M0 Gate");
    assert_eq!(parsed.tracks.len(), 3);
    let video = &parsed.tracks[0];
    assert_eq!(video.name, "V1");
    assert_eq!(video.kind, "Video");
    assert_eq!(video.clips.len(), 5);
    assert_eq!(
        video.gap_count, 2,
        "1s leading gap after trim-in plus 6s gap before clip-4"
    );
    let expected_frames = [
        ("Clip One", "clip-1", 30, 120),
        ("Clip Two", "clip-2", 150, 90),
        ("Clip Two", "clip-2-2", 240, 90),
        ("Clip Three", "clip-3", 330, 90),
        ("Crash Survivor", "clip-4", 600, 60),
    ];
    for (clip, (name, id, start, duration)) in video.clips.iter().zip(expected_frames) {
        assert_eq!(clip.name, name);
        assert_eq!(clip.clip_id.as_deref(), Some(id));
        assert_eq!(clip.start_frame, start, "{id} start");
        assert_eq!(clip.duration_frames, duration, "{id} duration");
    }

    // Exporting to stdout (no --output) yields the same OTIO document.
    let stdout_otio = run_ok(bin, &["export-otio", bundle_s]);
    let stdout_value: Value = serde_json::from_str(&stdout_otio).unwrap();
    assert_eq!(stdout_value, otio_value);
}
