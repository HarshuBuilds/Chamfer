//! M6 depth tools: branches/versions, locks/leases, keyframe curves, scopes,
//! LUTs, plugins/skills, visual search/embeddings, and subject tracking.
//!
//! This module is a child of `tools`, so it reuses the same op-bus apply,
//! renderer, job store, permission, and audit paths.

use super::*;
use crate::locks::{resources_for_ops, resources_for_request};
use chamfer_index::embed::{frame_embedding, EMBEDDING_DIM};
use chamfer_index::tracking::{track_subject, SampleFrame};
use chamfer_model::{Interpolation, KeyframeId};
use chamfer_plugin::{
    export_skill_package, list_skill_packages, SkillPackage, SKILL_SCHEMA_VERSION,
};
use chamfer_render::curve::{sample_curve, CURVE_PRESETS};

fn arg_string_array(args: &Args, key: &str) -> Result<Vec<String>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(values)) => {
            let mut out = Vec::with_capacity(values.len());
            for value in values {
                let text = value.as_str().ok_or_else(|| {
                    ToolError::invalid(format!("'{key}' must be an array of strings"))
                })?;
                let text = text.trim();
                if !text.is_empty() {
                    out.push(text.to_lowercase());
                }
            }
            Ok(out)
        }
        Some(_) => Err(ToolError::invalid(format!(
            "'{key}' must be an array of strings"
        ))),
    }
}

fn branch_error(err: chamfer_store::StoreError) -> ToolError {
    match err {
        chamfer_store::StoreError::Engine(op) => validation_error(&op, 0),
        other => {
            let message = other.to_string();
            if message.contains("not found") {
                ToolError::not_found(message)
            } else {
                ToolError::new("branch_error", message)
            }
        }
    }
}

/// Lock preflight for tools not covered by per-op lock checks.
pub(super) fn preflight_locks(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    tool: &str,
    _args: &Args,
) -> Result<(), ToolError> {
    let project_level = matches!(tool, "media_import" | "media_relink" | "captions_import");
    if project_level {
        session.check_locks(&actor.name, &["project".to_owned()])?;
    }
    Ok(())
}

/// Per-agent undo: apply the inverse of the latest batch applied by `filter`
/// as a new forward batch (so other agents' work is untouched).
pub(super) fn tool_undo_actor(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
    filter: &str,
) -> Result<Value, ToolError> {
    let target = if filter == "self" {
        actor.name.as_str()
    } else {
        filter
    };
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    let base_revision = revision_arg(args, false, current)?;
    if base_revision != current {
        return Err(stale_error(current, base_revision));
    }
    let audit = session.audit.read_all();
    let already_undone: Vec<(String, u64)> = session
        .actor_undos
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    let inverse = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        bundle.entries().iter().rev().find_map(|entry| {
            let owned = audit.iter().rev().any(|record| {
                record.revision == entry.revision
                    && record.actor == target
                    && record.outcome == "ok"
                    && matches!(
                        record.tool.as_str(),
                        "op_apply" | "recipe_run" | "branch_merge"
                    )
            });
            let already = already_undone
                .iter()
                .any(|(actor_name, revision)| actor_name == target && *revision == entry.revision);
            if owned && !already && !entry.backward.ops.is_empty() {
                Some((entry.revision, entry.backward.ops.clone()))
            } else {
                None
            }
        })
    };
    let Some((source_revision, ops)) = inverse else {
        return Err(ToolError::with_details(
            "nothing_to_undo",
            format!("actor '{target}' has no applied batch to undo"),
            json!({"actor": target}),
        ));
    };
    session.check_locks(&actor.name, &resources_for_ops(&ops))?;
    let before = project.clone();
    let (view, verified) = apply_via_bus(
        session,
        &actor.name,
        Some(&format!(
            "undo actor {target} batch at revision {source_revision}"
        )),
        base_revision,
        ops,
    )?;
    session
        .actor_undos
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .push((target.to_owned(), source_revision));
    let after = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let diff = project_diff(&before, &after);
    let warnings = project_warnings(&after);
    let ranges = dirty_ranges(&before, &after);
    let _ = (diff, warnings, ranges);
    Ok(json!({
        "receipt": view,
        "verified": verified,
        "applied": true,
        "actor_filter": target,
        "undone_revision": source_revision,
        "revision": view["revision"].clone()
    }))
}

// ------------------------------------------------------------------ dispatch

