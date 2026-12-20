//! M6 tool coverage: branches, locks, per-agent undo, keyframe curves, LUTs,
//! plugins/skills, visual search/tracking, scopes, and branch render.

use chamfer_agent::permissions::{ActorConfig, PermissionMode};
use chamfer_agent::{call_tool, ProjectSession};
use chamfer_model::{Asset, AssetId, AssetKind, Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick, TICKS_PER_SECOND};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn actor(name: &str) -> ActorConfig {
    ActorConfig::new(name, format!("token-{name}"), PermissionMode::Autopilot)
}

struct Fixture {
    _dir: tempfile::TempDir,
    dir: PathBuf,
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
        session,
    }
}

fn call(session: &Arc<ProjectSession>, actor: &ActorConfig, tool: &str, args: Value) -> Value {
    call_tool(session, actor, tool, args)
        .unwrap_or_else(|err| panic!("tool {tool} failed: {}", err.to_json()))
        .to_json()
}

fn call_err(session: &Arc<ProjectSession>, actor: &ActorConfig, tool: &str, args: Value) -> Value {
    call_tool(session, actor, tool, args)
        .expect_err("tool call should fail")
        .to_json()
}

fn apply(session: &Arc<ProjectSession>, actor: &ActorConfig, ops: Vec<Value>) -> Value {
    call(
        session,
        actor,
        "op_apply",
        json!({
            "base_revision": session.revision(),
            "ops": ops,
            "intent": "m6 test"
        }),
    )
}

fn write_dummy(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, b"dummy media").unwrap();
    path
}

fn add_video_asset(
    session: &Arc<ProjectSession>,
    a: &ActorConfig,
    id: &str,
    path: &Path,
    duration: i64,
) {
    let mut asset = Asset::new(
        AssetId::new(id),
        path.file_name().unwrap().to_string_lossy().to_string(),
        path.display().to_string(),
    );
    asset.kind = AssetKind::Video;
    asset.duration = secs(duration);
    asset.width = Some(128);
    asset.height = Some(96);
    asset.frame_rate = Some(FrameRate::FPS_30);
    apply(
        session,
        a,
        vec![json!({"type": "add_asset", "asset": asset})],
    );
}

fn add_clip(
    session: &Arc<ProjectSession>,
    a: &ActorConfig,
    clip_id: &str,
    asset_id: &str,
    start: i64,
    duration: i64,
) {
    apply(
        session,
        a,
        vec![json!({
            "type": "add_clip",
            "track_id": "V1",
            "clip": {
                "id": clip_id,
                "name": clip_id,
                "asset_id": asset_id,
                "start": secs(start),
                "duration": secs(duration),
                "source_start": 0
            }
        })],
    );
}

fn track_enabled(session: &Arc<ProjectSession>, track: &str) -> bool {
    let bundle = session.bundle.lock().unwrap();
    bundle
        .project()
        .find_track(track)
        .unwrap_or_else(|| panic!("track {track} missing"))
        .enabled
}

