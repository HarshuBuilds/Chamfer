//! M3-11 gate demo test: human + agent live co-editing through the embedded
//! server, live activity/pulse, agent-batch undo, and export.

use serde_json::json;
use std::process::Command;

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

#[test]
fn m3_gate_human_and_agent_coedit_undo_and_export() {
    if !ffmpeg_available() {
        eprintln!("skipping M3 gate demo test: ffmpeg/ffprobe not available");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let summary = chamfer_ui::gate::run_gate_demo(dir.path()).expect("gate demo");
    assert_eq!(summary["ok"], json!(true), "gate summary: {summary:#}");
    assert_eq!(summary["human_sees_agent_clip_live"], json!(true));
    assert_eq!(summary["activity_has_agent_entry"], json!(true));
    assert_eq!(summary["agent_pulse_seen"], json!(true));
    assert_eq!(summary["human_undo_ok"], json!(true));
    assert_eq!(summary["agent_clip_removed_after_undo"], json!(true));
    assert_eq!(summary["agent_api_sees_undo"], json!(true));
    assert_eq!(summary["final_clip_visible_live"], json!(true));
    assert!(summary["panel_count"].as_u64().unwrap() >= 7);
    assert!(summary["receipts_verified"].as_u64().unwrap() >= 3);
    assert_eq!(summary["export"]["status"], json!("done"));
    assert!(summary["export"]["bytes"].as_u64().unwrap() > 10_000);
    let probe = &summary["export"]["probe"];
    assert_eq!(probe["streams"][0]["codec_name"], json!("h264"));
    assert_eq!(probe["streams"][0]["width"], json!(640));
    assert_eq!(probe["streams"][0]["height"], json!(360));
}