pub(super) fn dispatch(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    tool: &str,
    args: &Args,
) -> Result<Option<Value>, ToolError> {
    let value = match tool {
        "branch_create" => tool_branch_create(session, args)?,
        "branch_list" => tool_branch_list(session)?,
        "branch_get" => tool_branch_get(session, args)?,
        "branch_apply" => tool_branch_apply(session, actor, args)?,
        "branch_diff" => tool_branch_diff(session, args)?,
        "branch_merge" => tool_branch_merge(session, actor, args)?,
        "branch_discard" => tool_branch_discard(session, args)?,
        "branch_render" => tool_branch_render(session, actor, args)?,
        "lock_acquire" => tool_lock_acquire(session, actor, args)?,
        "lock_renew" => tool_lock_renew(session, actor, args)?,
        "lock_release" => tool_lock_release(session, actor, args)?,
        "lock_list" => tool_lock_list(session)?,
        "keyframe_curve_get" => tool_keyframe_curve_get(session, actor, args)?,
        "keyframe_set" => tool_keyframe_set(session, actor, args)?,
        "scopes_get" => tool_scopes_get(session, args)?,
        "lut_list" => tool_lut_list(session)?,
        "lut_register" => tool_lut_register(session, actor, args)?,
        "lut_delete" => tool_lut_delete(session, args)?,
        "plugin_list" => tool_plugin_list(session)?,
        "skill_export" => tool_skill_export(session, actor, args)?,
        "skill_list" => tool_skill_list(session)?,
        "visual_index" => tool_visual_index(session, actor, args)?,
        "visual_search" => tool_visual_search(session, args)?,
        "subject_track" => tool_subject_track(session, args)?,
        _ => return Ok(None),
    };
    Ok(Some(value))
}

// ------------------------------------------------------------------ branches

fn tool_branch_create(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let name = arg_required_str(args, "name")?;
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    if let Some(provided) = args.get("base_revision").and_then(Value::as_u64) {
        if provided != current {
            return Err(stale_error(current, provided));
        }
    }
    let mut branches = session
        .branches
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let branch = branches
        .create(&name, current, &project)
        .map_err(branch_error)?;
    session.publish(json!({
        "type": "branch",
        "action": "create",
        "branch": branch.id,
        "name": branch.name,
        "base_revision": branch.base_revision
    }));
    Ok(json!({
        "branch": branch.id,
        "name": branch.name,
        "base_revision": branch.base_revision,
        "revision": branch.revision,
        "summary": branch_summary_json(&branch)
    }))
}

fn branch_summary_json(branch: &chamfer_store::Branch) -> Value {
    json!({
        "id": branch.id,
        "name": branch.name,
        "base_revision": branch.base_revision,
        "revision": branch.revision,
        "batch_count": branch.batches.len(),
        "created_ms": branch.created_ms,
        "updated_ms": branch.updated_ms,
        "batches": branch.batches.iter().map(|batch| json!({
            "id": batch.id,
            "revision": batch.revision,
            "op_count": batch.ops.len(),
            "intent": batch.intent,
            "actor": batch.actor,
            "summary": batch.summary
        })).collect::<Vec<_>>()
    })
}

fn tool_branch_list(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let branches = session
        .branches
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let summaries = branches.list();
    Ok(json!({"count": summaries.len(), "branches": summaries}))
}

fn tool_branch_get(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let key = arg_required_str(args, "branch")
        .or_else(|_| arg_required_str(args, "name"))
        .or_else(|_| arg_required_str(args, "branch_id"))?;
    let branches = session
        .branches
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let branch = branches
        .get(&key)
        .ok_or_else(|| ToolError::not_found(format!("branch '{key}' not found")))?;
    let mut value = branch_summary_json(branch);
    if arg_bool(args, "include_project").unwrap_or(false) {
        if let Some(object) = value.as_object_mut() {
            object.insert("project".into(), json!(branch.project));
        }
    }
    Ok(value)
}

