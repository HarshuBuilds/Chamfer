use chamfer_cli::{try_execute_args, CliError};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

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

fn bundle_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("Demo.chamfer")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn init_project(dir: &tempfile::TempDir) -> PathBuf {
    let bundle = bundle_path(dir);
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "Demo",
        "--fps",
        "29.97",
    ])
    .expect("init succeeds");
    bundle
}

fn import_media(dir: &tempfile::TempDir, bundle: &Path, file_name: &str, duration: &str) -> String {
    let file = dir.path().join(file_name);
    fs::write(&file, b"fake media bytes").unwrap();
    let json = run_json(&[
        "import",
        path_str(bundle),
        path_str(&file),
        "--duration",
        duration,
        "--kind",
        "video",
    ]);
    json["asset"]["id"]
        .as_str()
        .expect("asset id is a string")
        .to_owned()
}

#[test]
fn init_and_inspect_have_human_and_json_output() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = bundle_path(&dir);
    let human = run(&[
        "init",
        path_str(&bundle),
        "--name",
        "Demo",
        "--fps",
        "29.97",
        "--width",
        "1080",
        "--height",
        "1920",
    ])
    .unwrap();
    assert!(human.contains("Initialized 'Demo'"));
    assert!(human.contains("30000/1001"));
    assert!(bundle.join("project.json").is_file());

    let human_inspect = run(&["inspect", path_str(&bundle)]).unwrap();
    assert!(human_inspect.contains("Project: Demo"));
    assert!(human_inspect.contains("Revision: 0"));
    assert!(human_inspect.contains("Track V1"));
    assert!(human_inspect.contains("Track A1"));
    assert!(human_inspect.contains("30000/1001"));

    let json = run_json(&["inspect", path_str(&bundle)]);
    assert_eq!(json["revision"], 0);
    assert_eq!(json["project"]["name"], "Demo");
    let sequence = &json["project"]["sequences"][0];
    assert_eq!(sequence["frame_rate"]["num"], 30000);
    assert_eq!(sequence["frame_rate"]["den"], 1001);
    assert_eq!(sequence["resolution"]["width"], 1080);
    assert_eq!(sequence["resolution"]["height"], 1920);
    assert_eq!(sequence["tracks"].as_array().unwrap().len(), 3);

    // Re-initializing an existing bundle is an error.
    assert!(matches!(
        run(&["init", path_str(&bundle)]),
        Err(CliError::Store(_))
    ));
    assert!(matches!(
        run(&[
            "init",
            path_str(&dir.path().join("x.chamfer")),
            "--width",
            "0"
        ]),
        Err(CliError::InvalidResolution)
    ));
    assert!(matches!(
        run(&[
            "init",
            path_str(&dir.path().join("y.chamfer")),
            "--fps",
            "nope"
        ]),
        Err(CliError::Time(_))
    ));
}

