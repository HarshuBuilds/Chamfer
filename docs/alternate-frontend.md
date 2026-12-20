# Alternate frontend evaluation (M6-10)

## Question

Should Chamfer replace or supplement the v1 `egui`/`eframe` desktop frontend
with a Tauri/React or browser frontend, without changing the engine?

## What was evaluated

1. **Keep egui desktop client (current).**
   - Pros: already ships, single Rust binary, direct `FrameRenderer` preview
     with wgpu, shared `ProjectSession` via embedded `chamfer-server`.
   - Cons: egui visuals and community components are less familiar to web
     designers; no natural path to a hosted web client.
2. **Tauri + React shell.**
   - A Rust Tauri process can host the same `ProjectSession` and
     `chamfer-server`; the React UI talks HTTP/WS tools (`op_apply`,
     `timeline_get`, events, MCP-style endpoints).
   - Engine boundary is unchanged: UI is already a pure client (ADR-015).
   - Costs: WebView2/WKWebView/WebKitGTK runtime differences, a Node/JS build
     toolchain and dependency audit in the repo, dual UI code during migration,
     and a second rendering path for preview frames (PNG frames over HTTP or
     frames streamed to canvas) instead of in-process wgpu textures.
3. **Pure web client served by `chamferd`.**
   - Reuses the existing HTTP/WS API with no install; engine runs locally via
     `chamferd --bind 127.0.0.1`.
   - Preview requires remote frame transport (cached PNG frames or a future
     WebSocket frame stream); latency and memory are worse than in-process
     preview for 1080p scrubbing.

## Prototype notes (paper/protocol level, no new dependencies added)

- The existing tool surface is sufficient for a web client: `project_summary`,
  `timeline_get`, `op_preview`, `op_apply`, `undo`, `keyframe_curve_get/set`,
  `scopes_get`, `lut_list`, `branch_*`, `render_frame` (base64 PNG), job tools,
  and WebSocket events (`ops`, `job`, `presence`, `proposal`, `branch`,
  `locks`).
- `render_frame` returns PNG artifacts and already uses a timeframe-keyed cache;
  a web prototype can display them in `<img>`/canvas without engine changes.
  At 1080p this is acceptable for inspection, not for 30 fps playback.
- Actor tokens and permission modes map cleanly to a login-free local token
  entered once by the client.
- A Tauri wrapper would add no engine capability over the pure web client for
  v1 and adds toolchain and WebView parity risk on Linux/macOS/Windows.
- Desktop-specific features that are not in the HTTP API today (native file
  dialogs, drag-and-drop import, embedded wgpu preview) are the main reasons to
  keep the egui shell for now.

## Decision (see DECISIONS.md ADR-020)

Keep the `egui` desktop client as the shipped v1 frontend. Do not switch the
engine or add Tauri/React to the product now. Treat a browser client as a
future optional spike that consumes the existing `chamferd` HTTP/WS/MCP API,
after an interactive preview transport (frame streaming) is designed.
