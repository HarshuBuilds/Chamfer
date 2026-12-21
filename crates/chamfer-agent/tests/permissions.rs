use chamfer_agent::permissions::{ActorConfig, ActorRegistry, PermissionMode};
use chamfer_agent::{call_tool, ProjectSession};
use chamfer_model::{Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn new_session(dir: &Path, name: &str) -> (Arc<ProjectSession>, PathBuf) {
    let path = dir.join(format!("{name}.chamfer"));
    Bundle::create(
        &path,
        Project::new_with_rate(
            name,
            FrameRate::FPS_30,
            Resolution {
                width: 180,
                height: 320,
            },
        ),
    )
    .unwrap();
    (ProjectSession::open(&path).unwrap(), path)
}

fn add_clip_op(track: &str, id: &str, start: i64, duration: i64) -> Value {
    json!({
        "type": "add_clip",
        "track_id": track,
        "clip": {
            "id": id,
            "name": id,
            "start": secs(start),
            "duration": secs(duration)
        }
    })
}

#[test]
fn read_only_mode_allows_reads_and_rejects_all_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (session, _path) = new_session(dir.path(), "ReadOnly");
    let actor = ActorConfig::new("reader", "tok", PermissionMode::ReadOnly);

    let capabilities = call_tool(&session, &actor, "capabilities", json!({})).unwrap();
    assert_eq!(capabilities.revision, 0);
    assert_eq!(capabilities.data["recipes"].as_array().unwrap().len(), 11);

    for (tool, args) in [
        (
            "op_preview",
            json!({"ops": [add_clip_op("V1", "clip-1", 0, 2)]}),
        ),
        (
            "op_apply",
            json!({"base_revision": 0, "ops": [add_clip_op("V1", "clip-1", 0, 2)]}),
        ),
        ("undo", json!({})),
        ("media_import", json!({"path": "x.mp4"})),
        ("analysis_start", json!({})),
        ("render_start", json!({"output": "out.mp4"})),
    ] {
        let err = call_tool(&session, &actor, tool, args).unwrap_err();
        assert_eq!(err.code, "forbidden", "tool {tool}");
        assert!(err.details["mode"] == "read_only" || err.message.contains("read"));
    }
    let audit = session.audit.read_all();
    assert!(audit
        .iter()
        .any(|entry| entry.outcome == "denied" && entry.tool == "op_apply"));
    assert!(audit
        .iter()
        .any(|entry| entry.outcome == "ok" && entry.tool == "capabilities"));
}

#[test]
fn suggest_mode_previews_and_returns_proposals_without_mutating() {
    let dir = tempfile::tempdir().unwrap();
    let (session, _path) = new_session(dir.path(), "Suggest");
    let actor = ActorConfig::new("suggester", "tok", PermissionMode::Suggest);
    let ops = json!([add_clip_op("V1", "clip-1", 0, 2)]);

    let preview = call_tool(&session, &actor, "op_preview", json!({"ops": ops})).unwrap();
    assert_eq!(preview.data["dry_run"], true);
    assert_eq!(
        preview.data["diff"]["clips"]["added"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let proposal = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({"base_revision": 0, "ops": ops, "intent": "try a clip"}),
    )
    .unwrap();
    assert_eq!(proposal.data["proposal"], true);
    assert_eq!(proposal.data["applied"], false);
    assert_eq!(proposal.revision, 0);
    assert_eq!(proposal.data["projected_revision"], 1);
    assert!(proposal.data["proposal_id"]
        .as_str()
        .unwrap()
        .starts_with("prop-"));

    // The project was not changed.
    let summary = call_tool(&session, &actor, "project_summary", json!({})).unwrap();
    assert_eq!(summary.revision, 0);
    assert_eq!(summary.data["tracks"][0]["clip_count"], 0);

    for (tool, args) in [
        ("undo", json!({})),
        ("render_start", json!({"output": "out.mp4"})),
        ("media_import", json!({"path": "x.mp4"})),
    ] {
        let err = call_tool(&session, &actor, tool, args).unwrap_err();
        assert_eq!(err.code, "forbidden", "tool {tool}");
    }
    let audit = session.audit.read_all();
    assert!(audit
        .iter()
        .any(|entry| entry.outcome == "proposal" && entry.tool == "op_apply"));
}

#[test]
fn edit_mode_requires_confirmation_for_destructive_ops_and_reports_stale_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let (session, _path) = new_session(dir.path(), "Edit");
    let actor = ActorConfig::new("editor", "tok", PermissionMode::Edit);

    let applied = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({
            "base_revision": 0,
            "ops": [add_clip_op("V1", "clip-1", 0, 2)],
            "intent": "add first clip"
        }),
    )
    .unwrap();
    assert_eq!(applied.data["verified"], true);
    assert_eq!(applied.data["receipt"]["revision"], 1);

    // Stale base revision returns conflict details.
    let stale = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({"base_revision": 0, "ops": [add_clip_op("V1", "clip-2", 2, 2)]}),
    )
    .unwrap_err();
    assert_eq!(stale.code, "stale_revision");
    assert_eq!(stale.details["expected_revision"], 1);
    assert_eq!(stale.details["provided_base_revision"], 0);
    assert!(stale.details["conflict"]["resolution"].as_str().is_some());

    // Destructive op needs a confirm token.
    let remove = json!({"type": "remove_clip", "track_id": "V1", "clip_id": "clip-1"});
    let needs_confirm = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({"base_revision": 1, "ops": [remove.clone()]}),
    )
    .unwrap_err();
    assert_eq!(needs_confirm.code, "confirmation_required");
    let token = needs_confirm.details["confirm_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(token.starts_with("confirm-"));

    let removed = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({"base_revision": 1, "ops": [remove], "confirm": token}),
    )
    .unwrap();
    assert_eq!(removed.data["verified"], true);
    assert_eq!(removed.data["receipt"]["revision"], 2);
    assert_eq!(
        removed.data["receipt"]["changed"]["clips"]["removed"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn autopilot_allows_destructive_ops_and_scopes_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let (session, _path) = new_session(dir.path(), "Autopilot");
    let mut actor = ActorConfig::new("auto", "tok", PermissionMode::Autopilot);
    actor.tracks = vec!["V1".to_owned()];

    let denied = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({"base_revision": 0, "ops": [add_clip_op("A1", "clip-1", 0, 2)]}),
    )
    .unwrap_err();
    assert_eq!(denied.code, "forbidden");

    let applied = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({"base_revision": 0, "ops": [add_clip_op("V1", "clip-1", 0, 2)]}),
    )
    .unwrap();
    assert_eq!(applied.data["verified"], true);

    let removed = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({
            "base_revision": 1,
            "ops": [{"type": "remove_clip", "track_id": "V1", "clip_id": "clip-1"}]
        }),
    )
    .unwrap();
    assert_eq!(removed.data["receipt"]["revision"], 2);
}