#[test]
fn branch_tools_fork_apply_diff_merge_discard() {
    let fx = fixture("branches", 320, 180);
    let a = actor("agent-a");

    let created = call(&fx.session, &a, "branch_create", json!({"name": "alt-cut"}));
    assert_eq!(created["data"]["branch"], "alt-cut");
    let list = call(&fx.session, &a, "branch_list", json!({}));
    assert_eq!(list["data"]["count"], 1);

    let applied = call(
        &fx.session,
        &a,
        "branch_apply",
        json!({
            "branch": "alt-cut",
            "ops": [{"type": "set_track_enabled", "track_id": "V1", "enabled": false}],
            "intent": "hide V1"
        }),
    );
    assert_eq!(applied["data"]["applied"], true);
    assert_eq!(applied["data"]["batch_id"], "b-1");
    assert_eq!(applied["data"]["revision"], 1);
    // Main line is untouched while the branch is edited.
    assert!(track_enabled(&fx.session, "V1"));
    assert_eq!(fx.session.revision(), 0);

    let diff = call(&fx.session, &a, "branch_diff", json!({"branch": "alt-cut"}));
    assert_eq!(diff["data"]["identical"], false);
    assert!(diff["data"]["count"].as_u64().unwrap() >= 1);

    // Dry-run merge reports the projection without changing main.
    let dry = call(
        &fx.session,
        &a,
        "branch_merge",
        json!({"branch": "alt-cut", "dry_run": true}),
    );
    assert_eq!(dry["data"]["applied"], false);
    assert_eq!(dry["data"]["dry_run"], true);
    assert_eq!(fx.session.revision(), 0);

    let merged = call(
        &fx.session,
        &a,
        "branch_merge",
        json!({"branch": "alt-cut"}),
    );
    assert_eq!(merged["data"]["applied"], true);
    assert_eq!(merged["data"]["mode"], "merge");
    assert_eq!(merged["data"]["merged_batches"], json!(["b-1"]));
    assert!(!track_enabled(&fx.session, "V1"));
    assert_eq!(fx.session.revision(), 1);

    // Second branch: cherry-pick only one of two batches.
    call(
        &fx.session,
        &a,
        "branch_create",
        json!({"name": "two-steps"}),
    );
    for enabled in [true, false] {
        call(
            &fx.session,
            &a,
            "branch_apply",
            json!({
                "branch": "two-steps",
                "ops": [{"type": "set_track_enabled", "track_id": "V1", "enabled": enabled}]
            }),
        );
    }
    let picked = call(
        &fx.session,
        &a,
        "branch_merge",
        json!({"branch": "two-steps", "mode": "cherry_pick", "batches": [0]}),
    );
    assert_eq!(picked["data"]["mode"], "cherry_pick");
    assert_eq!(picked["data"]["merged_batches"], json!(["b-1"]));
    assert!(track_enabled(&fx.session, "V1"));

    let discarded = call(
        &fx.session,
        &a,
        "branch_discard",
        json!({"branch": "alt-cut"}),
    );
    assert_eq!(discarded["data"]["discarded"], true);
    let missing = call_err(&fx.session, &a, "branch_get", json!({"branch": "alt-cut"}));
    assert_eq!(missing["code"], "not_found");
    let list = call(&fx.session, &a, "branch_list", json!({}));
    assert_eq!(list["data"]["count"], 1);
}

#[test]
fn locks_block_other_agents_and_release_restores_access() {
    let fx = fixture("locks", 320, 180);
    let a = actor("agent-a");
    let b = actor("agent-b");
    let disable = json!([{"type": "set_track_enabled", "track_id": "V1", "enabled": false}]);

    let acquired = call(
        &fx.session,
        &a,
        "lock_acquire",
        json!({"tracks": ["V1"], "ttl_ms": 60_000, "note": "trimming V1"}),
    );
    assert_eq!(acquired["data"]["acquired"][0]["resource"], "track:v1");
    assert_eq!(acquired["data"]["acquired"][0]["owner"], "agent-a");
    assert!(fx
        .session
        .check_locks("agent-a", &["track:v1".into()])
        .is_ok());

    // Another agent cannot acquire the same resource...
    let conflict = call_err(&fx.session, &b, "lock_acquire", json!({"tracks": ["V1"]}));
    assert_eq!(conflict["code"], "locked");
    assert_eq!(conflict["details"]["owner"], "agent-a");

    // ...and cannot apply ops touching it.
    let blocked = call_err(
        &fx.session,
        &b,
        "op_apply",
        json!({"base_revision": fx.session.revision(), "ops": disable}),
    );
    assert_eq!(blocked["code"], "locked");
    assert_eq!(fx.session.revision(), 0);

    // The owner can apply ops on the leased track.
    apply(&fx.session, &a, disable.as_array().unwrap().clone());
    assert_eq!(fx.session.revision(), 1);
    assert!(!track_enabled(&fx.session, "V1"));

    // Renew keeps the lease; list shows it.
    let renewed = call(
        &fx.session,
        &a,
        "lock_renew",
        json!({"tracks": ["V1"], "ttl_ms": 60_000}),
    );
    assert_eq!(renewed["data"]["renewed"].as_array().unwrap().len(), 1);
    let listed = call(&fx.session, &b, "lock_list", json!({}));
    assert_eq!(listed["data"]["count"], 1);

    // Release restores access for the other agent.
    let released = call(&fx.session, &a, "lock_release", json!({"tracks": ["V1"]}));
    assert_eq!(released["data"]["count"], 1);
    apply(
        &fx.session,
        &b,
        vec![json!({"type": "set_track_enabled", "track_id": "V1", "enabled": true})],
    );
    assert!(track_enabled(&fx.session, "V1"));

    // A disconnected owner releases all of its leases.
    let owned = call(&fx.session, &a, "lock_acquire", json!({"project": true}));
    assert_eq!(owned["data"]["acquired"][0]["resource"], "project");
    let freed = fx.session.release_locks_for("agent-a");
    assert_eq!(freed.len(), 1);
    assert_eq!(fx.session.locks.lock().unwrap().list().len(), 0);
}

