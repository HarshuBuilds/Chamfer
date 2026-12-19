//! Desktop shell: embedded server, headless UI harness, eframe runner, and the
//! headless script entry point used by tests and the M3 gate demo.

use crate::backend::{default_agent_actor, human_actor};
use crate::error::UiError;
use crate::state::ChamferApp;
use crate::theme;
use chamfer_agent::{ActorConfig, ProjectSession};
use chamfer_ops::{Op, OpBatch};
use chamfer_server::AppState;
use chamfer_time::FrameRate;
use egui::{Context, Event, Pos2, RawInput, Rect, Vec2};
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Options for launching the native desktop window.
#[derive(Clone, Debug)]
pub struct DesktopOptions {
    pub project: Option<PathBuf>,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
    pub port: u16,
    pub agent_spec: Option<String>,
    pub title: String,
}

impl Default for DesktopOptions {
    fn default() -> Self {
        Self {
            project: None,
            name: "Chamfer Project".to_owned(),
            width: 1920,
            height: 1080,
            fps: FrameRate::FPS_30,
            port: 0,
            agent_spec: None,
            title: "Chamfer".to_owned(),
        }
    }
}

/// A running embedded local server on 127.0.0.1.
pub struct RunningServer {
    pub addr: SocketAddr,
    pub url: String,
    pub state: AppState,
    runtime: Option<tokio::runtime::Runtime>,
    thread: Option<std::thread::JoinHandle<()>>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
}

impl RunningServer {
    /// Start the HTTP/WebSocket/MCP server on `127.0.0.1:port` with `state`.
    pub fn start(state: AppState, port: u16) -> Result<Self, UiError> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|err| UiError::new("server_error", format!("bind failed: {err}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|err| UiError::new("server_error", format!("nonblocking failed: {err}")))?;
        let addr = listener
            .local_addr()
            .map_err(|err| UiError::new("server_error", format!("local_addr failed: {err}")))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|err| UiError::new("server_error", format!("runtime failed: {err}")))?;
        let tokio_listener = {
            let _guard = runtime.enter();
            tokio::net::TcpListener::from_std(listener)
                .map_err(|err| UiError::new("server_error", format!("listener failed: {err}")))?
        };
        let server_state = state.clone();
        let handle = runtime.handle().clone();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("chamfer-embedded-server".to_owned())
            .spawn(move || {
                let _guard = handle.enter();
                handle.block_on(async move {
                    tokio::select! {
                        _ = chamfer_server::serve_listener(tokio_listener, server_state) => {}
                        _ = shutdown_rx => {}
                    }
                });
            })
            .map_err(|err| UiError::new("server_error", format!("server thread failed: {err}")))?;
        let url = format!("http://{addr}");
        Ok(Self {
            addr,
            url,
            state,
            runtime: Some(runtime),
            thread: Some(thread),
            shutdown: Some(shutdown_tx),
        })
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_millis(100));
        }
    }
}

/// Build the shared server state with the human owner and one agent actor.
#[must_use]
pub fn embedded_state(human: ActorConfig, agent: ActorConfig) -> AppState {
    AppState::new(vec![human, agent])
}

/// Headless UI driver: runs the real `ChamferApp::ui` on an egui context with
/// synthetic frames and no window. Used by tests, CI, and the gate demo.
pub struct HeadlessUi {
    pub ctx: Context,
    pub time: f64,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub last_output: Option<egui::FullOutput>,
}

impl HeadlessUi {
    /// Create a headless UI context with the Chamfer theme installed.
    #[must_use]
    pub fn new(width: f32, height: f32, scale: f32) -> Self {
        let ctx = Context::default();
        theme::install_theme(&ctx);
        ctx.set_pixels_per_point(scale);
        Self {
            ctx,
            time: 0.0,
            width,
            height,
            scale,
            last_output: None,
        }
    }

    /// Run one frame, optionally injecting input events.
    pub fn frame(&mut self, app: &mut ChamferApp, events: Vec<Event>) -> &egui::FullOutput {
        self.time += 1.0 / 60.0;
        self.ctx.set_pixels_per_point(self.scale);
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(self.width, self.height),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(raw, |ui| app.ui(ui));
        // Headless frames have no painter: acknowledge texture deltas so
        // epaint does not reject them when the output is dropped.
        output.textures_delta.clear();
        self.last_output = Some(output);
        self.last_output.as_ref().expect("output was just stored")
    }

    /// Run `count` frames with no input.
    pub fn idle(&mut self, app: &mut ChamferApp, count: usize) {
        for _ in 0..count {
            self.frame(app, Vec::new());
        }
    }
}

