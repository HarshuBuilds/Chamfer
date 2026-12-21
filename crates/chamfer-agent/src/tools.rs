//! Tool execution for the agent surface: compact reads, analysis reads,
//! dry-run preview, atomic writes through the op bus, read-back verification,
//! frame inspection, durable render jobs, and recipe execution.

use crate::audit::{now_ms, AuditEntry};
use crate::error::ToolError;
use crate::jobs::{JobStatus, RenderJob};
use crate::permissions::{
    authorize_mode, authorize_scopes, is_destructive_op, op_tracks, should_propose, tool_class,
    ActorConfig, PermissionMode,
};
use crate::recipes;
use crate::session::{ArtifactMeta, ProjectSession};
use crate::util::{
    frame_rate, is_media_path, kind_from_path, parse_tick_value, project_duration, resolve_asset,
    sequence_duration,
};
use chamfer_compositor::effects::EFFECT_KINDS;
use chamfer_compositor::FrameImage;
use chamfer_index::captions::{
    caption_warnings, export_srt, export_vtt, parse_captions, CaptionCue,
};
use chamfer_index::detect::{
    detect_beats_pcm, detect_silence_pcm, frame_signature, scenes_from_signatures, SilenceOptions,
};
use chamfer_index::whisper::{self, WhisperOptions};
use chamfer_index::{analyze_kind, AnalysisData, Transcript, TranscriptSegment};
use chamfer_media::{DecodeOpts, FfmpegBackend, MediaAsset, MediaBackend};
use chamfer_model::{
    Asset, AssetId, AssetKind, Caption, CaptionId, Clip, ClipId, Effect, EffectId, Params, Project,
    Resolution, Sequence, TrackId, TrackKind,
};
use chamfer_ops::{apply_batch, Op, OpBatch, OpError};
use chamfer_render::{
    contact_sheet, export_mp4, resize_bilinear, sample_frame_times, save_png, ExportProgress,
    ExportSettings, ExportStage, FrameRenderer,
};
use chamfer_store::Bundle;
use chamfer_time::{FrameRate, Tick, TimeRange, TICKS_PER_SECOND};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[path = "m6_tools.rs"]
mod m6_tools;

/// Maximum frame dimension accepted by `render_frame`.
pub const MAX_FRAME_DIM: u32 = 4096;
/// Maximum pixel count accepted by `render_frame`.
pub const MAX_FRAME_PIXELS: u64 = 8_388_608;
/// Maximum number of cells in a contact sheet.
pub const MAX_SHEET_CELLS: usize = 24;
/// Maximum pixel count accepted by `render_contact_sheet`.
pub const MAX_SHEET_PIXELS: u64 = 16_777_216;
/// Maximum files imported in one `media_import` call.
pub const MAX_IMPORT_FILES: usize = 200;

const TRANSITION_KINDS: &[&str] = &[
    "crossfade",
    "dip_to_black",
    "dip_to_white",
    "wipe",
    "slide",
    "push",
    "zoom",
];

/// Successful tool output before the envelope is added.
#[derive(Clone, Debug)]
pub struct ToolOutput {
    pub tool: String,
    pub revision: u64,
    pub data: Value,
}

impl ToolOutput {
    /// Serialize the standard tool envelope.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "ok": true,
            "tool": self.tool,
            "revision": self.revision,
            "data": self.data,
        })
    }
}

type Args = Map<String, Value>;

fn normalize_args(value: Value) -> Result<Args, ToolError> {
    match value {
        Value::Null => Ok(Args::new()),
        Value::Object(map) => Ok(map),
        _ => Err(ToolError::invalid("arguments must be a JSON object")),
    }
}

fn arg_str(args: &Args, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn arg_required_str(args: &Args, key: &str) -> Result<String, ToolError> {
    arg_str(args, key).ok_or_else(|| ToolError::invalid(format!("'{key}' is required")))
}

fn arg_u64(args: &Args, key: &str) -> Result<Option<u64>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| ToolError::invalid(format!("'{key}' must be a non-negative integer"))),
        Some(Value::String(text)) => text
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| ToolError::invalid(format!("'{key}' must be a non-negative integer"))),
        Some(_) => Err(ToolError::invalid(format!(
            "'{key}' must be a non-negative integer"
        ))),
    }
}

