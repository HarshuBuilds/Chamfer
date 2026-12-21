use chamfer_agent::permissions::{ActorConfig, PermissionMode};
use chamfer_agent::{call_tool, ProjectSession};
use chamfer_model::{Asset, AssetId, AssetKind, Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, SampleRate, Tick};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn actor(mode: PermissionMode) -> ActorConfig {
    ActorConfig::new("tester", "token", mode)
}

struct Fixture {
    _dir: tempfile::TempDir,
    dir: PathBuf,
    bundle: PathBuf,
    session: Arc<ProjectSession>,
}

fn fixture(name: &str, width: u32, height: u32) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_path_buf();
    let bundle = dir.join(format!("{name}.chamfer"));
    Bundle::create(
        &bundle,
        Project::new_with_rate(name, FrameRate::FPS_30, Resolution { width, height }),
    )
    .unwrap();
    let session = ProjectSession::open(&bundle).unwrap();
    Fixture {
        _dir: temp,
        dir,
        bundle,
        session,
    }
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

fn audio_asset(id: &str, path: &Path, duration: i64) -> Asset {
    let mut asset = Asset::new(
        AssetId::new(id),
        path.file_name().unwrap().to_string_lossy().to_string(),
        path.display().to_string(),
    );
    asset.kind = AssetKind::Audio;
    asset.duration = secs(duration);
    asset.sample_rate = Some(SampleRate::HZ_48_000);
    asset.channels = Some(2);
    asset
}