fn tool_branch_apply(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let key = arg_required_str(args, "branch")?;
    let (project, branch_revision) = {
        let branches = session
            .branches
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let branch = branches
            .get(&key)
            .ok_or_else(|| ToolError::not_found(format!("branch '{key}' not found")))?;
        (branch.project.clone(), branch.revision)
    };
    let base_revision = match args.get("base_revision").and_then(Value::as_u64) {
        Some(provided) if provided != branch_revision => {
            return Err(stale_error(branch_revision, provided));
        }
        _ => None,
    };
    let ops = parse_ops(args, actor, &project)?;
    let mut branches = session
        .branches
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let (receipt, branch) = branches
        .apply(
            &key,
            base_revision,
            ops,
            arg_str(args, "intent"),
            Some(actor.name.clone()),
        )
        .map_err(branch_error)?;
    session.publish(json!({
        "type": "branch",
        "action": "apply",
        "branch": branch.id,
        "actor": actor.name,
        "revision": branch.revision,
        "summary": receipt.summary
    }));
    Ok(json!({
        "applied": true,
        "branch": branch.id,
        "revision": branch.revision,
        "batch_id": branch.batches.last().map(|batch| batch.id.clone()),
        "receipt": {
            "base_revision": receipt.base_revision,
            "revision": receipt.revision,
            "applied_ops": receipt.applied_ops,
            "summary": receipt.summary
        },
        "summary": branch_summary_json(&branch)
    }))
}

fn tool_branch_diff(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let key = arg_required_str(args, "branch")?;
    let main = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let branches = session
        .branches
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let diff = branches.diff(&key, &main).map_err(branch_error)?;
    let branch = branches
        .get(&key)
        .ok_or_else(|| ToolError::not_found(format!("branch '{key}' not found")))?;
    Ok(json!({
        "branch": branch.id,
        "identical": diff.identical,
        "count": diff.count,
        "diff": diff,
        "summary": diff.summary(),
        "branch_revision": branch.revision,
        "base_revision": branch.base_revision
    }))
}

fn tool_branch_merge(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let key = arg_required_str(args, "branch")?;
    let mode = arg_str(args, "mode").unwrap_or_else(|| "merge".to_owned());
    if !matches!(mode.as_str(), "merge" | "cherry_pick" | "cherry-pick") {
        return Err(ToolError::invalid("mode must be 'merge' or 'cherry_pick'"));
    }
    let selection: Option<Vec<usize>> = match args.get("batches") {
        None | Some(Value::Null) => None,
        Some(Value::Array(values)) => {
            let mut indexes = Vec::with_capacity(values.len());
            for value in values {
                let index = match value {
                    Value::Number(number) => number.as_u64().ok_or_else(|| {
                        ToolError::invalid("batches must contain non-negative indexes")
                    })? as usize,
                    Value::String(text) => {
                        let trimmed = text.trim().trim_start_matches("b-").trim_start_matches('b');
                        trimmed.parse::<usize>().map_err(|_| {
                            ToolError::invalid(format!("invalid batch selector '{text}'"))
                        })?
                    }
                    _ => return Err(ToolError::invalid("batches must contain indexes or ids")),
                };
                indexes.push(index);
            }
            Some(indexes)
        }
        Some(_) => return Err(ToolError::invalid("'batches' must be an array")),
    };
    let (ops, batch_ids) = {
        let branches = session
            .branches
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        branches
            .merge_ops(&key, selection.as_deref())
            .map_err(branch_error)?
    };
    if ops.is_empty() {
        return Err(ToolError::invalid(format!(
            "branch '{key}' has no batches to merge"
        )));
    }
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    let base_revision = revision_arg(args, false, current)?;
    if base_revision != current {
        return Err(stale_error(current, base_revision));
    }
    for op in &ops {
        for track in op_tracks(op) {
            actor.check_track(&track)?;
        }
    }
    if arg_bool(args, "dry_run").unwrap_or(false) {
        let projection = preview_projection(&project, current, &ops)?;
        return Ok(json!({
            "dry_run": true,
            "applied": false,
            "branch": key,
            "mode": if mode == "merge" { "merge" } else { "cherry_pick" },
            "merged_batches": batch_ids,
            "op_count": ops.len(),
            "diff": projection["diff"],
            "warnings": projection["warnings"],
            "estimated": projection["estimated"],
            "revision": current
        }));
    }
    session.check_locks(&actor.name, &resources_for_ops(&ops))?;
    let intent =
        arg_str(args, "intent").unwrap_or_else(|| format!("merge branch '{key}' ({mode})"));
    let before = project.clone();
    let (view, verified) = apply_via_bus(session, &actor.name, Some(&intent), base_revision, ops)?;
    let after = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let diff = project_diff(&before, &after);
    let _ = diff;
    session.publish(json!({
        "type": "branch",
        "action": if mode == "merge" { "merge" } else { "cherry_pick" },
        "branch": key,
        "actor": actor.name,
        "revision": view["revision"]
    }));
    Ok(json!({
        "applied": true,
        "dry_run": false,
        "branch": key,
        "mode": if mode == "merge" { "merge" } else { "cherry_pick" },
        "merged_batches": batch_ids,
        "receipt": view,
        "verified": verified,
        "revision": view["revision"].clone()
    }))
}

