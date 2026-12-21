//! `chamfer-server` — axum HTTP, WebSocket, MCP streamable HTTP, actor-token
//! auth, project sessions, and the admin kill switch.

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chamfer_agent::{
    call_tool, call_tool_batch, parse_batch_request, ActorConfig, ActorRegistry, McpServer,
    ProjectSession, ToolError,
};
use chamfer_time::FrameRate;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

/// Errors from serving HTTP.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("bind failed: {0}")]
    Bind(String),
    #[error("server failed: {0}")]
    Serve(String),
}

/// Structured HTTP API error.
pub struct ApiError {
    pub status: StatusCode,
    pub body: Value,
}

impl ApiError {
    #[must_use]
    pub fn new(status: StatusCode, code: &str, message: impl Into<String>, details: Value) -> Self {
        Self {
            status,
            body: json!({
                "ok": false,
                "error": {"code": code, "message": message.into(), "details": details}
            }),
        }
    }

    #[must_use]
    pub fn from_tool(err: ToolError) -> Self {
        let status = match err.code.as_str() {
            "unauthorized" => StatusCode::UNAUTHORIZED,
            "forbidden" | "killed" => StatusCode::FORBIDDEN,
            "not_found" | "job_not_found" | "analysis_missing" | "nothing_to_undo" => {
                StatusCode::NOT_FOUND
            }
            "stale_revision" | "confirmation_required" | "qc_failed" | "locked" => {
                StatusCode::CONFLICT
            }
            "invalid_request" | "validation_failed" | "unknown_recipe" => StatusCode::BAD_REQUEST,
            "out_of_range" | "too_large" => StatusCode::UNPROCESSABLE_ENTITY,
            "media_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self {
            status,
            body: json!({"ok": false, "error": err.to_json()}),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}

/// Options for opening or creating a project session.
#[derive(Clone, Debug)]
pub struct OpenProjectOptions {
    pub path: PathBuf,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub create: bool,
}

impl OpenProjectOptions {
    #[must_use]
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            name: "Chamfer Project".into(),
            width: 1920,
            height: 1080,
            frame_rate: FrameRate::FPS_30,
            create: true,
        }
    }
}

/// Registry of open project sessions keyed by session id.
#[derive(Clone, Default)]
pub struct SessionRegistry {
    sessions: Arc<Mutex<HashMap<String, Arc<ProjectSession>>>>,
}

impl SessionRegistry {
    pub fn insert(&self, session: Arc<ProjectSession>) {
        self.sessions
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(session.id.clone(), session);
    }

    /// Look up a session by session id or project id.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Arc<ProjectSession>> {
        let guard = self.sessions.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(session) = guard.get(key) {
            return Some(session.clone());
        }
        guard
            .values()
            .find(|session| {
                session
                    .bundle
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .project()
                    .id
                    .as_str()
                    == key
            })
            .cloned()
    }

    #[must_use]
    pub fn list(&self) -> Vec<Arc<ProjectSession>> {
        let guard = self.sessions.lock().unwrap_or_else(|err| err.into_inner());
        let mut sessions: Vec<Arc<ProjectSession>> = guard.values().cloned().collect();
        sessions.sort_by(|a, b| a.id.cmp(&b.id));
        sessions
    }
}

/// Shared server state: actor registry and open project sessions.
#[derive(Clone)]
pub struct AppState {
    pub actors: Arc<ActorRegistry>,
    pub sessions: Arc<SessionRegistry>,
}

impl AppState {
    #[must_use]
    pub fn new(actors: Vec<ActorConfig>) -> Self {
        Self {
            actors: Arc::new(ActorRegistry::new(actors)),
            sessions: Arc::new(SessionRegistry::default()),
        }
    }

    #[must_use]
    pub fn with_registry(actors: ActorRegistry) -> Self {
        Self {
            actors: Arc::new(actors),
            sessions: Arc::new(SessionRegistry::default()),
        }
    }

