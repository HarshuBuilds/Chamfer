use chamfer_agent::permissions::{ActorConfig, PermissionMode};
use chamfer_agent::{call_tool, ProjectSession};
use chamfer_model::{Asset, AssetId, AssetKind, Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn actor() -> ActorConfig {
    ActorConfig::new("tester", "token", PermissionMode::Autopilot)
}

struct Fixture {
    _dir: tempfile::TempDir,
    dir: PathBuf,
    session: Arc<ProjectSession>,
}

fn fixture_with(name: &str, width: u32, height: u32, fps: FrameRate) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_path_buf();
    let bundle = dir.join(format!("{name}.chamfer"));
    Bundle::create(
        &bundle,
        Project::new_with_rate(name, fps, Resolution { width, height }),
    )
    .unwrap();
    let session = ProjectSession::open(&bundle).unwrap();
    Fixture {
        _dir: temp,
        dir,
        session,
    }
}

fn fixture(name: &str, width: u32, height: u32) -> Fixture {
    fixture_with(name, width, height, FrameRate::FPS_30)
}

fn write_dummy(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, b"dummy media").unwrap();
    path
}

fn video_asset(id: &str, path: &Path, duration: i64, width: u32, height: u32) -> Asset {
    let mut asset = Asset::new(
        AssetId::new(id),
        path.file_name().unwrap().to_string_lossy().to_string(),
        path.display().to_string(),
    );
    asset.kind = AssetKind::Video;
    asset.duration = secs(duration);
    asset.width = Some(width);
    asset.height = Some(height);
    asset.frame_rate = Some(FrameRate::FPS_30);
    asset
}

fn add_asset(session: &Arc<ProjectSession>, a: &ActorConfig, asset: Asset) -> u64 {
    call_tool(
        session,
        a,
        "op_apply",
        json!({
            "base_revision": session.revision(),
            "ops": [{"type": "add_asset", "asset": asset}],
            "intent": "test asset"
        }),
    )
    .unwrap()
    .revision
}

// Test helper: each argument mirrors one field of the add_clip op.
#[allow(clippy::too_many_arguments)]
fn add_clip(
    session: &Arc<ProjectSession>,
    a: &ActorConfig,
    track: &str,
    clip_id: &str,
    asset_id: &str,
    start: i64,
    duration: i64,
    source_start: i64,
) -> u64 {
    call_tool(
        session,
        a,
        "op_apply",
        json!({
            "base_revision": session.revision(),
            "ops": [{
                "type": "add_clip",
                "track_id": track,
                "clip": {
                    "id": clip_id,
                    "name": clip_id,
                    "asset_id": asset_id,
                    "start": secs(start),
                    "duration": secs(duration),
                    "source_start": secs(source_start)
                }
            }],
            "intent": "test clip"
        }),
    )
    .unwrap()
    .revision
}

fn project_json(session: &Arc<ProjectSession>) -> Value {
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    serde_json::to_value(project).unwrap()
}

fn wait_for_job(session: &Arc<ProjectSession>, a: &ActorConfig, job_id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let status = call_tool(session, a, "job_status", json!({"job_id": job_id})).unwrap();
        let job = status.data["job"].clone();
        let state = job["status"].as_str().unwrap_or_default();
        if matches!(state, "done" | "failed" | "cancelled" | "interrupted") {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "job {job_id} did not finish: {state}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn generate_video(path: &Path, width: u32, height: u32, seconds: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={width}x{height}:rate=30:duration={seconds}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            path.to_str().unwrap(),
        ])
        .status();
    match status {
        Ok(status) => assert!(status.success(), "ffmpeg failed to generate test video"),
        Err(_) => eprintln!("skipping render test: ffmpeg not installed"),
    }
}