#[test]
fn scopes_and_folder_allowlist_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let (session, _path) = new_session(dir.path(), "Scopes");

    let mut read_only_scopes = ActorConfig::new("scoped", "tok", PermissionMode::Autopilot);
    read_only_scopes.scopes = vec!["read".into()];
    let err = call_tool(
        &session,
        &read_only_scopes,
        "op_apply",
        json!({"base_revision": 0, "ops": [add_clip_op("V1", "clip-1", 0, 2)]}),
    )
    .unwrap_err();
    assert_eq!(err.code, "forbidden");
    assert_eq!(err.details["required_any"], json!(["write"]));
    call_tool(&session, &read_only_scopes, "project_summary", json!({})).unwrap();

    let allowed_dir = dir.path().join("allowed");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    let inside_file = allowed_dir.join("inside.mp4");
    let outside_file = outside_dir.join("outside.mp4");
    std::fs::write(&inside_file, b"not real media").unwrap();
    std::fs::write(&outside_file, b"not real media").unwrap();

    let mut actor = ActorConfig::new("importer", "tok", PermissionMode::Autopilot);
    actor.allowlist = vec![allowed_dir.clone()];
    actor.scopes = vec!["*".into()];

    let denied = call_tool(
        &session,
        &actor,
        "media_import",
        json!({"paths": [outside_file.display().to_string()]}),
    )
    .unwrap_err();
    assert_eq!(denied.code, "forbidden");
    assert!(denied.details["allowlist"].is_array());

    let imported = call_tool(
        &session,
        &actor,
        "media_import",
        json!({"paths": [inside_file.display().to_string()]}),
    )
    .unwrap();
    assert_eq!(imported.data["verified"], true);
    assert_eq!(imported.data["assets"].as_array().unwrap().len(), 1);
    assert_eq!(imported.data["receipt"]["revision"], 1);
}

#[test]
fn kill_switch_revokes_tokens_and_blocks_tool_calls() {
    let dir = tempfile::tempdir().unwrap();
    let (session, _path) = new_session(dir.path(), "Kill");
    let actor = ActorConfig::new("agent", "secret", PermissionMode::Autopilot);
    let registry = ActorRegistry::new(vec![actor.clone()]);

    assert_eq!(registry.authenticate("secret").unwrap().name, "agent");
    assert_eq!(
        registry.authenticate("wrong").unwrap_err().code,
        "unauthorized"
    );
    assert!(registry.revoke("agent"));
    let err = registry.authenticate("secret").unwrap_err();
    assert_eq!(err.code, "killed");
    assert!(!registry.revoke("missing"));

    let mut revoked = actor;
    revoked.revoked = true;
    let err = call_tool(&session, &revoked, "project_summary", json!({})).unwrap_err();
    assert_eq!(err.code, "killed");
    let audit = session.audit.read_all();
    assert!(audit.iter().any(|entry| entry.outcome == "killed"));
}