fn add_asset(session: &Arc<ProjectSession>, a: &ActorConfig, asset: Asset) -> u64 {
    let revision = session.revision();
    let out = call_tool(
        session,
        a,
        "op_apply",
        json!({
            "base_revision": revision,
            "ops": [{"type": "add_asset", "asset": asset}],
            "intent": "test asset"
        }),
    )
    .unwrap();
    out.revision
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
    let revision = session.revision();
    let out = call_tool(
        session,
        a,
        "op_apply",
        json!({
            "base_revision": revision,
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
    .unwrap();
    out.revision
}

/// Render-backed tests skip on machines without FFmpeg (same policy as the
/// M1 CLI/media tests); CI installs FFmpeg so they always run there.
fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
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
        .status()
        .expect("ffmpeg must be installed for render tests");
    assert!(status.success(), "ffmpeg failed to generate test video");
}

fn wait_for_job(session: &Arc<ProjectSession>, a: &ActorConfig, job_id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let status = call_tool(session, a, "job_status", json!({"job_id": job_id})).unwrap();
        let state = status.data["job"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if matches!(
            state.as_str(),
            "done" | "failed" | "cancelled" | "interrupted"
        ) {
            return status.data["job"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "job {job_id} did not finish: {state}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn read_tools_return_compact_data_with_revision() {
    let fx = fixture("ReadTools", 180, 320);
    let a = actor(PermissionMode::Autopilot);
    let video = write_dummy(&fx.dir, "clip.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 10, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 4, 1);

    let summary = call_tool(&fx.session, &a, "project_summary", json!({})).unwrap();
    assert_eq!(summary.revision, 2);
    assert_eq!(summary.data["project"]["name"], "ReadTools");
    assert_eq!(summary.data["sequence"]["width"], 180);
    assert_eq!(summary.data["tracks"].as_array().unwrap().len(), 3);
    assert_eq!(summary.data["media_count"], 1);
    assert_eq!(summary.data["duration_ticks"], secs(4).get());

    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({})).unwrap();
    assert_eq!(timeline.revision, 2);
    assert_eq!(timeline.data["tracks"][0]["clips"][0]["id"], "clip-1");
    assert_eq!(timeline.data["tracks"][0]["clips"][0]["effects"], json!([]));
    let range = call_tool(
        &fx.session,
        &a,
        "timeline_get",
        json!({"start_ticks": secs(3).get(), "end_ticks": secs(4).get()}),
    )
    .unwrap();
    assert_eq!(range.data["tracks"][0]["clip_count"], 1);
    let outside = call_tool(
        &fx.session,
        &a,
        "timeline_get",
        json!({"start_ticks": secs(5).get(), "end_ticks": secs(6).get()}),
    )
    .unwrap();
    assert_eq!(outside.data["tracks"][0]["clip_count"], 0);

    let clip = call_tool(&fx.session, &a, "clip_get", json!({"clip_id": "clip-1"})).unwrap();
    assert_eq!(clip.data["clip"]["source_start"], secs(1).get());
    assert_eq!(clip.data["track_id"], "V1");
    let missing = call_tool(&fx.session, &a, "clip_get", json!({"clip_id": "nope"})).unwrap_err();
    assert_eq!(missing.code, "not_found");

    let media = call_tool(&fx.session, &a, "media_list", json!({})).unwrap();
    assert_eq!(media.data["count"], 1);
    assert_eq!(media.data["assets"][0]["exists"], true);
    assert_eq!(media.data["assets"][0]["analysis"], json!([]));

    let probe = call_tool(
        &fx.session,
        &a,
        "media_probe",
        json!({"asset_id": "asset-1"}),
    )
    .unwrap();
    assert_eq!(probe.data["registered"], true);
    assert_eq!(probe.data["asset"]["duration"], secs(10).get());

    let history = call_tool(&fx.session, &a, "history_list", json!({"limit": 10})).unwrap();
    assert_eq!(history.data["total"], 2);
    assert_eq!(history.data["can_undo"], true);
    assert_eq!(history.data["batches"][0]["actor"], "tester");

    let presence = call_tool(&fx.session, &a, "presence_get", json!({})).unwrap();
    assert_eq!(presence.data["count"], 0);
    fx.session
        .update_presence("tester", PermissionMode::Autopilot, Some(123), None);
    let presence = call_tool(&fx.session, &a, "presence_get", json!({})).unwrap();
    assert_eq!(presence.data["count"], 1);
    assert_eq!(presence.data["actors"][0]["playhead_ticks"], 123);

    let caps = call_tool(&fx.session, &a, "capabilities", json!({})).unwrap();
    assert!(caps.data["effects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|kind| kind == "transform"));
    assert_eq!(caps.data["tools"].as_array().unwrap().len(), 55);
    let qc = call_tool(
        &fx.session,
        &a,
        "qc_report",
        json!({"check_frames": false, "check_audio": false}),
    )
    .unwrap();
    assert_eq!(qc.data["passed"], true);
}

#[test]
fn analysis_tools_round_trip_fixtures() {
    let fx = fixture("Analysis", 180, 320);
    let a = actor(PermissionMode::Autopilot);
    let video = write_dummy(&fx.dir, "clip.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 10, 1920, 1080),
    );
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-2", &video, 10, 1920, 1080),
    );

    let missing = call_tool(
        &fx.session,
        &a,
        "transcript_get",
        json!({"asset_id": "asset-1"}),
    )
    .unwrap_err();
    assert_eq!(missing.code, "analysis_missing");

    let started = call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["transcript", "scenes", "beats", "silence"],
            "payload": {"text": "hello chamfer agent demo"}
        }),
    )
    .unwrap();
    assert_eq!(started.data["status"], "done");
    assert_eq!(
        started.data["analyses"]["transcript"]["summary"]["word_count"],
        4
    );
    assert_eq!(
        started.data["analyses"]["scenes"]["summary"]["cut_count"],
        1
    );
    assert_eq!(
        started.data["analyses"]["beats"]["summary"]["beat_count"],
        20
    );

    let transcript = call_tool(
        &fx.session,
        &a,
        "transcript_get",
        json!({"asset_id": "asset-1"}),
    )
    .unwrap();
    let t = &transcript.data["transcript"];
    assert_eq!(t["text"], "hello chamfer agent demo");
    assert_eq!(t["words"].as_array().unwrap().len(), 4);
    assert!(t["words"][0]["start_ticks"].is_i64());
    assert!(!t["segments"].as_array().unwrap().is_empty());

    let query = call_tool(
        &fx.session,
        &a,
        "transcript_get",
        json!({"asset_id": "asset-1", "query": "CHAM"}),
    )
    .unwrap();
    assert_eq!(
        query.data["transcript"]["words"].as_array().unwrap().len(),
        1
    );
    assert_eq!(query.data["transcript"]["words"][0]["text"], "chamfer");

    let scenes = call_tool(
        &fx.session,
        &a,
        "scenes_get",
        json!({"asset_id": "asset-1"}),
    )
    .unwrap();
    assert_eq!(scenes.data["cuts"][0]["at_ticks"], secs(5).get());
    let beats = call_tool(&fx.session, &a, "beats_get", json!({"asset_id": "asset-1"})).unwrap();
    assert_eq!(beats.data["bpm"], 120.0);
    assert_eq!(beats.data["beats_ticks"].as_array().unwrap().len(), 20);
    assert_eq!(beats.data["downbeats_ticks"].as_array().unwrap().len(), 5);

    // Asset 2 has no analysis yet and is not listed when querying all assets.
    let all = call_tool(&fx.session, &a, "transcript_get", json!({})).unwrap();
    assert_eq!(all.data["count"], 1);
    assert_eq!(all.data["transcripts"][0]["asset_id"], "asset-1");
    let missing_scenes = call_tool(
        &fx.session,
        &a,
        "scenes_get",
        json!({"asset_id": "asset-2"}),
    )
    .unwrap_err();
    assert_eq!(missing_scenes.code, "analysis_missing");
}

#[test]
fn op_preview_diff_and_structured_validation_errors() {
    let fx = fixture("Preview", 180, 320);
    let a = actor(PermissionMode::Edit);
    let preview = call_tool(
        &fx.session,
        &a,
        "op_preview",
        json!({
            "base_revision": 0,
            "ops": [{
                "type": "add_clip",
                "track_id": "V1",
                "clip": {"id": "clip-1", "name": "one", "start": 0, "duration": secs(2)}
            }]
        }),
    )
    .unwrap();
    assert_eq!(preview.data["dry_run"], true);
    assert_eq!(preview.data["projected_revision"], 1);
    assert_eq!(preview.data["diff"]["count"], 1);
    assert_eq!(preview.data["diff"]["clips"]["added"][0]["id"], "clip-1");
    assert_eq!(preview.data["estimated"]["frames"], 60);
    assert_eq!(
        preview.data["estimated"]["dirty_ranges"],
        json!([[0, secs(2).get()]])
    );
    assert_eq!(fx.session.revision(), 0);

    let stale = call_tool(
        &fx.session,
        &a,
        "op_preview",
        json!({
            "base_revision": 5,
            "ops": [{
                "type": "add_clip",
                "track_id": "V1",
                "clip": {"id": "clip-1", "name": "one", "start": 0, "duration": secs(2)}
            }]
        }),
    )
    .unwrap_err();
    assert_eq!(stale.code, "stale_revision");
    assert_eq!(stale.details["expected_revision"], 0);

    // Apply an asset and a clip, then try an overlapping insert with reject policy.
    let video = write_dummy(&fx.dir, "clip.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 10, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 4, 0);
    let overlap = call_tool(
        &fx.session,
        &a,
        "op_preview",
        json!({
            "base_revision": 2,
            "ops": [{
                "type": "add_clip",
                "track_id": "V1",
                "clip": {"id": "clip-2", "name": "two", "start": secs(2), "duration": secs(2)},
                "overlap": "reject"
            }]
        }),
    )
    .unwrap_err();
    assert_eq!(overlap.code, "validation_failed");
    assert_eq!(overlap.details["op_error"]["kind"], "overlap");
    assert_eq!(overlap.details["op_error"]["existing_clip_id"], "clip-1");

    let too_many = (0..300)
        .map(|_| json!({"type": "set_track_enabled", "track_id": "V1", "enabled": true}))
        .collect::<Vec<_>>();
    let too_large = call_tool(
        &fx.session,
        &a,
        "op_preview",
        json!({"base_revision": 2, "ops": too_many}),
    )
    .unwrap_err();
    assert_eq!(too_large.code, "too_large");
}

#[test]
fn op_apply_undo_receipts_and_readback_verification() {
    let fx = fixture("Writes", 180, 320);
    let a = actor(PermissionMode::Autopilot);
    let applied = call_tool(
        &fx.session,
        &a,
        "op_apply",
        json!({
            "base_revision": 0,
            "ops": [{
                "type": "add_clip",
                "track_id": "V1",
                "clip": {"id": "clip-1", "name": "one", "start": 0, "duration": secs(2)}
            }],
            "intent": "first cut"
        }),
    )
    .unwrap();
    let receipt = &applied.data["receipt"];
    assert_eq!(receipt["action"], "apply");
    assert_eq!(receipt["base_revision"], 0);
    assert_eq!(receipt["revision"], 1);
    assert_eq!(receipt["verified"], true);
    assert_eq!(receipt["dirty_ranges"], json!([[0, secs(2).get()]]));
    assert_eq!(applied.data["verified"], true);

    // Read-back from disk matches.
    let disk = Bundle::open(&fx.bundle).unwrap();
    assert_eq!(disk.revision(), 1);
    assert_eq!(disk.project().find_track("V1").unwrap().clips.len(), 1);

    let events = fx.session.events.subscribe();
    let undone = call_tool(&fx.session, &a, "undo", json!({"base_revision": 1})).unwrap();
    assert_eq!(undone.data["verified"], true);
    assert_eq!(undone.data["receipt"]["action"], "undo");
    assert_eq!(undone.data["receipt"]["revision"], 2);
    assert_eq!(
        undone.data["receipt"]["changed"]["clips"]["removed"][0]["id"],
        "clip-1"
    );
    assert!(events.len() <= 256);
    let disk = Bundle::open(&fx.bundle).unwrap();
    assert_eq!(disk.revision(), 2);
    assert_eq!(disk.project().find_track("V1").unwrap().clips.len(), 0);

    let stale_undo = call_tool(&fx.session, &a, "undo", json!({"base_revision": 1})).unwrap_err();
    assert_eq!(stale_undo.code, "stale_revision");
    let nothing = call_tool(&fx.session, &a, "undo", json!({"base_revision": 2})).unwrap_err();
    assert_eq!(nothing.code, "nothing_to_undo");
}

#[test]
fn media_import_goes_through_op_bus() {
    if !ffmpeg_available() {
        eprintln!("skipping media_import_goes_through_op_bus: ffmpeg/ffprobe not found");
        return;
    }
    let fx = fixture("Import", 180, 320);
    let mut a = actor(PermissionMode::Autopilot);
    a.allowlist = vec![fx.dir.clone()];
    generate_video(&fx.dir.join("source.mp4"), 180, 320, "1");
    let imported = call_tool(
        &fx.session,
        &a,
        "media_import",
        json!({"paths": [fx.dir.join("source.mp4").display().to_string()], "intent": "import"}),
    )
    .unwrap();
    assert_eq!(imported.data["applied"], true);
    assert_eq!(imported.data["verified"], true);
    let asset = &imported.data["assets"][0];
    assert_eq!(asset["kind"], "video");
    assert_eq!(asset["duration"], secs(1).get());
    assert_eq!(asset["width"], 180);
    assert_eq!(imported.data["receipt"]["revision"], 1);

    // Importing the same file again is idempotent and warns.
    let again = call_tool(
        &fx.session,
        &a,
        "media_import",
        json!({"paths": [fx.dir.join("source.mp4").display().to_string()]}),
    )
    .unwrap();
    assert_eq!(again.data["applied"], false);
    assert_eq!(again.data["warnings"][0]["code"], "already_imported");

    // Probe a path without importing.
    let probe = call_tool(
        &fx.session,
        &a,
        "media_probe",
        json!({"path": fx.dir.join("source.mp4").display().to_string()}),
    )
    .unwrap();
    assert_eq!(probe.data["probe"]["video"]["width"], 180);
    let missing_path = call_tool(
        &fx.session,
        &a,
        "media_probe",
        json!({"path": fx.dir.join("missing.mp4").display().to_string()}),
    )
    .unwrap_err();
    assert_eq!(missing_path.code, "probe_failed");
}

#[test]
fn frame_and_contact_sheet_tools_are_bounded_and_cached() {
    if !ffmpeg_available() {
        eprintln!(
            "skipping frame_and_contact_sheet_tools_are_bounded_and_cached: ffmpeg/ffprobe not found"
        );
        return;
    }
    let fx = fixture("Frames", 180, 320);
    let a = actor(PermissionMode::Autopilot);
    generate_video(&fx.dir.join("clip.mp4"), 180, 320, "1");
    let source = fx.dir.join("clip.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &source, 1, 180, 320),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 1, 0);

    let frame = call_tool(
        &fx.session,
        &a,
        "render_frame",
        json!({"time_ticks": secs(0).get()}),
    )
    .unwrap();
    assert_eq!(frame.data["width"], 180);
    assert_eq!(frame.data["height"], 320);
    assert_eq!(frame.data["cached"], false);
    assert_eq!(frame.data["mime"], "image/png");
    let path = PathBuf::from(frame.data["path"].as_str().unwrap());
    assert!(path.is_file());
    assert!(frame.data["bytes"].as_u64().unwrap() > 100);

    let cached = call_tool(
        &fx.session,
        &a,
        "render_frame",
        json!({"time_ticks": secs(0).get()}),
    )
    .unwrap();
    assert_eq!(cached.data["cached"], true);
    assert_eq!(cached.data["key"], frame.data["key"]);
    assert_eq!(cached.data["digest"], frame.data["digest"]);

    // Small custom size renders and caches separately.
    let small = call_tool(
        &fx.session,
        &a,
        "render_frame",
        json!({"time_ticks": 0, "width": 90, "height": 160}),
    )
    .unwrap();
    assert_eq!(small.data["width"], 90);

    // Out of range and oversized requests are rejected.
    let out_of_range = call_tool(
        &fx.session,
        &a,
        "render_frame",
        json!({"time_ticks": secs(2).get()}),
    )
    .unwrap_err();
    assert_eq!(out_of_range.code, "out_of_range");
    let oversized = call_tool(
        &fx.session,
        &a,
        "render_frame",
        json!({"time_ticks": 0, "width": 5000, "height": 100}),
    )
    .unwrap_err();
    assert_eq!(oversized.code, "too_large");

    let sheet = call_tool(
        &fx.session,
        &a,
        "render_contact_sheet",
        json!({"count": 4, "columns": 2, "cell_width": 80}),
    )
    .unwrap();
    assert_eq!(sheet.data["cells"], 4);
    assert_eq!(sheet.data["columns"], 2);
    assert_eq!(sheet.data["cached"], false);
    assert!(PathBuf::from(sheet.data["path"].as_str().unwrap()).is_file());
    let cached_sheet = call_tool(
        &fx.session,
        &a,
        "render_contact_sheet",
        json!({"count": 4, "columns": 2, "cell_width": 80}),
    )
    .unwrap();
    assert_eq!(cached_sheet.data["cached"], true);
    assert_eq!(cached_sheet.data["key"], sheet.data["key"]);

    let too_many_times = call_tool(
        &fx.session,
        &a,
        "render_contact_sheet",
        json!({"times_ticks": vec![0; 25]}),
    )
    .unwrap_err();
    assert_eq!(too_many_times.code, "too_large");
    let bad_time = call_tool(
        &fx.session,
        &a,
        "render_contact_sheet",
        json!({"times_ticks": [secs(5).get()]}),
    )
    .unwrap_err();
    assert_eq!(bad_time.code, "out_of_range");
    let huge_sheet = call_tool(
        &fx.session,
        &a,
        "render_contact_sheet",
        json!({"count": 24, "columns": 6, "cell_width": 1920, "cell_height": 1920}),
    )
    .unwrap_err();
    assert_eq!(huge_sheet.code, "too_large");
}

#[test]
fn render_jobs_run_to_completion_and_can_be_cancelled() {
    if !ffmpeg_available() {
        eprintln!(
            "skipping render_jobs_run_to_completion_and_can_be_cancelled: ffmpeg/ffprobe not found"
        );
        return;
    }
    let fx = fixture("Renders", 180, 320);
    let a = actor(PermissionMode::Autopilot);
    generate_video(&fx.dir.join("clip.mp4"), 180, 320, "1");
    let source = fx.dir.join("clip.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &source, 1, 180, 320),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 1, 0);
    let output = fx.dir.join("out.mp4");
    let started = call_tool(
        &fx.session,
        &a,
        "render_start",
        json!({"output": output.display().to_string(), "crf": 28}),
    )
    .unwrap();
    let job_id = started.data["job_id"].as_str().unwrap().to_owned();
    assert_eq!(started.data["status"], "queued");
    let job = wait_for_job(&fx.session, &a, &job_id);
    assert_eq!(job["status"], "done", "job: {job}");
    assert_eq!(job["result"]["width"], 180);
    assert_eq!(job["result"]["height"], 320);
    assert_eq!(job["result"]["frames"], 30);
    assert!(output.is_file());
    assert!(PathBuf::from(job["output"].as_str().unwrap()).is_file());

    let finished_cancel =
        call_tool(&fx.session, &a, "job_cancel", json!({"job_id": job_id})).unwrap_err();
    assert_eq!(finished_cancel.code, "invalid_request");
    let missing =
        call_tool(&fx.session, &a, "job_status", json!({"job_id": "job-99"})).unwrap_err();
    assert_eq!(missing.code, "job_not_found");

    // Long clip that we cancel immediately.
    let fx2 = fixture("Cancel", 180, 320);
    add_asset(
        &fx2.session,
        &a,
        video_asset("asset-1", &source, 1, 180, 320),
    );
    add_clip(&fx2.session, &a, "V1", "clip-1", "asset-1", 0, 20, 0);
    let cancel_output = fx2.dir.join("cancel.mp4");
    let started = call_tool(
        &fx2.session,
        &a,
        "render_start",
        json!({"output": cancel_output.display().to_string()}),
    )
    .unwrap();
    let cancel_id = started.data["job_id"].as_str().unwrap().to_owned();
    let cancelled =
        call_tool(&fx2.session, &a, "job_cancel", json!({"job_id": cancel_id})).unwrap();
    assert!(
        cancelled.data["job"]["cancel_requested"] == true
            || cancelled.data["job"]["status"] == "cancelled"
    );
    let job = wait_for_job(&fx2.session, &a, &cancel_id);
    assert!(
        matches!(
            job["status"].as_str(),
            Some("cancelled" | "done" | "failed")
        ),
        "job: {job}"
    );
    let jobs = call_tool(&fx2.session, &a, "job_status", json!({})).unwrap();
    assert_eq!(jobs.data["count"], 1);
}

#[test]
fn every_recipe_runs_through_the_op_bus() {
    let a = actor(PermissionMode::Autopilot);

    // rough-cut
    let fx = fixture("RoughCut", 180, 320);
    let video = write_dummy(&fx.dir, "video.mp4");
    let audio = write_dummy(&fx.dir, "music.wav");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 6, 1920, 1080),
    );
    add_asset(&fx.session, &a, audio_asset("asset-2", &audio, 6));
    let rough = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "rough-cut", "options": {"max_duration_ticks": secs(5).get()}}),
    )
    .unwrap();
    assert_eq!(rough.data["applied"], true);
    assert_eq!(rough.data["verified"], true);
    assert_eq!(rough.data["receipts"][0]["verified"], true);
    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({})).unwrap();
    assert_eq!(
        timeline.data["tracks"][0]["clips"][0]["duration_ticks"],
        secs(5).get()
    );
    assert_eq!(timeline.data["tracks"][1]["clip_count"], 1);
    let rough_again = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "rough-cut"}),
    )
    .unwrap();
    assert_eq!(rough_again.data["applied"], true);
    assert_eq!(rough_again.data["receipts"], json!([]));

    // silence-cut
    let fx = fixture("SilenceCut", 180, 320);
    let video = write_dummy(&fx.dir, "video.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 10, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 10, 0);
    call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["silence"],
            "payload": {"ranges": [{"start_ticks": secs(3).get(), "end_ticks": secs(5).get()}]}
        }),
    )
    .unwrap();
    let cut = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "silence-cut", "options": {"clip_id": "clip-1"}}),
    )
    .unwrap();
    assert_eq!(cut.data["applied"], true);
    assert_eq!(cut.data["verified"], true);
    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({})).unwrap();
    let clips = timeline.data["tracks"][0]["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2);
    assert_eq!(clips[0]["duration_ticks"], secs(3).get());
    assert_eq!(clips[1]["duration_ticks"], secs(5).get());
    assert_eq!(clips[1]["source_start_ticks"], secs(5).get());

    // caption
    let fx = fixture("Caption", 180, 320);
    let video = write_dummy(&fx.dir, "video.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 10, 1920, 1080),
    );
    let missing =
        call_tool(&fx.session, &a, "recipe_run", json!({"recipe": "caption"})).unwrap_err();
    assert_eq!(missing.code, "analysis_missing");
    call_tool(
        &fx.session,
        &a,
        "analysis_start",
        json!({
            "asset_id": "asset-1",
            "kinds": ["transcript"],
            "payload": {"text": "one two three four five six"}
        }),
    )
    .unwrap();
    let captioned = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "caption", "options": {"words_per_caption": 3, "style": "karaoke"}}),
    )
    .unwrap();
    assert_eq!(captioned.data["applied"], true);
    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({})).unwrap();
    let captions = timeline.data["captions"].as_array().unwrap();
    assert_eq!(captions.len(), 2);
    assert_eq!(captions[0]["text"], "one two three");
    assert_eq!(captions[1]["text"], "four five six");

    // vertical-reframe
    let fx = fixture("Vertical", 1080, 1920);
    let video = write_dummy(&fx.dir, "video.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 10, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 5, 0);
    let reframed = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "vertical-reframe"}),
    )
    .unwrap();
    assert_eq!(reframed.data["applied"], true);
    let clip = call_tool(&fx.session, &a, "clip_get", json!({"clip_id": "clip-1"})).unwrap();
    let effects = clip.data["clip"]["effects"].as_array().unwrap();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0]["kind"], "transform");
    let scale = effects[0]["params"]["scale"].as_f64().unwrap();
    assert!((scale - 1.7778).abs() < 0.01, "scale was {scale}");

    // beat-sync
    let fx = fixture("BeatSync", 180, 320);
    let video = write_dummy(&fx.dir, "video.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 4, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 4, 0);
    let synced = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "beat-sync", "options": {"bpm": 120, "max_splits": 3}}),
    )
    .unwrap();
    assert_eq!(synced.data["applied"], true);
    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({})).unwrap();
    assert_eq!(
        timeline.data["tracks"][0]["clips"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    // music-duck
    let fx = fixture("MusicDuck", 180, 320);
    let video = write_dummy(&fx.dir, "video.mp4");
    let audio = write_dummy(&fx.dir, "music.wav");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 10, 1920, 1080),
    );
    add_asset(&fx.session, &a, audio_asset("asset-2", &audio, 10));
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 10, 0);
    let ducked = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "music-duck", "options": {"duck_db": -9}}),
    )
    .unwrap();
    assert_eq!(ducked.data["applied"], true);
    let timeline = call_tool(&fx.session, &a, "timeline_get", json!({"detail": "full"})).unwrap();
    assert_eq!(timeline.data["tracks"][1]["clip_count"], 1);
    assert_eq!(
        timeline.data["tracks"][1]["clips"][0]["effects"],
        json!(["audio.duck", "audio.fades"])
    );
    let audio_clip_id = timeline.data["tracks"][1]["clips"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let audio_clip = call_tool(
        &fx.session,
        &a,
        "clip_get",
        json!({"clip_id": audio_clip_id}),
    )
    .unwrap();
    assert_eq!(
        audio_clip.data["clip"]["effects"][0]["params"]["gain_db"],
        -9.0
    );

    // qc-deliver: QC fails on an empty timeline before export.
    let fx = fixture("QcDeliver", 180, 320);
    let empty = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "qc-deliver", "options": {"output": fx.dir.join("empty.mp4").display().to_string()}}),
    )
    .unwrap_err();
    assert_eq!(empty.code, "qc_failed");
    assert_eq!(empty.details["qc"]["passed"], false);

    // qc-deliver on a valid small project runs QC and queues an export job.
    if ffmpeg_available() {
        generate_video(&fx.dir.join("clip.mp4"), 180, 320, "1");
        let source = fx.dir.join("clip.mp4");
        add_asset(
            &fx.session,
            &a,
            video_asset("asset-1", &source, 1, 180, 320),
        );
        add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 1, 0);
        let deliver = call_tool(
            &fx.session,
            &a,
            "recipe_run",
            json!({"recipe": "qc-deliver", "options": {"output": fx.dir.join("deliver.mp4").display().to_string()}}),
        )
        .unwrap();
        assert_eq!(deliver.data["qc"]["passed"], true);
        let job_id = deliver.data["render_job"]["job_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let job = wait_for_job(&fx.session, &a, &job_id);
        assert_eq!(job["status"], "done", "job: {job}");
        assert!(fx.dir.join("deliver.mp4").is_file());
    } else {
        eprintln!("skipping qc-deliver render check: ffmpeg/ffprobe not found");
    }

    let unknown = call_tool(&fx.session, &a, "recipe_run", json!({"recipe": "nope"})).unwrap_err();
    assert_eq!(unknown.code, "unknown_recipe");
    assert_eq!(unknown.details["recipes"].as_array().unwrap().len(), 11);
}

