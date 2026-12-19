//! UI backend: the only path from the UI to the authoritative engine.
//!
//! The UI never holds dispute-authoritative document state. It reads immutable
//! snapshots from the shared [`ProjectSession`] and submits every edit through
//! the same `call_tool` command bus used by HTTP, MCP, and the CLI.

use crate::error::UiError;
use chamfer_agent::permissions::PermissionMode;
use chamfer_agent::{call_tool, ActorConfig, ActorRegistry, JobStatus, ProjectSession, RenderJob};
use chamfer_model::Project;
use chamfer_ops::Op;
use chamfer_server::AppState;
use chamfer_store::Bundle;
use chamfer_time::FrameRate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// Immutable view of the authoritative document at one revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentSnapshot {
    pub project: Project,
    pub revision: u64,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

impl DocumentSnapshot {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            project: Project::new("Untitled"),
            revision: 0,
            undo_depth: 0,
            redo_depth: 0,
        }
    }
}

/// Local human actor used for UI edits (full local control).
#[must_use]
pub fn human_actor() -> ActorConfig {
    ActorConfig::new("human", "local-human-token", PermissionMode::Autopilot)
}

/// Default external agent actor embedded with the desktop server.
#[must_use]
pub fn default_agent_actor() -> ActorConfig {
    ActorConfig::new("agent", "local-agent-token", PermissionMode::Autopilot)
}

/// Cloneable handle around one open project session.
#[derive(Clone)]
pub struct UiBackend {
    pub session: Arc<ProjectSession>,
    pub human: ActorConfig,
    pub app_state: Option<AppState>,
}

impl UiBackend {
    /// Attach to an existing session. `app_state` lets the UI revoke/list
    /// agents and register new sessions with the embedded server.
    #[must_use]
    pub fn attach(
        session: Arc<ProjectSession>,
        app_state: Option<AppState>,
        human: ActorConfig,
    ) -> Self {
        Self {
            session,
            human,
            app_state,
        }
    }

    /// Open an existing bundle or create it, returning a backend and whether
    /// the bundle was newly created.
    pub fn open(
        path: &Path,
        name: &str,
        width: u32,
        height: u32,
        frame_rate: FrameRate,
        app_state: Option<AppState>,
        human: ActorConfig,
    ) -> Result<(Self, bool), UiError> {
        let existed = path.join("project.json").is_file();
        let session = ProjectSession::open_or_create(path, name, width, height, frame_rate)?;
        if let Some(state) = &app_state {
            state.sessions.insert(session.clone());
        }
        Ok((
            Self::attach(session.clone(), app_state.clone(), human),
            !existed,
        ))
    }

    /// Path of the open bundle.
    #[must_use]
    pub fn bundle_path(&self) -> &Path {
        &self.session.path
    }

    /// Read an immutable snapshot of the authoritative document.
    #[must_use]
    pub fn snapshot(&self) -> DocumentSnapshot {
        let bundle = self
            .session
            .bundle
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        DocumentSnapshot {
            project: bundle.project().clone(),
            revision: bundle.revision(),
            undo_depth: bundle.engine().undo_stack().len(),
            redo_depth: bundle.engine().redo_stack().len(),
        }
    }

    /// Call a typed tool through the shared command bus as the human actor.
    pub fn call(&self, tool: &str, args: Value) -> Result<Value, UiError> {
        call_tool(&self.session, &self.human, tool, args)
            .map(|output| output.to_json())
            .map_err(UiError::from)
    }

    /// Submit a typed op batch through the op bus.
    pub fn apply_ops(
        &self,
        base_revision: u64,
        intent: &str,
        ops: Vec<Op>,
    ) -> Result<Value, UiError> {
        self.call(
            "op_apply",
            json!({
                "base_revision": base_revision,
                "intent": intent,
                "ops": ops,
                "confirm": true
            }),
        )
    }

    /// Dry-run preview a batch.
    pub fn preview_ops(&self, base_revision: u64, ops: Vec<Op>) -> Result<Value, UiError> {
        self.call(
            "op_preview",
            json!({"base_revision": base_revision, "ops": ops}),
        )
    }

    /// Undo the latest batch through the op bus.
    pub fn undo(&self, base_revision: Option<u64>) -> Result<Value, UiError> {
        let mut args = json!({});
        if let Some(revision) = base_revision {
            args["base_revision"] = json!(revision);
        }
        self.call("undo", args)
    }

    /// Redo the latest undone batch through the bundle engine.
    pub fn redo(&self) -> Result<Value, UiError> {
        let mut bundle = self
            .session
            .bundle
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let before = bundle.project().clone();
        let receipt = bundle.redo()?;
        let after = bundle.project().clone();
        let verified = Bundle::open(&self.session.path)
            .is_ok_and(|disk| disk.revision() == receipt.revision && disk.project() == &after);
        drop(bundle);
        let changed = if before == after { 0 } else { 1 };
        let event = json!({
            "type": "ops",
            "action": "redo",
            "actor": self.human.name,
            "intent": Value::Null,
            "revision": receipt.revision,
            "applied_ops": receipt.applied_ops,
            "summary": receipt.summary,
            "changed_count": changed,
            "verified": verified
        });
        self.session.publish(event);
        Ok(json!({
            "receipt": {
                "action": "redo",
                "base_revision": receipt.base_revision,
                "revision": receipt.revision,
                "applied_ops": receipt.applied_ops,
                "summary": receipt.summary,
                "verified": verified
            },
            "verified": verified,
            "revision": receipt.revision
        }))
    }