#[test]
fn import_and_probe_have_human_and_json_output() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = init_project(&dir);
    let media = dir.path().join("one.mp4");
    fs::write(&media, b"fake media").unwrap();

    let human = run(&[
        "import",
        path_str(&bundle),
        path_str(&media),
        "--name",
        "One",
        "--kind",
        "video",
        "--duration",
        "10s",
    ])
    .unwrap();
    assert!(human.contains("Imported asset 'One'"));
    assert!(human.contains("asset-1"));

    let json = run_json(&[
        "import",
        path_str(&bundle),
        path_str(&media),
        "--duration",
        "1500ms",
    ]);
    assert_eq!(json["asset"]["id"], "asset-2");
    assert_eq!(json["asset"]["kind"], "video");
    assert_eq!(json["asset"]["size_bytes"], 10);
    assert_eq!(json["revision"], 2);
    assert_eq!(json["receipt"]["action"], "apply");

    let human_probe = run(&["probe", path_str(&bundle), "asset-1"]).unwrap();
    assert!(human_probe.contains("Asset 'One'"));
    assert!(human_probe.contains("kind: video"));
    assert!(human_probe.contains("duration: 2540160000000 ticks"));

    let json_probe = run_json(&["probe", path_str(&bundle), "asset-1"]);
    assert_eq!(json_probe["registered"], true);
    assert_eq!(json_probe["asset"]["id"], "asset-1");
    assert_eq!(json_probe["asset"]["duration"], 2_540_160_000_000i64);

    // Probe by asset path also matches the registered asset.
    let json_by_name = run_json(&["probe", path_str(&bundle), "One"]);
    assert_eq!(json_by_name["asset"]["id"], "asset-1");

    // Probing an unregistered file returns basic metadata without registering it.
    let loose = dir.path().join("loose.wav");
    fs::write(&loose, b"12345").unwrap();
    let human_loose = run(&["probe", path_str(&bundle), path_str(&loose)]).unwrap();
    assert!(human_loose.contains("Unregistered file"));
    let json_loose = run_json(&["probe", path_str(&bundle), path_str(&loose)]);
    assert_eq!(json_loose["registered"], false);
    assert_eq!(json_loose["kind"], "audio");
    assert_eq!(json_loose["size_bytes"], 5);
    assert!(
        run_json(&["inspect", path_str(&bundle)])["project"]["assets"]
            .as_array()
            .unwrap()
            .len()
            == 2
    );

    // Unknown targets return a clear not-found error.
    assert!(matches!(
        run(&["probe", path_str(&bundle), "missing.mp4"]),
        Err(CliError::NotFound(_))
    ));
    assert!(matches!(
        run(&[
            "import",
            path_str(&bundle),
            path_str(&media),
            "--kind",
            "hologram"
        ]),
        Err(CliError::InvalidAssetKind(_))
    ));
}

