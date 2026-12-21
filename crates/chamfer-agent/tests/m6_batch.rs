//! M6-17 engine batch semantics: sequential execution, stop-on-error,
//! non-atomic partial effects, per-call permission/lock enforcement, and one
//! audit row per attempted call (ADR-023).

use chamfer_agent::{
    call_tool, call_tool_batch, parse_batch_request, ActorConfig, PermissionMode, ProjectSession,
};
use chamfer_model::{Project, Resolution};
use chamfer_store::Bundle;
use chamfer_time::FrameRate;
use serde_json::{json, Value};
use std::sync::Arc;

fn actor(name: &str, token: &str, mode: PermissionMode, scopes: &[&str]) -> ActorConfig {
    let mut actor = ActorConfig::new(name, token, mode);
    actor.scopes = scopes.iter().map(|scope| (*scope).to_owned()).collect();
    actor
}

struct Fixture {
    _dir: tempfile::TempDir,
    session: Arc<ProjectSession>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = dir.path().join("Batch.chamfer");
    Bundle::create(
        &bundle,
        Project::new_with_rate(
            "Batch",
            FrameRate::FPS_30,
            Resolution {
                width: 180,
                height: 320,
            },
        ),
    )
    .expect("bundle");
    let session = ProjectSession::open(&bundle).expect("session");
    Fixture { _dir: dir, session }
}

fn clip_ops(id: &str, start: i64) -> Value {
    json!([{
        "type": "add_clip",
        "track_id": "V1",
        "clip": {"id": id, "name": id, "start": start, "duration": 30_000_000_000i64}
    }])
}

fn run_batch(session: &Arc<ProjectSession>, actor: &ActorConfig, request: Value) -> Value {
    let parsed = parse_batch_request(&request).expect("valid batch request");
    call_tool_batch(session, actor, &parsed)
}

#[test]
fn batch_stops_on_error_and_keeps_partial_effects() {
    let fx = fixture();
    let agent = actor("agent", "token-agent", PermissionMode::Autopilot, &["*"]);

    let batch = run_batch(
        &fx.session,
        &agent,
        json!({
            "calls": [
                {
                    "tool": "op_apply",
                    "arguments": {"base_revision": 0, "ops": clip_ops("c1", 0)}
                },
                {"tool": "no_such_tool", "arguments": {}},
                {"tool": "project_summary", "arguments": {}}
            ]
        }),
    );
    assert_eq!(batch["ok"], false);
    assert_eq!(batch["count"], 3);
    assert_eq!(batch["executed"], 2);
    assert_eq!(batch["succeeded"], 1);
    assert_eq!(batch["failed"], 1);
    assert_eq!(batch["skipped"], 1);
    assert_eq!(batch["stop_on_error"], true);
    assert_eq!(batch["revision"], 1);

    let results = batch["results"].as_array().expect("results");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["index"], 0);
    assert_eq!(results[0]["tool"], "op_apply");
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["revision"], 1);
    assert_eq!(results[0]["data"]["verified"], true);

    // The second call fails, is not rolled back, and the third is skipped.
    assert_eq!(results[1]["index"], 1);
    assert_eq!(results[1]["tool"], "no_such_tool");
    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["error"]["code"], "invalid_request");
    assert_eq!(results[1]["revision"], 1);
    assert_eq!(results[2]["index"], 2);
    assert_eq!(results[2]["ok"], false);
    assert_eq!(results[2]["skipped"], true);
    assert_eq!(results[2]["reason"], "stopped_after_error");
    assert_eq!(results[2]["revision"], 1);

    // One audit row per attempted call, including the unknown tool failure;
    // the skipped call has no audit row.
    let audit = fx.session.audit.read_all();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].tool, "op_apply");
    assert_eq!(audit[0].outcome, "ok");
    assert_eq!(audit[1].tool, "no_such_tool");
    assert_eq!(audit[1].outcome, "error");

    // The successful call stays committed: the clip exists at revision 1.
    assert_eq!(fx.session.revision(), 1);
    let timeline = call_tool(
        &fx.session,
        &agent,
        "timeline_get",
        json!({"detail": "compact"}),
    )
    .expect("timeline_get")
    .to_json();
    let tracks = timeline["data"]["tracks"].as_array().expect("tracks");
    let clips: Vec<&Value> = tracks
        .iter()
        .filter(|track| track["id"] == "V1")
        .flat_map(|track| track["clips"].as_array().expect("track clips").iter())
        .collect();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0]["id"], "c1");
}