fn tool_branch_discard(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let key = arg_required_str(args, "branch")?;
    let mut branches = session
        .branches
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let removed = branches.remove(&key).map_err(branch_error)?;
    if !removed {
        return Err(ToolError::not_found(format!("branch '{key}' not found")));
    }
    drop(branches);
    session.publish(json!({
        "type": "branch",
        "action": "discard",
        "branch": key
    }));
    Ok(json!({"discarded": true, "branch": key}))
}

fn tool_branch_render(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let key = arg_required_str(args, "branch")?;
    let output_input = arg_required_str(args, "output")?;
    let output = actor.check_path(Path::new(&output_input), &session.path)?;
    if output.is_dir() {
        return Err(ToolError::invalid("output path must be a file"));
    }
    let branch = {
        let branches = session
            .branches
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        branches
            .get(&key)
            .cloned()
            .ok_or_else(|| ToolError::not_found(format!("branch '{key}' not found")))?
    };
    let project = branch.project.clone();
    let sequence = project
        .sequence()
        .cloned()
        .ok_or_else(|| ToolError::invalid("branch project has no sequence"))?;
    let duration = sequence_duration(&sequence);
    if duration <= Tick::ZERO {
        return Err(ToolError::invalid("branch sequence has no clips to render"));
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
                    "render range end exceeds branch duration",
                    json!({"end_ticks": end.get(), "duration_ticks": duration.get()}),
                ));
            }
            Some(TimeRange::new(start, end).map_err(|err| ToolError::invalid(err.to_string()))?)
        }
    };
    let crf = match arg_u64(args, "crf")? {
        Some(value) if value > 51 => {
            return Err(ToolError::invalid("crf must be between 0 and 51"))
        }
        Some(value) => Some(u32::try_from(value).unwrap_or(51)),
        None => None,
    };
    let request = json!({
        "branch": branch.id,
        "output": output.display().to_string(),
        "crf": crf,
        "range": range.map(|range| [range.start.get(), range.end.get()]),
        "width": sequence.resolution.width,
        "height": sequence.resolution.height,
        "revision": branch.revision
    });
    let job = {
        let store = session.jobs.lock().unwrap_or_else(|err| err.into_inner());
        let id = store
            .next_id()
            .map_err(|err| ToolError::internal(format!("job store error: {err}")))?;
        let now = now_ms();
        let job = RenderJob {
            id,
            kind: "branch_export".into(),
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
    let settings = ExportSettings {
        output_path: output.clone(),
        crf,
        range,
        chunk_frames: arg_u64(args, "chunk_frames")?,
        keep_audio_wav: false,
        target_lufs: None,
        true_peak_db: -1.0,
        qc: arg_bool(args, "qc").unwrap_or(false),
        qc_report_path: None,
        qc_config: chamfer_render::QcConfig::default(),
        encoder: Default::default(),
        revision: branch.revision,
    };
    let job_id = job.id.clone();
    let session_clone = session.clone();
    let output_clone = output.clone();
    let spawn = std::thread::Builder::new()
        .name(format!("chamfer-branch-render-{job_id}"))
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
        "branch": branch.id,
        "revision": session.revision(),
        "request": request
    }))
}

// --------------------------------------------------------------------- locks

fn tool_lock_acquire(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let resources = resources_for_request(
        &arg_string_array(args, "resources")?,
        &arg_string_array(args, "tracks")?,
        &arg_string_array(args, "clips")?,
        arg_bool(args, "project").unwrap_or(false),
    );
    let ttl = arg_u64(args, "ttl_ms")?;
    let acquired = session.acquire_locks(&actor.name, &resources, ttl, arg_str(args, "note"))?;
    let active = session
        .locks
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .list();
    Ok(json!({
        "owner": actor.name,
        "acquired": acquired,
        "active": active,
        "count": active.len()
    }))
}

fn tool_lock_renew(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let resources: Vec<String> = if args.get("resources").is_some()
        || args.get("tracks").is_some()
        || args.get("clips").is_some()
    {
        resources_for_request(
            &arg_string_array(args, "resources")?,
            &arg_string_array(args, "tracks")?,
            &arg_string_array(args, "clips")?,
            false,
        )
    } else {
        Vec::new()
    };
    let renewed = session
        .locks
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .renew(
            &actor.name,
            if resources.is_empty() {
                None
            } else {
                Some(resources.as_slice())
            },
            arg_u64(args, "ttl_ms")?,
        )?;
    Ok(json!({"owner": actor.name, "renewed": renewed}))
}

