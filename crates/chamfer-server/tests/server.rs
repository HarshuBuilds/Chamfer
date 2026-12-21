use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use chamfer_agent::permissions::{ActorConfig, PermissionMode};
use chamfer_server::{router, serve_listener, AppState};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::time::Duration;
use tower::ServiceExt;

fn actor(name: &str, mode: PermissionMode, token: &str, scopes: &[&str]) -> ActorConfig {
    let mut actor = ActorConfig::new(name, token, mode);
    actor.scopes = scopes.iter().map(|scope| (*scope).to_owned()).collect();
    actor
}

fn state_with(dir: &std::path::Path) -> AppState {
    let mut admin = actor(
        "admin",
        PermissionMode::Autopilot,
        "admintoken",
        &["admin", "read", "write"],
    );
    admin.allowlist = vec![dir.to_path_buf()];
    let mut agent = actor(
        "agent",
        PermissionMode::Autopilot,
        "agenttoken",
        &["read", "write", "render", "analysis", "media"],
    );
    agent.allowlist = vec![dir.to_path_buf()];
    let mut reader = actor("reader", PermissionMode::ReadOnly, "readtoken", &["read"]);
    reader.allowlist = vec![dir.to_path_buf()];
    let mut suggester = actor(
        "suggester",
        PermissionMode::Suggest,
        "suggesttoken",
        &["read", "write"],
    );
    suggester.allowlist = vec![dir.to_path_buf()];
    let mut editor = actor(
        "editor",
        PermissionMode::Edit,
        "edittoken",
        &["read", "write"],
    );
    editor.allowlist = vec![dir.to_path_buf()];
    let mut outsider = actor(
        "outsider",
        PermissionMode::ReadOnly,
        "outsidertoken",
        &["read"],
    );
    outsider.allowlist = vec![dir.join("somewhere-else")];
    AppState::new(vec![admin, agent, reader, suggester, editor, outsider])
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

#[tokio::test]
async fn http_auth_project_open_and_tool_routes() {
    let dir = tempfile::tempdir().unwrap();
    let state = state_with(dir.path());
    let app = router(state);
    let project = dir.path().join("Server.chamfer");
    let project_str = project.display().to_string();

    let (status, body) = call(&app, "GET", "/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "chamferd");
    assert_eq!(body["ok"], true);

    let (status, body) = call(&app, "GET", "/v1/projects", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "unauthorized");
    let (status, _) = call(&app, "GET", "/v1/projects", Some("bad"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Open (create) a vertical project as an autopilot actor.
    let (status, opened) = call(
        &app,
        "POST",
        "/v1/projects/open",
        Some("agenttoken"),
        Some(json!({
            "path": project_str,
            "name": "Server",
            "width": 180,
            "height": 320,
            "fps": "30"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {opened}");
    assert_eq!(opened["created"], true);
    assert_eq!(opened["revision"], 0);
    let session_id = opened["session_id"].as_str().unwrap().to_owned();

    let (status, reopened) = call(
        &app,
        "POST",
        "/v1/projects/open",
        Some("agenttoken"),
        Some(json!({"path": project_str})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reopened["created"], false);
    assert_eq!(reopened["session_id"], session_id);
    let (_, listed) = call(&app, "GET", "/v1/projects", Some("agenttoken"), None).await;
    assert_eq!(listed["count"], 1);

    // Allowlist prevents opening outside the folder.
    let (status, denied) = call(
        &app,
        "POST",
        "/v1/projects/open",
        Some("outsidertoken"),
        Some(json!({"path": project_str})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(denied["error"]["code"], "forbidden");

    // Tool route: reads work, writes need write permission, read-only is rejected.
    let tool_uri = format!("/v1/projects/{session_id}/tools");
    let (status, caps) = call(
        &app,
        "POST",
        &format!("{tool_uri}/capabilities"),
        Some("agenttoken"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(caps["ok"], true);
    assert_eq!(caps["revision"], 0);

    let (status, _) = call(
        &app,
        "POST",
        &format!("{tool_uri}/op_apply"),
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, denied) = call(
        &app,
        "POST",
        &format!("{tool_uri}/op_apply"),
        Some("readtoken"),
        Some(json!({"base_revision": 0, "ops": [clip_op("clip-1", 0)]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(denied["error"]["code"], "forbidden");
    assert_eq!(denied["tool"], "op_apply");

    // Suggest mode returns a proposal with 200 and no revision change.
    let (status, proposal) = call(
        &app,
        "POST",
        &format!("{tool_uri}/op_apply"),
        Some("suggesttoken"),
        Some(json!({"base_revision": 0, "ops": [clip_op("clip-1", 0)]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(proposal["ok"], true);
    assert_eq!(proposal["data"]["proposal"], true);
    assert_eq!(proposal["revision"], 0);

    // Edit mode applies non-destructive ops and asks for confirmation on destructive ones.
    let (status, applied) = call(
        &app,
        "POST",
        &format!("{tool_uri}/op_apply"),
        Some("edittoken"),
        Some(json!({"base_revision": 0, "ops": [clip_op("clip-1", 0)]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {applied}");
    assert_eq!(applied["revision"], 1);
    assert_eq!(applied["data"]["receipt"]["verified"], true);

    let (status, conflict) = call(
        &app,
        "POST",
        &format!("{tool_uri}/op_apply"),
        Some("edittoken"),
        Some(json!({"base_revision": 0, "ops": [clip_op("clip-2", 60_000_000_000i64)]})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["error"]["code"], "stale_revision");
    assert_eq!(conflict["error"]["details"]["expected_revision"], 1);

    let remove_op = json!({"type": "remove_clip", "track_id": "V1", "clip_id": "clip-1"});
    let (status, needs_confirm) = call(
        &app,
        "POST",
        &format!("{tool_uri}/op_apply"),
        Some("edittoken"),
        Some(json!({"base_revision": 1, "ops": [remove_op.clone()]})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(needs_confirm["error"]["code"], "confirmation_required");
    let token = needs_confirm["error"]["details"]["confirm_token"]
        .as_str()
        .unwrap();
    let (status, confirmed) = call(
        &app,
        "POST",
        &format!("{tool_uri}/op_apply"),
        Some("edittoken"),
        Some(json!({"base_revision": 1, "ops": [remove_op], "confirm": token})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {confirmed}");
    assert_eq!(confirmed["revision"], 2);

    // Unknown session and invalid JSON are structured errors.
    let (status, missing) = call(
        &app,
        "POST",
        "/v1/projects/nope/tools/capabilities",
        Some("agenttoken"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["error"]["code"], "not_found");
    let (status, _) = call(
        &app,
        "POST",
        &format!("{tool_uri}/undo"),
        Some("agenttoken"),
        Some(json!({"base_revision": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn mcp_http_transport_speaks_json_rpc_and_uses_tool_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let state = state_with(dir.path());
    let app = router(state);
    let project = dir.path().join("Mcp.chamfer");
    let (_, opened) = call(
        &app,
        "POST",
        "/v1/projects/open",
        Some("agenttoken"),
        Some(json!({"path": project.display().to_string(), "width": 180, "height": 320})),
    )
    .await;
    let session_id = opened["session_id"].as_str().unwrap().to_owned();
    let uri = format!("/v1/projects/{session_id}/mcp");

    let (status, _) = call(
        &app,
        "POST",
        &uri,
        None,
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, init) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(init["jsonrpc"], "2.0");
    assert_eq!(init["id"], 1);
    assert!(init["result"]["protocolVersion"].is_string());
    assert_eq!(init["result"]["serverInfo"]["name"], "chamfer");

    let (_, tools) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
    )
    .await;
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 55);
    for expected in [
        "capabilities",
        "project_summary",
        "timeline_get",
        "media_probe",
        "transcript_get",
        "render_frame",
        "render_contact_sheet",
        "op_preview",
        "op_apply",
        "undo",
        "media_import",
        "analysis_start",
        "render_start",
        "job_status",
        "job_cancel",
        "recipe_run",
        "qc_report",
        "history_list",
        "presence_get",
        "clip_get",
        "media_list",
        "scenes_get",
        "beats_get",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }

    let (status, _notifications) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let (_, summary) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "project_summary", "arguments": {}}
        })),
    )
    .await;
    assert_eq!(summary["result"]["isError"], false);
    let text = summary["result"]["content"][0]["text"].as_str().unwrap();
    let parsed: Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["revision"], 0);

    // Read-only actor is rejected through MCP tool calls as isError.
    let (status, denied) = call(
        &app,
        "POST",
        &uri,
        Some("readtoken"),
        Some(json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": {"name": "op_apply", "arguments": {"base_revision": 0, "ops": [clip_op("clip-1", 0)]}}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(denied["result"]["isError"], true);
    assert!(denied["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("forbidden"));

    // Write through MCP then verify via HTTP tool route.
    let (_, applied) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {"name": "op_apply", "arguments": {"base_revision": 0, "ops": [clip_op("clip-1", 0)]}}
        })),
    )
    .await;
    assert_eq!(applied["result"]["isError"], false);
    let parsed: Value =
        serde_json::from_str(applied["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["revision"], 1);
    assert_eq!(parsed["data"]["verified"], true);

    let (_, timeline) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/tools/timeline_get"),
        Some("agenttoken"),
        Some(json!({})),
    )
    .await;
    assert_eq!(timeline["revision"], 1);
    assert_eq!(timeline["data"]["tracks"][0]["clips"][0]["id"], "clip-1");

    // MCP resources/prompts are supported.
    let (_, resources) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({"jsonrpc": "2.0", "id": 6, "method": "resources/list"})),
    )
    .await;
    assert!(!resources["result"]["resources"]
        .as_array()
        .unwrap()
        .is_empty());
    let (_, prompts) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({"jsonrpc": "2.0", "id": 7, "method": "prompts/list"})),
    )
    .await;
    assert_eq!(prompts["result"]["prompts"].as_array().unwrap().len(), 11);

    let (_, unknown) = call(
        &app,
        "POST",
        &uri,
        Some("agenttoken"),
        Some(json!({"jsonrpc": "2.0", "id": 8, "method": "nope"})),
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32601);
}

async fn next_json(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("timed out waiting for ws message")
            .expect("socket closed")
            .expect("ws error");
        if let tokio_tungstenite::tungstenite::Message::Text(text) = message {
            return serde_json::from_str::<Value>(&text).unwrap();
        }
    }
}

#[tokio::test]
async fn websocket_streams_events_and_presence_over_loopback() {
    let dir = tempfile::tempdir().unwrap();
    let state = state_with(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let serve_state = state.clone();
    let server = tokio::spawn(async move {
        let _ = serve_listener(listener, serve_state).await;
    });

    let project = dir.path().join("Socket.chamfer");
    let app = router(state.clone());
    let (status, opened) = call(
        &app,
        "POST",
        "/v1/projects/open",
        Some("agenttoken"),
        Some(json!({"path": project.display().to_string(), "width": 180, "height": 320})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let session_id = opened["session_id"].as_str().unwrap().to_owned();

    // Without a token the upgrade is rejected at the HTTP layer.
    let refused =
        tokio_tungstenite::connect_async(format!("ws://{addr}/v1/projects/{session_id}/ws")).await;
    assert!(refused.is_err());

    let (mut socket, _) = tokio_tungstenite::connect_async(format!(
        "ws://{addr}/v1/projects/{session_id}/ws?token=agenttoken"
    ))
    .await
    .expect("websocket connect");

    let hello = next_json(&mut socket).await;
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["actor"], "agent");
    assert_eq!(hello["session_id"], session_id);
    let presence = next_json(&mut socket).await;
    assert_eq!(presence["type"], "presence");

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            json!({"type": "subscribe", "since_revision": 0})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let subscribed = loop {
        let message = next_json(&mut socket).await;
        if message["type"] == "subscribed" {
            break message;
        }
    };
    assert_eq!(subscribed["type"], "subscribed");
    assert_eq!(subscribed["behind"], false);

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            json!({"type": "presence_set", "playhead_ticks": 420, "selection": ["clip-1"]})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    loop {
        let message = next_json(&mut socket).await;
        if message["type"] == "presence" {
            assert_eq!(message["presence"]["playhead_ticks"], 420);
            assert_eq!(message["presence"]["selection"], json!(["clip-1"]));
            break;
        }
    }

    // Presence is visible over HTTP.
    let (_, listed) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/tools/presence_get"),
        Some("agenttoken"),
        Some(json!({})),
    )
    .await;
    assert!(
        listed["data"]["actors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["actor"] == "agent" && entry["playhead_ticks"] == 420),
        "presence: {listed}"
    );

    // A write from another path is broadcast as an ops event.
    let session = state.sessions.get(&session_id).unwrap();
    let actor = state.actors.authenticate("agenttoken").unwrap();
    chamfer_agent::call_tool(
        &session,
        &actor,
        "op_apply",
        json!({"base_revision": 0, "ops": [clip_op("clip-1", 0)]}),
    )
    .unwrap();
    loop {
        let message = next_json(&mut socket).await;
        if message["type"] == "ops" {
            assert_eq!(message["revision"], 1);
            assert_eq!(message["action"], "apply");
            break;
        }
    }

    let _ = socket.close(None).await;
    server.abort();
}

#[tokio::test]
async fn websocket_disconnect_releases_locks_for_other_agents() {
    let dir = tempfile::tempdir().unwrap();
    let state = state_with(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let serve_state = state.clone();
    let server = tokio::spawn(async move {
        let _ = serve_listener(listener, serve_state).await;
    });
    let project = dir.path().join("Locks.chamfer");
    let app = router(state.clone());
    let (status, opened) = call(
        &app,
        "POST",
        "/v1/projects/open",
        Some("agenttoken"),
        Some(json!({"path": project.display().to_string(), "width": 180, "height": 320})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let session_id = opened["session_id"].as_str().unwrap().to_owned();

    // The WebSocket client acquires a lease on V1.
    let (mut socket, _) = tokio_tungstenite::connect_async(format!(
        "ws://{addr}/v1/projects/{session_id}/ws?token=agenttoken"
    ))
    .await
    .expect("websocket connect");
    assert_eq!(next_json(&mut socket).await["type"], "hello");
    assert_eq!(next_json(&mut socket).await["type"], "presence");
    let session = state.sessions.get(&session_id).unwrap();
    let agent = state.actors.authenticate("agenttoken").unwrap();
    chamfer_agent::call_tool(
        &session,
        &agent,
        "lock_acquire",
        json!({"tracks": ["V1"], "ttl_ms": 60_000}),
    )
    .unwrap();
    assert_eq!(session.locks.lock().unwrap().list().len(), 1);

    // A different actor cannot write to the leased track yet.
    let editor = state.actors.authenticate("edittoken").unwrap();
    let blocked = chamfer_agent::call_tool(
        &session,
        &editor,
        "op_apply",
        json!({"base_revision": 0, "ops": [{"type": "set_track_enabled", "track_id": "V1", "enabled": false}]}),
    );
    assert_eq!(blocked.unwrap_err().code, "locked");

    // Closing the socket releases every lease owned by that client.
    let _ = socket.close(None).await;
    let mut released = false;
    for _ in 0..40 {
        if session.locks.lock().unwrap().list().is_empty() {
            released = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        released,
        "leases should release when the websocket disconnects"
    );
    let leased =
        chamfer_agent::call_tool(&session, &editor, "lock_acquire", json!({"tracks": ["V1"]}))
            .expect("another actor can lease V1 after disconnect");
    assert_eq!(leased.data["acquired"][0]["owner"], "editor");
    server.abort();
}

#[tokio::test]
async fn admin_kill_switch_revokes_actors_and_audits_lists_them() {
    let dir = tempfile::tempdir().unwrap();
    let state = state_with(dir.path());
    let app = router(state);
    let project = dir.path().join("Kill.chamfer");
    let (_, opened) = call(
        &app,
        "POST",
        "/v1/projects/open",
        Some("agenttoken"),
        Some(json!({"path": project.display().to_string(), "width": 180, "height": 320})),
    )
    .await;
    let session_id = opened["session_id"].as_str().unwrap().to_owned();

    let (status, denied) = call(
        &app,
        "POST",
        "/v1/admin/revoke",
        Some("agenttoken"),
        Some(json!({"actor": "reader"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(denied["error"]["code"], "forbidden");

    let (status, _missing) = call(
        &app,
        "POST",
        "/v1/admin/revoke",
        Some("admintoken"),
        Some(json!({"actor": "nobody"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, actors) = call(&app, "GET", "/v1/admin/actors", Some("admintoken"), None).await;
    assert_eq!(status, StatusCode::OK);
    let listed = actors["actors"].as_array().unwrap();
    assert_eq!(listed.len(), 6);
    assert!(listed.iter().all(|entry| entry.get("token").is_none()));
    let (status, _) = call(&app, "GET", "/v1/admin/actors", Some("agenttoken"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, revoked) = call(
        &app,
        "POST",
        "/v1/admin/revoke",
        Some("admintoken"),
        Some(json!({"actor": "agent"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoked["revoked"], "agent");

    let (status, killed) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/tools/project_summary"),
        Some("agenttoken"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(killed["error"]["code"], "killed");

    let (status, killed) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/mcp"),
        Some("agenttoken"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(killed["error"]["code"], "killed");

    // Admin token still works after revoking an agent.
    let (status, summary) = call(
        &app,
        "POST",
        &format!("/v1/projects/{session_id}/tools/project_summary"),
        Some("admintoken"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["ok"], true);

    let (_, actors) = call(&app, "GET", "/v1/admin/actors", Some("admintoken"), None).await;
    let agent = actors["actors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "agent")
        .unwrap();
    assert_eq!(agent["revoked"], true);
}