#[test]
fn suggest_mode_recipe_run_returns_proposal_only() {
    let fx = fixture("SuggestRecipe", 180, 320);
    let auto = actor(PermissionMode::Autopilot);
    let video = write_dummy(&fx.dir, "video.mp4");
    add_asset(
        &fx.session,
        &auto,
        video_asset("asset-1", &video, 6, 1920, 1080),
    );
    let revision_before = fx.session.revision();
    let suggester = actor(PermissionMode::Suggest);
    let proposal = call_tool(
        &fx.session,
        &suggester,
        "recipe_run",
        json!({"recipe": "rough-cut"}),
    )
    .unwrap();
    assert_eq!(proposal.data["proposal"], true);
    assert_eq!(proposal.data["applied"], false);
    assert_eq!(proposal.revision, revision_before);
    assert_eq!(
        proposal.data["batches"][0]["diff"]["clips"]["added"][0]["id"],
        "clip-1"
    );
    let timeline = call_tool(&fx.session, &auto, "timeline_get", json!({})).unwrap();
    assert_eq!(timeline.data["tracks"][0]["clip_count"], 0);
}

#[test]
fn filler_cut_pacing_profile_writes_a_cut_receipt() {
    let a = actor(PermissionMode::Autopilot);
    let fx = fixture("Pacing", 180, 320);
    let video = write_dummy(&fx.dir, "video.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 4, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 4, 0);
    let run = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({
            "recipe": "filler-cut",
            "options": {
                "clip_id": "clip-1",
                "text": "one um two three um four",
                "pacing_profile": "tight"
            }
        }),
    )
    .unwrap();
    assert_eq!(run.data["applied"], true);
    let receipt = &run.data["cut_receipt"];
    assert_eq!(receipt["schema"], "chamfer.cut_receipt.v0");
    assert_eq!(receipt["profile"], "tight");
    assert!(receipt["removed_ticks"].as_i64().unwrap() > 0);
    assert!(receipt["removed_ranges"].is_array());
    let path = run.data["cut_receipt_path"].as_str().unwrap();
    assert!(std::path::Path::new(path).exists());
    let stored: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(stored, *receipt);
    let bad = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "filler-cut", "options": {"pacing_profile": "warp"}}),
    )
    .unwrap_err();
    assert_eq!(bad.code, "invalid_request");
}