    /// Resolve a project path against the current working directory.
    pub fn resolve_project_path(path: &Path) -> Result<PathBuf, ToolError> {
        if path.is_absolute() {
            return Ok(path.to_path_buf());
        }
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|err| ToolError::internal(format!("cannot read working directory: {err}")))
    }

    /// Open (or create) a project session and register it.
    pub fn open_session(
        &self,
        options: &OpenProjectOptions,
    ) -> Result<(Arc<ProjectSession>, bool), ToolError> {
        let path = Self::resolve_project_path(&options.path)?;
        if path.join("project.json").is_file() {
            let session = ProjectSession::open(&path)?;
            self.sessions.insert(session.clone());
            Ok((session, false))
        } else if options.create {
            if options.width == 0 || options.height == 0 {
                return Err(ToolError::invalid(
                    "project width and height must be positive",
                ));
            }
            let session = ProjectSession::open_or_create(
                &path,
                &options.name,
                options.width,
                options.height,
                options.frame_rate,
            )?;
            self.sessions.insert(session.clone());
            Ok((session, true))
        } else {
            Err(ToolError::not_found(format!(
                "project bundle not found at {}",
                path.display()
            )))
        }
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty() {
        Some(token.trim().to_owned())
    } else {
        None
    }
}

fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
    query_token: Option<String>,
) -> Result<ActorConfig, ApiError> {
    let token = bearer_token(headers).or(query_token).ok_or_else(|| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing bearer token",
            json!({"hint": "send Authorization: Bearer <token>"}),
        )
    })?;
    state
        .actors
        .authenticate(&token)
        .map_err(ApiError::from_tool)
}

fn session_for(state: &AppState, project: &str) -> Result<Arc<ProjectSession>, ApiError> {
    state.sessions.get(project).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("project session '{project}' not found"),
            json!({"session_id": project}),
        )
    })
}

fn parse_body(body: &Bytes) -> Result<Value, ApiError> {
    if body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).map_err(|err| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_json",
            format!("request body is not valid JSON: {err}"),
            json!({}),
        )
    })
}

fn project_id(session: &ProjectSession) -> Value {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    json!({
        "project_id": project.id,
        "project_name": project.name,
        "revision": bundle.revision()
    })
}

async fn health() -> Json<Value> {
    Json(json!({
        "ok": true,
        "name": "chamferd",
        "version": env!("CARGO_PKG_VERSION"),
        "status": "ready"
    }))
}

async fn open_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let actor = authenticate(&state, &headers, None)?;
    let args = parse_body(&body)?;
    let args = args.as_object().cloned().unwrap_or_default();
    let path_input = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "'path' is required",
                json!({}),
            )
        })?;
    let path =
        AppState::resolve_project_path(Path::new(path_input)).map_err(ApiError::from_tool)?;
    if !actor.allowlist.is_empty() {
        actor
            .check_path(&path, &path)
            .map_err(ApiError::from_tool)?;
    }
    let exists = path.join("project.json").is_file();
    let create = args
        .get("create")
        .and_then(Value::as_bool)
        .unwrap_or(!exists);
    if exists {
        if !actor.has_any_scope(&["read", "write"]) {
            return Err(ApiError::from_tool(ToolError::forbidden(
                "opening a project requires read or write scope",
            )));
        }
    } else if create {
        if !actor.has_any_scope(&["write"]) {
            return Err(ApiError::from_tool(ToolError::forbidden(
                "creating a project requires write scope",
            )));
        }
    } else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("project bundle not found at {}", path.display()),
            json!({}),
        ));
    }
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|stem| !stem.is_empty())
                .unwrap_or("Chamfer Project")
                .to_owned()
        });
    let width = args
        .get("width")
        .and_then(Value::as_u64)
        .map_or(1920, |value| u32::try_from(value).unwrap_or(0));
    let height = args
        .get("height")
        .and_then(Value::as_u64)
        .map_or(1080, |value| u32::try_from(value).unwrap_or(0));
    let frame_rate = match args.get("fps") {
        Some(Value::String(text)) => text.parse::<FrameRate>().map_err(|err| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("invalid fps '{text}': {err}"),
                json!({}),
            )
        })?,
        Some(Value::Object(map)) => {
            let num = map
                .get("num")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(30);
            let den = map
                .get("den")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(1);
            FrameRate::new(num, den).map_err(|err| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    format!("invalid fps: {err}"),
                    json!({}),
                )
            })?
        }
        _ => FrameRate::FPS_30,
    };
    let options = OpenProjectOptions {
        path,
        name,
        width,
        height,
        frame_rate,
        create,
    };
    let (session, created) = state.open_session(&options).map_err(ApiError::from_tool)?;
    let mut response = project_id(&session);
    if let Some(object) = response.as_object_mut() {
        object.insert("ok".into(), json!(true));
        object.insert("session_id".into(), json!(session.id));
        object.insert("path".into(), json!(session.path.display().to_string()));
        object.insert("created".into(), json!(created));
    }
    Ok(Json(response))
}