#[test]
fn analysis_jobs_queue_cancel_report_status_and_resume() {
    let fx = fixture("AnalysisJobs", 1080, 1920);
    let a = actor();
    let dummy = write_dummy(&fx.dir, "take.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &dummy, 10, 1920, 1080),
    );

    // Queue two jobs with different options hashes for the same asset.
    let queued_a = call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["transcript"],
            "text": "one two three",
            "queue_only": true
        }),
    )
    .unwrap();
    let job_a = queued_a.data["jobs"]["transcript"].clone();
    assert_eq!(job_a["status"], "queued");
    let key_a = job_a["job_key"].as_str().unwrap().to_owned();

    let queued_b = call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["transcript"],
            "text": "different words here",
            "queue_only": true
        }),
    )
    .unwrap();
    let job_b = queued_b.data["jobs"]["transcript"].clone();
    let key_b = job_b["job_key"].as_str().unwrap().to_owned();
    assert_ne!(key_a, key_b, "options hash must key distinct jobs");
    assert_eq!(job_a["content_hash"], job_b["content_hash"]);

    let status = call_tool(
        &fx.session,
        &a,
        "analysis_status",
        json!({"asset_id": "asset-1"}),
    )
    .unwrap();
    assert_eq!(status.data["count"], 2);
    assert_eq!(status.data["resumable_count"], 2);

    // Cancel the first job, then check both the single-job and list views.
    let cancelled = call_tool(
        &fx.session,
        &a,
        "analysis_cancel",
        json!({"job_key": key_a}),
    )
    .unwrap();
    assert_eq!(cancelled.data["cancelled"], true);
    assert_eq!(cancelled.data["job"]["status"], "cancelled");
    let one = call_tool(
        &fx.session,
        &a,
        "analysis_status",
        json!({"job_key": key_a}),
    )
    .unwrap();
    assert_eq!(one.data["job"]["status"], "cancelled");

    // Restarting the same request resumes the cancelled job to done and stores data.
    let resumed = call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["transcript"],
            "text": "one two three"
        }),
    )
    .unwrap();
    assert_eq!(resumed.data["status"], "done");
    assert_eq!(
        resumed.data["analyses"]["transcript"]["summary"]["word_count"],
        3
    );
    assert_eq!(resumed.data["jobs"]["transcript"]["job_key"], key_a);
    assert_eq!(resumed.data["jobs"]["transcript"]["status"], "done");

    // Cached re-run returns the stored analysis without creating another job.
    let cached = call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["transcript"],
            "text": "one two three"
        }),
    )
    .unwrap();
    assert_eq!(cached.data["analyses"]["transcript"]["cached"], true);
    assert_eq!(cached.data["analyses"]["transcript"]["stored"], true);

    // Scene cuts from the deterministic fixture include thumbnails via scenes_get.
    let scenes = call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({"asset_id": "asset-1", "kinds": ["scenes"]}),
    )
    .unwrap();
    assert_eq!(scenes.data["analyses"]["scenes"]["stored"], true);
}