fn arg_bool(args: &Args, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

fn arg_tick(args: &Args, keys: &[&str], rate: FrameRate) -> Result<Option<Tick>, ToolError> {
    for key in keys {
        if let Some(value) = args.get(*key) {
            if !value.is_null() {
                return parse_tick_value(value, rate).map(Some);
            }
        }
    }
    Ok(None)
}

fn revision_arg(args: &Args, required: bool, current: u64) -> Result<u64, ToolError> {
    match args.get("base_revision") {
        None | Some(Value::Null) => {
            if required {
                Err(ToolError::invalid(
                    "base_revision is required (read the current revision first)",
                ))
            } else {
                Ok(current)
            }
        }
        Some(value) => match value.as_u64() {
            Some(revision) => Ok(revision),
            None => Err(ToolError::invalid(
                "base_revision must be a non-negative integer",
            )),
        },
    }
}

fn stale_error(expected: u64, provided: u64) -> ToolError {
    ToolError::with_details(
        "stale_revision",
        format!("stale base_revision: provided {provided}, current revision is {expected}"),
        json!({
            "kind": "stale_revision",
            "expected_revision": expected,
            "provided_base_revision": provided,
            "current_revision": expected,
            "conflict": {
                "expected_revision": expected,
                "provided_base_revision": provided,
                "resolution": "re-read the project, rebase your ops, and retry with the current revision"
            }
        }),
    )
}

fn op_error_details(err: &OpError) -> Value {
    match err {
        OpError::StaleRevision { expected, provided } => json!({
            "kind": "stale_revision",
            "expected": expected,
            "provided": provided
        }),
        OpError::Overlap {
            track,
            requested_start,
            requested_end,
            existing_clip,
            existing_start,
            existing_end,
        } => json!({
            "kind": "overlap",
            "track": track,
            "requested_start_ticks": requested_start,
            "requested_end_ticks": requested_end,
            "existing_clip_id": existing_clip,
            "existing_start_ticks": existing_start,
            "existing_end_ticks": existing_end
        }),
        OpError::TrackNotFound(track) => json!({"kind": "track_not_found", "track": track}),
        OpError::ClipNotFound(clip) => json!({"kind": "clip_not_found", "clip": clip}),
        OpError::AssetNotFound(asset) => json!({"kind": "asset_not_found", "asset": asset}),
        OpError::InvalidSplit {
            clip,
            at,
            start,
            end,
        } => json!({
            "kind": "invalid_split",
            "clip": clip,
            "at_ticks": at,
            "clip_start_ticks": start,
            "clip_end_ticks": end
        }),
        OpError::InvalidClip { clip, reason } => {
            json!({"kind": "invalid_clip", "clip": clip, "reason": reason})
        }
        other => json!({"kind": "op_error", "message": other.to_string()}),
    }
}

fn validation_error(err: &OpError, base_revision: u64) -> ToolError {
    if let OpError::StaleRevision { expected, provided } = err {
        return stale_error(*expected, *provided);
    }
    ToolError::with_details(
        "validation_failed",
        err.to_string(),
        json!({"base_revision": base_revision, "op_error": op_error_details(err)}),
    )
}

fn store_apply_error(err: chamfer_store::StoreError, base_revision: u64) -> ToolError {
    match err {
        chamfer_store::StoreError::Engine(op) => validation_error(&op, base_revision),
        other => ToolError::new("store_error", other.to_string()),
    }
}

fn parse_ops(args: &Args, actor: &ActorConfig, project: &Project) -> Result<Vec<Op>, ToolError> {
    let value = args
        .get("ops")
        .ok_or_else(|| ToolError::invalid("'ops' is required"))?;
    let array = value
        .as_array()
        .ok_or_else(|| ToolError::invalid("'ops' must be an array of typed ops"))?;
    let limit = actor.max_batch_ops();
    if array.len() > limit {
        return Err(ToolError::with_details(
            "too_large",
            format!("batch has {} ops; actor limit is {limit}", array.len()),
            json!({"ops": array.len(), "max_batch_ops": limit}),
        ));
    }
    let sequence_id = project.sequence().map(|sequence| sequence.id.to_string());
    let mut ops = Vec::with_capacity(array.len());
    for (index, value) in array.iter().enumerate() {
        let op: Op = serde_json::from_value(value.clone()).map_err(|err| {
            ToolError::with_details(
                "invalid_request",
                format!("op at index {index} is invalid: {err}"),
                json!({"index": index, "message": err.to_string()}),
            )
        })?;
        for track in op_tracks(&op) {
            actor.check_track(&track)?;
        }
        if let Some(sequence_id) = &sequence_id {
            actor.check_sequence(sequence_id)?;
        }
        ops.push(op);
    }
    Ok(ops)
}

/// Execute a tool call with permission, scope, and audit enforcement.
pub fn call_tool(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    tool: &str,
    args: Value,
) -> Result<ToolOutput, ToolError> {
    let intent = args
        .get("intent")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let result = (|| -> Result<ToolOutput, ToolError> {
        let Some(class) = tool_class(tool) else {
            return Err(ToolError::with_details(
                "invalid_request",
                format!("unknown tool '{tool}'"),
                json!({"tool": tool}),
            ));
        };
        if actor.revoked {
            return Err(ToolError::with_details(
                "killed",
                format!("actor '{}' has been revoked by the kill switch", actor.name),
                json!({"actor": actor.name}),
            ));
        }
        authorize_mode(actor, tool, class)?;
        authorize_scopes(actor, class, tool)?;
        let args = normalize_args(args)?;
        m6_tools::preflight_locks(session, actor, tool, &args)?;
        let data = dispatch(session, actor, tool, &args)?;
        Ok(ToolOutput {
            tool: tool.to_owned(),
            revision: session.revision(),
            data,
        })
    })();

    let outcome = match &result {
        Ok(output) => {
            if output.data.get("applied").and_then(Value::as_bool) == Some(false)
                && output.data.get("proposal").and_then(Value::as_bool) == Some(true)
            {
                "proposal"
            } else {
                "ok"
            }
        }
        Err(err) => match err.code.as_str() {
            "forbidden" | "unauthorized" => "denied",
            "killed" => "killed",
            _ => "error",
        },
    };
    let entry = AuditEntry {
        timestamp_ms: now_ms(),
        actor: actor.name.clone(),
        mode: actor.mode,
        tool: tool.to_owned(),
        intent,
        outcome: outcome.to_owned(),
        revision: session.revision(),
        detail: result.as_ref().err().map(ToolError::to_json),
    };
    let _ = session.audit.append(&entry);
    result
}

fn dispatch(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    tool: &str,
    args: &Args,
) -> Result<Value, ToolError> {
    match tool {
        "capabilities" => tool_capabilities(Some(session)),
        "project_summary" => tool_project_summary(session),
        "project_inspect" => tool_project_inspect(session),
        "timeline_get" => tool_timeline_get(session, actor, args),
        "clip_get" => tool_clip_get(session, actor, args),
        "media_list" => tool_media_list(session),
        "media_probe" => tool_media_probe(session, actor, args),
        "history_list" => tool_history_list(session, args),
        "presence_get" => tool_presence_get(session),
        "transcript_get" => tool_transcript_get(session, args),
        "scenes_get" => tool_scenes_get(session, args),
        "beats_get" => tool_beats_get(session, args),
        "render_frame" => tool_render_frame(session, args),
        "render_contact_sheet" => tool_render_contact_sheet(session, args),
        "qc_report" => tool_qc_report(session, actor, args),
        "op_preview" => tool_op_preview(session, actor, args),
        "op_apply" => tool_op_apply(session, actor, args),
        "undo" => tool_undo(session, actor, args),
        "media_import" => tool_media_import(session, actor, args),
        "media_relink" => tool_media_relink(session, actor, args),
        "analysis_start" => tool_analysis_start(session, args),
        "analysis_status" => tool_analysis_status(session, args),
        "analysis_cancel" => tool_analysis_cancel(session, args),
        "captions_export" => tool_captions_export(session, actor, args),
        "captions_import" => tool_captions_import(session, actor, args),
        "loudness_get" => tool_loudness_get(session, args),
        "render_variants" => tool_render_variants(session, actor, args),
        "render_start" => tool_render_start(session, actor, args),
        "job_status" => tool_job_status(session, args),
        "job_cancel" => tool_job_cancel(session, args),
        "recipe_run" => tool_recipe_run(session, actor, args),
        other => match m6_tools::dispatch(session, actor, other, args)? {
            Some(value) => Ok(value),
            None => Err(ToolError::invalid(format!("unknown tool '{other}'"))),
        },
    }
}

// ---------------------------------------------------------------- read tools

fn tool_capabilities(session: Option<&Arc<ProjectSession>>) -> Result<Value, ToolError> {
    let mut effects: Vec<String> = EFFECT_KINDS.iter().map(|kind| (*kind).to_owned()).collect();
    effects.extend(
        [
            "audio.gain",
            "audio.pan",
            "audio.fades",
            "audio.duck",
            "audio.eq",
            "audio.compressor",
            "audio.noise_reduction",
            "audio.gate",
        ]
        .iter()
        .map(|kind| (*kind).to_owned()),
    );
    let mut plugin_effects = Vec::new();
    if let Some(session) = session {
        plugin_effects = session.plugins.effect_kinds();
        for kind in &plugin_effects {
            if !effects.contains(kind) {
                effects.push(kind.clone());
            }
        }
    }
    Ok(json!({
        "server": {"name": "chamferd", "version": env!("CARGO_PKG_VERSION")},
        "model_schema_version": chamfer_model::MODEL_SCHEMA_VERSION,
        "mcp_protocol_versions": ["2024-11-05", "2025-06-18"],
        "transports": ["stdio", "streamable_http", "http", "websocket"],
        "formats": {
            "input": ["mp4", "mov"],
            "video_codecs": ["h264"],
            "audio_codecs": ["aac"],
            "output": ["mp4", "png", "wav"],
            "media_backend": "ffmpeg_sidecar"
        },
        "resolutions": [
            {"name": "vertical-1080p", "width": 1080, "height": 1920},
            {"name": "landscape-1080p", "width": 1920, "height": 1080},
            {"name": "square-1080", "width": 1080, "height": 1080},
            {"name": "portrait-4x5", "width": 1080, "height": 1350}
        ],
        "effects": effects,
        "transitions": TRANSITION_KINDS,
        "recipes": recipes::RECIPES,
        "permission_modes": ["read_only", "suggest", "edit", "autopilot"],
        "limits": {
            "max_batch_ops": 256,
            "max_frame_dim": MAX_FRAME_DIM,
            "max_frame_pixels": MAX_FRAME_PIXELS,
            "max_contact_sheet_cells": MAX_SHEET_CELLS,
            "max_contact_sheet_pixels": MAX_SHEET_PIXELS,
            "max_import_files": MAX_IMPORT_FILES
        },
        "analysis": chamfer_index::analysis_schemas(),
        "plugins": plugin_effects,
        "features": [
            "branches",
            "locks",
            "agent_undo",
            "keyframe_curves",
            "scopes",
            "lut_management",
            "audio_dsp",
            "plugins",
            "visual_search",
            "subject_tracking"
        ],
        "interchange": ["otio", "edl", "fcpxml", "fcpxml_xml"],
        "directing": crate::directing::capabilities(),
        "tools": crate::mcp::TOOL_NAMES
    }))
}

fn tool_project_summary(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let sequence = project.sequence();
    let duration = project_duration(project);
    let tracks: Vec<Value> = sequence
        .map(|sequence| {
            sequence
                .tracks
                .iter()
                .map(|track| {
                    json!({
                        "id": track.id,
                        "name": track.name,
                        "kind": track.kind,
                        "enabled": track.enabled,
                        "clip_count": track.clips.len(),
                        "effect_count": track.effects.len(),
                        "transition_count": track.transitions.len(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "project": {
            "id": project.id,
            "name": project.name,
            "schema_version": project.schema_version
        },
        "sequence": sequence.map(|sequence| json!({
            "id": sequence.id,
            "name": sequence.name,
            "width": sequence.resolution.width,
            "height": sequence.resolution.height,
            "fps": {"num": sequence.frame_rate.num, "den": sequence.frame_rate.den},
            "duration_ticks": duration.get()
        })),
        "tracks": tracks,
        "media_count": project.assets.len(),
        "caption_count": project.captions.len(),
        "duration_ticks": duration.get(),
        "revision": bundle.revision(),
        "undo_depth": bundle.engine().undo_stack().len(),
        "redo_depth": bundle.engine().redo_stack().len()
    }))
}

fn tool_project_inspect(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let open_notes: Vec<Value> = project
        .review_notes
        .iter()
        .filter(|note| !note.resolved)
        .map(|note| {
            json!({
                "id": note.id,
                "author": note.author,
                "text": note.text,
                "at_ticks": note.at.map(|tick| tick.get()),
                "clip_id": note.clip_id
            })
        })
        .collect();
    let resolved_count = project
        .review_notes
        .iter()
        .filter(|note| note.resolved)
        .count();
    let rules: Vec<Value> = project
        .future_rules
        .iter()
        .map(|rule| json!({"id": rule.id, "text": rule.text, "active": rule.active}))
        .collect();
    let references: Vec<Value> = project
        .taste
        .references
        .iter()
        .map(|reference| {
            json!({
                "id": reference.id,
                "title": reference.title,
                "source": reference.source,
                "kind": reference.kind,
                "tags": reference.tags,
                "rating": reference.rating,
                "summary": reference.summary
            })
        })
        .collect();
    let locked_clips: Vec<String> = project
        .sequence()
        .map(|sequence| {
            sequence
                .tracks
                .iter()
                .flat_map(|track| track.clips.iter())
                .filter(|clip| clip.regen_locked)
                .map(|clip| clip.id.to_string())
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "project": {
            "id": project.id,
            "name": project.name,
            "schema_version": project.schema_version
        },
        "brand_kit": project.brand_kit,
        "review_notes": {
            "open": open_notes,
            "open_count": open_notes.len(),
            "resolved_count": resolved_count
        },
        "future_rules": rules,
        "taste": {
            "summary": project.taste.summary,
            "references": references
        },
        "regen_locked_clips": locked_clips,
        "brief": recipes::brief_with_project_context(project, ""),
        "duration_ticks": project_duration(project).get(),
        "revision": bundle.revision()
    }))
}

fn compact_clip(track_id: &TrackId, clip: &Clip, detail: &str) -> Value {
    let mut value = json!({
        "id": clip.id,
        "track_id": track_id,
        "name": clip.name,
        "asset_id": clip.asset_id,
        "start_ticks": clip.start.get(),
        "end_ticks": clip.end().get(),
        "duration_ticks": clip.duration.get(),
        "source_start_ticks": clip.source_start.get(),
        "effect_count": clip.effects.len(),
        "effects": clip.effects.iter().map(|effect| effect.kind.clone()).collect::<Vec<_>>(),
        "keyframe_count": clip.keyframes.len()
    });
    if detail == "full" {
        if let Some(object) = value.as_object_mut() {
            object.insert("effects_detail".into(), json!(clip.effects));
            object.insert("keyframes".into(), json!(clip.keyframes));
        }
    }
    value
}

fn compact_caption(caption: &Caption, detail: &str) -> Value {
    let mut value = json!({
        "id": caption.id,
        "text": caption.text,
        "start_ticks": caption.range.start.get(),
        "end_ticks": caption.range.end.get()
    });
    if detail == "full" {
        if let Some(object) = value.as_object_mut() {
            object.insert("style".into(), json!(caption.style));
        }
    }
    value
}

fn tool_timeline_get(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    actor.check_sequence(sequence.id.as_str())?;
    let rate = sequence.frame_rate;
    let start = arg_tick(args, &["start_ticks", "start"], rate)?;
    let end = arg_tick(args, &["end_ticks", "end"], rate)?;
    let range = match (start, end) {
        (None, None) => None,
        _ => {
            let start = start.unwrap_or(Tick::ZERO);
            let end = end.unwrap_or_else(|| sequence_duration(sequence));
            if end <= start {
                return Err(ToolError::invalid("timeline range end must be after start"));
            }
            Some((start, end))
        }
    };
    let detail = arg_str(args, "detail").unwrap_or_else(|| "compact".to_owned());
    if detail != "compact" && detail != "full" {
        return Err(ToolError::invalid("detail must be 'compact' or 'full'"));
    }
    let requested_tracks: Option<Vec<String>> = match args.get("tracks") {
        Some(Value::Array(values)) => Some(
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        ),
        Some(Value::Null) | None => None,
        _ => return Err(ToolError::invalid("tracks must be an array of track ids")),
    };
    let mut tracks = Vec::new();
    for track in &sequence.tracks {
        if let Some(requested) = &requested_tracks {
            if !requested
                .iter()
                .any(|entry| entry == track.id.as_str() || entry == track.name.as_str())
            {
                continue;
            }
        }
        if !actor.tracks.is_empty()
            && !actor
                .tracks
                .iter()
                .any(|entry| entry == track.id.as_str() || entry == track.name.as_str())
        {
            continue;
        }
        actor.check_track(track.id.as_str())?;
        let clips: Vec<Value> = track
            .clips
            .iter()
            .filter(|clip| match range {
                Some((start, end)) => clip.start < end && clip.end() > start,
                None => true,
            })
            .map(|clip| compact_clip(&track.id, clip, &detail))
            .collect();
        let transitions: Vec<Value> = track
            .transitions
            .iter()
            .map(|transition| {
                json!({
                    "id": transition.id,
                    "kind": transition.kind,
                    "at_ticks": transition.at.get(),
                    "duration_ticks": transition.duration.get()
                })
            })
            .collect();
        tracks.push(json!({
            "id": track.id,
            "name": track.name,
            "kind": track.kind,
            "enabled": track.enabled,
            "clip_count": clips.len(),
            "clips": clips,
            "transitions": transitions
        }));
    }
    if let Some(requested) = &requested_tracks {
        for entry in requested {
            let exists = sequence
                .tracks
                .iter()
                .any(|track| track.id.as_str() == entry || track.name.as_str() == entry);
            if !exists {
                return Err(ToolError::not_found(format!("track '{entry}' not found")));
            }
        }
    }
    let captions: Vec<Value> = project
        .captions
        .iter()
        .filter(|caption| match range {
            Some((start, end)) => caption.range.start < end && caption.range.end > start,
            None => true,
        })
        .map(|caption| compact_caption(caption, &detail))
        .collect();
    Ok(json!({
        "sequence_id": sequence.id,
        "detail": detail,
        "start_ticks": range.map(|(start, _)| start.get()),
        "end_ticks": range.map(|(_, end)| end.get()),
        "tracks": tracks,
        "captions": captions,
        "duration_ticks": sequence_duration(sequence).get()
    }))
}

fn tool_clip_get(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let clip_id = arg_required_str(args, "clip_id")?;
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    actor.check_sequence(sequence.id.as_str())?;
    for track in &sequence.tracks {
        if let Some(clip) = track.clip(&ClipId::new(&clip_id)) {
            actor.check_track(track.id.as_str())?;
            return Ok(json!({
                "track_id": track.id,
                "track_kind": track.kind,
                "clip": clip
            }));
        }
    }
    Err(ToolError::not_found(format!("clip '{clip_id}' not found")))
}

fn tool_media_list(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
    let mut assets = Vec::with_capacity(project.assets.len());
    for asset in &project.assets {
        let analysis = index
            .list_kinds(asset.id.as_str())
            .unwrap_or_else(|_| Vec::new());
        let full_path = asset_path(&asset.path, &session.path);
        assets.push(json!({
            "id": asset.id,
            "name": asset.name,
            "kind": asset.kind,
            "path": asset.path,
            "duration_ticks": asset.duration.get(),
            "width": asset.width,
            "height": asset.height,
            "fps": asset.frame_rate.map(|rate| json!({"num": rate.num, "den": rate.den})),
            "sample_rate": asset.sample_rate.map(|rate| rate.0),
            "channels": asset.channels,
            "size_bytes": asset.size_bytes,
            "exists": full_path.is_file(),
            "analysis": analysis
        }));
    }
    Ok(json!({"count": assets.len(), "assets": assets}))
}

fn asset_path(path: &str, bundle_path: &Path) -> PathBuf {
    crate::relink::resolve_asset_path(path, bundle_path)
}

fn missing_assets_json(missing: &[crate::relink::MissingAssetInfo]) -> Value {
    json!(missing)
}

fn compact_probe(probe: &chamfer_media::MediaProbe) -> Value {
    json!({
        "path": probe.path,
        "container": probe.container,
        "format_long_name": probe.format_long_name,
        "duration_ticks": probe.duration.get(),
        "duration_seconds": probe.duration.as_seconds_f64(),
        "bit_rate": probe.bit_rate,
        "size_bytes": probe.size_bytes,
        "video": probe.video.as_ref().map(|video| {
            let (display_w, display_h) = video.display_dimensions();
            json!({
                "codec": video.codec,
                "width": video.width,
                "height": video.height,
                "display_width": display_w,
                "display_height": display_h,
                "frame_rate": video.frame_rate.map(|rate| json!({"num": rate.num, "den": rate.den})),
                "rotation_degrees": video.rotation_degrees,
                "is_vfr": video.is_vfr,
                "duration_ticks": video.duration.get(),
                "frame_count": video.frame_count
            })
        }),
        "audio": probe.audio.as_ref().map(|audio| json!({
            "codec": audio.codec,
            "sample_rate": audio.sample_rate,
            "channels": audio.channels,
            "duration_ticks": audio.duration.get(),
            "bit_rate": audio.bit_rate
        }))
    })
}

fn tool_media_probe(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    if let Some(path_input) = arg_str(args, "path") {
        let checked = actor.check_path(Path::new(&path_input), &session.path)?;
        let backend = FfmpegBackend::discover().map_err(|err| {
            ToolError::new(
                "media_unavailable",
                format!("ffmpeg/ffprobe unavailable: {err}"),
            )
        })?;
        let probe = backend.probe(&checked).map_err(|err| {
            ToolError::with_details(
                "probe_failed",
                format!("cannot probe '{}': {err}", checked.display()),
                json!({"path": checked.display().to_string()}),
            )
        })?;
        return Ok(json!({"registered": false, "exists": true, "probe": compact_probe(&probe)}));
    }
    if let Some(key) = arg_str(args, "asset_id").or_else(|| arg_str(args, "asset")) {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        let project = bundle.project();
        let asset = resolve_asset(project, &key)
            .ok_or_else(|| ToolError::not_found(format!("asset '{key}' not found")))?;
        let full_path = asset_path(&asset.path, &session.path);
        return Ok(json!({
            "registered": true,
            "asset": asset,
            "exists": full_path.is_file()
        }));
    }
    Err(ToolError::invalid(
        "'path' or 'asset_id' is required for media_probe",
    ))
}

fn tool_history_list(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let limit = arg_u64(args, "limit")?.unwrap_or(20).clamp(1, 200) as usize;
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let audit = session.audit.read_all();
    let entries: Vec<Value> = bundle
        .entries()
        .iter()
        .rev()
        .take(limit)
        .map(|entry| {
            let actor = audit
                .iter()
                .rev()
                .find(|record| {
                    record.revision == entry.revision
                        && matches!(record.outcome.as_str(), "ok" | "proposal")
                        && matches!(
                            record.tool.as_str(),
                            "op_apply" | "undo" | "media_import" | "recipe_run"
                        )
                })
                .map(|record| record.actor.clone());
            json!({
                "revision": entry.revision,
                "action": format!("{:?}", entry.action).to_lowercase(),
                "base_revision": entry.receipt.base_revision,
                "applied_ops": entry.receipt.applied_ops,
                "summary": entry.receipt.summary,
                "actor": actor
            })
        })
        .collect();
    Ok(json!({
        "count": entries.len(),
        "total": bundle.entries().len(),
        "can_undo": bundle.engine().can_undo(),
        "can_redo": bundle.engine().can_redo(),
        "batches": entries
    }))
}

fn tool_presence_get(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let actors = session.presence_snapshot();
    Ok(json!({"count": actors.len(), "actors": actors}))
}

// ------------------------------------------------------------ analysis tools

fn resolve_asset_arg(project: &Project, args: &Args) -> Result<Option<Asset>, ToolError> {
    if let Some(key) = arg_str(args, "asset_id").or_else(|| arg_str(args, "asset")) {
        let asset = resolve_asset(project, &key)
            .ok_or_else(|| ToolError::not_found(format!("asset '{key}' not found")))?;
        Ok(Some(asset.clone()))
    } else {
        Ok(None)
    }
}

fn analysis_missing(asset_id: &str, kind: &str) -> ToolError {
    ToolError::with_details(
        "analysis_missing",
        format!("no '{kind}' analysis stored for asset '{asset_id}'"),
        json!({"asset_id": asset_id, "kind": kind, "next_action": "call analysis_start"}),
    )
}

fn tool_transcript_get(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let query = arg_str(args, "query").map(|value| value.to_ascii_lowercase());
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let target = resolve_asset_arg(project, args)?;
    let has_target = target.is_some();
    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
    let mut results = Vec::new();
    let assets: Vec<(String, Option<String>)> = match target {
        Some(asset) => vec![(asset.id.to_string(), Some(asset.name.clone()))],
        None => project
            .assets
            .iter()
            .map(|asset| (asset.id.to_string(), Some(asset.name.clone())))
            .collect(),
    };
    for (asset_id, name) in assets {
        let Some(stored) = index
            .get_typed(&asset_id, "transcript")
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
        else {
            if has_target {
                return Err(analysis_missing(&asset_id, "transcript"));
            }
            continue;
        };
        let chamfer_index::AnalysisData::Transcript(transcript) = stored else {
            continue;
        };
        let transcript = filter_transcript(transcript, query.as_deref());
        results.push((asset_id, name, transcript));
    }
    if has_target {
        let (asset_id, name, transcript) = results
            .into_iter()
            .next()
            .ok_or_else(|| ToolError::internal("transcript result vanished"))?;
        Ok(json!({
            "asset_id": asset_id,
            "asset_name": name,
            "transcript": transcript,
            "query": query
        }))
    } else {
        let transcripts: Vec<Value> = results
            .into_iter()
            .map(|(asset_id, name, transcript)| {
                json!({
                    "asset_id": asset_id,
                    "asset_name": name,
                    "transcript": transcript
                })
            })
            .collect();
        Ok(json!({"count": transcripts.len(), "transcripts": transcripts, "query": query}))
    }
}

fn filter_transcript(transcript: Transcript, query: Option<&str>) -> Transcript {
    let Some(query) = query else {
        return transcript;
    };
    let words: Vec<_> = transcript
        .words
        .into_iter()
        .filter(|word| word.text.to_ascii_lowercase().contains(query))
        .collect();
    let segments: Vec<TranscriptSegment> = transcript
        .segments
        .into_iter()
        .filter(|segment| segment.text.to_ascii_lowercase().contains(query))
        .collect();
    Transcript {
        language: transcript.language,
        text: transcript.text,
        words,
        segments,
    }
}

fn tool_scenes_get(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let target = resolve_asset_arg(project, args)?;
    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(asset) = target {
        let stored = index
            .get_typed(asset.id.as_str(), "scenes")
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
            .ok_or_else(|| analysis_missing(asset.id.as_str(), "scenes"))?;
        let chamfer_index::AnalysisData::Scenes(scenes) = stored else {
            return Err(ToolError::internal("scenes analysis has wrong kind"));
        };
        return Ok(json!({"asset_id": asset.id, "cuts": scenes.cuts, "count": scenes.cuts.len()}));
    }
    let mut items = Vec::new();
    for asset in &project.assets {
        if let Ok(Some(chamfer_index::AnalysisData::Scenes(scenes))) =
            index.get_typed(asset.id.as_str(), "scenes")
        {
            items.push(json!({
                "asset_id": asset.id,
                "cuts": scenes.cuts,
                "count": scenes.cuts.len()
            }));
        }
    }
    Ok(json!({"count": items.len(), "scenes": items}))
}

fn tool_beats_get(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let target = resolve_asset_arg(project, args)?;
    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(asset) = target {
        let stored = index
            .get_typed(asset.id.as_str(), "beats")
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
            .ok_or_else(|| analysis_missing(asset.id.as_str(), "beats"))?;
        let chamfer_index::AnalysisData::Beats(beats) = stored else {
            return Err(ToolError::internal("beats analysis has wrong kind"));
        };
        return Ok(json!({
            "asset_id": asset.id,
            "bpm": beats.bpm,
            "beats_ticks": beats.beats_ticks,
            "downbeats_ticks": beats.downbeats_ticks,
            "count": beats.beats_ticks.len()
        }));
    }
    let mut items = Vec::new();
    for asset in &project.assets {
        if let Ok(Some(chamfer_index::AnalysisData::Beats(beats))) =
            index.get_typed(asset.id.as_str(), "beats")
        {
            items.push(json!({
                "asset_id": asset.id,
                "bpm": beats.bpm,
                "beats_ticks": beats.beats_ticks,
                "downbeats_ticks": beats.downbeats_ticks,
                "count": beats.beats_ticks.len()
            }));
        }
    }
    Ok(json!({"count": items.len(), "beats": items}))
}

// ------------------------------------------------------------- frame tools

fn open_renderer(session: &Arc<ProjectSession>) -> Result<FrameRenderer, ToolError> {
    let backend = FfmpegBackend::discover().map_err(|err| {
        ToolError::new(
            "media_unavailable",
            format!("ffmpeg/ffprobe unavailable: {err}"),
        )
    })?;
    Ok(FrameRenderer::new(
        Arc::new(backend),
        Some(session.path.clone()),
    ))
}

fn tool_render_frame(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let revision = bundle.revision();
    let project = bundle.project().clone();
    drop(bundle);
    let sequence = project
        .sequence()
        .cloned()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let duration = sequence_duration(&sequence);
    if duration <= Tick::ZERO {
        return Err(ToolError::with_details(
            "invalid_request",
            "sequence has no clips to render",
            json!({"duration_ticks": 0}),
        ));
    }
    let time = arg_tick(args, &["time_ticks", "time"], sequence.frame_rate)?
        .ok_or_else(|| ToolError::invalid("'time_ticks' is required"))?;
    if time < Tick::ZERO || time >= duration {
        return Err(ToolError::with_details(
            "out_of_range",
            format!(
                "time {} is outside the sequence range [0, {})",
                time.get(),
                duration.get()
            ),
            json!({"time_ticks": time.get(), "duration_ticks": duration.get()}),
        ));
    }
    let width = arg_u64(args, "width")?.map_or(sequence.resolution.width, |value| {
        u32::try_from(value).unwrap_or(u32::MAX)
    });
    let height = arg_u64(args, "height")?.map_or(sequence.resolution.height, |value| {
        u32::try_from(value).unwrap_or(u32::MAX)
    });
    if width == 0
        || height == 0
        || width > MAX_FRAME_DIM
        || height > MAX_FRAME_DIM
        || u64::from(width) * u64::from(height) > MAX_FRAME_PIXELS
    {
        return Err(ToolError::with_details(
            "too_large",
            "frame size exceeds bounds",
            json!({
                "width": width,
                "height": height,
                "max_dim": MAX_FRAME_DIM,
                "max_pixels": MAX_FRAME_PIXELS
            }),
        ));
    }
    let key = {
        let material = format!("frame|rev={revision}|t={}|w={width}|h={height}", time.get());
        blake3::hash(material.as_bytes()).to_hex().to_string()
    };
    if let Some(meta) = session.get_artifact(&key) {
        return Ok(artifact_json(&meta, Some(time), sequence.frame_rate));
    }
    let mut renderer = open_renderer(session)?;
    let (plan, frame) = renderer
        .render_at(&project, &sequence, time)
        .map_err(|err| ToolError::new("render_failed", format!("frame render failed: {err}")))?;
    let frame = if frame.width == width && frame.height == height {
        frame
    } else {
        resize_bilinear(&frame, width, height)
    };
    let path = session.path.join("cache/frames").join(format!("{key}.png"));
    save_png(&path, &frame)
        .map_err(|err| ToolError::new("render_failed", format!("cannot save frame: {err}")))?;
    let bytes = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    let digest = file_digest(&path)?;
    let meta = ArtifactMeta {
        key,
        path: path.display().to_string(),
        width: frame.width,
        height: frame.height,
        bytes,
        digest,
        cached: false,
        time_ticks: Some(time.get()),
        times_ticks: Vec::new(),
        cells: None,
    };
    session.store_artifact(meta.clone());
    let mut value = artifact_json(&meta, Some(time), sequence.frame_rate);
    if let Some(object) = value.as_object_mut() {
        object.insert("frame_index".into(), json!(plan.frame_index));
        object.insert("ops".into(), json!(plan.ops.len()));
        object.insert("captions".into(), json!(plan.captions.len()));
        object.insert("mime".into(), json!("image/png"));
    }
    Ok(value)
}

fn artifact_json(meta: &ArtifactMeta, time: Option<Tick>, rate: FrameRate) -> Value {
    let time_ticks = time.map(Tick::get).or(meta.time_ticks);
    json!({
        "key": meta.key,
        "path": meta.path,
        "width": meta.width,
        "height": meta.height,
        "bytes": meta.bytes,
        "digest": meta.digest,
        "cached": meta.cached,
        "time_ticks": time_ticks,
        "times_ticks": meta.times_ticks,
        "cells": meta.cells,
        "frame_index": time.map(|tick| rate.ticks_to_frame(tick)),
        "mime": "image/png"
    })
}

fn file_digest(path: &Path) -> Result<String, ToolError> {
    let bytes = fs::read(path)
        .map_err(|err| ToolError::internal(format!("cannot read artifact: {err}")))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

fn tool_render_contact_sheet(
    session: &Arc<ProjectSession>,
    args: &Args,
) -> Result<Value, ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let revision = bundle.revision();
    let project = bundle.project().clone();
    drop(bundle);
    let sequence = project
        .sequence()
        .cloned()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let duration = sequence_duration(&sequence);
    if duration <= Tick::ZERO {
        return Err(ToolError::with_details(
            "invalid_request",
            "sequence has no clips to render",
            json!({"duration_ticks": 0}),
        ));
    }
    let times: Vec<Tick> =
        if let Some(value) = args.get("times_ticks").or_else(|| args.get("times")) {
            let array = value
                .as_array()
                .ok_or_else(|| ToolError::invalid("'times_ticks' must be an array"))?;
            if array.is_empty() || array.len() > MAX_SHEET_CELLS {
                return Err(ToolError::with_details(
                    "too_large",
                    format!("contact sheet needs 1 to {MAX_SHEET_CELLS} times"),
                    json!({"times": array.len(), "max_cells": MAX_SHEET_CELLS}),
                ));
            }
            let mut times = Vec::with_capacity(array.len());
            for value in array {
                times.push(parse_tick_value(value, sequence.frame_rate)?);
            }
            times
        } else {
            let count = arg_u64(args, "count")?.unwrap_or(6);
            if count == 0 || count as usize > MAX_SHEET_CELLS {
                return Err(ToolError::with_details(
                    "too_large",
                    format!("count must be between 1 and {MAX_SHEET_CELLS}"),
                    json!({"count": count, "max_cells": MAX_SHEET_CELLS}),
                ));
            }
            sample_frame_times(&sequence, count as u32)
                .map_err(|err| ToolError::invalid(format!("cannot sample frames: {err}")))?
        };
    for time in &times {
        if *time < Tick::ZERO || *time >= duration {
            return Err(ToolError::with_details(
                "out_of_range",
                format!(
                    "time {} is outside the sequence range [0, {})",
                    time.get(),
                    duration.get()
                ),
                json!({"time_ticks": time.get(), "duration_ticks": duration.get()}),
            ));
        }
    }
    let columns = arg_u64(args, "columns")?.unwrap_or(3);
    if columns == 0 || columns > 6 {
        return Err(ToolError::invalid("columns must be between 1 and 6"));
    }
    let columns = columns as u32;
    let cell_width = arg_u64(args, "cell_width")?.unwrap_or(320);
    if !(16..=1920).contains(&cell_width) {
        return Err(ToolError::with_details(
            "too_large",
            "cell_width must be between 16 and 1920",
            json!({"cell_width": cell_width}),
        ));
    }
    let default_height = (cell_width * u64::from(sequence.resolution.height)
        / u64::from(sequence.resolution.width.max(1)))
    .max(16);
    let cell_height = arg_u64(args, "cell_height")?.unwrap_or(default_height);
    if !(16..=1920).contains(&cell_height) {
        return Err(ToolError::invalid(
            "cell_height must be between 16 and 1920",
        ));
    }
    let gap = 6u32;
    let cols = u32::try_from(times.len()).unwrap_or(u32::MAX).min(columns);
    let rows = u32::try_from(times.len())
        .unwrap_or(u32::MAX)
        .div_ceil(cols.max(1));
    let sheet_w = cols
        .saturating_mul(cell_width as u32)
        .saturating_add((cols + 1).saturating_mul(gap));
    let sheet_h = rows
        .saturating_mul(cell_height as u32)
        .saturating_add((rows + 1).saturating_mul(gap));
    if sheet_w > MAX_FRAME_DIM
        || sheet_h > MAX_FRAME_DIM
        || u64::from(sheet_w) * u64::from(sheet_h) > MAX_SHEET_PIXELS
    {
        return Err(ToolError::with_details(
            "too_large",
            "contact sheet exceeds bounds",
            json!({
                "width": sheet_w,
                "height": sheet_h,
                "max_dim": MAX_FRAME_DIM,
                "max_pixels": MAX_SHEET_PIXELS
            }),
        ));
    }
    let key = {
        let times_text: Vec<String> = times.iter().map(|time| time.get().to_string()).collect();
        let material = format!(
            "sheet|rev={revision}|times={}|cols={columns}|cw={cell_width}|ch={cell_height}",
            times_text.join(",")
        );
        blake3::hash(material.as_bytes()).to_hex().to_string()
    };
    if let Some(meta) = session.get_artifact(&key) {
        return Ok(sheet_json(
            &meta,
            columns,
            cell_width as u32,
            cell_height as u32,
        ));
    }
    let mut renderer = open_renderer(session)?;
    let path = session.path.join("cache/sheets").join(format!("{key}.png"));
    let sheet = contact_sheet(
        &mut renderer,
        &project,
        &sequence,
        &times,
        columns,
        cell_width as u32,
        cell_height as u32,
        gap,
        Some(&path),
    )
    .map_err(|err| ToolError::new("render_failed", format!("contact sheet failed: {err}")))?;
    let bytes = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    let digest = file_digest(&path)?;
    let meta = ArtifactMeta {
        key,
        path: path.display().to_string(),
        width: sheet.width,
        height: sheet.height,
        bytes,
        digest,
        cached: false,
        time_ticks: None,
        times_ticks: times.iter().map(|time| time.get()).collect(),
        cells: Some(u32::try_from(times.len()).unwrap_or(u32::MAX)),
    };
    session.store_artifact(meta.clone());
    Ok(sheet_json(
        &meta,
        columns,
        cell_width as u32,
        cell_height as u32,
    ))
}

fn sheet_json(meta: &ArtifactMeta, columns: u32, cell_width: u32, cell_height: u32) -> Value {
    json!({
        "key": meta.key,
        "path": meta.path,
        "width": meta.width,
        "height": meta.height,
        "bytes": meta.bytes,
        "digest": meta.digest,
        "cached": meta.cached,
        "cells": meta.cells,
        "times_ticks": meta.times_ticks,
        "columns": columns,
        "cell_width": cell_width,
        "cell_height": cell_height,
        "mime": "image/png"
    })
}

// ---------------------------------------------------------------------- QC

fn qc_config_from_args(args: &Args) -> Result<(chamfer_render::QcConfig, bool, bool), ToolError> {
    let mut config = chamfer_render::QcConfig::default();
    let deep = arg_bool(args, "deep").unwrap_or(true);
    let check_frames = arg_bool(args, "check_frames").unwrap_or(deep);
    let check_audio = arg_bool(args, "check_audio").unwrap_or(deep);
    config.analyze_frames = check_frames;
    config.analyze_audio = check_audio;
    if let Some(value) = args.get("max_sampled_frames").and_then(Value::as_u64) {
        config.max_sampled_frames = u32::try_from(value.clamp(1, 2000)).unwrap_or(120);
    }
    if let Some(value) = args.get("black_luma_threshold").and_then(Value::as_f64) {
        config.black_luma_threshold = value as f32;
    }
    if let Some(value) = args.get("frozen_diff_threshold").and_then(Value::as_f64) {
        config.frozen_diff_threshold = value as f32;
    }
    if let Some(value) = args.get("silence_db").and_then(Value::as_f64) {
        config.silence_db = value as f32;
    }
    if let Some(value) = args.get("clipping_level").and_then(Value::as_f64) {
        config.clipping_level = value as f32;
    }
    if let Some(value) = args
        .get("true_peak_db")
        .or_else(|| args.get("true_peak_ceiling_db"))
        .and_then(Value::as_f64)
    {
        config.true_peak_ceiling_db = value as f32;
    }
    if let Some(value) = args.get("target_lufs").and_then(Value::as_f64) {
        if value.is_finite() {
            config.target_lufs = Some(value as f32);
        }
    }
    if let Some(value) = args.get("lufs_tolerance").and_then(Value::as_f64) {
        config.lufs_tolerance = value as f32;
    }
    if let Some(value) = args.get("caption_max_cps").and_then(Value::as_f64) {
        config.caption_max_cps = value as f32;
    }
    if let Some(value) = args.get("caption_max_line_chars").and_then(Value::as_u64) {
        config.caption_max_line_chars = value as usize;
    }
    if let Some(value) = args
        .get("caption_safe_margin_fraction")
        .and_then(Value::as_f64)
    {
        config.caption_safe_margin_fraction = value as f32;
    }
    if let Some(value) = args.get("av_drift_tolerance_ms").and_then(Value::as_i64) {
        config.av_drift_tolerance_ticks = Tick::from_millis(value.max(0)).map_or(0, |t| t.get());
    }
    if let Some(value) = args.get("duration_tolerance_ms").and_then(Value::as_i64) {
        config.duration_tolerance_ticks = Tick::from_millis(value.max(0)).map_or(0, |t| t.get());
    }
    Ok((config, check_frames, check_audio))
}

fn qc_report_for_session(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<(chamfer_render::QcReport, Option<PathBuf>), ToolError> {
    let (mut config, check_frames, check_audio) = qc_config_from_args(args)?;
    config.analyze_frames = check_frames;
    let (project, sequence) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (
            bundle.project().clone(),
            bundle.project().sequence().cloned(),
        )
    };
    let export_input = arg_str(args, "export").or_else(|| arg_str(args, "path"));
    let export_path = match export_input {
        Some(input) => {
            let path = actor.check_path(Path::new(&input), &session.path)?;
            if !path.is_file() {
                return Err(ToolError::with_details(
                    "not_found",
                    format!("exported file '{}' does not exist", path.display()),
                    json!({"path": path.display().to_string()}),
                ));
            }
            Some(path)
        }
        None => None,
    };
    let needs_renderer = config.analyze_frames || check_audio || export_path.is_some();
    let report = if needs_renderer {
        let sequence = sequence.ok_or_else(|| ToolError::invalid("project has no sequence"))?;
        let mut renderer = open_renderer(session)?;
        chamfer_render::run_qc(
            &mut renderer,
            &project,
            &sequence,
            export_path.as_deref(),
            &config,
            None,
        )
        .map_err(|err| ToolError::new("qc_failed", format!("QC failed: {err}")))?
    } else {
        let inputs = chamfer_render::QcEvaluation::default();
        chamfer_render::evaluate_qc(
            &project,
            sequence.as_ref(),
            Some(&session.path),
            &config,
            &inputs,
        )
    };
    let write_arg = arg_str(args, "report").or_else(|| arg_str(args, "write"));
    let report_path = if let Some(input) = write_arg {
        Some(actor.check_path(Path::new(&input), &session.path)?)
    } else if arg_bool(args, "write").unwrap_or(false) {
        Some(session.path.join("logs/qc_report.json"))
    } else {
        export_path
            .as_ref()
            .map(|path| chamfer_render::default_report_path(path))
    };
    if let Some(path) = &report_path {
        chamfer_render::write_qc_report(path, &report)
            .map_err(|err| ToolError::new("qc_failed", format!("cannot write QC report: {err}")))?;
    }
    Ok((report, report_path))
}

fn qc_response(
    report: &chamfer_render::QcReport,
    report_path: Option<&Path>,
) -> Result<Value, ToolError> {
    let mut value = serde_json::to_value(report)
        .map_err(|err| ToolError::internal(format!("cannot serialize QC report: {err}")))?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "report_path".into(),
            report_path.map_or(Value::Null, |path| {
                Value::String(path.display().to_string())
            }),
        );
        object.insert(
            "human_summary".into(),
            Value::String(chamfer_render::human_summary(report)),
        );
    }
    Ok(value)
}

fn tool_qc_report(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let (report, report_path) = qc_report_for_session(session, actor, args)?;
    qc_response(&report, report_path.as_deref())
}

// -------------------------------------------------------------- write tools

fn project_diff(before: &Project, after: &Project) -> Value {
    let clip_map = |project: &Project| -> BTreeMap<String, (String, Clip)> {
        let mut map = BTreeMap::new();
        for sequence in &project.sequences {
            for track in &sequence.tracks {
                for clip in &track.clips {
                    map.insert(clip.id.to_string(), (track.id.to_string(), clip.clone()));
                }
            }
        }
        map
    };
    let before_clips = clip_map(before);
    let after_clips = clip_map(after);
    let mut clips_added = Vec::new();
    let mut clips_removed = Vec::new();
    let mut clips_changed = Vec::new();
    for (id, (track_id, clip)) in &after_clips {
        match before_clips.get(id) {
            None => clips_added.push(clip_summary(track_id, clip)),
            Some((_, old)) if old != clip => clips_changed.push(json!({
                "id": id,
                "track_id": track_id,
                "before": clip_summary(track_id, old),
                "after": clip_summary(track_id, clip)
            })),
            Some(_) => {}
        }
    }
    for (id, (track_id, clip)) in &before_clips {
        if !after_clips.contains_key(id) {
            clips_removed.push(clip_summary(track_id, clip));
        }
    }

    let asset_map = |project: &Project| -> BTreeMap<String, Asset> {
        project
            .assets
            .iter()
            .map(|asset| (asset.id.to_string(), asset.clone()))
            .collect()
    };
    let before_assets = asset_map(before);
    let after_assets = asset_map(after);
    let mut assets_added = Vec::new();
    let mut assets_removed = Vec::new();
    for (id, asset) in &after_assets {
        match before_assets.get(id) {
            None => assets_added.push(asset_summary(asset)),
            Some(old) if old != asset => assets_added.push(asset_summary(asset)),
            Some(_) => {}
        }
    }
    for (id, asset) in &before_assets {
        if !after_assets.contains_key(id) {
            assets_removed.push(asset_summary(asset));
        }
    }

    let caption_map = |project: &Project| -> BTreeMap<String, Caption> {
        project
            .captions
            .iter()
            .map(|caption| (caption.id.to_string(), caption.clone()))
            .collect()
    };
    let before_captions = caption_map(before);
    let after_captions = caption_map(after);
    let mut captions_added = Vec::new();
    let mut captions_removed = Vec::new();
    let mut captions_changed = Vec::new();
    for (id, caption) in &after_captions {
        match before_captions.get(id) {
            None => captions_added.push(caption_summary(caption)),
            Some(old) if old != caption => captions_changed.push(json!({
                "id": id,
                "before": caption_summary(old),
                "after": caption_summary(caption)
            })),
            Some(_) => {}
        }
    }
    for (id, caption) in &before_captions {
        if !after_captions.contains_key(id) {
            captions_removed.push(caption_summary(caption));
        }
    }

    let transition_map = |project: &Project| -> BTreeMap<String, (String, Value)> {
        let mut map = BTreeMap::new();
        for sequence in &project.sequences {
            for track in &sequence.tracks {
                for transition in &track.transitions {
                    map.insert(
                        format!("{}:{}", track.id, transition.id),
                        (
                            track.id.to_string(),
                            json!({
                                "id": transition.id,
                                "track_id": track.id,
                                "kind": transition.kind,
                                "at_ticks": transition.at.get(),
                                "duration_ticks": transition.duration.get(),
                                "enabled": transition.enabled
                            }),
                        ),
                    );
                }
            }
        }
        map
    };
    let before_transitions = transition_map(before);
    let after_transitions = transition_map(after);
    let mut transitions_added = Vec::new();
    let mut transitions_removed = Vec::new();
    let mut transitions_changed = Vec::new();
    for (key, (_, value)) in &after_transitions {
        match before_transitions.get(key) {
            None => transitions_added.push(value.clone()),
            Some((_, old)) if old != value => transitions_changed.push(json!({
                "key": key, "before": old, "after": value
            })),
            Some(_) => {}
        }
    }
    for (key, (_, value)) in &before_transitions {
        if !after_transitions.contains_key(key) {
            transitions_removed.push(value.clone());
        }
    }

    let track_map = |project: &Project| -> BTreeMap<String, Value> {
        let mut map = BTreeMap::new();
        for sequence in &project.sequences {
            for track in &sequence.tracks {
                map.insert(
                    track.id.to_string(),
                    json!({
                        "id": track.id,
                        "name": track.name,
                        "enabled": track.enabled,
                        "muted": track.muted,
                        "solo": track.solo
                    }),
                );
            }
        }
        map
    };
    let before_tracks = track_map(before);
    let after_tracks = track_map(after);
    let mut tracks_changed = Vec::new();
    for (id, value) in &after_tracks {
        if let Some(old) = before_tracks.get(id) {
            if old != value {
                tracks_changed.push(json!({"id": id, "before": old, "after": value}));
            }
        }
    }

    let count = clips_added.len()
        + clips_removed.len()
        + clips_changed.len()
        + assets_added.len()
        + assets_removed.len()
        + captions_added.len()
        + captions_removed.len()
        + captions_changed.len()
        + transitions_added.len()
        + transitions_removed.len()
        + transitions_changed.len()
        + tracks_changed.len();
    json!({
        "count": count,
        "clips": {"added": clips_added, "removed": clips_removed, "changed": clips_changed},
        "assets": {"added": assets_added, "removed": assets_removed},
        "captions": {"added": captions_added, "removed": captions_removed, "changed": captions_changed},
        "transitions": {"added": transitions_added, "removed": transitions_removed, "changed": transitions_changed},
        "tracks": {"changed": tracks_changed}
    })
}

fn clip_summary(track_id: &str, clip: &Clip) -> Value {
    json!({
        "id": clip.id,
        "track_id": track_id,
        "name": clip.name,
        "asset_id": clip.asset_id,
        "start_ticks": clip.start.get(),
        "duration_ticks": clip.duration.get(),
        "end_ticks": clip.end().get(),
        "source_start_ticks": clip.source_start.get(),
        "effects": clip.effects.iter().map(|effect| effect.kind.clone()).collect::<Vec<_>>(),
        "keyframe_count": clip.keyframes.len()
    })
}

fn asset_summary(asset: &Asset) -> Value {
    json!({
        "id": asset.id,
        "name": asset.name,
        "kind": asset.kind,
        "path": asset.path,
        "duration_ticks": asset.duration.get()
    })
}

fn caption_summary(caption: &Caption) -> Value {
    json!({
        "id": caption.id,
        "text": caption.text,
        "start_ticks": caption.range.start.get(),
        "end_ticks": caption.range.end.get()
    })
}

fn project_warnings(project: &Project) -> Vec<Value> {
    let mut warnings = Vec::new();
    let Some(sequence) = project.sequence() else {
        return warnings;
    };
    for track in &sequence.tracks {
        if track.kind != TrackKind::Video {
            continue;
        }
        let mut cursor = Tick::ZERO;
        for clip in &track.clips {
            if clip.start > cursor {
                warnings.push(json!({
                    "code": "timeline_gap",
                    "track_id": track.id,
                    "start_ticks": cursor.get(),
                    "end_ticks": clip.start.get(),
                    "message": format!(
                        "gap of {:.3}s on {} at {}",
                        (clip.start - cursor).as_seconds_f64(),
                        track.id,
                        cursor.get()
                    )
                }));
            }
            cursor = cursor.max(clip.end());
        }
    }
    let mut captions: Vec<&Caption> = project.captions.iter().collect();
    captions.sort_by_key(|caption| caption.range.start);
    for caption in &captions {
        let chars = caption.text.chars().count();
        let seconds = caption.range.duration().get() as f64 / TICKS_PER_SECOND as f64;
        if seconds > 0.0 && chars as f64 / seconds > 25.0 {
            warnings.push(json!({
                "code": "caption_reading_speed",
                "caption_id": caption.id,
                "message": format!("caption '{}' exceeds 25 chars/sec", caption.id)
            }));
        }
    }
    for pair in captions.windows(2) {
        if pair[0].range.end > pair[1].range.start {
            warnings.push(json!({
                "code": "caption_overlap",
                "caption_ids": [pair[0].id, pair[1].id],
                "message": format!("captions '{}' and '{}' overlap", pair[0].id, pair[1].id)
            }));
        }
    }
    warnings
}

fn dirty_ranges(before: &Project, after: &Project) -> Vec<[i64; 2]> {
    let mut intervals: Vec<(i64, i64)> = Vec::new();
    let mut collect = |project: &Project, only_changed: Option<&BTreeSet<String>>| {
        for sequence in &project.sequences {
            for track in &sequence.tracks {
                for clip in &track.clips {
                    if let Some(changed) = only_changed {
                        if !changed.contains(clip.id.as_str()) {
                            continue;
                        }
                    }
                    intervals.push((clip.start.get(), clip.end().get()));
                }
            }
        }
    };
    let before_clips: BTreeMap<String, Clip> = before
        .sequences
        .iter()
        .flat_map(|sequence| sequence.tracks.iter())
        .flat_map(|track| track.clips.iter())
        .map(|clip| (clip.id.to_string(), clip.clone()))
        .collect();
    let after_clips: BTreeMap<String, Clip> = after
        .sequences
        .iter()
        .flat_map(|sequence| sequence.tracks.iter())
        .flat_map(|track| track.clips.iter())
        .map(|clip| (clip.id.to_string(), clip.clone()))
        .collect();
    let changed: BTreeSet<String> = before_clips
        .keys()
        .chain(after_clips.keys())
        .filter(|id| before_clips.get(*id) != after_clips.get(*id))
        .cloned()
        .collect();
    if changed.is_empty() {
        return Vec::new();
    }
    collect(before, Some(&changed));
    collect(after, Some(&changed));
    intervals.sort_unstable();
    let mut merged: Vec<[i64; 2]> = Vec::new();
    for (start, end) in intervals {
        if let Some(last) = merged.last_mut() {
            if start <= last[1] {
                last[1] = last[1].max(end);
                continue;
            }
        }
        merged.push([start, end]);
    }
    merged
}

fn estimated_frames(ranges: &[[i64; 2]], rate: FrameRate) -> u64 {
    let ticks_per_frame =
        i128::from(TICKS_PER_SECOND) * i128::from(rate.den) / i128::from(rate.num.max(1));
    let mut frames = 0i128;
    for [start, end] in ranges {
        let duration = i128::from((end - start).max(0));
        if ticks_per_frame > 0 {
            frames += (duration + ticks_per_frame - 1) / ticks_per_frame;
        }
    }
    u64::try_from(frames).unwrap_or(u64::MAX)
}

fn preview_projection(
    project: &Project,
    base_revision: u64,
    ops: &[Op],
) -> Result<Value, ToolError> {
    let mut candidate = project.clone();
    let batch = OpBatch::new(base_revision, ops.to_vec());
    apply_batch(&mut candidate, &batch).map_err(|err| validation_error(&err, base_revision))?;
    let diff = project_diff(project, &candidate);
    let warnings = project_warnings(&candidate);
    let ranges = dirty_ranges(project, &candidate);
    let frames = estimated_frames(&ranges, frame_rate(project));
    Ok(json!({
        "dry_run": true,
        "ok": true,
        "valid": true,
        "base_revision": base_revision,
        "projected_revision": base_revision.saturating_add(1),
        "diff": diff,
        "warnings": warnings,
        "estimated": {
            "op_count": ops.len(),
            "dirty_ranges": ranges,
            "frames": frames
        }
    }))
}

fn tool_op_preview(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    let base_revision = revision_arg(args, false, current)?;
    if base_revision != current {
        return Err(stale_error(current, base_revision));
    }
    let ops = parse_ops(args, actor, &project)?;
    preview_projection(&project, base_revision, &ops)
}

fn confirm_token(actor: &str, base_revision: u64, ops: &[Op]) -> String {
    let ops_text = serde_json::to_string(ops).unwrap_or_default();
    let material = format!("confirm|{actor}|{base_revision}|{ops_text}");
    let digest = blake3::hash(material.as_bytes()).to_hex();
    format!("confirm-{}", &digest[..16])
}

fn receipt_view(
    action: &str,
    receipt: &chamfer_ops::Receipt,
    diff: Value,
    warnings: Vec<Value>,
    ranges: Vec<[i64; 2]>,
    verified: bool,
) -> Value {
    json!({
        "action": action,
        "base_revision": receipt.base_revision,
        "revision": receipt.revision,
        "applied_ops": receipt.applied_ops,
        "summary": receipt.summary,
        "changed": diff,
        "warnings": warnings,
        "verified": verified,
        "dirty_ranges": ranges
    })
}

fn verify_readback(
    session: &Arc<ProjectSession>,
    expected_revision: u64,
    expected_project: &Project,
) -> bool {
    Bundle::open(&session.path).is_ok_and(|disk| {
        disk.revision() == expected_revision && disk.project() == expected_project
    })
}

fn apply_via_bus(
    session: &Arc<ProjectSession>,
    actor: &str,
    intent: Option<&str>,
    base_revision: u64,
    ops: Vec<Op>,
) -> Result<(Value, bool), ToolError> {
    let mut bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let current = bundle.revision();
    if base_revision != current {
        return Err(stale_error(current, base_revision));
    }
    let before = bundle.project().clone();
    let op_count = ops.len();
    let receipt = bundle
        .apply(OpBatch::new(base_revision, ops))
        .map_err(|err| store_apply_error(err, base_revision))?;
    let after = bundle.project().clone();
    let verified = verify_readback(session, receipt.revision, &after);
    drop(bundle);
    let diff = project_diff(&before, &after);
    let warnings = project_warnings(&after);
    let ranges = dirty_ranges(&before, &after);
    let view = receipt_view("apply", &receipt, diff.clone(), warnings, ranges, verified);
    session.publish(json!({
        "type": "ops",
        "action": "apply",
        "actor": actor,
        "intent": intent,
        "revision": receipt.revision,
        "applied_ops": receipt.applied_ops,
        "summary": receipt.summary,
        "changed_count": diff["count"],
        "verified": verified
    }));
    let _ = op_count;
    Ok((view, verified))
}

fn tool_op_apply(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    let base_revision = revision_arg(args, true, current)?;
    if base_revision != current {
        return Err(stale_error(current, base_revision));
    }
    let ops = parse_ops(args, actor, &project)?;
    session.check_locks(&actor.name, &crate::locks::resources_for_ops(&ops))?;

    if should_propose(actor, "op_apply") {
        let projection = preview_projection(&project, base_revision, &ops)?;
        let ops_text = serde_json::to_string(&ops).unwrap_or_default();
        let proposal_id = format!(
            "prop-{}",
            &blake3::hash(format!("proposal|{base_revision}|{ops_text}").as_bytes()).to_hex()[..12]
        );
        session.publish(json!({
            "type": "proposal",
            "proposal_id": proposal_id,
            "actor": actor.name,
            "tool": "op_apply",
            "intent": arg_str(args, "intent"),
            "base_revision": base_revision,
            "ops": ops,
            "diff": projection["diff"],
            "warnings": projection["warnings"]
        }));
        return Ok(json!({
            "proposal": true,
            "applied": false,
            "proposal_id": proposal_id,
            "intent": arg_str(args, "intent"),
            "base_revision": base_revision,
            "projected_revision": base_revision.saturating_add(1),
            "diff": projection["diff"],
            "warnings": projection["warnings"],
            "estimated": projection["estimated"],
            "ops": ops,
            "revision": current
        }));
    }

    let destructive: Vec<Value> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| is_destructive_op(op))
        .map(|(index, op)| {
            json!({
                "index": index,
                "type": op_type_name(op)
            })
        })
        .collect();
    if !destructive.is_empty() && actor.mode == PermissionMode::Edit {
        let token = confirm_token(&actor.name, base_revision, &ops);
        let confirmed = match args.get("confirm") {
            Some(Value::Bool(true)) => true,
            Some(Value::String(value)) => value == &token,
            _ => false,
        };
        if !confirmed {
            return Err(ToolError::with_details(
                "confirmation_required",
                "destructive ops require a confirm token in edit mode",
                json!({
                    "confirm_token": token,
                    "destructive_ops": destructive,
                    "hint": "retry with confirm set to the token"
                }),
            ));
        }
    }

    let intent = arg_str(args, "intent");
    let (view, verified) =
        apply_via_bus(session, &actor.name, intent.as_deref(), base_revision, ops)?;
    Ok(json!({
        "receipt": view,
        "verified": verified,
        "applied": true,
        "revision": view["revision"].clone()
    }))
}

fn op_type_name(op: &Op) -> &'static str {
    match op {
        Op::AddAsset { .. } => "add_asset",
        Op::RemoveAsset { .. } => "remove_asset",
        Op::AddTrack { .. } => "add_track",
        Op::RemoveTrack { .. } => "remove_track",
        Op::RelinkAsset { .. } => "relink_asset",
        Op::AddClip { .. } => "add_clip",
        Op::RemoveClip { .. } => "remove_clip",
        Op::SplitClip { .. } => "split_clip",
        Op::TrimClip { .. } => "trim_clip",
        Op::MoveClip { .. } => "move_clip",
        Op::AddEffect { .. } => "add_effect",
        Op::RemoveEffect { .. } => "remove_effect",
        Op::UpdateEffect { .. } => "update_effect",
        Op::AddKeyframe { .. } => "add_keyframe",
        Op::RemoveKeyframe { .. } => "remove_keyframe",
        Op::UpdateKeyframe { .. } => "update_keyframe",
        Op::AddCaption { .. } => "add_caption",
        Op::RemoveCaption { .. } => "remove_caption",
        Op::AddTransition { .. } => "add_transition",
        Op::RemoveTransition { .. } => "remove_transition",
        Op::SetTrackEnabled { .. } => "set_track_enabled",
        Op::SetTrackAudio { .. } => "set_track_audio",
        Op::SetBrandKit { .. } => "set_brand_kit",
        Op::ClearBrandKit => "clear_brand_kit",
        Op::AddReviewNote { .. } => "add_review_note",
        Op::ResolveReviewNote { .. } => "resolve_review_note",
        Op::RemoveReviewNote { .. } => "remove_review_note",
        Op::AddFutureRule { .. } => "add_future_rule",
        Op::RemoveFutureRule { .. } => "remove_future_rule",
        Op::AddReference { .. } => "add_reference",
        Op::RateReference { .. } => "rate_reference",
        Op::RemoveReference { .. } => "remove_reference",
        Op::SetTasteSummary { .. } => "set_taste_summary",
        Op::SetClipRegenLock { .. } => "set_clip_regen_lock",
    }
}