#[test]
fn batch_continues_when_stop_on_error_is_false() {
    let fx = fixture();
    let agent = actor("agent", "token-agent", PermissionMode::Autopilot, &["*"]);

    let batch = run_batch(
        &fx.session,
        &agent,
        json!({
            "stop_on_error": false,
            "calls": [
                {"tool": "project_summary", "arguments": {}},
                {"tool": "no_such_tool", "arguments": {}},
                {"tool": "capabilities", "arguments": {}}
            ]
        }),
    );
    assert_eq!(batch["ok"], false);
    assert_eq!(batch["count"], 3);
    assert_eq!(batch["executed"], 3);
    assert_eq!(batch["succeeded"], 2);
    assert_eq!(batch["failed"], 1);
    assert_eq!(batch["skipped"], 0);
    assert_eq!(batch["stop_on_error"], false);
    let results = batch["results"].as_array().expect("results");
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["tool"], "project_summary");
    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["error"]["code"], "invalid_request");
    assert_eq!(results[2]["ok"], true);
    assert_eq!(results[2]["tool"], "capabilities");
    assert!(results[2]["data"].is_object());
    assert_eq!(fx.session.audit.read_all().len(), 3);
}

#[test]
fn batch_enforces_permissions_audit_and_locks_per_call() {
    let fx = fixture();
    let reader = actor(
        "reader",
        "token-reader",
        PermissionMode::ReadOnly,
        &["read"],
    );

    // Read-only actor: the write is denied and audited; the read is skipped
    // because stop_on_error defaults to true.
    let denied = run_batch(
        &fx.session,
        &reader,
        json!({
            "calls": [
                {
                    "tool": "op_apply",
                    "arguments": {"base_revision": 0, "ops": clip_ops("denied", 0)}
                },
                {"tool": "project_summary", "arguments": {}}
            ]
        }),
    );
    assert_eq!(denied["ok"], false);
    assert_eq!(denied["executed"], 1);
    assert_eq!(denied["failed"], 1);
    assert_eq!(denied["skipped"], 1);
    let results = denied["results"].as_array().expect("results");
    assert_eq!(results[0]["ok"], false);
    assert_eq!(results[0]["error"]["code"], "forbidden");
    assert_eq!(results[1]["skipped"], true);
    assert_eq!(fx.session.revision(), 0);
    let audit = fx.session.audit.read_all();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].actor, "reader");
    assert_eq!(audit[0].tool, "op_apply");
    assert_eq!(audit[0].outcome, "denied");

    // Malformed batch requests are rejected before any call or audit row.
    let malformed = parse_batch_request(&json!({"calls": []})).expect_err("empty calls");
    assert_eq!(malformed.code, "invalid_request");
    assert_eq!(fx.session.audit.read_all().len(), 1);

    // Lock enforcement: another owner holding V1 blocks op_apply and skips
    // the following call.
    let owner = actor("owner", "token-owner", PermissionMode::Autopilot, &["*"]);
    let other = actor("other", "token-other", PermissionMode::Autopilot, &["*"]);
    call_tool(
        &fx.session,
        &owner,
        "lock_acquire",
        json!({"tracks": ["V1"], "ttl_ms": 60_000, "note": "batch test"}),
    )
    .expect("lock_acquire");

    let locked = run_batch(
        &fx.session,
        &other,
        json!({
            "calls": [
                {
                    "tool": "op_apply",
                    "arguments": {"base_revision": 0, "ops": clip_ops("locked", 0)}
                },
                {"tool": "capabilities", "arguments": {}}
            ]
        }),
    );
    assert_eq!(locked["ok"], false);
    assert_eq!(locked["executed"], 1);
    assert_eq!(locked["failed"], 1);
    assert_eq!(locked["skipped"], 1);
    let results = locked["results"].as_array().expect("results");
    assert_eq!(results[0]["ok"], false);
    assert_eq!(results[0]["error"]["code"], "locked");
    assert_eq!(results[1]["skipped"], true);
    assert_eq!(fx.session.revision(), 0);
    let audit = fx.session.audit.read_all();
    assert_eq!(audit.len(), 3);
    assert_eq!(audit[1].tool, "lock_acquire");
    assert_eq!(audit[1].outcome, "ok");
    assert_eq!(audit[2].actor, "other");
    assert_eq!(audit[2].tool, "op_apply");
    assert_eq!(audit[2].outcome, "error");
}