fn tool_lock_release(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let explicit = args.get("resources").is_some()
        || args.get("tracks").is_some()
        || args.get("clips").is_some();
    let resources = if explicit {
        resources_for_request(
            &arg_string_array(args, "resources")?,
            &arg_string_array(args, "tracks")?,
            &arg_string_array(args, "clips")?,
            false,
        )
    } else {
        Vec::new()
    };
    let released = session.release_locks(
        &actor.name,
        if resources.is_empty() {
            None
        } else {
            Some(resources.as_slice())
        },
    );
    Ok(json!({"owner": actor.name, "released": released, "count": released.len()}))
}

fn tool_lock_list(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let active = session
        .locks
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .list();
    Ok(json!({"count": active.len(), "leases": active}))
}

// ------------------------------------------------------------ keyframe curves

fn find_clip_with_track(sequence: &Sequence, clip_id: &str) -> Option<(TrackId, Clip)> {
    for track in &sequence.tracks {
        if let Some(clip) = track.clip(&ClipId::new(clip_id)) {
            return Some((track.id.clone(), clip.clone()));
        }
    }
    None
}

fn tool_keyframe_curve_get(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let clip_id = arg_required_str(args, "clip_id")?;
    let property = arg_str(args, "property");
    let samples = arg_u64(args, "samples")?.unwrap_or(32).clamp(2, 512) as usize;
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project();
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    actor.check_sequence(sequence.id.as_str())?;
    let (track_id, clip) = find_clip_with_track(sequence, &clip_id)
        .ok_or_else(|| ToolError::not_found(format!("clip '{clip_id}' not found")))?;
    actor.check_track(track_id.as_str())?;
    let properties: Vec<String> = match &property {
        Some(property) => vec![property.clone()],
        None => {
            let mut unique = Vec::new();
            for keyframe in &clip.keyframes {
                if !unique.contains(&keyframe.property) {
                    unique.push(keyframe.property.clone());
                }
            }
            unique
        }
    };
    let curves: Vec<Value> = properties
        .iter()
        .map(|name| {
            let keyframes: Vec<Value> = clip
                .keyframes
                .iter()
                .filter(|keyframe| &keyframe.property == name)
                .map(|keyframe| {
                    json!({
                        "id": keyframe.id,
                        "time_ticks": keyframe.time.get(),
                        "value": keyframe.value,
                        "interpolation": keyframe.interpolation,
                        "bezier": keyframe.bezier
                    })
                })
                .collect();
            let samples: Vec<Value> = sample_curve(&clip, name, samples)
                .into_iter()
                .map(|sample| json!({"time_ticks": sample.time_ticks, "value": sample.value}))
                .collect();
            json!({"property": name, "keyframes": keyframes, "samples": samples})
        })
        .collect();
    Ok(json!({
        "clip_id": clip_id,
        "track_id": track_id,
        "duration_ticks": clip.duration.get(),
        "curves": curves,
        "presets": CURVE_PRESETS.iter().map(|(name, points)| json!({"name": name, "bezier": points})).collect::<Vec<_>>()
    }))
}

fn parse_interpolation(value: &Value) -> Result<Interpolation, ToolError> {
    match value.as_str().map(str::trim).map(str::to_ascii_lowercase) {
        Some(text) if text == "linear" => Ok(Interpolation::Linear),
        Some(text) if text == "hold" || text == "step" => Ok(Interpolation::Hold),
        Some(text) if text == "ease" || text == "ease_in_out" => Ok(Interpolation::Ease),
        Some(text) if text == "bezier" => Ok(Interpolation::Bezier),
        _ => Err(ToolError::invalid(
            "interpolation must be linear, hold, ease, or bezier",
        )),
    }
}