fn tool_undo(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let mut bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let current = bundle.revision();
    if let Some(provided) = args.get("base_revision") {
        let provided = provided
            .as_u64()
            .ok_or_else(|| ToolError::invalid("base_revision must be a non-negative integer"))?;
        if provided != current {
            return Err(stale_error(current, provided));
        }
    }
    let actor_filter = arg_str(args, "actor_filter").or_else(|| {
        (arg_str(args, "scope").as_deref() == Some("actor")).then(|| actor.name.clone())
    });
    if let Some(filter) = actor_filter {
        drop(bundle);
        return m6_tools::tool_undo_actor(session, actor, args, &filter);
    }
    session.check_locks(&actor.name, &["project".to_owned()])?;
    let before = bundle.project().clone();
    let receipt = bundle.undo().map_err(|err| match err {
        chamfer_store::StoreError::Engine(chamfer_ops::OpError::NothingToUndo) => {
            ToolError::new("nothing_to_undo", "nothing to undo")
        }
        chamfer_store::StoreError::Engine(other) => validation_error(&other, current),
        other => ToolError::new("store_error", other.to_string()),
    })?;
    let after = bundle.project().clone();
    let verified = verify_readback(session, receipt.revision, &after);
    drop(bundle);
    let diff = project_diff(&before, &after);
    let warnings = project_warnings(&after);
    let ranges = dirty_ranges(&before, &after);
    let view = receipt_view("undo", &receipt, diff.clone(), warnings, ranges, verified);
    session.publish(json!({
        "type": "ops",
        "action": "undo",
        "actor": actor.name,
        "revision": receipt.revision,
        "applied_ops": receipt.applied_ops,
        "summary": receipt.summary,
        "changed_count": diff["count"],
        "verified": verified
    }));
    Ok(json!({
        "receipt": view,
        "verified": verified,
        "revision": receipt.revision
    }))
}

