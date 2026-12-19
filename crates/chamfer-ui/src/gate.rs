//! M3 gate demo: a human and an agent edit the same timeline live through the
//! desktop app, the external agent talks over the embedded local server, the
//! human sees the agent's changes, undoes the agent batch, and exports.

use crate::backend::{default_agent_actor, human_actor};
use crate::desktop::{embedded_state, http_get, http_post_json, HeadlessUi, RunningServer};
use crate::error::UiError;
use crate::state::ChamferApp;
use chamfer_time::{FrameRate, Tick};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn generate_video(path: &Path, width: u32, height: u32, seconds: &str) -> Result<(), UiError> {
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
        ])
        .arg(path)
        .status()
        .map_err(|err| UiError::new("io_error", format!("ffmpeg failed to start: {err}")))?;
    if !status.success() {
        return Err(UiError::new("io_error", "ffmpeg failed to generate source"));
    }
    Ok(())
}

fn generate_audio(path: &Path, seconds: &str) -> Result<(), UiError> {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=440:sample_rate=48000:duration={seconds}"),
            "-ac",
            "2",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(path)
        .status()
        .map_err(|err| UiError::new("io_error", format!("ffmpeg failed to start: {err}")))?;
    if !status.success() {
        return Err(UiError::new("io_error", "ffmpeg failed to generate audio"));
    }
    Ok(())
}