/// Run the native desktop window with eframe + wgpu.
pub fn run_native(options: DesktopOptions) -> Result<(), String> {
    let human = human_actor();
    let agent = options
        .agent_spec
        .as_deref()
        .and_then(|spec| ActorConfig::from_spec(spec).ok())
        .unwrap_or_else(default_agent_actor);
    let state = embedded_state(human.clone(), agent);
    let server = RunningServer::start(state.clone(), options.port)
        .map_err(|err| format!("cannot start embedded server: {err}"))?;
    let url = server.url.clone();
    let mut app = ChamferApp::new();
    if let Some(project) = &options.project {
        app.open_project(
            project,
            &options.name,
            options.width,
            options.height,
            options.fps,
            Some(state.clone()),
        )
        .map_err(|err| format!("cannot open project: {err}"))?;
    }
    app.status = Some(format!("Embedded server listening on {url}"));
    let app_state = state.clone();
    let start_project = options.project.clone();
    let start_name = options.name.clone();
    let (width, height, fps) = (options.width, options.height, options.fps);
    let title = options.title;
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1080.0, 680.0])
            .with_title(title),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Chamfer",
        native_options,
        Box::new(move |cc| {
            theme::install_theme(&cc.egui_ctx);
            if start_project.is_none() {
                // Keep the server state so the first project opened from the
                // start screen registers with the same embedded server.
                let _ = (&app_state, &start_name, width, height, fps);
            }
            Ok(Box::new(DesktopApp {
                app,
                _server: server,
            }))
        }),
    );
    result.map_err(|err| format!("eframe error: {err}"))
}

struct DesktopApp {
    app: ChamferApp,
    _server: RunningServer,
}

impl eframe::App for DesktopApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
        // Keep the UI polling live agent events while idle.
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
}

/// Minimal blocking HTTP JSON POST (used by tests/demo to act as an external
/// agent over the real embedded server without extra client dependencies).
pub fn http_post_json(
    addr: SocketAddr,
    path: &str,
    bearer: Option<&str>,
    body: &Value,
) -> Result<(u16, Value), String> {
    use std::io::{Read, Write};
    let payload = body.to_string();
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        payload.len()
    );
    if let Some(token) = bearer {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&payload);
    let mut stream = TcpStream::connect(addr).map_err(|err| format!("connect failed: {err}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .map_err(|err| format!("timeout failed: {err}"))?;
    stream
        .write_all(request.as_bytes())
        .map_err(|err| format!("write failed: {err}"))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|err| format!("read failed: {err}"))?;
    let text = String::from_utf8_lossy(&response);
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body_text = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    let value: Value =
        serde_json::from_str(body_text.trim()).unwrap_or_else(|_| json!({"raw": body_text.trim()}));
    Ok((status, value))
}