fn collect_files(root: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<(), ToolError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(root)
        .map_err(|err| {
            ToolError::new(
                "io_error",
                format!("cannot read '{}': {err}", root.display()),
            )
        })?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if recursive {
                collect_files(&path, recursive, out)?;
            }
        } else if is_media_path(&path) {
            out.push(path);
        }
        if out.len() > MAX_IMPORT_FILES {
            return Err(ToolError::with_details(
                "too_large",
                format!("import exceeds {MAX_IMPORT_FILES} files"),
                json!({"max_files": MAX_IMPORT_FILES}),
            ));
        }
    }
    Ok(())
}

fn next_asset_id_from(used: &mut BTreeSet<String>) -> String {
    let mut max = 0u64;
    for id in used.iter() {
        if let Some(suffix) = id.strip_prefix("asset-") {
            if let Ok(number) = suffix.parse::<u64>() {
                max = max.max(number);
            }
        }
    }
    let mut next = max + 1;
    loop {
        let candidate = format!("asset-{next}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        next += 1;
    }
}

fn tool_media_relink(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    let dry_run = arg_bool(args, "dry_run").unwrap_or(false);
    let missing = crate::relink::missing_assets(&project, &session.path);
    if let Some(asset_id) = arg_str(args, "asset_id") {
        let raw_path = arg_str(args, "path")
            .or_else(|| arg_str(args, "new_path"))
            .ok_or_else(|| ToolError::invalid("'path' is required when 'asset_id' is provided"))?;
        let asset = project
            .asset(&AssetId::new(&asset_id))
            .ok_or_else(|| ToolError::not_found(format!("asset '{asset_id}' not found")))?;
        let checked = actor.check_path(Path::new(&raw_path), &session.path)?;
        if !checked.is_file() {
            return Err(ToolError::with_details(
                "not_found",
                format!(
                    "relink path '{}' is not an existing file",
                    checked.display()
                ),
                json!({"asset_id": asset_id, "path": checked.display().to_string()}),
            ));
        }
        if !asset_exists_extension_hint(&checked, asset) {
            return Err(ToolError::with_details(
                "invalid_request",
                format!(
                    "relink path '{}' does not look like a media file for asset '{}'",
                    checked.display(),
                    asset_id
                ),
                json!({
                    "asset_id": asset_id,
                    "path": checked.display().to_string(),
                    "kind": asset.kind
                }),
            ));
        }
        let new_path = checked.display().to_string();
        let ops = vec![Op::RelinkAsset {
            asset_id: AssetId::new(&asset_id),
            path: new_path.clone(),
        }];
        if dry_run {
            return Ok(json!({
                "applied": false,
                "dry_run": true,
                "resolved": [{
                    "asset_id": asset_id,
                    "name": asset.name,
                    "old_path": asset.path,
                    "new_path": new_path
                }],
                "unresolved": [],
                "missing": missing_assets_json(&missing),
                "revision": current
            }));
        }
        let (view, verified) = apply_via_bus(
            session,
            &actor.name,
            arg_str(args, "intent").as_deref().or(Some("relink media")),
            current,
            ops,
        )?;
        let remaining = crate::relink::missing_assets(
            session
                .bundle
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .project(),
            &session.path,
        );
        return Ok(json!({
            "applied": true,
            "dry_run": false,
            "resolved": [{
                "asset_id": asset_id,
                "name": asset.name,
                "old_path": asset.path,
                "new_path": new_path
            }],
            "unresolved": [],
            "missing": missing_assets_json(&remaining),
            "receipt": view,
            "verified": verified
        }));
    }
    if let Some(folder) = arg_str(args, "folder").or_else(|| arg_str(args, "dir")) {
        let recursive = arg_bool(args, "recursive").unwrap_or(true);
        let checked = actor.check_path(Path::new(&folder), &session.path)?;
        if !checked.is_dir() {
            return Err(ToolError::with_details(
                "not_found",
                format!("relink folder '{}' is not a directory", checked.display()),
                json!({"folder": checked.display().to_string()}),
            ));
        }
        let only: Option<Vec<String>> = args.get("asset_ids").and_then(|value| {
            value.as_array().map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
        });
        let plan = crate::relink::plan_folder_relink(
            &project,
            &session.path,
            &checked,
            recursive,
            only.as_deref(),
        )
        .map_err(|err| {
            ToolError::with_details(
                "invalid_request",
                format!("cannot scan relink folder: {err}"),
                json!({"folder": checked.display().to_string()}),
            )
        })?;
        let ops = crate::relink::relink_matches_to_ops(&plan.resolved);
        if dry_run || ops.is_empty() {
            return Ok(json!({
                "applied": false,
                "dry_run": dry_run,
                "folder": checked.display().to_string(),
                "scanned_files": plan.scanned_files,
                "resolved": plan.resolved,
                "unresolved": plan.unresolved,
                "missing": missing_assets_json(&plan.missing),
                "revision": current
            }));
        }
        let (view, verified) = apply_via_bus(
            session,
            &actor.name,
            arg_str(args, "intent")
                .as_deref()
                .or(Some("relink missing media")),
            current,
            ops,
        )?;
        let remaining = crate::relink::missing_assets(
            session
                .bundle
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .project(),
            &session.path,
        );
        return Ok(json!({
            "applied": true,
            "dry_run": false,
            "folder": checked.display().to_string(),
            "scanned_files": plan.scanned_files,
            "resolved": plan.resolved,
            "unresolved": plan.unresolved,
            "missing": missing_assets_json(&remaining),
            "receipt": view,
            "verified": verified
        }));
    }
    if arg_str(args, "path").is_some() {
        return Err(ToolError::invalid("'asset_id' is required with 'path'"));
    }
    Ok(json!({
        "applied": false,
        "dry_run": dry_run,
        "resolved": [],
        "unresolved": [],
        "missing": missing_assets_json(&missing),
        "revision": current
    }))
}

fn asset_exists_extension_hint(path: &Path, asset: &Asset) -> bool {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match asset.kind {
        AssetKind::Video => matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "mkv" | "webm"),
        AssetKind::Audio => matches!(
            ext.as_str(),
            "mp4" | "mov" | "wav" | "m4a" | "aac" | "flac" | "mp3"
        ),
        AssetKind::Image => matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp"),
        AssetKind::Unknown => true,
    }
}

