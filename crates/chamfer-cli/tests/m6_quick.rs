//! M6-14 `chamfer quick`: deterministic read-only `--plan`, then one command
//! from a rushes folder to a captioned, loudness-normalized vertical short with
//! aspect-ratio variants, a QC report, and a `quick_report.json` receipt.

use chamfer_cli::{try_execute_args, CliError};
use chamfer_time::TICKS_PER_SECOND;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(args: &[&str]) -> Result<String, CliError> {
    let mut full = vec!["chamfer".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    try_execute_args(full)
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

fn seeded_rushes(dir: &tempfile::TempDir) -> PathBuf {
    let rushes = dir.path().join("rushes");
    std::fs::create_dir_all(&rushes).expect("mkdir rushes");
    std::fs::write(rushes.join("take-01.mp4"), b"video placeholder").expect("write take-01");
    std::fs::write(rushes.join("take-02.mp4"), b"video placeholder 2").expect("write take-02");
    std::fs::write(rushes.join("music.wav"), b"audio placeholder").expect("write music");
    std::fs::write(rushes.join("brief.txt"), "One quick line about the cut.").expect("write brief");
    rushes
}

#[test]
fn quick_plan_is_deterministic_and_read_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rushes = seeded_rushes(&dir);
    let canonical_rushes = std::fs::canonicalize(&rushes).expect("canonical rushes");
    let rushes_str = path_str(&rushes);

    let args = [
        "quick",
        rushes_str,
        "--plan",
        "--name",
        "Demo Short",
        "--scale",
        "0.2",
    ];
    let first = run(&args).expect("quick plan");
    let second = run(&args).expect("quick plan again");
    assert_eq!(first, second, "quick --plan must be deterministic");
    let with_json = run(&[
        "--json",
        "quick",
        rushes_str,
        "--plan",
        "--name",
        "Demo Short",
        "--scale",
        "0.2",
    ])
    .expect("quick plan with --json");
    assert_eq!(
        first, with_json,
        "--plan prints the same JSON in both modes"
    );

    let plan: Value = serde_json::from_str(&first).expect("plan json");
    assert_eq!(plan["quick"], true);
    assert_eq!(plan["plan"], true);
    assert_eq!(plan["name"], "Demo Short");
    assert_eq!(plan["slug"], "demo-short");
    assert_eq!(plan["project"]["width"], 216);
    assert_eq!(plan["project"]["height"], 384);
    assert_eq!(plan["project"]["fps"], 30);
    assert_eq!(plan["project"]["scale"], 0.2);
    assert_eq!(plan["project"]["exists"], false);
    assert_eq!(
        PathBuf::from(plan["project"]["bundle"].as_str().expect("bundle")),
        canonical_rushes.join("quick-output/demo-short.chamfer")
    );

    assert!(plan["inputs"]["main_video"]
        .as_str()
        .expect("main video")
        .ends_with("take-01.mp4"));
    assert!(plan["inputs"]["music"]
        .as_str()
        .expect("music")
        .ends_with("music.wav"));
    assert_eq!(
        plan["inputs"]["videos"].as_array().expect("videos").len(),
        2
    );
    assert_eq!(plan["inputs"]["brief"]["source"], "rushes/brief.txt");
    assert!(plan["inputs"]["brief"]["chars"].as_u64().unwrap_or(0) > 0);

    let output_dir = canonical_rushes.join("quick-output");
    assert_eq!(
        PathBuf::from(plan["outputs"]["output_dir"].as_str().expect("output dir")),
        output_dir
    );
    assert_eq!(
        PathBuf::from(
            plan["outputs"]["vertical"]
                .as_str()
                .expect("vertical output")
        ),
        output_dir.join("demo-short-vertical.mp4")
    );
    let variants = plan["outputs"]["variants"]
        .as_array()
        .expect("variant outputs");
    let labels: Vec<&str> = variants
        .iter()
        .map(|variant| variant["label"].as_str().expect("label"))
        .collect();
    assert_eq!(labels, vec!["16x9", "1x1", "4x5"]);
    let sizes: Vec<(u64, u64)> = variants
        .iter()
        .map(|variant| {
            (
                variant["width"].as_u64().expect("width"),
                variant["height"].as_u64().expect("height"),
            )
        })
        .collect();
    assert_eq!(sizes, vec![(384, 216), (216, 216), (216, 270)]);
    assert_eq!(
        PathBuf::from(plan["outputs"]["captions"]["srt"].as_str().expect("srt")),
        output_dir.join("demo-short-vertical.srt")
    );
    assert_eq!(
        PathBuf::from(plan["outputs"]["captions"]["vtt"].as_str().expect("vtt")),
        output_dir.join("demo-short-vertical.vtt")
    );
    assert_eq!(
        PathBuf::from(plan["outputs"]["qc_report"].as_str().expect("qc")),
        output_dir.join("qc_report.json")
    );
    assert_eq!(
        PathBuf::from(plan["outputs"]["report"].as_str().expect("report")),
        output_dir.join("quick_report.json")
    );

    let steps = plan["steps"].as_array().expect("steps");
    let names: Vec<&str> = steps
        .iter()
        .map(|step| step["step"].as_str().expect("step name"))
        .collect();
    assert_eq!(
        names,
        vec![
            "create_bundle",
            "import_media",
            "analyze_rush",
            "build_shortform",
            "export_captions",
            "measure_loudness",
            "wait_for_renders",
            "run_qc",
            "write_report"
        ]
    );
    let tools: Vec<&str> = steps
        .iter()
        .filter_map(|step| step["tool"].as_str())
        .collect();
    assert_eq!(
        tools,
        vec![
            "media_import",
            "analysis_start",
            "recipe_run",
            "captions_export",
            "loudness_get",
            "job_status",
            "qc_report"
        ]
    );
    assert_eq!(steps[0]["tool"], Value::Null);
    assert_eq!(steps[8]["tool"], Value::Null);

    // `--plan` must not create the output folder, bundle, or report.
    assert!(
        !rushes.join("quick-output").exists(),
        "--plan must not write files"
    );

    // Duration is parsed with the shared CLI time parser.
    let timed = run(&["quick", rushes_str, "--plan", "--duration", "2s"]).expect("timed plan");
    let timed: Value = serde_json::from_str(&timed).expect("timed plan json");
    assert_eq!(
        timed["settings"]["duration_ticks"].as_i64().expect("ticks"),
        2 * TICKS_PER_SECOND
    );

    // Unknown presets are rejected before any work starts.
    let err = run(&["quick", rushes_str, "--plan", "--presets", "7:3"])
        .expect_err("unknown preset must fail");
    assert!(
        err.to_string().contains("unknown variant preset"),
        "unexpected error: {err}"
    );

    // Missing rushes folder is a structured not-found error.
    let missing = dir.path().join("does-not-exist");
    let err = run(&["quick", path_str(&missing), "--plan"]).expect_err("missing rushes");
    assert!(
        err.to_string().contains("not_found") || err.to_string().contains("does not exist"),
        "unexpected error: {err}"
    );
}

fn generate_fixture(rushes: &Path) {
    std::fs::create_dir_all(rushes).expect("mkdir rushes");
    let take = rushes.join("take-01.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=10:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1:sample_rate=48000",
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
            "-shortest",
            path_str(&take),
        ])
        .status()
        .expect("ffmpeg video");
    assert!(status.success(), "ffmpeg failed to generate take-01.mp4");
    let music = rushes.join("music.wav");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=220:duration=1:sample_rate=48000",
            "-ac",
            "2",
            "-c:a",
            "pcm_s16le",
            path_str(&music),
        ])
        .status()
        .expect("ffmpeg audio");
    assert!(status.success(), "ffmpeg failed to generate music.wav");
    std::fs::write(
        rushes.join("brief.txt"),
        "Hello quick world this is one command editing with captions and a clean vertical cut.",
    )
    .expect("write brief");
}