#[test]
fn cover_recipe_exports_a_deterministic_still_matching_render_frame() {
    if !ffmpeg_available() {
        eprintln!("skipping cover_recipe test: ffmpeg/ffprobe not found");
        return;
    }
    let fx = fixture("Cover", 180, 320);
    let a = actor(PermissionMode::Autopilot);
    generate_video(&fx.dir.join("clip.mp4"), 180, 320, "1");
    let source = fx.dir.join("clip.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &source, 1, 180, 320),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 1, 0);

    let output = fx.dir.join("cover.png");
    let cover = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({
            "recipe": "cover",
            "options": {
                "time": "0.5s",
                "text": "Cover Title",
                "text_preset": "title-card",
                "output": output.display().to_string()
            }
        }),
    )
    .unwrap();
    assert_eq!(cover.data["applied"], true);
    let still = &cover.data["cover_still"];
    assert_eq!(still["width"], 180);
    assert_eq!(still["height"], 320);
    assert_eq!(still["mime"], "image/png");
    let still_path = PathBuf::from(still["path"].as_str().unwrap());
    assert!(still_path.is_file());
    assert!(output.is_file(), "cover output must be copied to --output");
    assert_eq!(
        std::fs::read(&output).unwrap(),
        std::fs::read(&still_path).unwrap(),
        "cover output must equal the cached still"
    );
    assert_eq!(
        cover.data["cover_output_path"],
        json!(output.display().to_string())
    );
    // The caption op was applied on the timeline.
    {
        let bundle = fx.session.bundle.lock().unwrap();
        assert_eq!(bundle.project().captions.len(), 1);
    }

    // Direct render_frame at the same time returns the same cached PNG.
    let half = secs(1).get() / 2;
    let frame = call_tool(&fx.session, &a, "render_frame", json!({"time_ticks": half})).unwrap();
    assert_eq!(frame.data["cached"], true);
    assert_eq!(frame.data["digest"], still["digest"]);
    assert_eq!(frame.data["key"], still["key"]);

    // Another time without text is deterministic and matches render_frame.
    let first = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "cover", "options": {"time": "0.25s"}}),
    )
    .unwrap();
    let second = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "cover", "options": {"time": "0.25s"}}),
    )
    .unwrap();
    assert_eq!(first.data["applied"], true);
    assert_eq!(second.data["applied"], true);
    assert_eq!(
        first.data["cover_still"]["digest"],
        second.data["cover_still"]["digest"]
    );
    let quarter = secs(1).get() / 4;
    let direct = call_tool(
        &fx.session,
        &a,
        "render_frame",
        json!({"time_ticks": quarter}),
    )
    .unwrap();
    assert_eq!(direct.data["digest"], first.data["cover_still"]["digest"]);
    assert!(
        first.data["cover_still"]["digest"] != still["digest"],
        "different time/text gives a different still"
    );
}