async fn list_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let actor = authenticate(&state, &headers, None)?;
    if !actor.has_any_scope(&["read", "write"]) {
        return Err(ApiError::from_tool(ToolError::forbidden(
            "listing projects requires read scope",
        )));
    }
    let projects: Vec<Value> = state
        .sessions
        .list()
        .iter()
        .map(|session| {
            let mut value = project_id(session);
            if let Some(object) = value.as_object_mut() {
                object.insert("session_id".into(), json!(session.id));
                object.insert("path".into(), json!(session.path.display().to_string()));
            }
            value
        })
        .collect();
    Ok(Json(
        json!({"ok": true, "count": projects.len(), "projects": projects}),
    ))
}

async fn tool_route(
    State(state): State<AppState>,
    AxumPath((project, tool)): AxumPath<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let actor = authenticate(&state, &headers, None)?;
    let session = session_for(&state, &project)?;
    let args = parse_body(&body)?;
    let args = match args {
        Value::Object(map)
            if map.len() == 1
                && map.contains_key("arguments")
                && !is_tool_arg(&tool, "arguments") =>
        {
            map.get("arguments").cloned().unwrap_or(Value::Null)
        }
        other => other,
    };
    match call_tool(&session, &actor, &tool, args) {
        Ok(output) => Ok(Json(output.to_json())),
        Err(err) => {
            let status = ApiError::from_tool(err.clone()).status;
            let body = json!({
                "ok": false,
                "tool": tool,
                "error": err.to_json()
            });
            Err(ApiError { status, body })
        }
    }
}

async fn tools_batch_route(
    State(state): State<AppState>,
    AxumPath(project): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let actor = authenticate(&state, &headers, None)?;
    let session = session_for(&state, &project)?;
    let body = parse_body(&body)?;
    let request = parse_batch_request(&body).map_err(ApiError::from_tool)?;
    Ok(Json(call_tool_batch(&session, &actor, &request)))
}

fn is_tool_arg(tool: &str, key: &str) -> bool {
    matches!(
        (tool, key),
        (
            "op_preview" | "op_apply" | "media_import" | "analysis_start" | "recipe_run",
            "arguments"
        )
    )
}

async fn mcp_route(
    State(state): State<AppState>,
    AxumPath(project): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let actor = authenticate(&state, &headers, None)?;
    let session = session_for(&state, &project)?;
    let request = parse_body(&body)?;
    if request.is_null() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_json",
            "MCP request body is empty",
            json!({}),
        ));
    }
    let server = McpServer::new(session, actor);
    match request {
        Value::Array(items) => {
            let responses: Vec<Value> = items
                .iter()
                .filter_map(|item| server.handle(item))
                .collect();
            if responses.is_empty() {
                Ok(StatusCode::ACCEPTED.into_response())
            } else {
                Ok(Json(Value::Array(responses)).into_response())
            }
        }
        single => match server.handle(&single) {
            Some(response) => Ok(Json(response).into_response()),
            None => Ok(StatusCode::ACCEPTED.into_response()),
        },
    }
}

async fn ws_route(
    State(state): State<AppState>,
    AxumPath(project): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let actor = authenticate(&state, &headers, query.get("token").cloned())?;
    let session = session_for(&state, &project)?;
    Ok(upgrade.on_upgrade(move |socket| ws_loop(socket, session, actor)))
}

async fn ws_send(socket: &mut WebSocket, value: &Value) -> bool {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .is_ok()
}