fn tool_keyframe_set(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let clip_id = arg_required_str(args, "clip_id")?;
    let keyframe_id = arg_required_str(args, "keyframe_id")?;
    let (project, current) = {
        let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
        (bundle.project().clone(), bundle.revision())
    };
    let base_revision = revision_arg(args, false, current)?;
    if base_revision != current {
        return Err(stale_error(current, base_revision));
    }
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    actor.check_sequence(sequence.id.as_str())?;
    let (track_id, clip) = find_clip_with_track(sequence, &clip_id)
        .ok_or_else(|| ToolError::not_found(format!("clip '{clip_id}' not found")))?;
    actor.check_track(track_id.as_str())?;
    let keyframe = clip
        .keyframes
        .iter()
        .find(|keyframe| keyframe.id.as_str() == keyframe_id)
        .ok_or_else(|| {
            ToolError::not_found(format!(
                "keyframe '{keyframe_id}' not found on clip '{clip_id}'"
            ))
        })?;
    let value = match args.get("value") {
        Some(value) => value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| ToolError::invalid("'value' must be a finite number"))?,
        None => keyframe.value,
    };
    let time = match arg_tick(args, &["time_ticks", "time"], sequence.frame_rate)? {
        Some(time) => time,
        None => keyframe.time,
    };
    let interpolation = match args.get("interpolation") {
        Some(value) => parse_interpolation(value)?,
        None => keyframe.interpolation,
    };
    let bezier = match args.get("bezier") {
        None | Some(Value::Null) => keyframe.bezier,
        Some(Value::Array(values)) if values.len() == 4 => {
            let mut points = [0.0f64; 4];
            for (index, item) in values.iter().enumerate() {
                points[index] = item
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| ToolError::invalid("'bezier' must contain 4 numbers"))?;
            }
            Some(points)
        }
        Some(_) => return Err(ToolError::invalid("'bezier' must be an array of 4 numbers")),
    };
    let op = Op::UpdateKeyframe {
        track_id,
        clip_id: ClipId::new(&clip_id),
        keyframe_id: KeyframeId::new(&keyframe_id),
        value,
        time,
        interpolation,
        bezier,
    };
    session.check_locks(&actor.name, &resources_for_ops(std::slice::from_ref(&op)))?;
    let (view, verified) = apply_via_bus(
        session,
        &actor.name,
        arg_str(args, "intent").as_deref().or(Some("set keyframe")),
        base_revision,
        vec![op],
    )?;
    Ok(json!({
        "applied": true,
        "clip_id": clip_id,
        "keyframe_id": keyframe_id,
        "receipt": view,
        "verified": verified,
        "revision": view["revision"].clone()
    }))
}

// -------------------------------------------------------------------- scopes

fn tool_scopes_get(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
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
    let mut renderer = open_renderer(session)?;
    let (plan, frame) = renderer
        .render_at(&project, &sequence, time)
        .map_err(|err| ToolError::new("render_failed", format!("frame render failed: {err}")))?;
    let scopes = chamfer_compositor::scopes::compute_scopes(&frame);
    let pixels: u64 = scopes
        .histogram
        .luma
        .iter()
        .map(|count| u64::from(*count))
        .sum();
    let luma_sum: u64 = scopes
        .histogram
        .luma
        .iter()
        .enumerate()
        .map(|(level, count)| level as u64 * u64::from(*count))
        .sum();
    let mean_luma = if pixels > 0 {
        luma_sum as f64 / pixels as f64
    } else {
        0.0
    };
    let clipped_low: u64 = scopes.histogram.luma[..2]
        .iter()
        .map(|count| u64::from(*count))
        .sum();
    let clipped_high: u64 = scopes.histogram.luma[254..]
        .iter()
        .map(|count| u64::from(*count))
        .sum();
    let percent = |value: u64| -> f64 {
        if pixels > 0 {
            100.0 * value as f64 / pixels as f64
        } else {
            0.0
        }
    };
    Ok(json!({
        "time_ticks": time.get(),
        "revision": revision,
        "frame_index": plan.frame_index,
        "width": frame.width,
        "height": frame.height,
        "summary": {
            "mean_luma": mean_luma,
            "clipped_low_percent": percent(clipped_low),
            "clipped_high_percent": percent(clipped_high)
        },
        "scopes": scopes
    }))
}

// ---------------------------------------------------------------------- LUTs

fn tool_lut_list(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let entries = chamfer_render::luts::list_luts(&session.path)
        .map_err(|err| ToolError::new("io_error", err.to_string()))?;
    Ok(json!({"count": entries.len(), "luts": entries}))
}

fn tool_lut_register(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let name = arg_required_str(args, "name")?;
    let content = if let Some(text) = arg_str(args, "content") {
        text
    } else if let Some(path) = arg_str(args, "path") {
        let checked = actor.check_path(Path::new(&path), &session.path)?;
        fs::read_to_string(&checked).map_err(|err| {
            ToolError::new(
                "io_error",
                format!("cannot read LUT '{}': {err}", checked.display()),
            )
        })?
    } else {
        return Err(ToolError::invalid("'content' or 'path' is required"));
    };
    let entry = chamfer_render::luts::register_lut(&session.path, &name, &content)
        .map_err(|err| ToolError::new("invalid_request", err.to_string()))?;
    Ok(json!({"registered": true, "lut": entry}))
}

