//! MCP server (JSON-RPC 2.0) over stdio and streamable HTTP.
//!
//! Supports `initialize`, `ping`, `tools/list`, `tools/call`, `tools/batch`,
//! `resources/list`, and `prompts/list` (one prompt per built-in recipe).
//! Every tool call goes through the same permission, audit, and op-bus path
//! as the HTTP API.

use crate::batch::{call_tool_batch, parse_batch_request};
use crate::permissions::{tool_class, ActorConfig, ToolClass};
use crate::session::ProjectSession;
use crate::tools::call_tool;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::Arc;

/// Protocol version returned when the client does not request one.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// All v1 tools exposed over MCP, HTTP, and WebSocket control.
pub const TOOL_NAMES: &[&str] = &[
    "capabilities",
    "project_summary",
    "project_inspect",
    "timeline_get",
    "clip_get",
    "media_list",
    "media_probe",
    "transcript_get",
    "scenes_get",
    "beats_get",
    "render_frame",
    "render_contact_sheet",
    "qc_report",
    "history_list",
    "presence_get",
    "op_preview",
    "op_apply",
    "undo",
    "media_import",
    "media_relink",
    "analysis_start",
    "analysis_status",
    "analysis_cancel",
    "captions_export",
    "captions_import",
    "loudness_get",
    "render_start",
    "render_variants",
    "job_status",
    "job_cancel",
    "recipe_run",
    "branch_create",
    "branch_list",
    "branch_get",
    "branch_apply",
    "branch_diff",
    "branch_merge",
    "branch_discard",
    "branch_render",
    "lock_acquire",
    "lock_renew",
    "lock_release",
    "lock_list",
    "keyframe_curve_get",
    "keyframe_set",
    "scopes_get",
    "lut_list",
    "lut_register",
    "lut_delete",
    "plugin_list",
    "skill_export",
    "skill_list",
    "visual_index",
    "visual_search",
    "subject_track",
];

fn empty_schema() -> Value {
    json!({"type": "object", "properties": {}})
}

/// Human-readable tool title derived from the tool name.
#[must_use]
pub fn tool_title(name: &str) -> String {
    name.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Standard MCP annotation hints for a tool.
#[must_use]
pub fn tool_annotations(name: &str) -> Value {
    let class = tool_class(name);
    let read_only = matches!(class, Some(ToolClass::Read | ToolClass::Preview));
    let destructive = matches!(class, Some(ToolClass::Write));
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "openWorldHint": false
    })
}