fn tool_media_import(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let recursive = arg_bool(args, "recursive").unwrap_or(true);
    let mut raw_paths: Vec<String> = Vec::new();
    if let Some(value) = args.get("paths").or_else(|| args.get("files")) {
        let array = value
            .as_array()
            .ok_or_else(|| ToolError::invalid("'paths' must be an array of paths"))?;
        for entry in array {
            let text = entry
                .as_str()
                .ok_or_else(|| ToolError::invalid("each path must be a string"))?;
            raw_paths.push(text.to_owned());
        }
    } else if let Some(path) = arg_str(args, "path").or_else(|| arg_str(args, "folder")) {
        raw_paths.push(path);
    }
    if raw_paths.is_empty() {
        return Err(ToolError::invalid(
            "'paths', 'path', or 'folder' is required",
        ));
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for raw in &raw_paths {
        let checked = actor.check_path(Path::new(raw), &session.path)?;
        if !checked.exists() {
            return Err(ToolError::with_details(
                "not_found",
                format!("import path '{}' does not exist", checked.display()),
                json!({"path": checked.display().to_string()}),
            ));
        }
        if checked.is_dir() {
            collect_files(&checked, recursive, &mut files)?;
        } else {
            files.push(checked);
        }
        if files.len() > MAX_IMPORT_FILES {
            return Err(ToolError::with_details(
                "too_large",
                format!("import exceeds {MAX_IMPORT_FILES} files"),
                json!({"max_files": MAX_IMPORT_FILES}),
            ));
        }
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        return Err(ToolError::with_details(
            "invalid_request",
            "no media files found in the given paths",
            json!({"paths": raw_paths}),
        ));
    }
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    let mut known_assets: BTreeMap<PathBuf, String> = BTreeMap::new();
    for asset in &project.assets {
        let full = asset_path(&asset.path, &session.path);
        let canonical = std::fs::canonicalize(&full).unwrap_or(full);
        known_assets.insert(canonical, asset.id.to_string());
    }
    let backend = FfmpegBackend::discover().ok();
    let mut used_assets: BTreeSet<String> = project
        .assets
        .iter()
        .map(|asset| asset.id.to_string())
        .collect();
    let mut ops = Vec::new();
    let mut imported = Vec::new();
    let mut warnings = Vec::new();
    for file in &files {
        if let Some(existing) = known_assets.get(file) {
            warnings.push(json!({
                "code": "already_imported",
                "asset_id": existing,
                "path": file.display().to_string(),
                "message": format!("media already imported as '{existing}'")
            }));
            continue;
        }
        let probe = backend
            .as_ref()
            .and_then(|backend| backend.probe(file).ok());
        if probe.is_none() {
            warnings.push(json!({
                "code": "probe_failed",
                "path": file.display().to_string(),
                "message": "ffprobe could not probe this file; imported by extension"
            }));
        }
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("asset")
            .to_owned();
        let asset_id = next_asset_id_from(&mut used_assets);
        let mut asset = Asset::new(AssetId::new(&asset_id), name, file.display().to_string());
        asset.kind = match &probe {
            Some(probe) if probe.video.is_some() => AssetKind::Video,
            Some(probe) if probe.audio.is_some() => AssetKind::Audio,
            _ => kind_from_path(file),
        };
        asset.size_bytes = fs::metadata(file).ok().map(|meta| meta.len());
        if let Some(probe) = &probe {
            asset.duration = probe.duration;
            if let Some(video) = &probe.video {
                let (width, height) = video.display_dimensions();
                asset.width = Some(width);
                asset.height = Some(height);
                asset.frame_rate = video.frame_rate;
            }
            if let Some(audio) = &probe.audio {
                asset.sample_rate = Some(chamfer_time::SampleRate(audio.sample_rate));
                asset.channels = Some(audio.channels);
            }
        }
        ops.push(Op::AddAsset {
            asset: asset.clone(),
        });
        imported.push(asset);
    }
    if ops.is_empty() {
        return Ok(json!({
            "applied": false,
            "assets": [],
            "warnings": warnings,
            "receipt": Value::Null,
            "verified": true,
            "revision": current
        }));
    }
    let (view, verified) = apply_via_bus(
        session,
        &actor.name,
        arg_str(args, "intent").as_deref(),
        current,
        ops,
    )?;
    Ok(json!({
        "applied": true,
        "assets": imported,
        "warnings": warnings,
        "receipt": view,
        "verified": verified,
        "revision": view["revision"].clone()
    }))
}

fn analysis_summary(data: &AnalysisData) -> Value {
    match data {
        AnalysisData::Transcript(transcript) => json!({
            "word_count": transcript.words.len(),
            "segment_count": transcript.segments.len()
        }),
        AnalysisData::Scenes(scenes) => json!({
            "cut_count": scenes.cuts.len(),
            "cuts_ticks": scenes.cuts.iter().map(|cut| cut.at_ticks).collect::<Vec<_>>()
        }),
        AnalysisData::Beats(beats) => json!({
            "bpm": beats.bpm,
            "beat_count": beats.beats_ticks.len(),
            "downbeat_count": beats.downbeats_ticks.len()
        }),
        AnalysisData::Silence(silence) => json!({
            "range_count": silence.ranges.len()
        }),
        AnalysisData::Subjects(subjects) => json!({
            "hint_count": subjects.hints.len()
        }),
    }
}

fn analysis_job_json(job: &chamfer_index::AnalysisJob) -> Value {
    serde_json::to_value(job).unwrap_or(Value::Null)
}

fn probe_real_media(
    session: &Arc<ProjectSession>,
    asset: &Asset,
) -> Option<(FfmpegBackend, MediaAsset)> {
    let path = asset_path(&asset.path, &session.path);
    if !path.is_file() {
        return None;
    }
    let backend = FfmpegBackend::discover().ok()?;
    let probe = backend.probe(&path).ok()?;
    Some((backend, MediaAsset { path, probe }))
}

fn decode_media_audio(
    backend: &FfmpegBackend,
    media: &MediaAsset,
    duration: Tick,
) -> Option<(Vec<f32>, u16, u32)> {
    let range = TimeRange::new(Tick::ZERO, duration).ok()?;
    let buffer = backend.decode_audio(media, range).ok()?;
    Some((buffer.samples, buffer.channels, buffer.sample_rate))
}

fn detect_scenes_real(
    session: &Arc<ProjectSession>,
    asset: &Asset,
    backend: &FfmpegBackend,
    media: &MediaAsset,
    duration: Tick,
    args: &Args,
) -> Option<chamfer_index::Scenes> {
    let sample_seconds = args
        .get("sample_seconds")
        .and_then(Value::as_f64)
        .filter(|value| *value > 0.0)
        .unwrap_or(0.5)
        .clamp(0.1, 10.0);
    let threshold = args
        .get("scene_threshold")
        .and_then(Value::as_f64)
        .map_or(0.35, |value| value.clamp(0.0, 1.0) as f32);
    let min_gap_ms = args
        .get("min_scene_gap_ms")
        .and_then(Value::as_f64)
        .unwrap_or(250.0)
        .max(0.0);
    let sample_ticks = ((sample_seconds * TICKS_PER_SECOND as f64).round() as i64).max(1);
    let min_gap_ticks = (min_gap_ms / 1000.0 * TICKS_PER_SECOND as f64).round() as i64;
    let opts = DecodeOpts::default();
    let mut samples = Vec::new();
    let mut time = Tick::ZERO;
    while time < duration {
        if let Ok(frame) = backend.decode_frame(media, time, &opts) {
            samples.push((
                time.get(),
                frame_signature(&frame.data, frame.width, frame.height),
            ));
        }
        time += Tick(sample_ticks);
    }
    if samples.len() < 2 {
        return None;
    }
    let mut scenes = scenes_from_signatures(&samples, threshold, min_gap_ticks);
    for cut in &mut scenes.cuts {
        if let Ok(frame) = backend.decode_frame(media, Tick(cut.at_ticks), &opts) {
            if let Ok(image) = FrameImage::new(frame.width, frame.height, frame.data) {
                let path = session
                    .path
                    .join("artifacts")
                    .join("scenes")
                    .join(format!("{}-{}.png", asset.id, cut.at_ticks));
                if save_png(&path, &image).is_ok() {
                    let relative = path
                        .strip_prefix(&session.path)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    cut.thumbnail = Some(relative);
                }
            }
        }
    }
    Some(scenes)
}

fn tool_analysis_start(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let asset = match resolve_asset_arg(&project, args)? {
        Some(asset) => asset,
        None => project
            .assets
            .iter()
            .find(|asset| asset.kind == AssetKind::Video)
            .or_else(|| project.assets.first())
            .cloned()
            .ok_or_else(|| {
                ToolError::invalid(
                    "analysis_start needs an imported asset; call media_import first",
                )
            })?,
    };
    let kinds: Vec<String> = match args.get("kinds") {
        Some(Value::Array(values)) => {
            let mut kinds = Vec::new();
            for value in values {
                let kind = value
                    .as_str()
                    .ok_or_else(|| ToolError::invalid("each kind must be a string"))?;
                kinds.push(kind.to_owned());
            }
            kinds
        }
        Some(Value::String(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|kind| !kind.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::Null) | None => vec![
            "transcript".to_owned(),
            "scenes".to_owned(),
            "beats".to_owned(),
        ],
        _ => return Err(ToolError::invalid("'kinds' must be an array or string")),
    };
    if kinds.is_empty() {
        return Err(ToolError::invalid("'kinds' must contain at least one kind"));
    }
    let for_kind_payload = |kind: &str| -> Option<Value> {
        match args.get("payload") {
            Some(Value::Object(map)) => {
                if kind == "transcript" && !map.contains_key("text") {
                    let mut map = map.clone();
                    if let Some(text) =
                        arg_str(args, "text").or_else(|| arg_str(args, "transcript_text"))
                    {
                        map.insert("text".into(), Value::String(text));
                    }
                    Some(Value::Object(map))
                } else {
                    Some(Value::Object(map.clone()))
                }
            }
            Some(Value::String(text)) if kind == "transcript" => Some(json!({"text": text})),
            Some(Value::Null) | None => arg_str(args, "text")
                .or_else(|| arg_str(args, "transcript_text"))
                .filter(|_| kind == "transcript")
                .map(|text| json!({"text": text})),
            _ => None,
        }
    };
    let duration = if asset.duration > Tick::ZERO {
        asset.duration
    } else {
        Tick::from_seconds(10).map_err(|err| ToolError::internal(err.to_string()))?
    };
    let refresh = arg_bool(args, "refresh") == Some(true);
    let queue_only = arg_bool(args, "queue_only") == Some(true);
    let resolved_path = asset_path(&asset.path, &session.path);
    let content_hash = chamfer_index::content_hash_file(&resolved_path)
        .unwrap_or_else(|_| chamfer_index::content_hash(asset.id.as_str().as_bytes()));
    let media = probe_real_media(session, &asset);
    let audio = media
        .as_ref()
        .and_then(|(backend, media)| decode_media_audio(backend, media, duration));
    let mut analyses = Map::new();
    let mut jobs = Map::new();
    for kind in &kinds {
        let payload = for_kind_payload(kind);
        let mut hasher = blake3::Hasher::new();
        hasher.update(content_hash.as_bytes());
        hasher.update(kind.as_bytes());
        if let Some(payload) = &payload {
            hasher.update(
                serde_json::to_string(payload)
                    .unwrap_or_default()
                    .as_bytes(),
            );
        }
        for key in [
            "threshold_db",
            "min_silence_ms",
            "padding_ms",
            "sample_seconds",
            "scene_threshold",
            "min_scene_gap_ms",
            "engine",
            "language",
            "model_path",
            "whisper_bin",
            "whisper",
        ] {
            if let Some(value) = args.get(key) {
                hasher.update(key.as_bytes());
                hasher.update(value.to_string().as_bytes());
            }
        }
        let options_hash = hasher.finalize().to_hex().to_string()[..24].to_owned();
        let mut job = {
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .enqueue_job(asset.id.as_str(), kind, &content_hash, &options_hash)
                .map_err(|err| ToolError::internal(format!("cannot enqueue analysis job: {err}")))?
        };
        if queue_only {
            jobs.insert(kind.clone(), analysis_job_json(&job));
            continue;
        }
        if job.status == chamfer_index::JobStatus::Done && !refresh {
            let cached = {
                let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
                index
                    .get_typed(asset.id.as_str(), kind)
                    .map_err(|err| ToolError::internal(format!("index error: {err}")))?
            };
            if let Some(data) = cached {
                analyses.insert(
                    kind.clone(),
                    json!({
                        "stored": true,
                        "cached": true,
                        "summary": analysis_summary(&data)
                    }),
                );
                jobs.insert(kind.clone(), analysis_job_json(&job));
                continue;
            }
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .restart_job(&job.job_key)
                .map_err(|err| ToolError::internal(format!("cannot restart job: {err}")))?;
        }
        {
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .claim_job(&job.job_key)
                .map_err(|err| ToolError::internal(format!("cannot claim job: {err}")))?;
            job = index
                .get_job(&job.job_key)
                .map_err(|err| ToolError::internal(format!("cannot read job: {err}")))?
                .unwrap_or(job);
        }
        let outcome: Result<(AnalysisData, Option<String>), ToolError> = (|| {
            let has_fixture_payload = payload.as_ref().is_some_and(|value| {
                value.get("text").is_some()
                    || value.get("transcript_text").is_some()
                    || value.get("words").is_some()
                    || value.get("cuts").is_some()
                    || value.get("ranges").is_some()
                    || value.get("beats_ticks").is_some()
                    || value.get("bpm").is_some()
                    || value.get("interval_seconds").is_some()
                    || value.get("hints").is_some()
            });
            let engine = arg_str(args, "engine").unwrap_or_default();
            match kind.as_str() {
                "transcript" if !has_fixture_payload && !refresh => {
                    if engine == "whisper" || audio.is_some() {
                        let options = WhisperOptions {
                            model_path: arg_str(args, "model_path")
                                .or_else(|| arg_str(args, "whisper_model"))
                                .map(PathBuf::from),
                            binary: arg_str(args, "whisper_bin").map(PathBuf::from),
                            language: arg_str(args, "language"),
                            text_hint: None,
                        };
                        if let Some((samples, channels, sample_rate)) = &audio {
                            let result = whisper::transcribe(
                                samples,
                                *channels,
                                *sample_rate,
                                duration,
                                &options,
                            );
                            match result {
                                Ok((transcript, backend)) => {
                                    return Ok((
                                        AnalysisData::Transcript(transcript),
                                        Some(backend),
                                    ));
                                }
                                Err(message) if engine == "whisper" => {
                                    return Err(ToolError::with_details(
                                        "media_unavailable",
                                        format!("whisper transcription failed: {message}"),
                                        json!({"asset_id": asset.id, "kind": "transcript"}),
                                    ));
                                }
                                Err(_) => {}
                            }
                        } else if engine == "whisper" {
                            return Err(ToolError::with_details(
                                "media_unavailable",
                                format!("asset '{}' has no decodable audio for whisper", asset.id),
                                json!({"asset_id": asset.id, "kind": "transcript"}),
                            ));
                        }
                    }
                    let data = analyze_kind(kind, duration, payload.as_ref()).map_err(|err| {
                        ToolError::invalid(format!("invalid analysis request: {err}"))
                    })?;
                    Ok((data, None))
                }
                "silence" if !has_fixture_payload => {
                    if let Some((samples, channels, sample_rate)) = &audio {
                        let options = SilenceOptions {
                            threshold_db: args
                                .get("threshold_db")
                                .and_then(Value::as_f64)
                                .map_or(-38.0, |value| value as f32),
                            min_silence_ms: args
                                .get("min_silence_ms")
                                .and_then(Value::as_i64)
                                .unwrap_or(350),
                            padding_ms: args
                                .get("padding_ms")
                                .and_then(Value::as_i64)
                                .unwrap_or(100),
                        };
                        let silence =
                            detect_silence_pcm(samples, *channels, *sample_rate, duration, options);
                        return Ok((AnalysisData::Silence(silence), Some("vad".into())));
                    }
                    let data = analyze_kind(kind, duration, payload.as_ref()).map_err(|err| {
                        ToolError::invalid(format!("invalid analysis request: {err}"))
                    })?;
                    Ok((data, None))
                }
                "scenes" if !has_fixture_payload => {
                    if let Some((backend, media)) = &media {
                        if let Some(scenes) =
                            detect_scenes_real(session, &asset, backend, media, duration, args)
                        {
                            return Ok((AnalysisData::Scenes(scenes), Some("histogram".into())));
                        }
                    }
                    let data = analyze_kind(kind, duration, payload.as_ref()).map_err(|err| {
                        ToolError::invalid(format!("invalid analysis request: {err}"))
                    })?;
                    Ok((data, None))
                }
                "beats" if !has_fixture_payload => {
                    if let Some((samples, channels, sample_rate)) = &audio {
                        let result = detect_beats_pcm(samples, *channels, *sample_rate, duration);
                        if result.beats.bpm > 0.0 && !result.beats.beats_ticks.is_empty() {
                            return Ok((
                                AnalysisData::Beats(result.beats),
                                Some("spectral_flux".into()),
                            ));
                        }
                    }
                    let data = analyze_kind(kind, duration, Some(&json!({"bpm": 120.0}))).map_err(
                        |err| ToolError::invalid(format!("invalid analysis request: {err}")),
                    )?;
                    Ok((data, None))
                }
                _ => {
                    let data = analyze_kind(kind, duration, payload.as_ref()).map_err(|err| {
                        ToolError::invalid(format!("invalid analysis request: {err}"))
                    })?;
                    Ok((data, None))
                }
            }
        })();
        let (data, engine_name) = match outcome {
            Ok(value) => value,
            Err(err) => {
                let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
                let _ = index.fail_job(&job.job_key, &err.message);
                let _ = index.update_job_progress(&job.job_key, 100);
                return Err(err);
            }
        };
        let summary = analysis_summary(&data);
        {
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .update_job_progress(&job.job_key, 60)
                .map_err(|err| ToolError::internal(format!("cannot update job: {err}")))?;
            index
                .put_typed(asset.id.as_str(), &data)
                .map_err(|err| ToolError::internal(format!("cannot store analysis: {err}")))?;
            index
                .complete_job(
                    &job.job_key,
                    &serde_json::to_string(&summary).unwrap_or_default(),
                )
                .map_err(|err| ToolError::internal(format!("cannot complete job: {err}")))?;
            if let Ok(Some(updated)) = index.get_job(&job.job_key) {
                job = updated;
            }
        }
        let mut entry = json!({"stored": true, "summary": summary});
        if let Some(engine_name) = engine_name {
            entry["engine"] = Value::String(engine_name);
        }
        analyses.insert(kind.clone(), entry);
        jobs.insert(kind.clone(), analysis_job_json(&job));
    }
    Ok(json!({
        "asset_id": asset.id,
        "content_hash": content_hash,
        "status": if queue_only { "queued" } else { "done" },
        "analyses": analyses,
        "jobs": jobs,
        "kinds": kinds
    }))
}

fn tool_analysis_status(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(job_key) = arg_str(args, "job_key") {
        let job = index
            .get_job(&job_key)
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
            .ok_or_else(|| {
                ToolError::with_details(
                    "job_not_found",
                    format!("analysis job '{job_key}' not found"),
                    json!({"job_key": job_key}),
                )
            })?;
        return Ok(json!({"job": analysis_job_json(&job)}));
    }
    let asset_id = arg_str(args, "asset_id");
    let jobs = index
        .list_jobs(asset_id.as_deref())
        .map_err(|err| ToolError::internal(format!("index error: {err}")))?;
    let resumable = index
        .resumable_jobs()
        .map_err(|err| ToolError::internal(format!("index error: {err}")))?;
    Ok(json!({
        "count": jobs.len(),
        "resumable_count": resumable.len(),
        "jobs": jobs.iter().map(analysis_job_json).collect::<Vec<_>>()
    }))
}

fn tool_analysis_cancel(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let job_key = arg_required_str(args, "job_key")?;
    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
    let cancelled = index
        .cancel_job(&job_key)
        .map_err(|err| ToolError::internal(format!("index error: {err}")))?;
    let job = index
        .get_job(&job_key)
        .map_err(|err| ToolError::internal(format!("index error: {err}")))?
        .ok_or_else(|| {
            ToolError::with_details(
                "job_not_found",
                format!("analysis job '{job_key}' not found"),
                json!({"job_key": job_key}),
            )
        })?;
    if !cancelled {
        return Err(ToolError::with_details(
            "invalid_request",
            format!(
                "analysis job '{job_key}' cannot be cancelled in state {}",
                job.status.as_str()
            ),
            json!({"job": analysis_job_json(&job)}),
        ));
    }
    Ok(json!({"cancelled": true, "job": analysis_job_json(&job)}))
}

fn caption_style_from_args(args: &Args) -> Params {
    let mut style = Params::new();
    match args.get("style") {
        Some(Value::Object(map)) => {
            for (key, value) in map {
                style.insert(key.clone(), value.clone());
            }
        }
        Some(Value::String(preset)) => {
            style.insert("preset".into(), Value::String(preset.clone()));
        }
        _ => {
            style.insert("preset".into(), Value::String("clean".into()));
        }
    }
    style
}

fn tool_captions_export(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let mut cues: Vec<CaptionCue> = project
        .captions
        .iter()
        .map(|caption| CaptionCue {
            text: caption.text.clone(),
            start_ticks: caption.range.start.get(),
            end_ticks: caption.range.end.get(),
        })
        .collect();
    cues.sort_by_key(|cue| cue.start_ticks);
    let format = arg_str(args, "format")
        .unwrap_or_else(|| "srt".into())
        .to_ascii_lowercase();
    let content = match format.as_str() {
        "srt" => export_srt(&cues),
        "vtt" | "webvtt" => export_vtt(&cues),
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported caption format '{other}'; use srt or vtt"
            )))
        }
    };
    let duration = project_duration(&project);
    let warnings = caption_warnings(&cues, Some(duration.get()));
    let mut output_path: Option<String> = None;
    if let Some(requested) = arg_str(args, "output") {
        let path = actor.check_path(Path::new(&requested), &session.path)?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    ToolError::internal(format!("cannot create output folder: {err}"))
                })?;
            }
        }
        fs::write(&path, &content)
            .map_err(|err| ToolError::internal(format!("cannot write captions: {err}")))?;
        output_path = Some(path.display().to_string());
    }
    Ok(json!({
        "format": format,
        "cue_count": cues.len(),
        "content": content,
        "output": output_path,
        "warnings": warnings
    }))
}