#[test]
fn per_agent_undo_only_reverts_the_requested_agents_batch() {
    let fx = fixture("undo", 320, 180);
    let a = actor("agent-a");
    let b = actor("agent-b");
    apply(
        &fx.session,
        &a,
        vec![json!({"type": "set_track_enabled", "track_id": "V1", "enabled": false})],
    );
    apply(
        &fx.session,
        &b,
        vec![json!({"type": "set_track_enabled", "track_id": "A1", "enabled": false})],
    );
    assert_eq!(fx.session.revision(), 2);
    assert!(!track_enabled(&fx.session, "V1"));
    assert!(!track_enabled(&fx.session, "A1"));

    let undone = call(&fx.session, &a, "undo", json!({"actor_filter": "agent-a"}));
    assert_eq!(undone["data"]["applied"], true);
    assert_eq!(undone["data"]["actor_filter"], "agent-a");
    assert_eq!(undone["data"]["undone_revision"], 1);
    assert_eq!(fx.session.revision(), 3);
    // Agent A's change is reverted; agent B's change remains.
    assert!(track_enabled(&fx.session, "V1"));
    assert!(!track_enabled(&fx.session, "A1"));

    // No further batches owned by agent A.
    let again = call_err(&fx.session, &a, "undo", json!({"actor_filter": "agent-a"}));
    assert_eq!(again["code"], "nothing_to_undo");
}