/// Compact JSON Schemas for the v1 tool set.
#[must_use]
pub fn tool_descriptors() -> Vec<Value> {
    let mut tools = Vec::new();
    let mut push = |name: &str, description: &str, schema: Value| {
        tools.push(json!({
            "name": name,
            "title": tool_title(name),
            "description": description,
            "inputSchema": schema,
            "annotations": tool_annotations(name)
        }));
    };
    push(
        "capabilities",
        "Supported formats, effects, transitions, limits, recipes, and permission modes.",
        empty_schema(),
    );
    push(
        "project_summary",
        "Compact project summary: name, sequence, tracks, counts, duration, revision.",
        empty_schema(),
    );
    push(
        "project_inspect",
        "One-call document inspect: brand kit, review notes, future rules, taste references, locked clips, and brief text.",
        empty_schema(),
    );
    push(
        "timeline_get",
        "Compact clips, transitions, and captions for a time range or track filter.",
        json!({
            "type": "object",
            "properties": {
                "start_ticks": {"type": "integer"},
                "end_ticks": {"type": "integer"},
                "start": {"type": ["integer", "string"]},
                "end": {"type": ["integer", "string"]},
                "tracks": {"type": "array", "items": {"type": "string"}},
                "detail": {"type": "string", "enum": ["compact", "full"], "default": "compact"}
            }
        }),
    );
    push(
        "clip_get",
        "Full clip details including effects, params, and keyframes.",
        json!({
            "type": "object",
            "properties": {"clip_id": {"type": "string"}},
            "required": ["clip_id"]
        }),
    );
    push(
        "media_list",
        "Imported assets with metadata, existence, and analysis status.",
        empty_schema(),
    );
    push(
        "media_probe",
        "Probe a file path without importing it, or inspect a registered asset.",
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "asset_id": {"type": "string"}
            }
        }),
    );
    push(
        "transcript_get",
        "Word-timed transcript for one asset (or all indexed assets), optional word query.",
        json!({
            "type": "object",
            "properties": {
                "asset_id": {"type": "string"},
                "query": {"type": "string"}
            }
        }),
    );
    push(
        "scenes_get",
        "Scene cut times for one asset (or all indexed assets).",
        json!({
            "type": "object",
            "properties": {"asset_id": {"type": "string"}}
        }),
    );
    push(
        "beats_get",
        "BPM, beat grid, and downbeats for one asset (or all indexed assets).",
        json!({
            "type": "object",
            "properties": {"asset_id": {"type": "string"}}
        }),
    );
    push(
        "render_frame",
        "Render one bounded preview PNG frame at a timeline time (cached).",
        json!({
            "type": "object",
            "properties": {
                "time_ticks": {"type": ["integer", "string"]},
                "time": {"type": ["integer", "string"]},
                "width": {"type": "integer"},
                "height": {"type": "integer"}
            },
            "required": ["time_ticks"]
        }),
    );
    push(
        "render_contact_sheet",
        "Render a bounded grid of preview PNG frames (cached).",
        json!({
            "type": "object",
            "properties": {
                "times_ticks": {"type": "array", "items": {"type": ["integer", "string"]}},
                "count": {"type": "integer"},
                "columns": {"type": "integer"},
                "cell_width": {"type": "integer"},
                "cell_height": {"type": "integer"}
            }
        }),
    );
    push(
        "qc_report",
        "Run the QC engine: black/frozen frames, silence, clipping, loudness, true peak, caption speed/line length/safe area, missing media, stream/duration and A/V drift; writes qc_report.json.",
        json!({
            "type": "object",
            "properties": {
                "export": {"type": "string", "description": "Exported media file to verify"},
                "report": {"type": "string", "description": "Where to write qc_report.json"},
                "write": {"type": "boolean", "description": "Write the report (default false unless export/report is set)"},
                "deep": {"type": "boolean", "default": true},
                "check_frames": {"type": "boolean", "default": true},
                "check_audio": {"type": "boolean", "default": true},
                "target_lufs": {"type": "number"},
                "true_peak_db": {"type": "number"},
                "max_sampled_frames": {"type": "integer"},
                "caption_max_cps": {"type": "number"},
                "caption_max_line_chars": {"type": "integer"},
                "caption_safe_margin_fraction": {"type": "number"}
            }
        }),
    );
    push(
        "history_list",
        "Recent committed batches with revision, action, summary, and actor.",
        json!({
            "type": "object",
            "properties": {"limit": {"type": "integer", "default": 20}}
        }),
    );
    push(
        "presence_get",
        "Connected actors with playhead, selection, and mode.",
        empty_schema(),
    );
    push(
        "op_preview",
        "Dry-run a typed op batch: projected diff, warnings, dirty ranges, estimated frames.",
        json!({
            "type": "object",
            "properties": {
                "base_revision": {"type": "integer"},
                "ops": {"type": "array", "items": {"type": "object"}},
                "intent": {"type": "string"}
            },
            "required": ["ops"]
        }),
    );
    push(
        "op_apply",
        "Apply an atomic typed op batch through the op bus and return a verified receipt.",
        json!({
            "type": "object",
            "properties": {
                "base_revision": {"type": "integer"},
                "ops": {"type": "array", "items": {"type": "object"}},
                "intent": {"type": "string"},
                "confirm": {"type": ["boolean", "string"]}
            },
            "required": ["base_revision", "ops"]
        }),
    );
    push(
        "undo",
        "Undo the latest committed batch and return a verified receipt.",
        json!({
            "type": "object",
            "properties": {"base_revision": {"type": "integer"}}
        }),
    );
    push(
        "media_import",
        "Import media files or folders inside the allowlist; registers assets via ops.",
        json!({
            "type": "object",
            "properties": {
                "paths": {"type": "array", "items": {"type": "string"}},
                "path": {"type": "string"},
                "folder": {"type": "string"},
                "recursive": {"type": "boolean", "default": true},
                "intent": {"type": "string"}
            }
        }),
    );
    push(
        "media_relink",
        "List missing media or relink offline assets by explicit path or by scanning a folder for matching file names; dry-run supported.",
        json!({
            "type": "object",
            "properties": {
                "asset_id": {"type": "string"},
                "path": {"type": "string"},
                "folder": {"type": "string"},
                "recursive": {"type": "boolean", "default": true},
                "asset_ids": {"type": "array", "items": {"type": "string"}},
                "dry_run": {"type": "boolean", "default": false},
                "intent": {"type": "string"}
            }
        }),
    );
    push(
        "analysis_start",
        "Run analysis (whisper transcript, VAD silence, scene cuts with thumbnails, beat grid, subjects) with content-hash keyed jobs and store it in the index.",
        json!({
            "type": "object",
            "properties": {
                "asset_id": {"type": "string"},
                "kinds": {"type": "array", "items": {"type": "string"}},
                "payload": {"type": ["object", "string"]},
                "text": {"type": "string"},
                "engine": {"type": "string"},
                "model_path": {"type": "string"},
                "queue_only": {"type": "boolean"},
                "refresh": {"type": "boolean"}
            }
        }),
    );
    push(
        "analysis_status",
        "Get one analysis job by job_key or list analysis jobs (resumable jobs included).",
        json!({
            "type": "object",
            "properties": {
                "job_key": {"type": "string"},
                "asset_id": {"type": "string"}
            }
        }),
    );
    push(
        "analysis_cancel",
        "Cancel a queued or interrupted analysis job.",
        json!({
            "type": "object",
            "properties": {"job_key": {"type": "string"}},
            "required": ["job_key"]
        }),
    );
    push(
        "captions_export",
        "Export timeline captions as SRT or WebVTT with reading-speed warnings.",
        json!({
            "type": "object",
            "properties": {
                "format": {"type": "string", "enum": ["srt", "vtt"]},
                "output": {"type": "string"}
            }
        }),
    );
    push(
        "captions_import",
        "Import SRT/VTT captions into the timeline as an undoable batch with style presets.",
        json!({"type": "object", "properties": {
            "content": {"type": "string"},
            "path": {"type": "string"},
            "replace": {"type": "boolean"},
            "style": {"type": ["string", "object"]}
        }}),
    );
    push(
        "loudness_get",
        "Measure EBU R128 integrated loudness (LUFS), true peak, and per-bus levels for the current mix.",
        json!({"type": "object", "properties": {
            "target_lufs": {"type": "number"},
            "true_peak_db": {"type": "number"}
        }}),
    );
    push(
        "render_start",
        "Start a durable MP4 render job and return its job id (optional EBU R128 target_lufs/true_peak_db).",
        json!({
            "type": "object",
            "properties": {
                "output": {"type": "string"},
                "crf": {"type": "integer"},
                "start_ticks": {"type": ["integer", "string"]},
                "end_ticks": {"type": ["integer", "string"]},
                "chunk_frames": {"type": "integer"},
                "preset": {"type": "string"},
                "target_lufs": {"type": "number"},
                "true_peak_db": {"type": "number"}
            },
            "required": ["output"]
        }),
    );
    push(
        "render_variants",
        "Queue one action for 16:9, 9:16, 1:1 and 4:5 exports with cover reframing and platform presets.",
        json!({
            "type": "object",
            "properties": {
                "output_dir": {"type": "string"},
                "basename": {"type": "string"},
                "presets": {"type": "array"},
                "scale": {"type": "number"},
                "focus_x": {"type": "number"},
                "focus_y": {"type": "number"},
                "crf": {"type": "integer"},
                "preset": {"type": "string"},
                "target_lufs": {"type": "number"},
                "true_peak_db": {"type": "number"}
            },
            "required": ["output_dir"]
        }),
    );
    push(
        "job_status",
        "Get one durable render job by id, or list all jobs.",
        json!({
            "type": "object",
            "properties": {"job_id": {"type": "string"}}
        }),
    );
    push(
        "job_cancel",
        "Cancel a queued or running render job.",
        json!({
            "type": "object",
            "properties": {"job_id": {"type": "string"}},
            "required": ["job_id"]
        }),
    );
    push(
        "recipe_run",
        "Run a built-in skill recipe through the op bus (rough-cut, silence-cut, caption, vertical-reframe, beat-sync, music-duck, qc-deliver, filler-cut, shortform).",
        json!({
            "type": "object",
            "properties": {
                "recipe": {"type": "string"},
                "options": {"type": "object"},
                "force": {"type": "boolean"}
            },
            "required": ["recipe"]
        }),
    );
    push(
        "branch_create",
        "Fork a named branch from the current project revision.",
        json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "base_revision": {"type": "integer"}
            },
            "required": ["name"]
        }),
    );
    push(
        "branch_list",
        "List branches with revision and batch counts.",
        empty_schema(),
    );
    push(
        "branch_get",
        "Get one branch summary, optionally with its full project snapshot.",
        json!({
            "type": "object",
            "properties": {
                "branch": {"type": "string"},
                "include_project": {"type": "boolean"}
            },
            "required": ["branch"]
        }),
    );
    push(
        "branch_apply",
        "Apply a typed op batch on a branch without touching the main line.",
        json!({
            "type": "object",
            "properties": {
                "branch": {"type": "string"},
                "ops": {"type": "array", "items": {"type": "object"}},
                "base_revision": {"type": "integer"},
                "intent": {"type": "string"}
            },
            "required": ["branch", "ops"]
        }),
    );
    push(
        "branch_diff",
        "Structural diff between a branch project and the main project.",
        json!({
            "type": "object",
            "properties": {"branch": {"type": "string"}},
            "required": ["branch"]
        }),
    );
    push(
        "branch_merge",
        "Merge or cherry-pick branch batches onto the main line through the op bus; supports dry_run.",
        json!({
            "type": "object",
            "properties": {
                "branch": {"type": "string"},
                "mode": {"type": "string", "enum": ["merge", "cherry_pick"]},
                "batches": {"type": "array"},
                "base_revision": {"type": "integer"},
                "dry_run": {"type": "boolean"},
                "intent": {"type": "string"}
            },
            "required": ["branch"]
        }),
    );
    push(
        "branch_discard",
        "Discard a branch and its stored batches.",
        json!({
            "type": "object",
            "properties": {"branch": {"type": "string"}},
            "required": ["branch"]
        }),
    );
    push(
        "branch_render",
        "Queue an MP4 export of a branch snapshot as a render job while main stays editable.",
        json!({
            "type": "object",
            "properties": {
                "branch": {"type": "string"},
                "output": {"type": "string"},
                "crf": {"type": "integer"},
                "start_ticks": {"type": "integer"},
                "end_ticks": {"type": "integer"},
                "qc": {"type": "boolean"}
            },
            "required": ["branch", "output"]
        }),
    );
    push(
        "lock_acquire",
        "Acquire or renew time-limited leases on project, tracks, or clips.",
        json!({
            "type": "object",
            "properties": {
                "resources": {"type": "array", "items": {"type": "string"}},
                "tracks": {"type": "array", "items": {"type": "string"}},
                "clips": {"type": "array", "items": {"type": "string"}},
                "project": {"type": "boolean"},
                "ttl_ms": {"type": "integer"},
                "note": {"type": "string"}
            }
        }),
    );
    push(
        "lock_renew",
        "Renew leases owned by the calling actor.",
        json!({
            "type": "object",
            "properties": {
                "resources": {"type": "array", "items": {"type": "string"}},
                "tracks": {"type": "array", "items": {"type": "string"}},
                "clips": {"type": "array", "items": {"type": "string"}},
                "ttl_ms": {"type": "integer"}
            }
        }),
    );
    push(
        "lock_release",
        "Release the calling actor's leases (all, or selected resources).",
        json!({
            "type": "object",
            "properties": {
                "resources": {"type": "array", "items": {"type": "string"}},
                "tracks": {"type": "array", "items": {"type": "string"}},
                "clips": {"type": "array", "items": {"type": "string"}}
            }
        }),
    );
    push("lock_list", "List active leases.", empty_schema());
    push(
        "keyframe_curve_get",
        "Keyframes plus sampled curve points and bezier presets for a clip property.",
        json!({
            "type": "object",
            "properties": {
                "clip_id": {"type": "string"},
                "property": {"type": "string"},
                "samples": {"type": "integer"}
            },
            "required": ["clip_id"]
        }),
    );
    push(
        "keyframe_set",
        "Update a keyframe value, time, interpolation, or bezier handles via UpdateKeyframe.",
        json!({
            "type": "object",
            "properties": {
                "clip_id": {"type": "string"},
                "keyframe_id": {"type": "string"},
                "value": {"type": "number"},
                "time_ticks": {"type": "integer"},
                "interpolation": {"type": "string", "enum": ["linear", "hold", "ease", "bezier"]},
                "bezier": {"type": "array", "items": {"type": "number"}},
                "base_revision": {"type": "integer"}
            },
            "required": ["clip_id", "keyframe_id"]
        }),
    );
    push(
        "scopes_get",
        "Render one frame and return histogram, waveform, and vectorscope scopes.",
        json!({
            "type": "object",
            "properties": {"time_ticks": {"type": "integer"}},
            "required": ["time_ticks"]
        }),
    );
    push(
        "lut_list",
        "List managed .cube LUTs under the bundle.",
        empty_schema(),
    );
    push(
        "lut_register",
        "Validate and register a named .cube LUT from content or a file path.",
        json!({"type": "object", "properties": {"name": {"type": "string"}, "content": {"type": "string"}, "path": {"type": "string"}}, "required": ["name"]}),
    );
    push(
        "lut_delete",
        "Delete a managed LUT by name.",
        json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}),
    );
    push(
        "plugin_list",
        "List loaded plugins and registered effect kinds.",
        empty_schema(),
    );
    push(
        "skill_export",
        "Export a shareable skill/template package into the bundle's skills folder.",
        json!({"type": "object", "properties": {"name": {"type": "string"}, "version": {"type": "string"}, "description": {"type": "string"}, "prompt": {"type": "string"}, "recipes": {"type": "array", "items": {"type": "string"}}, "tags": {"type": "array", "items": {"type": "string"}}}, "required": ["name"]}),
    );
    push(
        "skill_list",
        "List skill/template packages stored in the bundle.",
        empty_schema(),
    );
    push(
        "visual_index",
        "Sample timeline frames, compute deterministic embeddings, and store them for visual search.",
        json!({"type": "object", "properties": {"asset_id": {"type": "string"}, "label": {"type": "string"}, "samples": {"type": "integer"}, "replace": {"type": "boolean"}}}),
    );
    push(
        "visual_search",
        "Rank stored shot embeddings by visual similarity to a timeline frame or stored vector.",
        json!({"type": "object", "properties": {"time_ticks": {"type": "integer"}, "source": {"type": "string", "enum": ["timeline", "stored"]}, "query_asset_id": {"type": "string"}, "limit": {"type": "integer"}}}),
    );
    push(
        "subject_track",
        "Estimate per-frame subject focus and optionally store subject hints for vertical-reframe.",
        json!({"type": "object", "properties": {"asset_id": {"type": "string"}, "samples": {"type": "integer"}, "store": {"type": "boolean"}}}),
    );
    tools
}