fn tool_captions_import(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let source = if let Some(content) = args.get("content").and_then(Value::as_str) {
        content.to_owned()
    } else if let Some(requested) = arg_str(args, "path") {
        let path = actor.check_path(Path::new(&requested), &session.path)?;
        fs::read_to_string(&path)
            .map_err(|err| ToolError::invalid(format!("cannot read captions file: {err}")))?
    } else {
        return Err(ToolError::invalid("'content' or 'path' is required"));
    };
    let (cues, detected) = parse_captions(&source)
        .map_err(|err| ToolError::invalid(format!("invalid captions: {err}")))?;
    if cues.is_empty() {
        return Err(ToolError::invalid("caption file has no cues"));
    }
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let replace = args.get("replace").and_then(Value::as_bool).unwrap_or(true);
    let style = caption_style_from_args(args);
    let mut ops = Vec::new();
    if replace {
        for caption in &project.captions {
            ops.push(Op::RemoveCaption {
                caption_id: caption.id.clone(),
            });
        }
    }
    let mut used_ids: BTreeSet<String> = project
        .captions
        .iter()
        .map(|caption| caption.id.to_string())
        .collect();
    let mut added = 0usize;
    for (index, cue) in cues.iter().enumerate() {
        if cue.end_ticks <= cue.start_ticks {
            return Err(ToolError::invalid(format!(
                "caption cue {} has no duration",
                index + 1
            )));
        }
        let mut next = used_ids.len() + 1;
        let caption_id = loop {
            let candidate = format!("cap-{next}");
            if used_ids.insert(candidate.clone()) {
                break candidate;
            }
            next += 1;
        };
        let mut caption = Caption::new(
            CaptionId::new(caption_id),
            cue.text.clone(),
            TimeRange::new(Tick(cue.start_ticks), Tick(cue.end_ticks))
                .map_err(|err| ToolError::invalid(format!("invalid cue range: {err}")))?,
        )
        .map_err(|err| ToolError::invalid(format!("invalid cue {}: {err}", index + 1)))?;
        caption.style = style.clone();
        ops.push(Op::AddCaption { caption });
        added += 1;
    }
    let warnings = caption_warnings(&cues, Some(project_duration(&project).get()));
    let base_revision = revision_arg(args, false, session.revision())?;
    let (receipt, verified) = apply_via_bus(
        session,
        &actor.name,
        Some("captions_import"),
        base_revision,
        ops,
    )?;
    Ok(json!({
        "applied": true,
        "format": arg_str(args, "format").unwrap_or_else(|| detected.to_owned()),
        "detected_format": detected,
        "cues": cues.len(),
        "caption_count": added,
        "replaced": if replace { project.captions.len() } else { 0 },
        "warnings": warnings,
        "receipt": receipt,
        "verified": verified,
        "revision": session.revision()
    }))
}

