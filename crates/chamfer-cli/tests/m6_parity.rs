//! M6-13 CLI parity: every agent tool is reachable from `chamfer tool`,
//! recipes run through the CLI, and typed workflow wrappers share the bus.

use chamfer_agent::mcp::TOOL_NAMES;
use chamfer_agent::recipes::RECIPES;
use chamfer_cli::{try_execute_args, CliError};
use serde_json::{json, Value};
use std::collections::BTreeSet;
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

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn init_small(dir: &tempfile::TempDir) -> PathBuf {
    let bundle = dir.path().join("Parity.chamfer");
    run(&[
        "init",
        path_str(&bundle),
        "--name",
        "Parity",
        "--fps",
        "10",
        "--width",
        "160",
        "--height",
        "90",
    ])
    .expect("init");
    bundle
}

#[test]
fn tool_and_recipe_catalog_matches_the_agent_surface() {
    let listed = run_json(&["tool", "list"]);
    assert_eq!(
        listed["count"].as_u64().expect("count"),
        TOOL_NAMES.len() as u64
    );
    let names: BTreeSet<String> = listed["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_owned())
        .collect();
    let expected: BTreeSet<String> = TOOL_NAMES.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(names, expected);
    for name in TOOL_NAMES {
        let schema = run_json(&["tool", "schema", name]);
        assert_eq!(schema["name"], *name);
        assert_eq!(schema["inputSchema"]["type"], "object", "schema for {name}");
        assert!(
            schema["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "missing description for {name}"
        );
    }
    let filtered = run_json(&["tool", "list", "--query", "caption"]);
    let filtered_names: Vec<&str> = filtered["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(filtered_names.contains(&"captions_export"));
    assert!(filtered_names.contains(&"captions_import"));

    let err = run(&["tool", "schema", "not_a_tool"]).expect_err("unknown tool must fail");
    assert!(err.to_string().contains("not found"), "unexpected: {err}");

    let recipes = run_json(&["recipe", "list"]);
    assert_eq!(
        recipes["count"].as_u64().expect("count"),
        RECIPES.len() as u64
    );
    let recipe_names: Vec<&str> = recipes["recipes"]
        .as_array()
        .expect("recipes")
        .iter()
        .filter_map(|recipe| recipe["name"].as_str())
        .collect();
    for name in RECIPES {
        assert!(recipe_names.contains(name), "missing recipe {name}");
    }
}

#[test]
fn every_tool_name_is_reachable_through_tool_call() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    for name in TOOL_NAMES {
        let result = run(&["tool", "call", path_str(&bundle), name, "--args", "{}"]);
        if let Err(err) = result {
            let message = err.to_string();
            assert!(
                !message.contains("unknown tool"),
                "tool '{name}' is not wired into the dispatcher: {message}"
            );
        }
    }
    let summary = run_json(&[
        "tool",
        "call",
        path_str(&bundle),
        "project_summary",
        "--args",
        "{}",
    ]);
    assert_eq!(summary["ok"], true);
    assert_eq!(summary["tool"], "project_summary");
    assert!(summary["revision"].as_u64().is_some());
    assert_eq!(summary["data"]["project"]["name"], "Parity");

    // Read-only mode can inspect but cannot run mutating tools.
    let read_only = run_json(&[
        "tool",
        "call",
        path_str(&bundle),
        "project_summary",
        "--mode",
        "read-only",
        "--args",
        "{}",
    ]);
    assert_eq!(read_only["ok"], true);
    let denied = run(&[
        "tool",
        "call",
        path_str(&bundle),
        "recipe_run",
        "--mode",
        "read-only",
        "--args",
        r#"{"recipe":"rough-cut"}"#,
    ])
    .expect_err("read-only actor must not run mutating recipes");
    assert!(
        denied.to_string().contains("forbidden") || denied.to_string().contains("read_only"),
        "unexpected denial: {denied}"
    );
}

#[test]
fn relink_wrapper_lists_missing_and_relinks_by_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let original = dir.path().join("original.mp4");
    std::fs::write(&original, b"not real media").expect("write media");
    let imported = run_json(&[
        "import",
        path_str(&bundle),
        path_str(&original),
        "--kind",
        "video",
        "--duration",
        "1s",
    ]);
    let asset_id = imported["asset"]["id"].as_str().expect("asset id");
    std::fs::remove_file(&original).expect("remove original");

    let missing = run_json(&["relink", path_str(&bundle)]);
    assert_eq!(missing["tool"], "media_relink");
    let missing_list = missing["data"]["missing"]
        .as_array()
        .expect("missing array");
    assert!(
        missing_list
            .iter()
            .any(|entry| entry["id"] == asset_id || entry["asset_id"] == asset_id),
        "missing list did not include {asset_id}: {missing}"
    );

    let replacement = dir.path().join("replacement.mp4");
    std::fs::write(&replacement, b"not real media either").expect("write replacement");
    let preview = run_json(&[
        "relink",
        path_str(&bundle),
        "--asset",
        asset_id,
        "--path",
        path_str(&replacement),
        "--dry-run",
    ]);
    assert_eq!(preview["data"]["dry_run"], true);
    assert_eq!(preview["data"]["applied"], false);
    assert_eq!(preview["data"]["resolved"][0]["asset_id"], asset_id);

    let applied = run_json(&[
        "relink",
        path_str(&bundle),
        "--asset",
        asset_id,
        "--path",
        path_str(&replacement),
    ]);
    assert_eq!(applied["data"]["applied"], true);
    assert_eq!(applied["data"]["resolved"][0]["asset_id"], asset_id);
    assert!(applied["data"]["missing"]
        .as_array()
        .expect("missing")
        .is_empty());

    let clean = run_json(&["relink", path_str(&bundle)]);
    assert!(clean["data"]["missing"]
        .as_array()
        .expect("missing")
        .is_empty());
}

#[test]
fn cli_workflow_runs_recipe_qc_export_variants_and_wrappers() {
    if !ffmpeg_available() {
        eprintln!("skipping CLI parity workflow: ffmpeg/ffprobe not found");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = init_small(&dir);
    let source = dir.path().join("source.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=10:duration=1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            path_str(&source),
        ])
        .status()
        .expect("ffmpeg video");
    assert!(status.success());
    let music = dir.path().join("music.wav");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1:sample_rate=48000",
            "-c:a",
            "pcm_s16le",
            path_str(&music),
        ])
        .status()
        .expect("ffmpeg audio");
    assert!(status.success());

    let video_import = run_json(&[
        "import",
        path_str(&bundle),
        path_str(&source),
        "--kind",
        "video",
        "--duration",
        "1s",
    ]);
    let video_id = video_import["asset"]["id"].as_str().expect("video id");
    let audio_import = run_json(&[
        "import",
        path_str(&bundle),
        path_str(&music),
        "--kind",
        "audio",
        "--duration",
        "1s",
    ]);
    let audio_id = audio_import["asset"]["id"].as_str().expect("audio id");

    // 1. Recipe (rough-cut) through the CLI with options from a file.
    let options_file = dir.path().join("rough-options.json");
    std::fs::write(
        &options_file,
        serde_json::to_string(&json!({
            "asset_id": video_id,
            "audio_asset_id": audio_id,
            "duration": "1s"
        }))
        .expect("options"),
    )
    .expect("write options");
    let rough = run_json(&[
        "recipe",
        "run",
        path_str(&bundle),
        "rough-cut",
        "--options-file",
        path_str(&options_file),
    ]);
    assert_eq!(rough["ok"], true);
    assert_eq!(rough["tool"], "recipe_run");
    assert_eq!(rough["data"]["applied"], true);
    assert_eq!(rough["data"]["verified"], true);
    assert_eq!(
        rough["data"]["receipts"]
            .as_array()
            .expect("receipts")
            .len(),
        1
    );
    assert!(rough["revision"].as_u64().unwrap_or(0) > 0);

    // 2. Recipe QC + export with --wait, then verify the job and file.
    let output = dir.path().join("deliver.mp4");
    let qc_options = json!({
        "output": output.display().to_string(),
        "crf": 30,
        "target_lufs": -14,
        "true_peak_db": -1
    })
    .to_string();
    let deliver = run_json(&[
        "recipe",
        "run",
        path_str(&bundle),
        "qc-deliver",
        "--options",
        &qc_options,
        "--wait",
    ]);
    assert_eq!(deliver["data"]["applied"], true, "deliver: {deliver}");
    assert_eq!(deliver["data"]["qc"]["passed"], true, "deliver: {deliver}");
    let job_id = deliver["data"]["render_job"]["job_id"]
        .as_str()
        .expect("render job id")
        .to_owned();
    assert_eq!(deliver["data"]["waited_jobs"][0]["id"], job_id);
    assert_eq!(deliver["data"]["waited_jobs"][0]["status"], "done");
    assert!(output.is_file());
    let metadata = std::fs::metadata(&output).expect("export metadata");
    assert!(metadata.len() > 0);

    let jobs = run_json(&["jobs", "list", path_str(&bundle)]);
    assert_eq!(jobs["tool"], "job_status");
    assert!(jobs["data"]["count"].as_u64().unwrap_or(0) >= 1);
    let job = run_json(&["jobs", "status", path_str(&bundle), &job_id]);
    assert_eq!(job["data"]["job"]["status"], "done");
    assert_eq!(job["data"]["job"]["id"], job_id);
    let waited = run_json(&["jobs", "wait", path_str(&bundle), &job_id]);
    assert_eq!(waited["data"]["job"]["status"], "done");

    let report = dir.path().join("verify-qc.json");
    let verified = run_json(&[
        "qc",
        path_str(&bundle),
        "--export",
        path_str(&output),
        "--report",
        path_str(&report),
    ]);
    assert_eq!(verified["passed"], true, "verify qc: {verified}");
    assert_eq!(verified["metrics"]["export"]["width"], 160);

    // 3. Typed loudness wrapper.
    let loudness = run_json(&[
        "loudness",
        path_str(&bundle),
        "--target-lufs",
        "-14",
        "--true-peak-db",
        "-1",
    ]);
    assert_eq!(loudness["tool"], "loudness_get");
    assert!(loudness["data"]["integrated_lufs"].is_number());
    assert!(!loudness["data"]["buses"]
        .as_array()
        .expect("buses")
        .is_empty());

    // 4. Typed variants wrapper with small scaled outputs and --wait.
    let variants_dir = dir.path().join("variants");
    let variants = run_json(&[
        "variants",
        path_str(&bundle),
        "--output-dir",
        path_str(&variants_dir),
        "--presets",
        "9:16,1:1",
        "--scale",
        "0.05",
        "--crf",
        "30",
        "--wait",
    ]);
    assert_eq!(variants["tool"], "render_variants");
    assert_eq!(variants["data"]["queued"], 2);
    let queued_jobs = variants["data"]["jobs"].as_array().expect("jobs");
    assert_eq!(queued_jobs.len(), 2);
    for (index, waited_job) in variants["data"]["waited_jobs"]
        .as_array()
        .expect("waited")
        .iter()
        .enumerate()
    {
        assert_eq!(waited_job["status"], "done", "variant job: {waited_job}");
        assert_eq!(waited_job["id"], queued_jobs[index]["job_id"]);
        let variant_path = queued_jobs[index]["output"]
            .as_str()
            .expect("variant output");
        assert!(Path::new(variant_path).is_file());
    }

    // 5. Typed captions import/export wrappers.
    let srt = dir.path().join("captions.srt");
    std::fs::write(&srt, "1\n00:00:00,100 --> 00:00:00,800\nHello parity\n").expect("write srt");
    let imported = run_json(&[
        "captions",
        "import",
        path_str(&bundle),
        path_str(&srt),
        "--style",
        "karaoke",
    ]);
    assert_eq!(imported["tool"], "captions_import");
    assert_eq!(imported["data"]["applied"], true);
    assert_eq!(imported["data"]["caption_count"], 1);
    let exported = run_json(&["captions", "export", path_str(&bundle), "--format", "srt"]);
    assert_eq!(exported["data"]["cue_count"], 1);
    assert!(exported["data"]["content"]
        .as_str()
        .unwrap_or_default()
        .contains("Hello parity"));
    let export_file = dir.path().join("captions-out.srt");
    let exported_file = run_json(&[
        "captions",
        "export",
        path_str(&bundle),
        "--output",
        path_str(&export_file),
    ]);
    let canonical_export = std::fs::canonicalize(&export_file).expect("canonical export path");
    assert_eq!(
        Path::new(
            exported_file["data"]["output"]
                .as_str()
                .expect("output path")
        ),
        canonical_export.as_path()
    );
    assert!(export_file.is_file());
    let human_export = run(&["captions", "export", path_str(&bundle)]).expect("human captions");
    assert!(human_export.contains("Hello parity"));

    // 6. Typed analysis wrappers: run, status, queue-only, cancel.
    let analysis = run_json(&[
        "analysis",
        "start",
        path_str(&bundle),
        "--asset",
        video_id,
        "--kinds",
        "transcript",
        "--text",
        "hello world",
    ]);
    assert_eq!(analysis["tool"], "analysis_start");
    assert_eq!(analysis["data"]["status"], "done");
    assert_eq!(analysis["data"]["analyses"]["transcript"]["stored"], true);
    let status = run_json(&["analysis", "status", path_str(&bundle)]);
    assert_eq!(status["tool"], "analysis_status");
    assert!(status["data"]["count"].as_u64().unwrap_or(0) >= 1);
    let queued = run_json(&[
        "analysis",
        "start",
        path_str(&bundle),
        "--asset",
        video_id,
        "--kinds",
        "transcript",
        "--text",
        "queued text",
        "--queue-only",
    ]);
    assert_eq!(queued["data"]["status"], "queued");
    let job_key = queued["data"]["jobs"]["transcript"]["job_key"]
        .as_str()
        .expect("analysis job key");
    let queued_status = run_json(&[
        "analysis",
        "status",
        path_str(&bundle),
        "--job-key",
        job_key,
    ]);
    assert_eq!(queued_status["data"]["job"]["status"], "queued");
    let cancelled = run_json(&[
        "analysis",
        "cancel",
        path_str(&bundle),
        "--job-key",
        job_key,
    ]);
    assert_eq!(cancelled["data"]["cancelled"], true);

    // 7. `tool call` with a JSON args file, plus a human `tool call` envelope.
    let args_file = dir.path().join("history-args.json");
    std::fs::write(&args_file, r#"{"limit": 2}"#).expect("write args");
    let history = run_json(&[
        "tool",
        "call",
        path_str(&bundle),
        "history_list",
        "--args-file",
        path_str(&args_file),
    ]);
    assert_eq!(history["ok"], true);
    assert_eq!(history["tool"], "history_list");
    assert!(history["data"]["batches"]
        .as_array()
        .is_some_and(|entries| !entries.is_empty()));
    let human_call = run(&[
        "tool",
        "call",
        path_str(&bundle),
        "project_summary",
        "--args",
        "{}",
    ])
    .expect("human tool call");
    let human_envelope: Value = serde_json::from_str(&human_call).expect("envelope json");
    assert_eq!(human_envelope["ok"], true);
    assert_eq!(human_envelope["tool"], "project_summary");
}