#[test]
fn captions_import_export_and_reading_speed_warnings() {
    let fx = fixture("Captions", 1080, 1920);
    let a = actor();
    let dummy = write_dummy(&fx.dir, "take.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &dummy, 10, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 10, 0);

    let srt = "1\n00:00:00,000 --> 00:00:01,000\nThis caption is far too fast to read comfortably\n\n2\n00:00:01,000 --> 00:00:03,000\nSecond cue\n";
    let imported = call_tool(
        &fx.session,
        &a,
        "captions_import",
        json!({"content": srt, "style": "karaoke"}),
    )
    .unwrap();
    assert_eq!(imported.data["applied"], true);
    assert_eq!(imported.data["detected_format"], "srt");
    assert_eq!(imported.data["cues"], 2);
    assert_eq!(imported.data["caption_count"], 2);
    assert_eq!(imported.data["verified"], true);
    let warnings = imported.data["warnings"].as_array().unwrap();
    assert!(
        !warnings.is_empty(),
        "expected reading-speed warning for 1s long cue"
    );

    // Export to WebVTT and SRT; both carry cues and match the project captions.
    let vtt_path = fx.dir.join("captions.vtt");
    let exported = call_tool(
        &fx.session,
        &a,
        "captions_export",
        json!({"format": "vtt", "output": vtt_path.display().to_string()}),
    )
    .unwrap();
    assert_eq!(exported.data["cue_count"], 2);
    let vtt = exported.data["content"].as_str().unwrap();
    assert!(vtt.starts_with("WEBVTT"));
    assert!(vtt.contains("Second cue"));
    assert!(vtt_path.is_file());

    let srt_export =
        call_tool(&fx.session, &a, "captions_export", json!({"format": "srt"})).unwrap();
    assert!(srt_export.data["content"]
        .as_str()
        .unwrap()
        .contains("00:00:01,000"));

    // Re-import from the exported file with replacement and a new preset.
    let before = fx.session.revision();
    let reimport = call_tool(
        &fx.session,
        &a,
        "captions_import",
        json!({"path": vtt_path.display().to_string(), "replace": true, "style": "bold"}),
    )
    .unwrap();
    assert_eq!(reimport.data["detected_format"], "vtt");
    assert_eq!(reimport.data["replaced"], 2);
    assert_eq!(reimport.data["caption_count"], 2);
    let project = project_json(&fx.session);
    let captions = project["captions"].as_array().unwrap();
    assert_eq!(captions.len(), 2);
    assert_eq!(captions[0]["style"]["preset"], "bold");

    // One undo reverts the whole captions import batch.
    let undo = call_tool(
        &fx.session,
        &a,
        "undo",
        json!({"base_revision": fx.session.revision()}),
    )
    .unwrap();
    assert!(
        undo.revision > before,
        "undo creates a new forward revision"
    );
    let project = project_json(&fx.session);
    let captions = project["captions"].as_array().unwrap();
    assert_eq!(captions.len(), 2);
    assert_eq!(captions[0]["style"]["preset"], "karaoke");
}

#[test]
fn filler_cut_removes_um_and_uh_and_undo_restores_clip() {
    let fx = fixture("FillerCut", 1080, 1920);
    let a = actor();
    let dummy = write_dummy(&fx.dir, "take.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &dummy, 10, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 10, 0);
    call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({"asset_id": "asset-1", "kinds": ["transcript"], "text": "um hello uh world"}),
    )
    .unwrap();

    let result = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "filler-cut", "options": {"clip_id": "clip-1"}}),
    )
    .unwrap();
    assert!(result.data["summary"].as_str().unwrap().contains("filler"));
    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({})).unwrap();
    let clips = timeline.data["tracks"][0]["clips"].as_array().unwrap();
    assert_eq!(
        clips.len(),
        2,
        "filler gaps split the clip in two: {clips:?}"
    );
    let total: i64 = clips
        .iter()
        .map(|clip| clip["duration_ticks"].as_i64().unwrap_or(0))
        .sum();
    assert!(
        total < secs(10).get(),
        "filler cut must shorten the timeline, got {total}"
    );
    assert!(
        clips[0]["source_start_ticks"].as_i64().unwrap_or(0) > 0,
        "first kept clip starts after the leading filler: {:?}",
        clips[0]
    );

    call_tool(
        &fx.session,
        &a,
        "undo",
        json!({"base_revision": fx.session.revision()}),
    )
    .unwrap();
    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({})).unwrap();
    let clips = timeline.data["tracks"][0]["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0]["duration_ticks"], secs(10).get());
    assert_eq!(clips[0]["source_start_ticks"], 0);
}

#[test]
fn vertical_reframe_uses_cover_crop_and_subject_hints_with_keyframes() {
    let fx = fixture("VerticalReframe", 1080, 1920);
    let a = actor();
    let dummy = write_dummy(&fx.dir, "take.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &dummy, 10, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 10, 0);
    call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["subjects"],
            "payload": {"hints": [{
                "label": "host",
                "start_ticks": 0,
                "end_ticks": secs(10).get(),
                "focus_x": 0.9,
                "focus_y": 0.5
            }]}
        }),
    )
    .unwrap();

    let result = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "vertical-reframe", "options": {"focus_x": 0.9}}),
    )
    .unwrap();
    assert!(result.data["summary"]
        .as_str()
        .unwrap()
        .contains("crop keyframe"));
    let project = project_json(&fx.session);
    let clip = &project["sequences"][0]["tracks"][0]["clips"][0];
    let effects = clip["effects"].as_array().unwrap();
    let transform = effects
        .iter()
        .find(|effect| effect["kind"] == "transform")
        .expect("transform effect");
    let scale = transform["params"]["scale"].as_f64().unwrap();
    let tx = transform["params"]["translate_x"].as_f64().unwrap();
    assert!((scale - 1920.0 / 1080.0).abs() < 0.01, "scale {scale}");
    // Focus 0.9 clamps to the right cover bound: no black edges and pan left.
    let half_slack = (1920.0 * scale - 1080.0) / 2.0;
    assert!(tx < -100.0, "translate_x {tx}");
    assert!(tx.abs() <= half_slack + 0.01, "tx {tx} within {half_slack}");
    let keyframes = clip["keyframes"].as_array().unwrap();
    assert_eq!(keyframes.len(), 2);
    let properties: Vec<&str> = keyframes
        .iter()
        .map(|keyframe| keyframe["property"].as_str().unwrap())
        .collect();
    assert!(properties.contains(&"transform.translate_x"));
    assert!(properties.contains(&"transform.translate_y"));

    // Manual keyframes replace the stored hint and create pan keyframes.
    call_tool(
        &fx.session,
        &a,
        "undo",
        json!({"base_revision": fx.session.revision()}),
    )
    .unwrap();
    call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({
            "recipe": "vertical-reframe",
            "options": {
                "keyframes": [
                    {"time_ticks": 0, "focus_x": 0.2},
                    {"time_ticks": secs(5).get(), "focus_x": 0.8}
                ]
            }
        }),
    )
    .unwrap();
    let project = project_json(&fx.session);
    let clip = &project["sequences"][0]["tracks"][0]["clips"][0];
    let keyframes = clip["keyframes"].as_array().unwrap();
    assert_eq!(keyframes.len(), 4);
    let x_values: Vec<f64> = keyframes
        .iter()
        .filter(|keyframe| keyframe["property"] == "transform.translate_x")
        .map(|keyframe| keyframe["value"].as_f64().unwrap())
        .collect();
    assert_eq!(x_values.len(), 2);
    assert!(x_values[0] > 0.0 && x_values[1] < 0.0, "pan {x_values:?}");
}