fn tool_loudness_get(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let sequence = project
        .sequence()
        .cloned()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let has_audio = sequence
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Audio && !track.clips.is_empty());
    if !has_audio {
        return Err(ToolError::invalid("no audio clips to measure"));
    }
    let backend = FfmpegBackend::discover().map_err(|err| {
        ToolError::with_details(
            "media_unavailable",
            format!("ffmpeg/ffprobe unavailable: {err}"),
            json!({}),
        )
    })?;
    let mix = chamfer_audio::mix_sequence(&project, &sequence, &backend, Some(&session.path))
        .map_err(|err| {
            ToolError::with_details(
                "media_unavailable",
                format!("cannot mix audio for loudness: {err}"),
                json!({"sequence_id": sequence.id}),
            )
        })?;
    let buses: Vec<Value> = mix
        .buses
        .iter()
        .map(|bus| {
            let measurement = chamfer_audio::measure_loudness(
                &bus.buffer.samples,
                bus.buffer.channels,
                bus.buffer.sample_rate,
            );
            json!({
                "track_id": bus.track_id,
                "name": bus.name,
                "peak_db": chamfer_audio::peak_dbfs(&bus.buffer.samples),
                "integrated_lufs": measurement.integrated_lufs,
                "true_peak_db": measurement.true_peak_db
            })
        })
        .collect();
    let target_lufs = args
        .get("target_lufs")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (-70.0..=0.0).contains(value))
        .map(|value| value as f32);
    let true_peak_ceiling = args
        .get("true_peak_db")
        .and_then(Value::as_f64)
        .map_or(-1.0, |value| value as f32);
    let within_true_peak = mix.loudness.true_peak_db <= true_peak_ceiling + 0.05;
    let mut qc = json!({
        "true_peak_ceiling_db": true_peak_ceiling,
        "within_true_peak": within_true_peak,
        "passed": within_true_peak
    });
    let mut payload = json!({
        "integrated_lufs": mix.loudness.integrated_lufs,
        "true_peak_db": mix.loudness.true_peak_db,
        "sample_peak_db": mix.loudness.sample_peak_db,
        "peak_db": mix.peak_db(),
        "limiter_gain": mix.limiter_gain,
        "duration_ticks": mix.duration_ticks.get(),
        "buses": buses
    });
    if let Some(target_lufs) = target_lufs {
        let gain_db = target_lufs - mix.loudness.integrated_lufs;
        let projected_true_peak = if mix.loudness.true_peak_db.is_finite() {
            mix.loudness.true_peak_db + gain_db
        } else {
            f32::NEG_INFINITY
        };
        let feasible = mix.loudness.integrated_lufs.is_finite()
            && projected_true_peak <= true_peak_ceiling + 0.05;
        let normalized = chamfer_audio::LoudnessNormalization {
            input_lufs: mix.loudness.integrated_lufs,
            input_true_peak_db: mix.loudness.true_peak_db,
            gain_db,
            output_lufs: if feasible {
                target_lufs
            } else {
                mix.loudness.integrated_lufs
            },
            output_true_peak_db: projected_true_peak.min(true_peak_ceiling),
            limited_by_true_peak: !feasible,
        };
        qc["target_lufs"] = json!(target_lufs);
        qc["target_feasible"] = json!(feasible);
        qc["passed"] = json!(within_true_peak && feasible);
        qc["normalization_preview"] = serde_json::to_value(normalized).unwrap_or(Value::Null);
        payload["gain_to_target_db"] = json!(gain_db);
    }
    payload["qc"] = qc;
    Ok(payload)
}

fn parse_variant_presets(args: &Args) -> Result<Vec<(String, u32, u32)>, ToolError> {
    const DEFAULTS: &[(&str, &str, u32, u32)] = &[
        ("16:9", "16x9", 1920, 1080),
        ("9:16", "9x16", 1080, 1920),
        ("1:1", "1x1", 1080, 1080),
        ("4:5", "4x5", 1080, 1350),
    ];
    let items: Vec<Value> = match args.get("presets") {
        None | Some(Value::Null) => DEFAULTS
            .iter()
            .map(|(name, _, width, height)| json!({"name": name, "width": width, "height": height}))
            .collect(),
        Some(Value::Array(values)) => values.clone(),
        Some(_) => return Err(ToolError::invalid("'presets' must be an array")),
    };
    let mut presets = Vec::new();
    let mut seen_labels: BTreeSet<String> = BTreeSet::new();
    for item in items {
        let (label, width, height) = match &item {
            Value::String(name) => {
                let preset = DEFAULTS
                    .iter()
                    .find(|(key, _, _, _)| {
                        *key == name.as_str() || key.replace(':', "x") == name.to_ascii_lowercase()
                    })
                    .ok_or_else(|| {
                        ToolError::invalid(format!(
                            "unknown variant preset '{name}'; use 16:9, 9:16, 1:1, or 4:5"
                        ))
                    })?;
                (preset.1.to_owned(), preset.2, preset.3)
            }
            Value::Object(map) => {
                let width = map
                    .get("width")
                    .and_then(Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| ToolError::invalid("variant preset needs width"))?;
                let height = map
                    .get("height")
                    .and_then(Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| ToolError::invalid("variant preset needs height"))?;
                let label = map
                    .get("label")
                    .or_else(|| map.get("name"))
                    .and_then(Value::as_str)
                    .map(|value| {
                        value
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { 'x' })
                            .collect::<String>()
                    })
                    .unwrap_or_else(|| format!("{width}x{height}"));
                (label, width, height)
            }
            _ => {
                return Err(ToolError::invalid(
                    "variant preset must be a string or object",
                ))
            }
        };
        if width == 0 || height == 0 {
            return Err(ToolError::invalid(
                "variant preset dimensions must be positive",
            ));
        }
        let mut unique = label.clone();
        let mut suffix = 2;
        while !seen_labels.insert(unique.clone()) {
            unique = format!("{label}-{suffix}");
            suffix += 1;
        }
        presets.push((unique, width, height));
    }
    if presets.is_empty() {
        return Err(ToolError::invalid(
            "'presets' must contain at least one preset",
        ));
    }
    Ok(presets)
}

fn tool_render_variants(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let (project, sequence, revision) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        let project = bundle.project().clone();
        let sequence = project
            .sequence()
            .cloned()
            .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
        (project, sequence, bundle.revision())
    };
    let duration = sequence_duration(&sequence);
    if duration <= Tick::ZERO {
        return Err(ToolError::invalid("sequence has no clips to render"));
    }
    let output_dir_input = arg_str(args, "output_dir")
        .or_else(|| arg_str(args, "dir"))
        .ok_or_else(|| ToolError::invalid("'output_dir' is required"))?;
    let output_dir = actor.check_path(Path::new(&output_dir_input), &session.path)?;
    if output_dir.is_file() {
        return Err(ToolError::invalid("output_dir must be a folder"));
    }
    fs::create_dir_all(&output_dir)
        .map_err(|err| ToolError::internal(format!("cannot create output folder: {err}")))?;
    let basename_raw = arg_str(args, "basename")
        .or_else(|| arg_str(args, "prefix"))
        .unwrap_or_else(|| sequence.name.clone());
    let basename: String = basename_raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let basename = basename.trim_matches('-').to_owned();
    let basename = if basename.is_empty() {
        "variant".to_owned()
    } else {
        basename
    };
    let presets = parse_variant_presets(args)?;
    let resolution_scale = args
        .get("scale")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0)
        .clamp(0.05, 4.0);
    let start = arg_tick(args, &["start_ticks", "start"], sequence.frame_rate)?;
    let end = arg_tick(args, &["end_ticks", "end"], sequence.frame_rate)?;
    let range = match (start, end) {
        (None, None) => None,
        _ => {
            let start = start.unwrap_or(Tick::ZERO);
            let end = end.unwrap_or(duration);
            if end <= start {
                return Err(ToolError::invalid("render range end must be after start"));
            }
            if end > duration {
                return Err(ToolError::with_details(
                    "out_of_range",
                    format!(
                        "render range end {} exceeds sequence duration {}",
                        end.get(),
                        duration.get()
                    ),
                    json!({"end_ticks": end.get(), "duration_ticks": duration.get()}),
                ));
            }
            Some(TimeRange::new(start, end).map_err(|err| ToolError::invalid(err.to_string()))?)
        }
    };
    let crf = match arg_u64(args, "crf")? {
        Some(value) if value > 51 => {
            return Err(ToolError::invalid("crf must be between 0 and 51"));
        }
        Some(value) => Some(u32::try_from(value).unwrap_or(51)),
        None => None,
    };
    let chunk_frames = arg_u64(args, "chunk_frames")?;
    let preset = arg_str(args, "preset");
    let target_lufs = args
        .get("target_lufs")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (-70.0..=0.0).contains(value))
        .map(|value| value as f32);
    let true_peak_db = args
        .get("true_peak_db")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map_or(-1.0, |value| value.clamp(-20.0, 0.0) as f32);
    let focus_x = args.get("focus_x").and_then(Value::as_f64).unwrap_or(0.5);
    let focus_y = args.get("focus_y").and_then(Value::as_f64).unwrap_or(0.5);
    let mut jobs = Vec::new();
    for (label, base_width, base_height) in presets {
        let even = |value: f64| -> u32 {
            let rounded = (value * resolution_scale).round().max(16.0) as u32;
            rounded + (rounded % 2)
        };
        let width = even(f64::from(base_width));
        let height = even(f64::from(base_height));
        let output_input = output_dir.join(format!("{basename}-{label}.mp4"));
        let output = actor.check_path(&output_input, &session.path)?;
        if output.is_dir() {
            return Err(ToolError::invalid("variant output path must be a file"));
        }
        let mut variant_project = project.clone();
        let source_dims: BTreeMap<String, (f64, f64)> = project
            .assets
            .iter()
            .map(|asset| {
                (
                    asset.id.to_string(),
                    match (asset.width, asset.height) {
                        (Some(w), Some(h)) if w > 0 && h > 0 => (f64::from(w), f64::from(h)),
                        _ => (1920.0, 1080.0),
                    },
                )
            })
            .collect();
        if let Some(seq) = variant_project.sequence_mut() {
            seq.resolution = Resolution { width, height };
            for track in seq
                .tracks
                .iter_mut()
                .filter(|track| track.kind == TrackKind::Video)
            {
                for clip in &mut track.clips {
                    clip.effects.retain(|effect| effect.kind != "transform");
                    let (src_w, src_h) = clip
                        .asset_id
                        .as_ref()
                        .and_then(|id| source_dims.get(id.as_str()).copied())
                        .unwrap_or((1920.0, 1080.0));
                    let (scale, tx, ty) = recipes::cover_transform(
                        src_w,
                        src_h,
                        f64::from(width),
                        f64::from(height),
                        focus_x,
                        focus_y,
                        None,
                    );
                    let effect_id = crate::util::next_numbered_id(
                        clip.effects.iter().map(|effect| effect.id.to_string()),
                        "fx-",
                    );
                    let mut transform = Effect::new(EffectId::new(effect_id), "transform");
                    transform
                        .params
                        .insert("scale".into(), json!((scale * 10_000.0).round() / 10_000.0));
                    transform.params.insert(
                        "translate_x".into(),
                        json!((tx * 10_000.0).round() / 10_000.0),
                    );
                    transform.params.insert(
                        "translate_y".into(),
                        json!((ty * 10_000.0).round() / 10_000.0),
                    );
                    clip.effects.push(transform);
                }
            }
        }
        let variant_sequence = variant_project
            .sequence()
            .cloned()
            .ok_or_else(|| ToolError::internal("variant lost its sequence"))?;
        let request = json!({
            "output": output.display().to_string(),
            "crf": crf,
            "range": range.map(|range| [range.start.get(), range.end.get()]),
            "chunk_frames": chunk_frames,
            "preset": preset,
            "target_lufs": target_lufs,
            "true_peak_db": true_peak_db,
            "width": width,
            "height": height,
            "variant": label,
            "resolution_scale": resolution_scale,
            "revision": revision
        });
        let job = {
            let store = session.jobs.lock().unwrap_or_else(|err| err.into_inner());
            let id = store
                .next_id()
                .map_err(|err| ToolError::internal(format!("job store error: {err}")))?;
            let now = now_ms();
            let job = RenderJob {
                id,
                kind: "export".into(),
                status: JobStatus::Queued,
                progress: 0.0,
                output: output.display().to_string(),
                error: None,
                created_ms: now,
                updated_ms: now,
                request: request.clone(),
                result: None,
                cancel_requested: false,
            };
            store
                .create(&job)
                .map_err(|err| ToolError::internal(format!("job store error: {err}")))?;
            job
        };
        let cancel = Arc::new(AtomicBool::new(false));
        session
            .cancel_flags
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(job.id.clone(), cancel.clone());
        session.publish(json!({
            "type": "job",
            "job_id": job.id,
            "status": "queued",
            "progress": 0.0,
            "output": job.output,
            "variant": label
        }));
        let settings = ExportSettings {
            output_path: output.clone(),
            crf,
            range,
            chunk_frames,
            keep_audio_wav: false,
            target_lufs,
            true_peak_db,
            revision,
            ..ExportSettings::new(output.clone())
        };
        let job_id = job.id.clone();
        let session_clone = session.clone();
        let output_clone = output.clone();
        let spawn = std::thread::Builder::new()
            .name(format!("chamfer-variant-{job_id}"))
            .spawn(move || {
                run_render_job(
                    session_clone,
                    job_id,
                    variant_project,
                    variant_sequence,
                    settings,
                    cancel,
                    output_clone,
                );
            });
        if let Err(err) = spawn {
            let _ = update_job(session, &job.id, |job| {
                job.status = JobStatus::Failed;
                job.error = Some(format!("cannot start render thread: {err}"));
            });
            return Err(ToolError::internal(format!(
                "cannot start render thread: {err}"
            )));
        }
        jobs.push(json!({
            "variant": label,
            "job_id": job.id,
            "status": "queued",
            "width": width,
            "height": height,
            "output": job.output,
            "request": request
        }));
    }
    Ok(json!({
        "queued": jobs.len(),
        "output_dir": output_dir.display().to_string(),
        "resolution_scale": resolution_scale,
        "jobs": jobs,
        "revision": revision
    }))
}

fn update_job<F: FnOnce(&mut RenderJob)>(
    session: &Arc<ProjectSession>,
    job_id: &str,
    update: F,
) -> Option<RenderJob> {
    let store = session.jobs.lock().unwrap_or_else(|err| err.into_inner());
    let mut job = store.get(job_id).ok().flatten()?;
    update(&mut job);
    job.updated_ms = now_ms();
    let _ = store.update(&job);
    Some(job)
}

fn tool_render_start(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    handle_render_start(session, actor, args)
}