fn tool_lut_delete(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let name = arg_required_str(args, "name")?;
    let removed = chamfer_render::luts::delete_lut(&session.path, &name)
        .map_err(|err| ToolError::new("io_error", err.to_string()))?;
    if !removed {
        return Err(ToolError::not_found(format!("LUT '{name}' not found")));
    }
    Ok(json!({"deleted": true, "name": name}))
}

// ----------------------------------------------------------- plugins & skills

fn tool_plugin_list(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let plugins: Vec<Value> = session
        .plugins
        .list()
        .iter()
        .map(|manifest| manifest.schema_json())
        .collect();
    Ok(json!({
        "count": plugins.len(),
        "effect_kinds": session.plugins.effect_kinds(),
        "plugins": plugins
    }))
}

fn tool_skill_export(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let name = arg_required_str(args, "name")?;
    let recipes: Vec<String> = arg_string_array(args, "recipes")?;
    for recipe in &recipes {
        if !recipes::RECIPES
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(recipe))
        {
            return Err(ToolError::invalid(format!(
                "unknown recipe '{recipe}' in skill package"
            )));
        }
    }
    let package = SkillPackage {
        schema_version: SKILL_SCHEMA_VERSION,
        name,
        version: arg_str(args, "version").unwrap_or_else(|| "0.1.0".to_owned()),
        description: arg_str(args, "description").unwrap_or_default(),
        prompt: arg_str(args, "prompt").unwrap_or_default(),
        recipes,
        tags: arg_string_array(args, "tags")?,
        author: Some(actor.name.clone()),
    };
    let dir = session.path.join("skills");
    let path = export_skill_package(&dir, &package)
        .map_err(|err| ToolError::new("invalid_request", err.to_string()))?;
    Ok(json!({
        "exported": true,
        "path": path.display().to_string(),
        "skill": package
    }))
}

fn tool_skill_list(session: &Arc<ProjectSession>) -> Result<Value, ToolError> {
    let packages = list_skill_packages(&session.path.join("skills"))
        .map_err(|err| ToolError::new("io_error", err.to_string()))?;
    Ok(json!({"count": packages.len(), "skills": packages}))
}

// ------------------------------------------------- visual index and tracking

fn timeline_snapshot(session: &Arc<ProjectSession>) -> Result<(Project, Sequence, u64), ToolError> {
    let bundle = session.bundle.lock().unwrap_or_else(|err| err.into_inner());
    let project = bundle.project().clone();
    let sequence = project
        .sequence()
        .cloned()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    Ok((project, sequence, bundle.revision()))
}

fn sample_count_arg(args: &Args, default: u64) -> Result<u32, ToolError> {
    let count = arg_u64(args, "samples")?.unwrap_or(default).clamp(1, 32);
    u32::try_from(count).map_err(|_| ToolError::invalid("'samples' is too large"))
}

fn render_sample_frames(
    session: &Arc<ProjectSession>,
    project: &Project,
    sequence: &Sequence,
    count: u32,
) -> Result<Vec<(Tick, Tick, FrameImage)>, ToolError> {
    let duration = sequence_duration(sequence);
    if duration <= Tick::ZERO {
        return Err(ToolError::invalid("sequence has no clips to render"));
    }
    let times = sample_frame_times(sequence, count)
        .map_err(|err| ToolError::new("render_failed", err.to_string()))?;
    let mut renderer = open_renderer(session)?;
    let mut frames = Vec::with_capacity(times.len());
    for (index, time) in times.iter().enumerate() {
        let next = times.get(index + 1).copied().unwrap_or(duration);
        let (_plan, frame) = renderer
            .render_at(project, sequence, *time)
            .map_err(|err| {
                ToolError::new("render_failed", format!("frame render failed: {err}"))
            })?;
        frames.push((*time, next, frame));
    }
    Ok(frames)
}