/// MCP server bound to one project session and one actor.
pub struct McpServer {
    pub session: Arc<ProjectSession>,
    pub actor: ActorConfig,
}

impl McpServer {
    #[must_use]
    pub fn new(session: Arc<ProjectSession>, actor: ActorConfig) -> Self {
        Self { session, actor }
    }

    /// Handle one JSON-RPC request. Returns `None` for notifications.
    #[must_use]
    pub fn handle(&self, request: &Value) -> Option<Value> {
        let id = request.get("id").cloned()?;
        let Some(method) = request.get("method").and_then(Value::as_str) else {
            return Some(jsonrpc_error(id, -32600, "invalid request: missing method"));
        };
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(MCP_PROTOCOL_VERSION);
                let version = if requested == "2025-06-18" {
                    requested
                } else {
                    MCP_PROTOCOL_VERSION
                };
                Some(jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {
                            "tools": {"listChanged": false},
                            "resources": {},
                            "prompts": {}
                        },
                        "serverInfo": {
                            "name": "chamfer",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                ))
            }
            "ping" => Some(jsonrpc_result(id, json!({}))),
            "tools/list" => Some(jsonrpc_result(id, json!({"tools": tool_descriptors()}))),
            "tools/call" => Some(self.handle_tool_call(id, &params)),
            "tools/batch" => Some(self.handle_tool_batch(id, &params)),
            "resources/list" => Some(jsonrpc_result(
                id,
                json!({"resources": resource_descriptors()}),
            )),
            "prompts/list" => Some(jsonrpc_result(id, json!({"prompts": prompt_descriptors()}))),
            other => Some(jsonrpc_error(
                id,
                -32601,
                &format!("method '{other}' not found"),
            )),
        }
    }

    fn handle_tool_call(&self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return jsonrpc_error(id, -32602, "tools/call requires params.name");
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        match call_tool(&self.session, &self.actor, name, arguments.clone()) {
            Ok(output) => {
                let envelope = output.to_json();
                let mut content = vec![json!({
                    "type": "text",
                    "text": envelope.to_string()
                })];
                if matches!(name, "render_frame" | "render_contact_sheet") {
                    if let Some(path) = output.data.get("path").and_then(Value::as_str) {
                        let inline = arguments
                            .get("inline_image")
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                        if inline {
                            if let Ok(bytes) = std::fs::read(path) {
                                if bytes.len() <= 8 * 1024 * 1024 {
                                    content.push(json!({
                                        "type": "image",
                                        "data": base64_encode(&bytes),
                                        "mimeType": "image/png"
                                    }));
                                }
                            }
                        }
                    }
                }
                jsonrpc_result(id, json!({"content": content, "isError": false}))
            }
            Err(err) => {
                let error = json!({
                    "ok": false,
                    "tool": name,
                    "error": err.to_json()
                });
                jsonrpc_result(
                    id,
                    json!({
                        "content": [{"type": "text", "text": error.to_string()}],
                        "isError": true
                    }),
                )
            }
        }
    }

    fn handle_tool_batch(&self, id: Value, params: &Value) -> Value {
        match parse_batch_request(params) {
            Ok(request) => {
                let batch = call_tool_batch(&self.session, &self.actor, &request);
                let ok = batch.get("ok").and_then(Value::as_bool).unwrap_or(false);
                jsonrpc_result(
                    id,
                    json!({
                        "content": [{"type": "text", "text": batch.to_string()}],
                        "isError": !ok
                    }),
                )
            }
            Err(err) => jsonrpc_error(
                id,
                -32602,
                &format!("invalid tools/batch params: {}", err.message),
            ),
        }
    }
}