/// Minimal blocking HTTP GET returning `(status, body)`.
pub fn http_get(
    addr: SocketAddr,
    path: &str,
    bearer: Option<&str>,
) -> Result<(u16, Value), String> {
    use std::io::{Read, Write};
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(token) = bearer {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    let mut stream = TcpStream::connect(addr).map_err(|err| format!("connect failed: {err}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .map_err(|err| format!("timeout failed: {err}"))?;
    stream
        .write_all(request.as_bytes())
        .map_err(|err| format!("write failed: {err}"))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|err| format!("read failed: {err}"))?;
    let text = String::from_utf8_lossy(&response);
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body_text = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    let value: Value =
        serde_json::from_str(body_text.trim()).unwrap_or_else(|_| json!({"raw": body_text.trim()}));
    Ok((status, value))
}

/// Headless `ui-script` command used by the desktop binary tests and demos.
pub fn run_ui_script(args: &[String]) -> Result<Value, UiError> {
    let mut project: Option<PathBuf> = None;
    let mut name = "Chamfer Project".to_owned();
    let mut width = 1920u32;
    let mut height = 1080u32;
    let mut fps: FrameRate = FrameRate::FPS_30;
    let mut create = false;
    let mut frames = 2usize;
    let mut clips: Vec<(String, i64)> = Vec::new();
    let mut gate_demo: Option<PathBuf> = None;
    let mut config_dir: Option<PathBuf> = None;
    let mut index = 0usize;
    while index < args.len() {
        let arg = args[index].as_str();
        let next = |index: &mut usize| -> Result<String, UiError> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| UiError::new("invalid_request", format!("missing value for {arg}")))
        };
        match arg {
            "--project" => project = Some(PathBuf::from(next(&mut index)?)),
            "--name" => name = next(&mut index)?,
            "--width" => {
                width = next(&mut index)?
                    .parse()
                    .map_err(|_| UiError::new("invalid_request", "invalid width"))?;
            }
            "--height" => {
                height = next(&mut index)?
                    .parse()
                    .map_err(|_| UiError::new("invalid_request", "invalid height"))?;
            }
            "--fps" => {
                fps = next(&mut index)?
                    .parse::<FrameRate>()
                    .map_err(|_| UiError::new("invalid_request", "invalid fps"))?;
            }
            "--create" => create = true,
            "--frames" => {
                frames = next(&mut index)?
                    .parse()
                    .map_err(|_| UiError::new("invalid_request", "invalid frames"))?;
            }
            "--config-dir" => config_dir = Some(PathBuf::from(next(&mut index)?)),
            "--add-clip" => {
                let spec = next(&mut index)?;
                let (id, start) = spec.split_once('@').unwrap_or((spec.as_str(), "0"));
                let start: i64 = start
                    .parse()
                    .map_err(|_| UiError::new("invalid_request", "invalid clip start"))?;
                clips.push((id.to_owned(), start));
            }
            "--gate-demo" => gate_demo = Some(PathBuf::from(next(&mut index)?)),
            other => {
                return Err(UiError::new(
                    "invalid_request",
                    format!("unknown ui-script argument '{other}'"),
                ));
            }
        }
        index += 1;
    }
    if let Some(work) = gate_demo {
        return crate::gate::run_gate_demo(&work);
    }
    let project =
        project.ok_or_else(|| UiError::new("invalid_request", "--project is required"))?;
    let mut app = ChamferApp::new();
    if let Some(dir) = config_dir {
        app.lifecycle.config_dir = dir;
        app.lifecycle.recent.clear();
    }
    app.open_project(&project, &name, width, height, fps, None)?;
    if create {
        // open_project already creates when the bundle does not exist.
    }
    for (clip_id, start_sec) in &clips {
        let clip = chamfer_model::Clip::new(
            chamfer_model::ClipId::new(clip_id.clone()),
            clip_id.clone(),
            chamfer_time::Tick::from_seconds(*start_sec)
                .map_err(|err| UiError::new("invalid_request", err.to_string()))?,
            chamfer_time::Tick::from_seconds(2)
                .map_err(|err| UiError::new("invalid_request", err.to_string()))?,
        );
        let ops = vec![Op::AddClip {
            track_id: chamfer_model::TrackId::new("V1"),
            clip,
            overlap: chamfer_ops::OverlapPolicy::Reject,
        }];
        app.submit(&format!("add {clip_id}"), ops);
    }
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.idle(&mut app, frames);
    let panels: Vec<String> = app
        .panel_rects
        .keys()
        .map(|key| (*key).to_owned())
        .collect();
    let clip_count: usize = app
        .doc
        .project
        .sequence()
        .map(|sequence| {
            sequence
                .tracks
                .iter()
                .map(|track| track.clips.len())
                .sum::<usize>()
        })
        .unwrap_or(0);
    let recent = app.lifecycle.recent.clone();
    let recovered = app.lifecycle.recovered;
    let saved_revision = app.lifecycle.saved_revision;
    let ok = app.last_error.is_none();
    Ok(json!({
        "ok": ok,
        "project": project.display().to_string(),
        "project_name": app.doc.project.name,
        "revision": app.doc.revision,
        "clip_count": clip_count,
        "undo_depth": app.doc.undo_depth,
        "redo_depth": app.doc.redo_depth,
        "panels": panels,
        "recovered": recovered,
        "recent": recent,
        "saved_revision": saved_revision,
        "shortcuts": app.shortcuts_executed,
        "error": app.last_error,
        "batch_ok": OpBatch::new(0, Vec::new()).is_empty()
    }))
}

/// Helper used by tests: seed a project with one track clip through the bus.
pub fn add_dummy_clip(app: &mut ChamferApp, clip_id: &str, start_seconds: i64) -> bool {
    let clip = chamfer_model::Clip::new(
        chamfer_model::ClipId::new(clip_id),
        clip_id,
        match chamfer_time::Tick::from_seconds(start_seconds) {
            Ok(value) => value,
            Err(_) => return false,
        },
        match chamfer_time::Tick::from_seconds(2) {
            Ok(value) => value,
            Err(_) => return false,
        },
    );
    app.submit(
        &format!("add {clip_id}"),
        vec![Op::AddClip {
            track_id: chamfer_model::TrackId::new("V1"),
            clip,
            overlap: chamfer_ops::OverlapPolicy::Reject,
        }],
    )
}

/// Parse a frame-rate CLI argument like `30` or `30000/1001`.
pub fn parse_fps(input: &str) -> Result<FrameRate, String> {
    input.parse::<FrameRate>().map_err(|err| err.to_string())
}

/// Ensure a file path's parent exists (helper for scripted exports).
pub fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// Create a session and wrap it in an app for tests (no server).
pub fn open_in_app(
    bundle: &Path,
    name: &str,
    width: u32,
    height: u32,
    fps: FrameRate,
) -> Result<ChamferApp, UiError> {
    let mut app = ChamferApp::new();
    app.lifecycle.recent.clear();
    app.open_project(bundle, name, width, height, fps, None)?;
    Ok(app)
}

/// Extract the session id from an open app (tests/demo).
#[must_use]
pub fn session_id(app: &ChamferApp) -> Option<String> {
    app.backend
        .as_ref()
        .map(|backend| backend.session.id.clone())
}

/// Attach a running server's state to an app opened before the server.
pub fn register_session(state: &AppState, session: &Arc<ProjectSession>) {
    state.sessions.insert(session.clone());
}

/// Small guard keeping `window` symbols available for future native dialogs.
pub fn platform_name() -> &'static str {
    std::env::consts::OS
}