fn tool_visual_index(
    session: &Arc<ProjectSession>,
    _actor: &ActorConfig,
    args: &Args,
) -> Result<Value, ToolError> {
    let (project, sequence, revision) = timeline_snapshot(session)?;
    let count = sample_count_arg(args, 6)?;
    let frames = render_sample_frames(session, &project, &sequence, count)?;
    let asset_id = arg_str(args, "asset_id").unwrap_or_else(|| "timeline".to_owned());
    let label = arg_str(args, "label");
    let replace = arg_bool(args, "replace").unwrap_or(true);
    let mut indexed = Vec::with_capacity(frames.len());
    {
        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
        if replace {
            index
                .clear_embeddings(&asset_id)
                .map_err(|err| ToolError::new("store_error", err.to_string()))?;
        }
        for (time, _next, frame) in &frames {
            let vector = frame_embedding(frame.width, frame.height, &frame.pixels);
            index
                .put_embedding(&asset_id, time.get(), &vector, label.as_deref())
                .map_err(|err| ToolError::new("store_error", err.to_string()))?;
            indexed.push(json!({"time_ticks": time.get(), "dim": vector.len()}));
        }
    }
    Ok(json!({
        "indexed": indexed.len(),
        "asset_id": asset_id,
        "label": label,
        "dim": EMBEDDING_DIM,
        "revision": revision,
        "frames": indexed
    }))
}

fn tool_visual_search(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let limit = arg_u64(args, "limit")?.unwrap_or(10).clamp(1, 100) as usize;
    let source = arg_str(args, "source").unwrap_or_else(|| "timeline".to_owned());
    let query_vector = if source == "stored" {
        let asset_id = arg_str(args, "query_asset_id")
            .or_else(|| arg_str(args, "asset_id"))
            .ok_or_else(|| ToolError::invalid("'query_asset_id' is required for stored search"))?;
        let rate = FrameRate::new(30, 1)
            .map_err(|err| ToolError::internal(format!("invalid default frame rate: {err}")))?;
        let time = arg_tick(args, &["time_ticks", "time"], rate)?
            .ok_or_else(|| ToolError::invalid("'time_ticks' is required for stored search"))?;
        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
        let records = index
            .list_embeddings(Some(&asset_id))
            .map_err(|err| ToolError::new("store_error", err.to_string()))?;
        records
            .into_iter()
            .min_by_key(|record| (record.time_ticks - time.get()).abs())
            .map(|record| record.vector)
            .ok_or_else(|| {
                ToolError::not_found(format!("no stored embedding for asset '{asset_id}'"))
            })?
    } else {
        let (project, sequence, _revision) = timeline_snapshot(session)?;
        let duration = sequence_duration(&sequence);
        if duration <= Tick::ZERO {
            return Err(ToolError::invalid("sequence has no clips to render"));
        }
        let time = arg_tick(args, &["time_ticks", "time"], sequence.frame_rate)?
            .ok_or_else(|| ToolError::invalid("'time_ticks' is required"))?;
        if time < Tick::ZERO || time >= duration {
            return Err(ToolError::with_details(
                "out_of_range",
                "query time is outside the sequence range",
                json!({"time_ticks": time.get(), "duration_ticks": duration.get()}),
            ));
        }
        let mut renderer = open_renderer(session)?;
        let (_plan, frame) = renderer
            .render_at(&project, &sequence, time)
            .map_err(|err| {
                ToolError::new("render_failed", format!("frame render failed: {err}"))
            })?;
        frame_embedding(frame.width, frame.height, &frame.pixels)
    };
    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
    let hits = index
        .search_embeddings(&query_vector, limit)
        .map_err(|err| ToolError::new("store_error", err.to_string()))?;
    Ok(json!({
        "source": source,
        "query_dim": query_vector.len(),
        "count": hits.len(),
        "hits": hits
    }))
}

fn tool_subject_track(session: &Arc<ProjectSession>, args: &Args) -> Result<Value, ToolError> {
    let (project, sequence, revision) = timeline_snapshot(session)?;
    let count = sample_count_arg(args, 6)?;
    let frames = render_sample_frames(session, &project, &sequence, count)?;
    let asset_id = arg_str(args, "asset_id").unwrap_or_else(|| "timeline".to_owned());
    let samples: Vec<SampleFrame> = frames
        .iter()
        .map(|(start, end, frame)| SampleFrame {
            start_ticks: start.get(),
            end_ticks: end.get(),
            width: frame.width,
            height: frame.height,
            rgba: frame.pixels.clone(),
        })
        .collect();
    let mut subjects = track_subject(&samples);
    for hint in &mut subjects.hints {
        hint.asset_id = Some(asset_id.clone());
    }
    let store = arg_bool(args, "store").unwrap_or(true);
    if store {
        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
        index
            .put_typed(&asset_id, &AnalysisData::Subjects(subjects.clone()))
            .map_err(|err| ToolError::new("store_error", err.to_string()))?;
    }
    Ok(json!({
        "asset_id": asset_id,
        "stored": store,
        "count": subjects.hints.len(),
        "revision": revision,
        "hints": subjects.hints
    }))
}