fn resource_descriptors() -> Vec<Value> {
    vec![
        json!({
            "uri": "chamfer://project/summary",
            "name": "project_summary",
            "description": "Compact project summary; read with the project_summary tool",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "chamfer://project/timeline",
            "name": "timeline",
            "description": "Current timeline; read with the timeline_get tool",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "chamfer://project/capabilities",
            "name": "capabilities",
            "description": "Supported ops, effects, and recipes; read with the capabilities tool",
            "mimeType": "application/json"
        }),
    ]
}

pub fn recipe_description(name: &str) -> &'static str {
    match name {
        "rough-cut" => "Lay the primary video and music assets onto an empty timeline",
        "silence-cut" => "Remove silence ranges from a video clip into an undoable batch",
        "caption" => "Turn stored transcript analysis into styled captions",
        "vertical-reframe" => "Scale video clips to fill the vertical sequence",
        "beat-sync" => "Split video clips on a beat grid",
        "music-duck" => "Duck the music clip with sidechain ducking and fades",
        "qc-deliver" => "Run QC and optionally queue the export job",
        "filler-cut" => "Remove filler words from a clip into an undoable batch",
        "shortform" => "Assemble a captioned vertical short from rushes, brief, and music, then export variants",
        "directing" => "Apply the layered-paper motion pilot: camera move, lighting mood, and text preset",
        "cover" => "Export a deterministic cover still at a chosen time with optional text",
        _ => "Chamfer recipe",
    }
}

