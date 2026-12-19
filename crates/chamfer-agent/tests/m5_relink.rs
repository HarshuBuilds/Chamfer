//! M5-04: offline media stays a valid project and relinks atomically.

use chamfer_agent::permissions::{ActorConfig, PermissionMode};
use chamfer_agent::{call_tool, ProjectSession};
use chamfer_model::{Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).expect("seconds")
}

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn generate_video(path: &Path) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=30:duration=1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "32",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
}

fn generate_audio(path: &Path) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
}

struct Fixture {
    _temp: tempfile::TempDir,
    dir: PathBuf,
    bundle: PathBuf,
    session: Arc<ProjectSession>,
    actor: ActorConfig,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_path_buf();
    let bundle = dir.join("Offline.chamfer");
    Bundle::create(
        &bundle,
        Project::new_with_rate(
            "Offline",
            FrameRate::FPS_30,
            Resolution {
                width: 160,
                height: 90,
            },
        ),
    )
    .unwrap();
    let session = ProjectSession::open(&bundle).unwrap();
    let mut actor = ActorConfig::new("tester", "token", PermissionMode::Autopilot);
    actor.allowlist = vec![dir.clone()];
    Fixture {
        _temp: temp,
        dir,
        bundle,
        session,
        actor,
    }
}

#[test]
fn offline_media_relinks_by_folder_atomically_and_survives_reopen() {
    if !ffmpeg_available() {
        eprintln!("skipping M5-04 relink test: ffmpeg/ffprobe not installed");
        return;
    }
    let fx = fixture();
    let media = fx.dir.join("media");
    std::fs::create_dir_all(&media).unwrap();
    let video = media.join("clip.mp4");
    let audio = media.join("tone.wav");
    generate_video(&video);
    generate_audio(&audio);

    let imported = call_tool(
        &fx.session,
        &fx.actor,
        "media_import",
        json!({"paths": [video.display().to_string(), audio.display().to_string()], "intent": "import"}),
    )
    .unwrap();
    let imported_assets = imported.data["assets"].as_array().expect("imported assets");
    assert_eq!(imported_assets.len(), 2);
    let video_id = imported_assets
        .iter()
        .find(|asset| asset["kind"] == "video")
        .and_then(|asset| asset["id"].as_str())
        .expect("video asset id")
        .to_owned();
    let audio_id = imported_assets
        .iter()
        .find(|asset| asset["kind"] == "audio")
        .and_then(|asset| asset["id"].as_str())
        .expect("audio asset id")
        .to_owned();

    call_tool(
        &fx.session,
        &fx.actor,
        "op_apply",
        json!({
            "base_revision": fx.session.revision(),
            "intent": "cut offline fixture",
            "ops": [
                {
                    "type": "add_clip",
                    "track_id": "V1",
                    "clip": {
                        "id": "video-clip", "name": "video",
                        "asset_id": video_id, "start": 0, "duration": secs(1)
                    }
                },
                {
                    "type": "add_clip",
                    "track_id": "A1",
                    "clip": {
                        "id": "audio-clip", "name": "audio",
                        "asset_id": audio_id, "start": 0, "duration": secs(1)
                    }
                }
            ]
        }),
    )
    .unwrap();
    let before = call_tool(&fx.session, &fx.actor, "media_list", json!({})).unwrap();
    assert!(before.data["assets"]
        .as_array()
        .unwrap()
        .iter()
        .all(|asset| asset["exists"] == true));

    // Move every media file offline: the project still opens and stays intact.
    let moved = fx.dir.join("moved");
    std::fs::rename(&media, &moved).unwrap();
    let reopened = ProjectSession::open(&fx.bundle).unwrap();
    let reopened_project = reopened
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    assert_eq!(reopened_project.assets.len(), 2);
    assert_eq!(
        reopened_project
            .sequence()
            .unwrap()
            .tracks
            .iter()
            .map(|track| track.clips.len())
            .sum::<usize>(),
        2
    );

    let offline_list = call_tool(&fx.session, &fx.actor, "media_list", json!({})).unwrap();
    assert!(offline_list.data["assets"]
        .as_array()
        .unwrap()
        .iter()
        .all(|asset| asset["exists"] == false));
    let missing = call_tool(&fx.session, &fx.actor, "media_relink", json!({})).unwrap();
    assert_eq!(missing.data["applied"], false);
    assert_eq!(missing.data["missing"].as_array().unwrap().len(), 2);

    // Rendering offline media fails with a clear typed error, not corruption.
    let render_error = call_tool(
        &fx.session,
        &fx.actor,
        "render_frame",
        json!({"time_ticks": 0}),
    )
    .unwrap_err();
    assert!(
        render_error.message.contains("offline"),
        "expected offline error, got {:?}",
        render_error
    );

    // A bad explicit relink target is rejected and does not change the project.
    let bad = call_tool(
        &fx.session,
        &fx.actor,
        "media_relink",
        json!({"asset_id": video_id, "path": moved.join("missing.mp4").display().to_string()}),
    )
    .unwrap_err();
    assert_eq!(bad.code, "not_found");
    let docs = serde_json::to_value(
        fx.session
            .bundle
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .project()
            .assets
            .iter()
            .map(|asset| (&asset.id, &asset.path))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(docs.to_string().contains("media"));

    // Dry-run plans both relinks without touching the revision.
    let revision_before = fx.session.revision();
    let dry = call_tool(
        &fx.session,
        &fx.actor,
        "media_relink",
        json!({"folder": moved.display().to_string(), "dry_run": true}),
    )
    .unwrap();
    assert_eq!(dry.data["applied"], false);
    assert_eq!(dry.data["dry_run"], true);
    assert_eq!(dry.data["resolved"].as_array().unwrap().len(), 2);
    assert_eq!(fx.session.revision(), revision_before);

    // Apply both relinks in one atomic batch; read-back is verified.
    let applied = call_tool(
        &fx.session,
        &fx.actor,
        "media_relink",
        json!({"folder": moved.display().to_string()}),
    )
    .unwrap();
    assert_eq!(applied.data["applied"], true);
    assert_eq!(applied.data["resolved"].as_array().unwrap().len(), 2);
    assert_eq!(applied.data["missing"].as_array().unwrap().len(), 0);
    assert_eq!(applied.data["verified"], true);
    let online = call_tool(&fx.session, &fx.actor, "media_list", json!({})).unwrap();
    assert!(online.data["assets"]
        .as_array()
        .unwrap()
        .iter()
        .all(|asset| asset["exists"] == true));

    // One undo restores both paths; relinking again brings media back.
    call_tool(&fx.session, &fx.actor, "undo", json!({})).unwrap();
    let undone = call_tool(&fx.session, &fx.actor, "media_relink", json!({})).unwrap();
    assert_eq!(undone.data["missing"].as_array().unwrap().len(), 2);
    let reapplied = call_tool(
        &fx.session,
        &fx.actor,
        "media_relink",
        json!({"folder": moved.display().to_string()}),
    )
    .unwrap();
    assert_eq!(reapplied.data["applied"], true);

    // Rendering succeeds again and the relinked paths persist on disk.
    let frame = call_tool(
        &fx.session,
        &fx.actor,
        "render_frame",
        json!({"time_ticks": 0}),
    )
    .unwrap();
    assert!(PathBuf::from(frame.data["path"].as_str().unwrap()).is_file());
    let disk = Bundle::open(&fx.bundle).unwrap();
    for asset in &disk.project().assets {
        assert!(
            asset.path.contains("moved"),
            "path not persisted: {}",
            asset.path
        );
        assert!(Path::new(&asset.path).is_file());
    }

    // Relink back to the original folder layout and verify it still renders.
    std::fs::rename(&moved, &media).unwrap();
    let back = call_tool(
        &fx.session,
        &fx.actor,
        "media_relink",
        json!({"folder": media.display().to_string()}),
    )
    .unwrap();
    assert_eq!(back.data["applied"], true);
    assert_eq!(back.data["missing"].as_array().unwrap().len(), 0);
    let frame_again = call_tool(
        &fx.session,
        &fx.actor,
        "render_frame",
        json!({"time_ticks": 0}),
    )
    .unwrap();
    assert!(frame_again.data["path"].as_str().is_some());

    // Explicit relink of one asset works too.
    let single = call_tool(
        &fx.session,
        &fx.actor,
        "media_relink",
        json!({
            "asset_id": video_id,
            "path": media.join("clip.mp4").display().to_string()
        }),
    )
    .unwrap();
    assert_eq!(single.data["applied"], true);
    assert_eq!(single.data["verified"], true);
    let _missing: Value = json!({});
}