#[test]
fn quick_renders_vertical_variants_captions_qc_and_report() {
    if !ffmpeg_available() {
        eprintln!("skipping quick workflow: ffmpeg/ffprobe not found");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let rushes = dir.path().join("rushes");
    generate_fixture(&rushes);
    let canonical_rushes = std::fs::canonicalize(&rushes).expect("canonical rushes");
    let rushes_str = path_str(&rushes);

    let output = run(&[
        "--json",
        "quick",
        rushes_str,
        "--name",
        "Test Short",
        "--fps",
        "10",
        "--scale",
        "0.1",
        "--crf",
        "30",
        "--presets",
        "16:9,1:1",
    ])
    .expect("quick run");
    let report: Value = serde_json::from_str(&output).expect("quick report json");

    assert_eq!(report["quick"], true);
    assert_eq!(report["plan"], false);
    assert_eq!(report["ok"], true);
    assert_eq!(report["name"], "Test Short");
    assert_eq!(report["slug"], "test-short");
    assert_eq!(report["project"]["created"], true);
    assert_eq!(report["project"]["width"], 108);
    assert_eq!(report["project"]["height"], 192);
    assert_eq!(report["project"]["fps"], 10);
    assert_eq!(report["project"]["scale"], 0.1);
    assert!(report["project"]["main_asset_id"].is_string());
    assert!(report["project"]["music_asset_id"].is_string());
    assert!(report["project"]["revision"].as_u64().unwrap_or(0) > 0);
    assert_eq!(report["inputs"]["brief"]["source"], "rushes/brief.txt");

    let output_dir = canonical_rushes.join("quick-output");
    assert_eq!(
        PathBuf::from(report["project"]["bundle"].as_str().expect("bundle path")),
        output_dir.join("test-short.chamfer")
    );
    assert!(output_dir.join("test-short.chamfer").is_dir());

    // Vertical cut.
    let vertical = &report["outputs"]["vertical"];
    let vertical_path = PathBuf::from(vertical["path"].as_str().expect("vertical path"));
    assert_eq!(vertical_path, output_dir.join("test-short-vertical.mp4"));
    let vertical_meta = std::fs::metadata(&vertical_path).expect("vertical file");
    assert!(vertical_meta.len() > 0, "vertical cut must be non-empty");
    assert_eq!(vertical["bytes"].as_u64(), Some(vertical_meta.len()));
    assert_eq!(vertical["width"], 108);
    assert_eq!(vertical["height"], 192);
    assert!(vertical["frames"].as_u64().unwrap_or(0) > 0);

    // Aspect-ratio variants.
    let variants = report["outputs"]["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 2);
    let presets: Vec<&str> = variants
        .iter()
        .map(|variant| variant["preset"].as_str().expect("preset"))
        .collect();
    assert_eq!(presets, vec!["16:9", "1:1"]);
    let expected_sizes = [(192_u64, 108_u64), (108, 108)];
    for (variant, (width, height)) in variants.iter().zip(expected_sizes) {
        let path = PathBuf::from(variant["path"].as_str().expect("variant path"));
        assert!(
            path.starts_with(&output_dir),
            "variant outside output folder: {}",
            path.display()
        );
        let meta = std::fs::metadata(&path).expect("variant file");
        assert!(
            meta.len() > 0,
            "variant must be non-empty: {}",
            path.display()
        );
        assert_eq!(variant["bytes"].as_u64(), Some(meta.len()));
        assert_eq!(variant["width"], width);
        assert_eq!(variant["height"], height);
        assert_eq!(variant["role"], "variant");
    }
    assert!(output_dir.join("test-short-vertical-16x9.mp4").is_file());
    assert!(output_dir.join("test-short-vertical-1x1.mp4").is_file());

    // Captions exported as SRT and WebVTT.
    let captions = &report["outputs"]["captions"];
    let cue_count = captions["cue_count"].as_u64().expect("cue count");
    assert!(cue_count > 0, "brief text must produce caption cues");
    let srt_path = PathBuf::from(captions["srt"].as_str().expect("srt path"));
    let vtt_path = PathBuf::from(captions["vtt"].as_str().expect("vtt path"));
    let srt = std::fs::read_to_string(&srt_path).expect("read srt");
    let vtt = std::fs::read_to_string(&vtt_path).expect("read vtt");
    assert!(srt.contains("-->"), "srt should contain timed cues");
    assert!(
        srt.contains("Hello"),
        "srt should contain the brief words: {srt}"
    );
    assert!(vtt.starts_with("WEBVTT"), "vtt should start with WEBVTT");

    // Loudness measurement ran.
    assert!(
        report["loudness"]["integrated_lufs"].is_number(),
        "loudness measurement should succeed: {}",
        report["loudness"]
    );

    // QC passed with zero blocking errors and wrote qc_report.json.
    let qc = &report["outputs"]["qc"];
    assert_eq!(qc["passed"], true, "qc: {qc}");
    assert_eq!(qc["summary"]["errors"], 0, "qc: {qc}");
    let qc_path = PathBuf::from(qc["report_path"].as_str().expect("qc report path"));
    assert_eq!(qc_path, output_dir.join("qc_report.json"));
    let qc_doc: Value =
        serde_json::from_str(&std::fs::read_to_string(&qc_path).expect("read qc report"))
            .expect("qc json");
    assert_eq!(qc_doc["passed"], true);

    // quick_report.json matches the CLI JSON output exactly.
    let report_path = PathBuf::from(
        report["outputs"]["report"]
            .as_str()
            .expect("quick report path"),
    );
    assert_eq!(report_path, output_dir.join("quick_report.json"));
    let on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&report_path).expect("read report"))
            .expect("report json");
    assert_eq!(on_disk, report, "report file must match CLI --json output");

    // Every step is recorded in order and reports done.
    let steps = report["steps"].as_array().expect("steps");
    let names: Vec<&str> = steps
        .iter()
        .map(|step| step["step"].as_str().expect("step name"))
        .collect();
    assert_eq!(
        names,
        vec![
            "create_bundle",
            "import_media",
            "analyze_rush",
            "build_shortform",
            "export_captions",
            "measure_loudness",
            "wait_for_renders",
            "run_qc",
            "write_report"
        ]
    );
    for step in steps {
        assert_eq!(step["status"], "done", "step failed: {step}");
    }
    assert_eq!(steps[3]["recipe"], "shortform");
    assert_eq!(steps[3]["status"], "done");
    assert!(steps[3]["summary"]
        .as_str()
        .is_some_and(|summary| summary.contains("assembled")));
    assert_eq!(steps[4]["cue_count"], cue_count);
    assert_eq!(steps[6]["jobs"], 3);
    assert_eq!(steps[7]["errors"], 0);

    // Human output summarizes the same run when --json is not passed.
    let human_out = dir.path().join("human-output");
    let human = run(&[
        "quick",
        rushes_str,
        "--name",
        "Test Short",
        "--fps",
        "10",
        "--scale",
        "0.1",
        "--crf",
        "30",
        "--presets",
        "16:9,1:1",
        "--output-dir",
        path_str(&human_out),
    ])
    .expect("quick human run");
    assert!(
        human.contains("Quick short complete: Test Short"),
        "unexpected human output: {human}"
    );
    assert!(human.contains("variants: 2"), "human output: {human}");
    assert!(human.contains("passed=true"), "human output: {human}");
    assert!(human.contains("quick_report.json"), "human output: {human}");
    assert!(human_out.join("test-short-vertical.mp4").is_file());
}