    /// Undo one specific batch by its revision (agent-batch undo).
    ///
    /// If the target is the newest batch, this performs a normal undo. If later
    /// batches exist, the batch's stored inverse ops are re-applied as a new
    /// batch through the op bus; a conflicting later edit surfaces a structured
    /// `validation_failed` error and changes nothing.
    pub fn undo_revision(&self, target_revision: u64) -> Result<Value, UiError> {
        let (current, entry) = {
            let bundle = self
                .session
                .bundle
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            let current = bundle.revision();
            let entry = bundle
                .entries()
                .iter()
                .rev()
                .find(|entry| entry.revision == target_revision)
                .cloned();
            (current, entry)
        };
        let Some(entry) = entry else {
            return Err(UiError::new(
                "not_found",
                format!("history batch at revision {target_revision} not found"),
            ));
        };
        if entry.action != chamfer_ops::ActionKind::Apply {
            return Err(UiError::new(
                "invalid_request",
                format!("revision {target_revision} is not an applied batch"),
            ));
        }
        if target_revision == current {
            return self.undo(Some(current));
        }
        let ops = entry.backward.ops;
        if ops.is_empty() {
            return Err(UiError::new(
                "invalid_request",
                format!("revision {target_revision} has no inverse ops to apply"),
            ));
        }
        self.apply_ops(current, &format!("undo batch r{target_revision}"), ops)
    }

    /// List history batches newest-first as JSON values (from `history_list`).
    pub fn history(&self, limit: usize) -> Result<Value, UiError> {
        self.call("history_list", json!({"limit": limit}))
    }

    /// Save: refresh the autosave snapshot on disk.
    pub fn save(&self) -> Result<(), UiError> {
        let bundle = self
            .session
            .bundle
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        bundle.autosave()?;
        Ok(())
    }

    /// Import media through the shared tool bus.
    pub fn import_media(&self, paths: &[String], intent: &str) -> Result<Value, UiError> {
        self.call("media_import", json!({"paths": paths, "intent": intent}))
    }

    /// Relink a missing asset through the op bus.
    pub fn relink_asset(&self, asset_id: &str, new_path: &str) -> Result<Value, UiError> {
        let new_path = new_path.trim();
        let resolved = chamfer_audio::resolve_asset_path(new_path, Some(self.bundle_path()));
        if new_path.is_empty() || !resolved.is_file() {
            return Err(UiError::new(
                "not_found",
                format!("relink path '{}' is not an existing file", new_path),
            ));
        }
        let snapshot = self.snapshot();
        let ops = crate::editing::relink_ops(
            &snapshot.project,
            &chamfer_model::AssetId::new(asset_id),
            new_path,
        );
        if ops.is_empty() {
            return Err(UiError::new(
                "not_found",
                format!("asset '{asset_id}' not found or path is empty"),
            ));
        }
        self.apply_ops(snapshot.revision, &format!("relink {asset_id}"), ops)
    }

    /// Start an MP4 export job through `render_start`.
    pub fn render_start(
        &self,
        output: &str,
        range_start: Option<i64>,
        range_end: Option<i64>,
        cancel_flag: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<Value, UiError> {
        let _ = cancel_flag;
        let mut args = json!({"output": output});
        if let (Some(start), Some(end)) = (range_start, range_end) {
            args["start_ticks"] = json!(start);
            args["end_ticks"] = json!(end);
        }
        self.call("render_start", args)
    }

    /// Cancel a running job.
    pub fn job_cancel(&self, job_id: &str) -> Result<Value, UiError> {
        self.call("job_cancel", json!({"job_id": job_id}))
    }

    /// List durable render jobs.
    #[must_use]
    pub fn jobs(&self) -> Vec<RenderJob> {
        self.session
            .jobs
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .list()
            .unwrap_or_default()
    }

    /// Active presence entries.
    #[must_use]
    pub fn presence(&self) -> Vec<chamfer_agent::PresenceEntry> {
        self.session.presence_snapshot()
    }

    /// List configured actors (never includes tokens).
    #[must_use]
    pub fn actors(&self) -> Vec<chamfer_agent::permissions::ActorSummary> {
        self.app_state
            .as_ref()
            .map(|state| state.actors.list())
            .unwrap_or_default()
    }

    /// Revoke an actor token (admin kill switch).
    pub fn revoke_actor(&self, name: &str) -> Result<bool, UiError> {
        let Some(state) = &self.app_state else {
            return Err(UiError::new(
                "forbidden",
                "no embedded server is attached to this session",
            ));
        };
        Ok(state.actors.revoke(name))
    }

    /// Fetch recent audit rows from `logs/audit.jsonl` (best effort).
    #[must_use]
    pub fn audit_rows(&self, limit: usize) -> Vec<Value> {
        let path = self.session.path.join("logs/audit.jsonl");
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        let mut rows: Vec<Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect();
        if rows.len() > limit {
            rows.drain(..rows.len() - limit);
        }
        rows
    }

    /// Human-readable presence of an actor registry token list.
    #[must_use]
    pub fn actors_registry(&self) -> Option<Arc<ActorRegistry>> {
        self.app_state.as_ref().map(|state| state.actors.clone())
    }

    /// Job status as text for tests and status bars.
    #[must_use]
    pub fn job_status(job: &RenderJob) -> &'static str {
        match job.status {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Done => "done",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
            JobStatus::Interrupted => "interrupted",
        }
    }
}