fn handle_render_start(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let output_input = arg_required_str(args, "output")?;
    let output = actor.check_path(Path::new(&output_input), &session.path)?;
    if output.is_dir() {
        return Err(ToolError::invalid("output path must be a file"));
    }
    let (project, sequence, revision) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        let project = bundle.project().clone();
        let sequence = project
            .sequence()
            .cloned()
            .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
        (project, sequence, bundle.revision())
    };
    let duration = sequence_duration(&sequence);
    if duration <= Tick::ZERO {
        return Err(ToolError::with_details(
            "invalid_request",
            "sequence has no clips to render",
            json!({"duration_ticks": 0}),
        ));
    }
    let start = arg_tick(args, &["start_ticks", "start"], sequence.frame_rate)?;
    let end = arg_tick(args, &["end_ticks", "end"], sequence.frame_rate)?;
    let range = match (start, end) {
        (None, None) => None,
        _ => {
            let start = start.unwrap_or(Tick::ZERO);
            let end = end.unwrap_or(duration);
            if end <= start {
                return Err(ToolError::invalid("render range end must be after start"));
            }
            if end > duration {
                return Err(ToolError::with_details(
                    "out_of_range",
                    format!(
                        "render range end {} exceeds sequence duration {}",
                        end.get(),
                        duration.get()
                    ),
                    json!({"end_ticks": end.get(), "duration_ticks": duration.get()}),
                ));
            }
            Some(TimeRange::new(start, end).map_err(|err| ToolError::invalid(err.to_string()))?)
        }
    };
    let crf = match arg_u64(args, "crf")? {
        Some(value) if value > 51 => {
            return Err(ToolError::invalid("crf must be between 0 and 51"));
        }
        Some(value) => Some(u32::try_from(value).unwrap_or(51)),
        None => None,
    };
    let chunk_frames = arg_u64(args, "chunk_frames")?;
    let preset = arg_str(args, "preset");
    let target_lufs = args
        .get("target_lufs")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (-70.0..=0.0).contains(value))
        .map(|value| value as f32);
    let true_peak_db = args
        .get("true_peak_db")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map_or(-1.0, |value| value.clamp(-20.0, 0.0) as f32);
    let request = json!({
        "output": output.display().to_string(),
        "crf": crf,
        "range": range.map(|range| [range.start.get(), range.end.get()]),
        "chunk_frames": chunk_frames,
        "preset": preset,
        "target_lufs": target_lufs,
        "true_peak_db": true_peak_db,
        "width": sequence.resolution.width,
        "height": sequence.resolution.height,
        "revision": revision
    });
    let job = {
        let store = session.jobs.lock().unwrap_or_else(|err| err.into_inner());
        let id = store
            .next_id()
            .map_err(|err| ToolError::internal(format!("job store error: {err}")))?;
        let now = now_ms();
        let job = RenderJob {
            id,
            kind: "export".into(),
            status: JobStatus::Queued,
            progress: 0.0,
            output: output.display().to_string(),
            error: None,
            created_ms: now,
            updated_ms: now,
            request: request.clone(),
            result: None,
            cancel_requested: false,
        };
        store
            .create(&job)
            .map_err(|err| ToolError::internal(format!("job store error: {err}")))?;
        job
    };
    let cancel = Arc::new(AtomicBool::new(false));
    session
        .cancel_flags
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .insert(job.id.clone(), cancel.clone());
    session.publish(json!({
        "type": "job",
        "job_id": job.id,
        "status": "queued",
        "progress": 0.0,
        "output": job.output
    }));
    let qc = arg_bool(args, "qc").unwrap_or(true);
    let qc_config = chamfer_render::QcConfig {
        target_lufs,
        true_peak_ceiling_db: true_peak_db,
        ..chamfer_render::QcConfig::default()
    };
    let settings = ExportSettings {
        output_path: output.clone(),
        crf,
        range,
        chunk_frames,
        keep_audio_wav: false,
        target_lufs,
        true_peak_db,
        qc,
        qc_report_path: None,
        qc_config,
        encoder: Default::default(),
        revision,
    };
    let job_id = job.id.clone();
    let session_clone = session.clone();
    let output_clone = output.clone();
    let spawn = std::thread::Builder::new()
        .name(format!("chamfer-render-{job_id}"))
        .spawn(move || {
            run_render_job(
                session_clone,
                job_id,
                project,
                sequence,
                settings,
                cancel,
                output_clone,
            );
        });
    if let Err(err) = spawn {
        let _ = update_job(session, &job.id, |job| {
            job.status = JobStatus::Failed;
            job.error = Some(format!("cannot start render thread: {err}"));
        });
        return Err(ToolError::internal(format!(
            "cannot start render thread: {err}"
        )));
    }
    Ok(json!({
        "job_id": job.id,
        "status": "queued",
        "output": job.output,
        "request": request,
        "revision": revision
    }))
}

fn run_render_job(
    session: Arc<ProjectSession>,
    job_id: String,
    project: Project,
    sequence: Sequence,
    settings: ExportSettings,
    cancel: Arc<AtomicBool>,
    output: PathBuf,
) {
    let _ = update_job(&session, &job_id, |job| {
        job.status = JobStatus::Running;
    });
    let result = (|| -> Result<chamfer_render::ExportResult, String> {
        let backend = FfmpegBackend::discover()
            .map_err(|err| format!("ffmpeg/ffprobe unavailable: {err}"))?;
        let mut renderer = FrameRenderer::new(Arc::new(backend), Some(session.path.clone()));
        let progress_session = session.clone();
        let progress_job = job_id.clone();
        let mut last_bucket = u32::MAX;
        export_mp4(
            &mut renderer,
            &project,
            &sequence,
            &settings,
            cancel.as_ref(),
            |progress: &ExportProgress| {
                let bucket = progress
                    .frames_done
                    .saturating_mul(20)
                    .checked_div(progress.total_frames.max(1))
                    .unwrap_or(20) as u32;
                let state_bucket = (progress.stage == ExportStage::Video).then_some(bucket);
                if state_bucket == Some(last_bucket) {
                    return;
                }
                last_bucket = state_bucket.unwrap_or(u32::MAX);
                let Some(job) = update_job(&progress_session, &progress_job, |job| {
                    job.status = JobStatus::Running;
                    job.progress = f64::from(progress.fraction.clamp(0.0, 1.0));
                }) else {
                    return;
                };
                progress_session.publish(json!({
                    "type": "job",
                    "job_id": progress_job,
                    "status": "running",
                    "stage": progress.stage.as_str(),
                    "progress": job.progress,
                    "frames_done": progress.frames_done,
                    "total_frames": progress.total_frames
                }));
            },
        )
        .map_err(|err| err.to_string())
    })();
    let cancelled = cancel.load(Ordering::SeqCst);
    let job = update_job(&session, &job_id, |job| match result {
        Ok(result) => {
            job.status = JobStatus::Done;
            job.progress = 1.0;
            job.error = None;
            job.result = Some(json!({
                "output": result.output_path.display().to_string(),
                "width": result.width,
                "height": result.height,
                "frame_rate": format!("{}/{}", result.frame_rate.num, result.frame_rate.den),
                "frames": result.frames,
                "duration_ticks": result.duration_ticks.get(),
                "bytes": result.bytes,
                "audio_peak_db": result.audio_peak_db,
                "limiter_gain": result.limiter_gain,
                "integrated_lufs": result.integrated_lufs,
                "true_peak_db": result.true_peak_db,
                "loudness_before_lufs": result.loudness_before_lufs,
                "loudness_gain_db": result.loudness_gain_db,
                "qc": result.qc.brief(),
                "qc_report": result.qc_report_path.display().to_string(),
                "manifest": result.manifest_path.display().to_string(),
                "segments_total": result.segments_total,
                "segments_reused": result.segments_reused,
                "segments_encoded": result.segments_encoded
            }));
            job.output = result.output_path.display().to_string();
        }
        Err(message) => {
            if cancelled {
                job.status = JobStatus::Cancelled;
                job.error = Some("cancelled".into());
            } else {
                job.status = JobStatus::Failed;
                job.error = Some(message);
            }
        }
    });
    session
        .cancel_flags
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .remove(&job_id);
    let _ = output;
    if let Some(job) = job {
        session.publish(json!({
            "type": "job",
            "job_id": job.id,
            "status": job.status,
            "progress": job.progress,
            "output": job.output,
            "error": job.error,
            "result": job.result
        }));
    }
}

fn job_json(job: &RenderJob) -> Value {
    json!({
        "id": job.id,
        "kind": job.kind,
        "status": job.status,
        "progress": job.progress,
        "output": job.output,
        "error": job.error,
        "created_ms": job.created_ms,
        "updated_ms": job.updated_ms,
        "request": job.request,
        "result": job.result,
        "cancel_requested": job.cancel_requested
    })
}

fn tool_job_status(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let store = session.jobs.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(job_id) = arg_str(args, "job_id").or_else(|| arg_str(args, "id")) {
        let job = store
            .get(&job_id)
            .map_err(|err| ToolError::internal(format!("job store error: {err}")))?
            .ok_or_else(|| {
                ToolError::with_details(
                    "job_not_found",
                    format!("job '{job_id}' not found"),
                    json!({"job_id": job_id}),
                )
            })?;
        return Ok(json!({"job": job_json(&job)}));
    }
    let jobs = store
        .list()
        .map_err(|err| ToolError::internal(format!("job store error: {err}")))?;
    Ok(json!({
        "count": jobs.len(),
        "jobs": jobs.iter().map(job_json).collect::<Vec<_>>()
    }))
}

fn tool_job_cancel(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let job_id = arg_required_str(args, "job_id")?;
    let current = {
        let store = session.jobs.lock().unwrap_or_else(|err| err.into_inner());
        store
            .get(&job_id)
            .map_err(|err| ToolError::internal(format!("job store error: {err}")))?
            .ok_or_else(|| {
                ToolError::with_details(
                    "job_not_found",
                    format!("job '{job_id}' not found"),
                    json!({"job_id": job_id}),
                )
            })?
    };
    if current.status.is_terminal() {
        return Err(ToolError::with_details(
            "invalid_request",
            format!("job '{job_id}' is already {}", current.status.as_str()),
            json!({"job_id": job_id, "status": current.status}),
        ));
    }
    let updated = {
        let store = session.jobs.lock().unwrap_or_else(|err| err.into_inner());
        store
            .request_cancel(&job_id)
            .map_err(|err| ToolError::internal(format!("job store error: {err}")))?
            .ok_or_else(|| {
                ToolError::with_details(
                    "job_not_found",
                    format!("job '{job_id}' not found"),
                    json!({"job_id": job_id}),
                )
            })?
    };
    if let Some(flag) = session
        .cancel_flags
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(&job_id)
    {
        flag.store(true, Ordering::SeqCst);
    }
    session.publish(json!({
        "type": "job",
        "job_id": updated.id,
        "status": updated.status,
        "cancel_requested": updated.cancel_requested
    }));
    Ok(json!({"job": job_json(&updated)}))
}

fn tool_recipe_run(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let recipe = arg_required_str(args, "recipe")?;
    let options: Args = match args.get("options") {
        None | Some(Value::Null) => Args::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(ToolError::invalid("'options' must be a JSON object")),
    };
    let plan = recipes::plan_recipe(session, &recipe, &options)?;
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    for batch in &plan.batches {
        let limit = actor.max_batch_ops();
        if batch.ops.len() > limit {
            return Err(ToolError::with_details(
                "too_large",
                format!(
                    "recipe batch has {} ops; actor limit is {limit}",
                    batch.ops.len()
                ),
                json!({"ops": batch.ops.len(), "max_batch_ops": limit}),
            ));
        }
        for op in &batch.ops {
            for track in op_tracks(op) {
                actor.check_track(&track)?;
            }
        }
        if let Some(sequence) = project.sequence() {
            actor.check_sequence(sequence.id.as_str())?;
        }
        session.check_locks(&actor.name, &crate::locks::resources_for_ops(&batch.ops))?;
    }

    if should_propose(actor, "recipe_run") {
        let mut candidate = project.clone();
        let mut base = session.revision();
        let mut previews = Vec::new();
        for batch in &plan.batches {
            let before = candidate.clone();
            apply_batch(&mut candidate, &OpBatch::new(base, batch.ops.clone()))
                .map_err(|err| validation_error(&err, base))?;
            let diff = project_diff(&before, &candidate);
            let warnings = project_warnings(&candidate);
            let ranges = dirty_ranges(&before, &candidate);
            previews.push(json!({
                "intent": batch.intent,
                "op_count": batch.ops.len(),
                "diff": diff,
                "warnings": warnings,
                "estimated": {
                    "op_count": batch.ops.len(),
                    "dirty_ranges": ranges,
                    "frames": estimated_frames(&ranges, frame_rate(&candidate))
                }
            }));
            base = base.saturating_add(1);
        }
        let ops_text = serde_json::to_string(
            &plan
                .batches
                .iter()
                .map(|batch| batch.ops.clone())
                .collect::<Vec<_>>(),
        )
        .unwrap_or_default();
        let proposal_id = format!(
            "prop-{}",
            &blake3::hash(format!("recipe|{recipe}|{}|{ops_text}", session.revision()).as_bytes())
                .to_hex()[..12]
        );
        session.publish(json!({
            "type": "proposal",
            "proposal_id": proposal_id,
            "actor": actor.name,
            "tool": "recipe_run",
            "recipe": recipe,
            "base_revision": session.revision(),
            "batches": plan.batches.iter().map(|batch| {
                json!({"intent": batch.intent, "ops": batch.ops})
            }).collect::<Vec<_>>()
        }));
        return Ok(json!({
            "proposal": true,
            "applied": false,
            "recipe": recipe,
            "proposal_id": proposal_id,
            "base_revision": session.revision(),
            "projected_revision": base,
            "batches": previews,
            "warnings": plan.warnings,
            "summary": plan.summary,
            "verified": false,
            "revision": session.revision()
        }));
    }

    let mut receipt_views = Vec::new();
    let mut all_verified = true;
    for batch in &plan.batches {
        let base = session.revision();
        let (view, verified) = apply_via_bus(
            session,
            &actor.name,
            Some(batch.intent.as_str()),
            base,
            batch.ops.clone(),
        )?;
        all_verified &= verified;
        receipt_views.push(json!({"intent": batch.intent, "receipt": view}));
    }

    let mut qc = Value::Null;
    let mut render_job = Value::Null;
    let mut variants = Value::Null;
    if plan.qc {
        let report = tool_qc_report(session, actor, &Args::new())?;
        qc = report.clone();
        if let Some(render_args) = &plan.render_args {
            if report["passed"].as_bool() != Some(true) && arg_bool(args, "force") != Some(true) {
                return Err(ToolError::with_details(
                    "qc_failed",
                    "QC found blocking errors; export not started",
                    json!({"qc": report, "recipe": recipe}),
                ));
            }
            let job = handle_render_start(session, actor, render_args)?;
            render_job = job;
        }
    } else if let Some(render_args) = &plan.render_args {
        let job = handle_render_start(session, actor, render_args)?;
        render_job = job;
    }
    if recipe == "shortform"
        && plan.render_args.is_some()
        && options
            .get("variants")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    {
        if let Some(render_args) = &plan.render_args {
            if let Some(output) = render_args.get("output").and_then(Value::as_str) {
                let output_path = PathBuf::from(output);
                let directory = output_path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| session.path.clone());
                let basename = output_path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("shortform");
                let mut variant_args = Map::new();
                variant_args.insert("output_dir".into(), json!(directory.display().to_string()));
                variant_args.insert("basename".into(), json!(basename));
                if let Some(presets) = options.get("variant_presets") {
                    variant_args.insert("presets".into(), presets.clone());
                }
                for key in ["scale", "crf", "preset", "target_lufs", "true_peak_db"] {
                    if let Some(value) = options.get(key) {
                        variant_args.insert(key.to_owned(), value.clone());
                    }
                }
                variants = tool_render_variants(session, actor, &variant_args)?;
            }
        }
    }

    let receipts: Vec<Value> = receipt_views
        .iter()
        .map(|entry| entry["receipt"].clone())
        .collect();
    let mut cut_receipt = Value::Null;
    let mut cut_receipt_path = Value::Null;
    if recipe == "filler-cut" {
        if let Some(receipt) = recipes::cut_receipt_for_options(session, &options)? {
            let directory = session.path.join("artifacts");
            std::fs::create_dir_all(&directory).map_err(|err| {
                ToolError::internal(format!("cannot create artifacts directory: {err}"))
            })?;
            let path = directory.join(format!("cut-receipt-{}.json", session.revision()));
            let bytes = serde_json::to_vec_pretty(&receipt)
                .map_err(|err| ToolError::internal(err.to_string()))?;
            std::fs::write(&path, bytes)
                .map_err(|err| ToolError::internal(format!("cannot write cut receipt: {err}")))?;
            cut_receipt_path = json!(path.display().to_string());
            cut_receipt = receipt;
        }
    }
    let mut cover_still = Value::Null;
    let mut cover_output_path = Value::Null;
    if recipe == "cover" {
        let still_args = recipes::cover_render_args(session, &options)?;
        let still = tool_render_frame(session, &still_args)?;
        if let Some(output) = options.get("output").and_then(Value::as_str) {
            let source = still["path"]
                .as_str()
                .ok_or_else(|| ToolError::internal("render_frame returned no path"))?;
            let destination = PathBuf::from(output);
            if let Some(parent) = destination.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|err| {
                        ToolError::internal(format!("cannot create cover output folder: {err}"))
                    })?;
                }
            }
            std::fs::copy(source, &destination)
                .map_err(|err| ToolError::internal(format!("cannot copy cover still: {err}")))?;
            cover_output_path = json!(destination.display().to_string());
        }
        cover_still = still;
    }
    Ok(json!({
        "proposal": false,
        "applied": true,
        "recipe": recipe,
        "batches": receipt_views,
        "receipts": receipts,
        "verified": all_verified,
        "warnings": plan.warnings,
        "summary": plan.summary,
        "cut_receipt": cut_receipt,
        "cut_receipt_path": cut_receipt_path,
        "cover_still": cover_still,
        "cover_output_path": cover_output_path,
        "qc": qc,
        "render_job": render_job,
        "variants": variants,
        "revision": session.revision()
    }))
}