fn probe_summary(path: &Path) -> Value {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,nb_frames",
            "-of",
            "json",
        ])
        .arg(path)
        .output();
    match output {
        Ok(output) if output.status.success() => {
            serde_json::from_slice::<Value>(&output.stdout).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

/// Run the full M3 gate scenario in `work_dir` and return a JSON summary.
pub fn run_gate_demo(work_dir: &Path) -> Result<Value, UiError> {
    if !ffmpeg_available() {
        return Err(UiError::new(
            "media_unavailable",
            "ffmpeg and ffprobe are required for the M3 gate demo",
        ));
    }
    std::fs::create_dir_all(work_dir)
        .map_err(|err| UiError::new("io_error", format!("cannot create work dir: {err}")))?;
    let source = work_dir.join("source.mp4");
    let music = work_dir.join("music.wav");
    let duration_seconds = "2";
    generate_video(&source, 640, 360, duration_seconds)?;
    generate_audio(&music, duration_seconds)?;

    let bundle = work_dir.join("M3Gate.chamfer");
    if bundle.exists() {
        std::fs::remove_dir_all(&bundle)
            .map_err(|err| UiError::new("io_error", format!("cannot reset bundle: {err}")))?;
    }
    let output_mp4 = work_dir.join("m3-gate.mp4");
    let _ = std::fs::remove_file(&output_mp4);

    // Embedded server: human owner + external agent.
    let human = human_actor();
    let agent = default_agent_actor();
    let state = embedded_state(human.clone(), agent.clone());
    let server = RunningServer::start(state.clone(), 0)?;
    let addr = server.addr;

    // Desktop app opens the project and shares the session with the server.
    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = work_dir.join("config");
    app.lifecycle.recent.clear();
    let open_started = Instant::now();
    app.open_project(
        &bundle,
        "M3 Gate",
        640,
        360,
        FrameRate::FPS_30,
        Some(state.clone()),
    )?;
    let open_ms = open_started.elapsed().as_secs_f64() * 1000.0;
    let session_id = app
        .backend
        .as_ref()
        .map(|backend| backend.session.id.clone())
        .ok_or_else(|| UiError::new("internal_error", "session missing after open"))?;
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.idle(&mut app, 2);
    let panel_count = app.panel_rects.len();

    // ---- External agent over HTTP: import media ------------------------
    let agent_token = agent.token.clone();
    let tools_base = format!("/v1/projects/{session_id}/tools");
    let (status, imported) = http_post_json(
        addr,
        &format!("{tools_base}/media_import"),
        Some(&agent_token),
        &json!({
            "paths": [source.display().to_string(), music.display().to_string()],
            "intent": "agent imports rushes and music"
        }),
    )
    .map_err(|err| UiError::new("server_error", err))?;
    if status != 200 || imported.pointer("/data/verified").and_then(Value::as_bool) != Some(true) {
        return Err(UiError::new(
            "server_error",
            format!("agent media_import failed: status {status}, body {imported}"),
        ));
    }
    let mut receipts_verified = 1u64;
    let assets = imported
        .pointer("/data/assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let video_asset = assets
        .iter()
        .find(|asset| asset.get("kind").and_then(Value::as_str) == Some("video"))
        .cloned()
        .ok_or_else(|| UiError::new("internal_error", "no video asset imported"))?;
    let audio_asset = assets
        .iter()
        .find(|asset| asset.get("kind").and_then(Value::as_str) == Some("audio"))
        .cloned()
        .ok_or_else(|| UiError::new("internal_error", "no audio asset imported"))?;
    let video_id = video_asset["id"].as_str().unwrap_or_default().to_owned();
    let audio_id = audio_asset["id"].as_str().unwrap_or_default().to_owned();
    let video_ticks = video_asset["duration"].as_i64().unwrap_or(0);
    let audio_ticks = audio_asset["duration"].as_i64().unwrap_or(0);
    let revision = imported["revision"].as_u64().unwrap_or(0);

    app.sync_now();
    let media_seen_live = app.doc.project.assets.len() >= 2;

    // ---- External agent over HTTP: first cut batch ---------------------
    let first_batch_ops = json!([
        {
            "type": "add_clip",
            "track_id": "V1",
            "clip": {
                "id": "agent-clip-1",
                "name": "agent cut",
                "asset_id": video_id,
                "start": 0,
                "duration": video_ticks,
                "source_start": 0
            }
        },
        {
            "type": "add_clip",
            "track_id": "A1",
            "clip": {
                "id": "agent-music-1",
                "name": "agent music",
                "asset_id": audio_id,
                "start": 0,
                "duration": audio_ticks,
                "source_start": 0
            }
        }
    ]);
    let (status, first_apply) = http_post_json(
        addr,
        &format!("{tools_base}/op_apply"),
        Some(&agent_token),
        &json!({
            "base_revision": revision,
            "intent": "agent builds the first cut",
            "ops": first_batch_ops
        }),
    )
    .map_err(|err| UiError::new("server_error", err))?;
    if status != 200
        || first_apply
            .pointer("/data/verified")
            .and_then(Value::as_bool)
            != Some(true)
    {
        return Err(UiError::new(
            "server_error",
            format!("agent op_apply failed: status {status}, body {first_apply}"),
        ));
    }
    receipts_verified += 1;
    let agent_batch_revision = first_apply["revision"].as_u64().unwrap_or(0);

    // Human UI pumps events: agent changes appear live with activity + pulse.
    app.sync_now();
    ui.idle(&mut app, 2);
    let clip_present = app
        .doc
        .project
        .find_clip(&chamfer_model::ClipId::new("agent-clip-1"))
        .is_some();
    let activity_has_agent = app
        .activity
        .entries
        .iter()
        .any(|entry| entry.actor == "agent" && entry.revision == Some(agent_batch_revision));
    let agent_pulse = app.clip_is_pulsing(&chamfer_model::ClipId::new("agent-clip-1"))
        || app.pulses.values().any(|frames| *frames > 0);

    // ---- Human undoes the agent batch from the UI ----------------------
    let undo_ok = app.undo_batch(agent_batch_revision);
    ui.idle(&mut app, 1);
    let clip_removed_after_undo = app
        .doc
        .project
        .find_clip(&chamfer_model::ClipId::new("agent-clip-1"))
        .is_none();
    let (status, timeline) = http_get(
        addr,
        &format!("/v1/projects/{session_id}/tools/timeline_get"),
        Some(&agent_token),
    )
    .unwrap_or((0, Value::Null));
    let _ = (status, timeline);
    // Verify over the agent API with a real POST tool call.
    let (status, timeline) = http_post_json(
        addr,
        &format!("{tools_base}/timeline_get"),
        Some(&agent_token),
        &json!({}),
    )
    .map_err(|err| UiError::new("server_error", err))?;
    let agent_sees_undo = status == 200
        && !timeline
            .pointer("/data/tracks")
            .map(|tracks| tracks.to_string().contains("agent-clip-1"))
            .unwrap_or(true);

    // ---- Agent applies another batch (the cut that ships) --------------
    let current_revision = app.doc.revision;
    let second_ops = json!([
        {
            "type": "add_clip",
            "track_id": "V1",
            "clip": {
                "id": "agent-clip-2",
                "name": "agent final cut",
                "asset_id": video_id,
                "start": 0,
                "duration": video_ticks,
                "source_start": 0
            }
        },
        {
            "type": "add_clip",
            "track_id": "A1",
            "clip": {
                "id": "agent-music-2",
                "name": "agent music",
                "asset_id": audio_id,
                "start": 0,
                "duration": audio_ticks,
                "source_start": 0
            }
        },
        {
            "type": "add_caption",
            "caption": {
                "id": "agent-caption-1",
                "text": "Live human + agent co-edit",
                "range": {"start": 0, "end": 254016000000i64 * 2},
                "style": {"preset": "outline"}
            }
        }
    ]);
    let (status, second_apply) = http_post_json(
        addr,
        &format!("{tools_base}/op_apply"),
        Some(&agent_token),
        &json!({
            "base_revision": current_revision,
            "intent": "agent adds final cut and caption",
            "ops": second_ops
        }),
    )
    .map_err(|err| UiError::new("server_error", err))?;
    if status != 200
        || second_apply
            .pointer("/data/verified")
            .and_then(Value::as_bool)
            != Some(true)
    {
        return Err(UiError::new(
            "server_error",
            format!("agent second op_apply failed: status {status}, body {second_apply}"),
        ));
    }
    receipts_verified += 1;
    let live_revision = second_apply["revision"].as_u64().unwrap_or(0);
    app.sync_now();
    ui.idle(&mut app, 3);
    let final_clip_visible = app
        .doc
        .project
        .find_clip(&chamfer_model::ClipId::new("agent-clip-2"))
        .is_some();
    let caption_count = app.doc.project.captions.len();

    // ---- Human exports from the render queue ---------------------------
    let export_started = app.start_export(Some(&output_mp4.display().to_string()));
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut export_status = String::new();
    while Instant::now() < deadline {
        app.refresh_jobs();
        if let Some(job) = app.render_ui.jobs.last() {
            export_status = format!("{:?}", job.status).to_lowercase();
            if job.status.is_terminal() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    app.refresh_jobs();
    let job = app.render_ui.jobs.last().cloned();
    let output_bytes = std::fs::metadata(&output_mp4)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let probe = probe_summary(&output_mp4);
    let export_done = job
        .as_ref()
        .is_some_and(|job| job.status == chamfer_agent::JobStatus::Done)
        && output_bytes > 0;
    if !export_done {
        let error = job
            .as_ref()
            .and_then(|job| job.error.clone())
            .unwrap_or_else(|| "export did not finish".to_owned());
        return Err(UiError::new("render_failed", error));
    }

    let panels: Vec<String> = app
        .panel_rects
        .keys()
        .map(|key| (*key).to_owned())
        .collect();
    let activity_entries = app.activity.entries.len();
    app.save();
    let ok = media_seen_live
        && clip_present
        && activity_has_agent
        && agent_pulse
        && undo_ok
        && clip_removed_after_undo
        && agent_sees_undo
        && final_clip_visible
        && export_done;
    let summary = json!({
        "ok": ok,
        "server_url": server.url,
        "session_id": session_id,
        "project_open": app.is_open(),
        "panels": panels,
        "panel_count": panel_count,
        "open_ms": open_ms,
        "assets_imported": app.doc.project.assets.len(),
        "media_seen_live": media_seen_live,
        "agent_batch_revision": agent_batch_revision,
        "human_sees_agent_clip_live": clip_present,
        "activity_has_agent_entry": activity_has_agent,
        "agent_pulse_seen": agent_pulse,
        "human_undo_ok": undo_ok,
        "agent_clip_removed_after_undo": clip_removed_after_undo,
        "agent_api_sees_undo": agent_sees_undo,
        "final_clip_visible_live": final_clip_visible,
        "live_revision": live_revision,
        "final_revision": app.doc.revision,
        "captions": caption_count,
        "activity_entries": activity_entries,
        "receipts_verified": receipts_verified,
        "export": {
            "started": export_started,
            "status": export_status,
            "job_id": job.as_ref().map(|job| job.id.clone()),
            "output": output_mp4.display().to_string(),
            "bytes": output_bytes,
            "probe": probe
        }
    });
    Ok(summary)
}

/// Verify a tick helper is exported for tests (unused placeholder).
#[must_use]
pub fn gate_tick_seconds(seconds: i64) -> Tick {
    Tick::from_seconds(seconds).unwrap_or(Tick::ZERO)
}