#[test]
fn add_clip_split_trim_undo_redo_human_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = init_project(&dir);
    let asset_id = import_media(&dir, &bundle, "one.mp4", "20s");
    let second_asset = import_media(&dir, &bundle, "two.mp4", "20s");

    // Human add-clip.
    let human_add = run(&[
        "add-clip",
        path_str(&bundle),
        "--track",
        "V1",
        "--asset",
        &asset_id,
        "--start",
        "0s",
        "--duration",
        "10s",
        "--name",
        "First",
    ])
    .unwrap();
    assert!(human_add.contains("Added clip 'First'"));
    assert!(human_add.contains("revision"));
    assert!(human_add.contains("add_clip clip-1 on V1"));

    // JSON add-clip with explicit clip id.
    let json_add = run_json(&[
        "add-clip",
        path_str(&bundle),
        "--track",
        "V1",
        "--asset",
        &second_asset,
        "--start",
        "10s",
        "--duration",
        "10s",
        "--clip-id",
        "clip-2",
    ]);
    assert_eq!(json_add["clip_id"], "clip-2");
    assert_eq!(json_add["track_id"], "V1");
    assert_eq!(json_add["clip"]["asset_id"], "asset-2");
    assert_eq!(json_add["revision"], 4);

    // Split human / JSON and verify ranges.
    let human_split = run(&["split", path_str(&bundle), "--clip", "clip-1", "--at", "4s"]).unwrap();
    assert!(human_split.contains("Split clip 'clip-1'"));
    assert!(human_split.contains("clip-1-2"));

    let json_split = run_json(&[
        "split",
        path_str(&bundle),
        "--clip",
        "clip-2",
        "--at",
        "15s",
        "--right-id",
        "clip-2b",
    ]);
    assert_eq!(json_split["right_clip_id"], "clip-2b");
    assert_eq!(json_split["at_ticks"], 15 * 254_016_000_000i64);
    assert_eq!(json_split["revision"], 6);

    // Trim human (start-only keeps the original end and advances source in).
    let human_trim = run(&[
        "trim",
        path_str(&bundle),
        "--clip",
        "clip-1",
        "--start",
        "1s",
    ])
    .unwrap();
    assert!(human_trim.contains("Trimmed clip 'clip-1'"));
    assert!(human_trim.contains("source_in"));

    // Trim JSON with duration.
    let json_trim = run_json(&[
        "trim",
        path_str(&bundle),
        "--clip",
        "clip-1-2",
        "--duration",
        "2s",
    ]);
    assert_eq!(json_trim["clip_id"], "clip-1-2");
    assert_eq!(json_trim["duration_ticks"], 2 * 254_016_000_000i64);
    assert_eq!(json_trim["revision"], 8);

    let state = run_json(&["inspect", path_str(&bundle)]);
    assert_eq!(state["revision"], 8);
    let clips = state["project"]["sequences"][0]["tracks"][0]["clips"]
        .as_array()
        .unwrap();
    assert_eq!(clips.len(), 4);
    let first = &clips[0];
    assert_eq!(first["id"], "clip-1");
    assert_eq!(first["start"], 254_016_000_000i64);
    assert_eq!(first["duration"], 3 * 254_016_000_000i64);
    assert_eq!(first["source_start"], 254_016_000_000i64);
    let second = &clips[1];
    assert_eq!(second["id"], "clip-1-2");
    assert_eq!(second["duration"], 2 * 254_016_000_000i64);
    assert_eq!(second["source_start"], 4 * 254_016_000_000i64);

    // Undo / redo human and JSON.
    let human_undo = run(&["undo", path_str(&bundle)]).unwrap();
    assert!(human_undo.starts_with("undo "));
    assert!(human_undo.contains("op(s): revision 8 -> 9"));
    let json_undo = run_json(&["undo", path_str(&bundle)]);
    assert_eq!(json_undo["receipt"]["action"], "undo");
    assert_eq!(json_undo["revision"], 10);
    let undone = run_json(&["inspect", path_str(&bundle)]);
    let undone_clips = undone["project"]["sequences"][0]["tracks"][0]["clips"]
        .as_array()
        .unwrap();
    assert_eq!(undone_clips[1]["duration"], 6 * 254_016_000_000i64);

    let human_redo = run(&["redo", path_str(&bundle)]).unwrap();
    assert!(human_redo.contains("redo 1 op(s)"));
    let json_redo = run_json(&["redo", path_str(&bundle)]);
    assert_eq!(json_redo["receipt"]["action"], "redo");
    assert_eq!(json_redo["revision"], 12);
    let redone = run_json(&["inspect", path_str(&bundle)]);
    assert_eq!(
        redone["project"]["sequences"][0]["tracks"][0]["clips"][1]["duration"],
        2 * 254_016_000_000i64
    );

    // Undo through the remaining history (all edits but the two imports), then
    // confirm undo is exhausted and redo works again.
    for _ in 0..8 {
        run(&["undo", path_str(&bundle)]).unwrap();
    }
    let empty = run_json(&["inspect", path_str(&bundle)]);
    assert!(empty["project"]["sequences"][0]["tracks"][0]["clips"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(matches!(
        run(&["undo", path_str(&bundle)]),
        Err(CliError::Ops(_))
    ));
    assert!(run(&["redo", path_str(&bundle)]).is_ok());
}

#[test]
fn trim_end_and_source_options_and_overlap_policies() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = init_project(&dir);
    let asset_id = import_media(&dir, &bundle, "one.mp4", "30s");
    run(&[
        "add-clip",
        path_str(&bundle),
        "--track",
        "V1",
        "--asset",
        &asset_id,
        "--start",
        "0s",
        "--duration",
        "10s",
        "--clip-id",
        "clip-1",
    ])
    .unwrap();
    let trimmed = run_json(&[
        "trim",
        path_str(&bundle),
        "--clip",
        "clip-1",
        "--end",
        "6s",
        "--source-start",
        "2s",
    ]);
    assert_eq!(trimmed["duration_ticks"], 6 * 254_016_000_000i64);
    assert_eq!(trimmed["source_start_ticks"], 2 * 254_016_000_000i64);

    assert!(matches!(
        run(&[
            "trim",
            path_str(&bundle),
            "--clip",
            "clip-1",
            "--duration",
            "2s",
            "--end",
            "5s"
        ]),
        Err(CliError::Usage(_))
    ));
    assert!(matches!(
        run(&["trim", path_str(&bundle), "--clip", "clip-1", "--end", "0s"]),
        Err(CliError::InvalidTime(_))
    ));

    // Overlap policy push via CLI.
    let pushed = run_json(&[
        "add-clip",
        path_str(&bundle),
        "--track",
        "V1",
        "--asset",
        &asset_id,
        "--start",
        "2s",
        "--duration",
        "2s",
        "--overlap",
        "push",
        "--clip-id",
        "clip-new",
    ]);
    assert_eq!(pushed["revision"], 4);
    let state = run_json(&["inspect", path_str(&bundle)]);
    let clips = state["project"]["sequences"][0]["tracks"][0]["clips"]
        .as_array()
        .unwrap();
    assert_eq!(clips[0]["id"], "clip-new");
    assert_eq!(clips[1]["id"], "clip-1");
    assert_eq!(clips[1]["start"], 4 * 254_016_000_000i64);

    // Decoding and reject path.
    assert!(matches!(
        run(&[
            "add-clip",
            path_str(&bundle),
            "--track",
            "V1",
            "--asset",
            &asset_id,
            "--start",
            "5s",
            "--duration",
            "1s"
        ]),
        Err(CliError::Ops(_))
    ));
    assert!(matches!(
        run(&[
            "add-clip",
            path_str(&bundle),
            "--track",
            "V9",
            "--asset",
            &asset_id,
            "--start",
            "20s",
            "--duration",
            "1s"
        ]),
        Err(CliError::TrackNotFound(_))
    ));
    assert!(matches!(
        run(&[
            "split",
            path_str(&bundle),
            "--clip",
            "missing",
            "--at",
            "1s"
        ]),
        Err(CliError::ClipNotFound(_))
    ));
}