async fn ws_loop(mut socket: WebSocket, session: Arc<ProjectSession>, actor: ActorConfig) {
    let hello = json!({
        "type": "hello",
        "session_id": session.id,
        "revision": session.revision(),
        "actor": actor.name,
        "mode": actor.mode
    });
    if !ws_send(&mut socket, &hello).await {
        session.release_locks_for(&actor.name);
        session.update_presence(&actor.name, actor.mode, None, None);
        return;
    }
    let mut events = session.events.subscribe();
    let presence = session.update_presence(&actor.name, actor.mode, None, None);
    if !ws_send(
        &mut socket,
        &json!({"type": "presence", "presence": presence}),
    )
    .await
    {
        session.release_locks_for(&actor.name);
        return;
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(message) = serde_json::from_str::<Value>(&text) else {
                            continue;
                        };
                        match message.get("type").and_then(Value::as_str) {
                            Some("subscribe") => {
                                let since = message.get("since_revision").and_then(Value::as_u64).unwrap_or(0);
                                let revision = session.revision();
                                if !ws_send(&mut socket, &json!({
                                    "type": "subscribed",
                                    "since_revision": since,
                                    "revision": revision,
                                    "behind": since < revision
                                })).await {
                                    break;
                                }
                            }
                            Some("presence_set") => {
                                let playhead = message.get("playhead_ticks").and_then(Value::as_i64);
                                let selection: Option<Vec<String>> = message
                                    .get("selection")
                                    .and_then(Value::as_array)
                                    .map(|items| {
                                        items.iter().filter_map(Value::as_str).map(str::to_owned).collect()
                                    });
                                let entry = session.update_presence(
                                    &actor.name,
                                    actor.mode,
                                    playhead,
                                    selection,
                                );
                                if !ws_send(&mut socket, &json!({"type": "presence", "presence": entry})).await {
                                    break;
                                }
                            }
                            Some("ping") if !ws_send(&mut socket, &json!({"type": "pong"})).await => {
                                break;
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
            event = events.recv() => {
                match event {
                    Ok(value) => {
                        if !ws_send(&mut socket, &value).await {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    // A disconnected client releases every lease it held (M6-02).
    session.release_locks_for(&actor.name);
    session.update_presence(&actor.name, actor.mode, None, None);
}

async fn admin_revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let actor = authenticate(&state, &headers, None)?;
    if !actor.is_admin() {
        return Err(ApiError::from_tool(ToolError::forbidden(
            "kill switch requires admin scope",
        )));
    }
    let args = parse_body(&body)?;
    let target = args
        .get("actor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "'actor' is required",
                json!({}),
            )
        })?;
    if !state.actors.revoke(target) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("actor '{target}' not found"),
            json!({"actor": target}),
        ));
    }
    Ok(Json(json!({"ok": true, "revoked": target})))
}

async fn actors_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let actor = authenticate(&state, &headers, None)?;
    if !actor.is_admin() {
        return Err(ApiError::from_tool(ToolError::forbidden(
            "listing actors requires admin scope",
        )));
    }
    Ok(Json(json!({"ok": true, "actors": state.actors.list()})))
}

/// Build the axum router for the server state.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/projects", get(list_projects))
        .route("/v1/projects/open", post(open_project))
        .route(
            "/v1/projects/{project}/tools/batch",
            post(tools_batch_route),
        )
        .route("/v1/projects/{project}/tools/{tool}", post(tool_route))
        .route("/v1/projects/{project}/mcp", post(mcp_route))
        .route("/v1/projects/{project}/ws", get(ws_route))
        .route("/v1/admin/revoke", post(admin_revoke))
        .route("/v1/admin/actors", get(actors_list))
        .with_state(state)
}

/// Bind and serve the router on `addr`.
pub async fn serve(state: AppState, addr: SocketAddr) -> Result<SocketAddr, ServerError> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|err| ServerError::Bind(err.to_string()))?;
    let local = listener
        .local_addr()
        .map_err(|err| ServerError::Bind(err.to_string()))?;
    axum::serve(listener, router(state))
        .await
        .map_err(|err| ServerError::Serve(err.to_string()))?;
    Ok(local)
}

/// Serve a pre-bound listener (used by `chamferd` so it can print the address).
pub async fn serve_listener(listener: TcpListener, state: AppState) -> Result<(), ServerError> {
    axum::serve(listener, router(state))
        .await
        .map_err(|err| ServerError::Serve(err.to_string()))
}