fn prompt_descriptors() -> Vec<Value> {
    crate::recipes::RECIPES
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "description": recipe_description(name),
                "arguments": [{
                    "name": "options",
                    "description": "Optional JSON object of recipe options",
                    "required": false
                }]
            })
        })
        .collect()
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    })
}

/// Parse one MCP message line into a response line, or `None` for notifications.
#[must_use]
pub fn handle_line(server: &McpServer, line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(err) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {"code": -32700, "message": format!("parse error: {err}")}
            }));
        }
    };
    server.handle(&request)
}

/// Run the MCP stdio transport until stdin closes.
pub fn run_stdio(server: &McpServer) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(server, &line) {
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
    Ok(())
}

/// Minimal standard base64 encoder for MCP image content.
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn tool_descriptors_cover_every_tool() {
        let descriptors = tool_descriptors();
        let names: Vec<String> = descriptors
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect();
        for name in TOOL_NAMES {
            assert!(names.iter().any(|entry| entry == name), "missing {name}");
        }
        assert_eq!(names.len(), TOOL_NAMES.len());
        assert!(descriptors
            .iter()
            .all(|tool| tool["inputSchema"]["type"] == "object"));
    }

    #[test]
    fn tool_descriptors_have_titles_and_standard_hints() {
        let descriptors = tool_descriptors();
        for tool in &descriptors {
            let name = tool["name"].as_str().expect("tool name");
            let title = tool["title"].as_str().unwrap_or_default();
            assert!(!title.is_empty(), "missing title for {name}");
            let annotations = tool["annotations"].as_object().expect("annotations");
            assert!(
                annotations
                    .get("readOnlyHint")
                    .is_some_and(Value::is_boolean),
                "missing readOnlyHint for {name}"
            );
            assert!(
                annotations
                    .get("destructiveHint")
                    .is_some_and(Value::is_boolean),
                "missing destructiveHint for {name}"
            );
            assert_eq!(annotations.get("openWorldHint"), Some(&json!(false)));
        }
        let by_name = |name: &str| {
            descriptors
                .iter()
                .find(|tool| tool["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("missing tool {name}"))
        };
        assert_eq!(
            by_name("project_inspect")["annotations"]["readOnlyHint"],
            true
        );
        assert_eq!(
            by_name("project_summary")["annotations"]["readOnlyHint"],
            true
        );
        assert_eq!(by_name("op_preview")["annotations"]["readOnlyHint"], true);
        assert_eq!(by_name("op_apply")["annotations"]["readOnlyHint"], false);
        assert_eq!(by_name("op_apply")["annotations"]["destructiveHint"], true);
        assert_eq!(by_name("project_inspect")["title"], "Project Inspect");
    }

    #[test]
    fn agent_surface_exposes_no_self_permission_tools() {
        for name in TOOL_NAMES {
            let lower = name.to_ascii_lowercase();
            for forbidden in [
                "permission",
                "allowlist",
                "actor_set",
                "set_mode",
                "mode_set",
                "integration",
                "token",
            ] {
                assert!(
                    !lower.contains(forbidden),
                    "tool '{name}' must not expose self-permission or integration settings"
                );
            }
        }
        assert!(tool_class("actor_set_mode").is_none());
        assert!(tool_class("set_allowlist").is_none());
    }
}