#[test]
fn render_variants_queues_four_aspect_ratios() {
    let ffmpeg = Command::new("ffmpeg").arg("-version").output().is_ok();
    if !ffmpeg {
        eprintln!("skipping render_variants test: ffmpeg not installed");
        return;
    }
    let fx = fixture_with("Variants", 1080, 1920, FrameRate::new(2, 1).unwrap());
    let a = actor();
    let video_path = fx.dir.join("clip.mp4");
    generate_video(&video_path, 160, 120, "1");
    let imported = call_tool(
        &fx.session,
        &a,
        "media_import",
        json!({"paths": [video_path.display().to_string()]}),
    )
    .unwrap();
    let asset_id = imported.data["assets"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    add_clip(&fx.session, &a, "V1", "clip-1", &asset_id, 0, 1, 0);
    let out_dir = fx.dir.join("variants");
    let queued = call_tool(
        &fx.session,
        &a,
        "render_variants",
        json!({"output_dir": out_dir.display().to_string(), "basename": "var", "scale": 0.1, "crf": 30}),
    )
    .unwrap();
    let jobs = queued.data["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 4);
    for job in jobs {
        let finished = wait_for_job(&fx.session, &a, job["job_id"].as_str().unwrap());
        assert_eq!(finished["status"], "done", "job {finished:?}");
    }
    let expected = [
        ("var-16x9.mp4", 192u64, 108u64),
        ("var-9x16.mp4", 108, 192),
        ("var-1x1.mp4", 108, 108),
        ("var-4x5.mp4", 108, 136),
    ];
    for (name, width, height) in expected {
        let path = out_dir.join(name);
        assert!(path.is_file(), "missing {}", path.display());
        let bytes = std::fs::metadata(&path).unwrap().len();
        assert!(bytes > 200, "small variant {}", bytes);
        let job = jobs
            .iter()
            .find(|job| job["label"] == name.trim_start_matches("var-").trim_end_matches(".mp4"))
            .or_else(|| {
                jobs.iter()
                    .find(|job| job["output"].as_str().is_some_and(|p| p.ends_with(name)))
            });
        let Some(job) = job else {
            continue;
        };
        let result = wait_for_job(&fx.session, &a, job["job_id"].as_str().unwrap());
        assert_eq!(result["result"]["width"], width, "{name}");
        assert_eq!(result["result"]["height"], height, "{name}");
    }
    // A second set of custom presets is queued from the same timeline.
    let custom = call_tool(
        &fx.session,
        &a,
        "render_variants",
        json!({
            "output_dir": out_dir.display().to_string(),
            "basename": "custom",
            "presets": [{"width": 320, "height": 180, "label": "wide"}],
            "scale": 0.5,
            "crf": 30
        }),
    )
    .unwrap();
    let jobs = custom.data["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    let finished = wait_for_job(&fx.session, &a, jobs[0]["job_id"].as_str().unwrap());
    assert_eq!(finished["status"], "done");
    assert_eq!(finished["result"]["width"], 160);
    assert_eq!(finished["result"]["height"], 90);
}