#[test]
fn human_output_has_no_json_only_wrappers_and_json_is_parseable_for_every_command() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = init_project(&dir);
    let asset_id = import_media(&dir, &bundle, "one.mp4", "20s");
    run(&[
        "add-clip",
        path_str(&bundle),
        "--track",
        "V1",
        "--asset",
        &asset_id,
        "--start",
        "0s",
        "--duration",
        "8s",
        "--clip-id",
        "clip-1",
    ])
    .unwrap();
    let commands: Vec<Vec<&str>> = vec![
        vec!["inspect", path_str(&bundle)],
        vec!["probe", path_str(&bundle), "asset-1"],
    ];
    for command in commands {
        let human = run(&command).unwrap();
        assert!(!human.trim().is_empty(), "human output for {command:?}");
        let mut json_args = vec!["--json"];
        json_args.extend(command.iter().copied());
        let json_output = run(&json_args).unwrap();
        let parsed: Value = serde_json::from_str(&json_output).unwrap();
        assert!(
            parsed.is_object() || parsed.is_null(),
            "json for {command:?}"
        );
    }
    // Mutating commands emit human and JSON output in their own tests above;
    // verify the JSON envelope for split/trim/undo/redo here as well.
    let split_json = run_json(&["split", path_str(&bundle), "--clip", "clip-1", "--at", "4s"]);
    assert!(split_json["receipt"].is_object());
    let trim_json = run_json(&[
        "trim",
        path_str(&bundle),
        "--clip",
        "clip-1",
        "--duration",
        "2s",
    ]);
    assert!(trim_json["receipt"].is_object());
    let undo_human = run(&["undo", path_str(&bundle)]).unwrap();
    assert!(!undo_human.trim().is_empty());
    let redo_json = run_json(&["redo", path_str(&bundle)]);
    assert!(redo_json["receipt"].is_object());
}
