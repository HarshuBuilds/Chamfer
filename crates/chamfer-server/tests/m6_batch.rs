//! M6-17 HTTP `POST /v1/projects/{project}/tools/batch` and MCP `tools/batch`
//! integration tests (ADR-023).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use chamfer_agent::permissions::{ActorConfig, PermissionMode};
use chamfer_server::{router, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

fn actor(name: &str, mode: PermissionMode, token: &str, scopes: &[&str]) -> ActorConfig {
    let mut actor = ActorConfig::new(name, token, mode);
    actor.scopes = scopes.iter().map(|scope| (*scope).to_owned()).collect();
    actor
}

fn state_with(dir: &std::path::Path) -> AppState {
    let mut agent = actor(
        "agent",
        PermissionMode::Autopilot,
        "agenttoken",
        &["read", "write", "render", "analysis", "media"],
    );
    agent.allowlist = vec![dir.to_path_buf()];
    let mut reader = actor("reader", PermissionMode::ReadOnly, "readtoken", &["read"]);
    reader.allowlist = vec![dir.to_path_buf()];
    AppState::new(vec![agent, reader])
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let body = match body {
        Some(value) => Body::from(value.to_string()),
        None => Body::empty(),
    };
    let request = if method == "POST" {
        builder
            .header("content-type", "application/json")
            .body(body)
            .unwrap()
    } else {
        builder.body(body).unwrap()
    };
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

fn clip_op(id: &str, start: i64) -> Value {
    json!({
        "type": "add_clip",
        "track_id": "V1",
        "clip": {"id": id, "name": id, "start": start, "duration": 60_000_000_000i64}
    })
}

async fn open_session(app: &Router, dir: &std::path::Path, name: &str) -> String {
    let project = dir.join(name);
    let (status, opened) = call(
        app,
        "POST",
        "/v1/projects/open",
        Some("agenttoken"),
        Some(json!({"path": project.display().to_string(), "width": 180, "height": 320})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    opened["session_id"]
        .as_str()
        .expect("session id")
        .to_owned()
}

#[tokio::test]
async fn http_tools_batch_reports_partial_success_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let app = router(state_with(dir.path()));
    let session_id = open_session(&app, dir.path(), "Batch.chamfer").await;
    let batch_uri = format!("/v1/projects/{session_id}/tools/batch");

    // Sequential batch: the apply commits (revision 1), the unknown tool
    // fails, and the last call is skipped because stop_on_error defaults on.
    let (status, batch) = call(
        &app,
        "POST",
        &batch_uri,
        Some("agenttoken"),
        Some(json!({
            "calls": [
                {
                    "tool": "op_apply",
                    "arguments": {"base_revision": 0, "ops": [clip_op("clip-1", 0)]}
                },
                {"tool": "no_such_tool", "arguments": {}},
                {"tool": "project_summary", "arguments": {}}
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(batch["ok"], false);
    assert_eq!(batch["count"], 3);
    assert_eq!(batch["executed"], 2);
    assert_eq!(batch["succeeded"], 1);
    assert_eq!(batch["failed"], 1);
    assert_eq!(batch["skipped"], 1);
    assert_eq!(batch["stop_on_error"], true);
    assert_eq!(batch["revision"], 1);
    let results = batch["results"].as_array().expect("results");
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["revision"], 1);
    assert_eq!(results[0]["data"]["verified"], true);
    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["error"]["code"], "invalid_request");
    assert_eq!(results[2]["ok"], false);
    assert_eq!(results[2]["skipped"], true);

    // The earlier partial effect persisted even though the batch failed.
    let (status, timeline) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/tools/timeline_get"),
        Some("agenttoken"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let v1 = timeline["data"]["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .find(|track| track["id"] == "V1")
        .expect("V1");
    assert_eq!(v1["clips"].as_array().expect("clips").len(), 1);

    // Read-only actor with stop_on_error false: the read succeeds, the write
    // is forbidden per call, and the revision is unchanged.
    let (status, denied) = call(
        &app,
        "POST",
        &batch_uri,
        Some("readtoken"),
        Some(json!({
            "stop_on_error": false,
            "calls": [
                {"tool": "project_summary", "arguments": {}},
                {
                    "tool": "op_apply",
                    "arguments": {"base_revision": 1, "ops": [clip_op("clip-2", 0)]}
                }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(denied["ok"], false);
    assert_eq!(denied["executed"], 2);
    assert_eq!(denied["succeeded"], 1);
    assert_eq!(denied["failed"], 1);
    assert_eq!(denied["skipped"], 0);
    assert_eq!(denied["revision"], 1);
    assert_eq!(denied["results"][0]["ok"], true);
    assert_eq!(denied["results"][1]["ok"], false);
    assert_eq!(denied["results"][1]["error"]["code"], "forbidden");

    // Malformed requests are rejected before any call runs.
    for body in [
        json!({}),
        json!({"calls": []}),
        json!({"calls": [{"tool": ""}]}),
        json!({"calls": [{"tool": "capabilities", "arguments": []}]}),
    ] {
        let (status, error) = call(&app, "POST", &batch_uri, Some("agenttoken"), Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["ok"], false);
        assert_eq!(error["error"]["code"], "invalid_request");
    }
    let (status, error) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/tools/batch"),
        None,
        Some(json!({"calls": [{"tool": "capabilities"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(error["error"]["code"], "unauthorized");

    // Still only one clip after all failed/malformed batches.
    let (_, timeline) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/tools/timeline_get"),
        Some("agenttoken"),
        Some(json!({})),
    )
    .await;
    let v1 = timeline["data"]["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .find(|track| track["id"] == "V1")
        .expect("V1");
    assert_eq!(v1["clips"].as_array().expect("clips").len(), 1);
}

#[tokio::test]
async fn mcp_tools_batch_and_invalid_params() {
    let dir = tempfile::tempdir().unwrap();
    let app = router(state_with(dir.path()));
    let session_id = open_session(&app, dir.path(), "McpBatch.chamfer").await;
    let mcp_uri = format!("/v1/projects/{session_id}/mcp");

    // Stop-on-error defaults to true and the result is an MCP isError tool
    // result whose text is the batch envelope JSON.
    let (status, response) = call(
        &app,
        "POST",
        &mcp_uri,
        Some("agenttoken"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/batch",
            "params": {
                "calls": [
                    {"tool": "project_summary", "arguments": {}},
                    {"tool": "no_such_tool", "arguments": {}},
                    {"tool": "capabilities", "arguments": {}}
                ]
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["result"]["isError"], true);
    let envelope: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["count"], 3);
    assert_eq!(envelope["executed"], 2);
    assert_eq!(envelope["succeeded"], 1);
    assert_eq!(envelope["failed"], 1);
    assert_eq!(envelope["skipped"], 1);
    assert_eq!(envelope["results"][0]["ok"], true);
    assert_eq!(envelope["results"][1]["ok"], false);
    assert_eq!(envelope["results"][2]["skipped"], true);

    // stop_on_error false continues after the failing call.
    let (status, response) = call(
        &app,
        "POST",
        &mcp_uri,
        Some("agenttoken"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/batch",
            "params": {
                "stop_on_error": false,
                "calls": [
                    {"tool": "project_summary", "arguments": {}},
                    {"tool": "no_such_tool", "arguments": {}},
                    {"tool": "capabilities", "arguments": {}}
                ]
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["result"]["isError"], true);
    let envelope: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["executed"], 3);
    assert_eq!(envelope["succeeded"], 2);
    assert_eq!(envelope["failed"], 1);
    assert_eq!(envelope["skipped"], 0);
    assert_eq!(envelope["results"][2]["ok"], true);

    // Malformed batch params return JSON-RPC -32602 and execute nothing.
    let (status, response) = call(
        &app,
        "POST",
        &mcp_uri,
        Some("agenttoken"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/batch",
            "params": {"calls": []}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["error"]["code"], -32602);
    assert!(response.get("result").is_none());

    // Read-only actor: write denied per call, MCP isError true.
    let (status, response) = call(
        &app,
        "POST",
        &mcp_uri,
        Some("readtoken"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/batch",
            "params": {
                "calls": [
                    {
                        "tool": "op_apply",
                        "arguments": {"base_revision": 0, "ops": [clip_op("clip-1", 0)]}
                    },
                    {"tool": "project_summary", "arguments": {}}
                ]
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["result"]["isError"], true);
    let envelope: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["executed"], 1);
    assert_eq!(envelope["failed"], 1);
    assert_eq!(envelope["skipped"], 1);
    assert_eq!(envelope["results"][0]["error"]["code"], "forbidden");
    assert_eq!(envelope["revision"], 0);
}