#[test]
fn directing_recipe_applies_the_pilot_presets_and_honors_regen_lock() {
    let fx = fixture("Directing", 180, 320);
    let a = actor(PermissionMode::Autopilot);
    let video = write_dummy(&fx.dir, "clip.mp4");
    add_asset(
        &fx.session,
        &a,
        video_asset("asset-1", &video, 4, 1920, 1080),
    );
    add_clip(&fx.session, &a, "V1", "clip-1", "asset-1", 0, 2, 0);

    let before = call_tool(&fx.session, &a, "capabilities", json!({})).unwrap();
    assert_eq!(before.data["directing"]["style"], "layered-paper");
    assert_eq!(
        before.data["directing"]["camera_presets"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        before.data["directing"]["lighting_moods"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        before.data["directing"]["text_presets"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let applied = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({
            "recipe": "directing",
            "options": {
                "camera": "push-in",
                "mood": "warm-afternoon",
                "text": "Title",
                "text_preset": "title-card"
            }
        }),
    )
    .unwrap();
    assert_eq!(applied.data["applied"], true);
    assert_eq!(applied.data["verified"], true);
    {
        let bundle = fx.session.bundle.lock().unwrap();
        let project = bundle.project();
        assert_eq!(project.captions.len(), 1);
        let clip = &project.sequence().unwrap().tracks[0].clips[0];
        assert!(clip.effects.len() >= 3, "camera + two lighting effects");
        assert!(clip.keyframes.len() >= 2, "camera keyframes");
    }

    // Unknown presets are rejected before any change.
    let bad = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "directing", "options": {"camera": "spin"}}),
    )
    .unwrap_err();
    assert_eq!(bad.code, "invalid_preset");
    let empty = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "directing", "options": {}}),
    )
    .unwrap_err();
    assert_eq!(empty.code, "invalid_request");

    // A regeneration-locked clip is skipped with a warning.
    let revision = fx.session.revision();
    call_tool(
        &fx.session,
        &a,
        "op_apply",
        json!({
            "base_revision": revision,
            "ops": [{"type": "set_clip_regen_lock", "clip_id": "clip-1", "locked": true}],
            "intent": "lock clip"
        }),
    )
    .unwrap();
    let locked = call_tool(
        &fx.session,
        &a,
        "recipe_run",
        json!({"recipe": "directing", "options": {"mood": "cool-evening"}}),
    )
    .unwrap();
    assert_eq!(locked.data["applied"], true);
    assert!(locked.data["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning
            .as_str()
            .unwrap_or_default()
            .contains("regeneration-locked")));
    let inspect = call_tool(&fx.session, &a, "project_inspect", json!({})).unwrap();
    assert!(inspect.data["regen_locked_clips"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == "clip-1"));
}