#[test]
fn keyframe_curve_get_and_keyframe_set_drive_bezier_curves() {
    let fx = fixture("curves", 320, 180);
    let a = actor("agent-a");
    let dummy = write_dummy(&fx.dir, "dummy.mp4");
    add_video_asset(&fx.session, &a, "asset-1", &dummy, 5);
    add_clip(&fx.session, &a, "clip-1", "asset-1", 0, 2);
    let one_second = Tick::from_seconds(1).unwrap().get();
    apply(
        &fx.session,
        &a,
        vec![
            json!({
                "type": "add_keyframe",
                "track_id": "V1",
                "clip_id": "clip-1",
                "keyframe": {"id": "kf-1", "property": "opacity", "time": 0, "value": 0.5}
            }),
            json!({
                "type": "add_keyframe",
                "track_id": "V1",
                "clip_id": "clip-1",
                "keyframe": {"id": "kf-2", "property": "opacity", "time": one_second, "value": 1.5}
            }),
        ],
    );

    let curve = call(
        &fx.session,
        &a,
        "keyframe_curve_get",
        json!({"clip_id": "clip-1", "property": "opacity", "samples": 8}),
    );
    let data = &curve["data"];
    let curve = &data["curves"][0];
    assert_eq!(curve["keyframes"].as_array().unwrap().len(), 2);
    let samples = curve["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 8);
    assert!((samples[0]["value"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    assert!((samples[7]["value"].as_f64().unwrap() - 1.5).abs() < 1e-6);
    assert!(samples[3]["value"].as_f64().unwrap() > 0.5);
    assert_eq!(data["presets"].as_array().unwrap().len(), 5);

    // Edit the first keyframe with bezier handles and a new value.
    let updated = call(
        &fx.session,
        &a,
        "keyframe_set",
        json!({
            "clip_id": "clip-1",
            "keyframe_id": "kf-1",
            "value": 0.25,
            "interpolation": "bezier",
            "bezier": [0.25, 0.1, 0.25, 1.0]
        }),
    );
    assert_eq!(updated["data"]["applied"], true);
    let curve = call(
        &fx.session,
        &a,
        "keyframe_curve_get",
        json!({"clip_id": "clip-1", "property": "opacity", "samples": 8}),
    );
    let keyframe = &curve["data"]["curves"][0]["keyframes"][0];
    assert_eq!(keyframe["interpolation"], "bezier");
    assert_eq!(keyframe["value"], 0.25);
    assert_eq!(keyframe["bezier"], json!([0.25, 0.1, 0.25, 1.0]));
    let samples = curve["data"]["curves"][0]["samples"].as_array().unwrap();
    assert!((samples[0]["value"].as_f64().unwrap() - 0.25).abs() < 1e-6);

    // Invalid interpolation and unknown keyframes are rejected cleanly.
    let bad = call_err(
        &fx.session,
        &a,
        "keyframe_set",
        json!({"clip_id": "clip-1", "keyframe_id": "kf-1", "interpolation": "wobble"}),
    );
    assert_eq!(bad["code"], "invalid_request");
    let missing = call_err(
        &fx.session,
        &a,
        "keyframe_set",
        json!({"clip_id": "clip-1", "keyframe_id": "kf-404", "value": 1.0}),
    );
    assert_eq!(missing["code"], "not_found");
}

#[test]
fn lut_management_validates_registers_lists_and_deletes() {
    let fx = fixture("luts", 320, 180);
    let a = actor("agent-a");
    let cube = "TITLE \"identity\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

    let empty = call(&fx.session, &a, "lut_list", json!({}));
    assert_eq!(empty["data"]["count"], 0);
    let registered = call(
        &fx.session,
        &a,
        "lut_register",
        json!({"name": "warm-day", "content": cube}),
    );
    assert_eq!(registered["data"]["registered"], true);
    assert_eq!(registered["data"]["lut"]["name"], "warm-day");
    assert_eq!(registered["data"]["lut"]["size"], 2);
    assert!(Path::new(registered["data"]["lut"]["path"].as_str().unwrap()).is_file());

    let listed = call(&fx.session, &a, "lut_list", json!({}));
    assert_eq!(listed["data"]["count"], 1);
    assert_eq!(listed["data"]["luts"][0]["name"], "warm-day");
    assert!(chamfer_render::luts::lut_path(&fx.session.path, "warm-day").is_some());

    let bad = call_err(
        &fx.session,
        &a,
        "lut_register",
        json!({"name": "broken", "content": "not a cube"}),
    );
    assert_eq!(bad["code"], "invalid_request");
    let traversal = call_err(
        &fx.session,
        &a,
        "lut_register",
        json!({"name": "../escape", "content": cube}),
    );
    assert_eq!(traversal["code"], "invalid_request");

    let deleted = call(&fx.session, &a, "lut_delete", json!({"name": "warm-day"}));
    assert_eq!(deleted["data"]["deleted"], true);
    let missing = call_err(&fx.session, &a, "lut_delete", json!({"name": "warm-day"}));
    assert_eq!(missing["code"], "not_found");
}

#[test]
fn plugin_list_loads_sample_plugin_and_skill_packages_round_trip() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_path_buf();
    let bundle_path = dir.join("plugins.chamfer");
    let plugin_src =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/sample-tint/plugin.json");
    Bundle::create(
        &bundle_path,
        Project::new_with_rate(
            "Plugins",
            FrameRate::FPS_30,
            Resolution {
                width: 320,
                height: 180,
            },
        ),
    )
    .unwrap();
    let plugin_dir = bundle_path.join("plugins/sample-tint");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::copy(&plugin_src, plugin_dir.join("plugin.json")).unwrap();
    let session = ProjectSession::open(&bundle_path).unwrap();
    let a = actor("agent-a");

    let listed = call(&session, &a, "plugin_list", json!({}));
    assert_eq!(listed["data"]["count"], 1);
    assert_eq!(listed["data"]["effect_kinds"], json!(["tint"]));
    assert_eq!(listed["data"]["plugins"][0]["name"], "sample-tint");
    assert_eq!(
        listed["data"]["plugins"][0]["effects"][0]["processor"],
        "tint"
    );

    let ops = call(
        &session,
        &a,
        "op_apply",
        json!({
            "base_revision": 0,
            "ops": [{"type": "set_track_enabled", "track_id": "V1", "enabled": false}]
        }),
    );
    assert_eq!(ops["data"]["applied"], true);
    let caps = call(&session, &a, "capabilities", json!({}));
    assert!(caps["data"]["effects"]
        .as_array()
        .unwrap()
        .contains(&json!("tint")));
    assert!(caps["data"]["features"]
        .as_array()
        .unwrap()
        .contains(&json!("plugins")));

    let exported = call(
        &session,
        &a,
        "skill_export",
        json!({
            "name": "Shortform Pack",
            "description": "Vertical shorts with captions",
            "prompt": "Cut the rushes into a 60 second vertical short.",
            "recipes": ["rough-cut", "caption"],
            "tags": ["shortform"]
        }),
    );
    assert_eq!(exported["data"]["exported"], true);
    let path = exported["data"]["path"].as_str().unwrap();
    assert!(
        path.ends_with("skill.json") && path.contains("shortform-pack"),
        "path: {path}"
    );
    assert!(Path::new(path).is_file());
    let skills = call(&session, &a, "skill_list", json!({}));
    assert_eq!(skills["data"]["count"], 1);
    assert_eq!(skills["data"]["skills"][0]["name"], "Shortform Pack");
    assert_eq!(
        skills["data"]["skills"][0]["recipes"],
        json!(["rough-cut", "caption"])
    );

    let bad = call_err(
        &session,
        &a,
        "skill_export",
        json!({"name": "Bad Pack", "recipes": ["no-such-recipe"]}),
    );
    assert_eq!(bad["code"], "invalid_request");
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn make_color_video(path: &Path, color: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c={color}:s=128x96:d=1:r=30"),
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
        ])
        .arg(path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "ffmpeg failed to generate {color} clip");
}

#[test]
fn ffmpeg_scopes_visual_search_subject_track_and_branch_render() {
    if !ffmpeg_available() {
        return;
    }
    let fx = fixture("visual", 128, 96);
    let a = actor("agent-a");
    let red = fx.dir.join("red.mp4");
    let blue = fx.dir.join("blue.mp4");
    make_color_video(&red, "red");
    make_color_video(&blue, "blue");
    add_video_asset(&fx.session, &a, "asset-red", &red, 1);
    add_video_asset(&fx.session, &a, "asset-blue", &blue, 1);
    add_clip(&fx.session, &a, "clip-red", "asset-red", 0, 1);
    add_clip(&fx.session, &a, "clip-blue", "asset-blue", 1, 1);

    // Visual index: deterministic embeddings for 4 sampled timeline frames.
    let indexed = call(&fx.session, &a, "visual_index", json!({"samples": 4}));
    assert_eq!(indexed["data"]["indexed"], 4);
    assert_eq!(indexed["data"]["dim"], 64);
    assert_eq!(indexed["data"]["asset_id"], "timeline");

    let red_query = call(
        &fx.session,
        &a,
        "visual_search",
        json!({"time_ticks": Tick::from_millis(200).unwrap().get(), "limit": 4}),
    );
    let hits = red_query["data"]["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert!(
        hits[0]["time_ticks"].as_i64().unwrap() < TICKS_PER_SECOND,
        "red query should match a red (first second) shot: {:?}",
        hits[0]
    );
    let blue_query = call(
        &fx.session,
        &a,
        "visual_search",
        json!({"time_ticks": Tick::from_millis(1700).unwrap().get(), "limit": 4}),
    );
    let blue_hits = blue_query["data"]["hits"].as_array().unwrap();
    assert!(
        blue_hits[0]["time_ticks"].as_i64().unwrap() >= TICKS_PER_SECOND,
        "blue query should match a blue (second second) shot: {:?}",
        blue_hits[0]
    );

    // Scopes summarize the rendered frame and return full histogram data.
    let scopes = call(
        &fx.session,
        &a,
        "scopes_get",
        json!({"time_ticks": Tick::from_millis(300).unwrap().get()}),
    );
    assert_eq!(scopes["data"]["width"], 128);
    assert_eq!(scopes["data"]["height"], 96);
    let mean_luma = scopes["data"]["summary"]["mean_luma"].as_f64().unwrap();
    assert!(
        mean_luma > 20.0 && mean_luma < 100.0,
        "red frame mean luma: {mean_luma}"
    );
    let luma_bins = scopes["data"]["scopes"]["histogram"]["luma"]
        .as_array()
        .unwrap();
    assert_eq!(luma_bins.len(), 256);
    let total: u64 = luma_bins.iter().map(|value| value.as_u64().unwrap()).sum();
    assert_eq!(total, 128 * 96);

    // Subject tracking samples the timeline and stores subject hints.
    let tracked = call(
        &fx.session,
        &a,
        "subject_track",
        json!({"asset_id": "asset-red", "samples": 2}),
    );
    assert_eq!(tracked["data"]["stored"], true);
    assert_eq!(tracked["data"]["count"], 2);
    assert_eq!(tracked["data"]["hints"][0]["asset_id"], "asset-red");
    let stored = fx
        .session
        .index
        .lock()
        .unwrap()
        .get_typed("asset-red", "subjects")
        .unwrap();
    assert!(matches!(
        stored,
        Some(chamfer_index::AnalysisData::Subjects(_))
    ));

    // Branch render exports a branch snapshot while main stays untouched.
    call(
        &fx.session,
        &a,
        "branch_create",
        json!({"name": "render-alt"}),
    );
    let output = fx.dir.join("branch.mp4");
    let started = call(
        &fx.session,
        &a,
        "branch_render",
        json!({
            "branch": "render-alt",
            "output": output.display().to_string(),
            "crf": 30,
            "start_ticks": 0,
            "end_ticks": secs(1)
        }),
    );
    let job_id = started["data"]["job_id"].as_str().unwrap().to_owned();
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut status = String::new();
    while Instant::now() < deadline {
        let job = call(&fx.session, &a, "job_status", json!({"job_id": job_id}));
        status = job["data"]["job"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if status == "done" || status == "failed" || status == "cancelled" {
            if status != "done" {
                panic!("branch render job ended with {status}: {}", job["data"]);
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(status, "done", "branch render job did not finish in time");
    let bytes = std::fs::metadata(&output)
        .expect("branch output exists")
        .len();
    assert!(bytes > 500, "branch output too small: {bytes} bytes");
    // Main project never changed across the branch edits/render.
    assert_eq!(fx.session.revision(), 4);
}
