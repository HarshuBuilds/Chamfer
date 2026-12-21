//! Actor tokens, permission modes, scopes, folder allowlists, and the kill switch.

use crate::error::ToolError;
use chamfer_ops::{Op, OverlapPolicy};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};

/// Actor permission mode (plan §10.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    ReadOnly,
    Suggest,
    #[default]
    Edit,
    Autopilot,
}

impl PermissionMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Suggest => "suggest",
            Self::Edit => "edit",
            Self::Autopilot => "autopilot",
        }
    }
}

impl FromStr for PermissionMode {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.trim().to_ascii_lowercase().as_str() {
            "read_only" | "readonly" | "read-only" => Ok(Self::ReadOnly),
            "suggest" => Ok(Self::Suggest),
            "edit" => Ok(Self::Edit),
            "autopilot" => Ok(Self::Autopilot),
            other => Err(format!("unknown permission mode '{other}'")),
        }
    }
}

/// Class of a tool for permission and scope checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolClass {
    Read,
    Preview,
    Write,
    Render,
    Analysis,
    Media,
    Admin,
}

impl ToolClass {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Preview => "preview",
            Self::Write => "write",
            Self::Render => "render",
            Self::Analysis => "analysis",
            Self::Media => "media",
            Self::Admin => "admin",
        }
    }
}

/// One configured actor (agent, human client, or test harness).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActorConfig {
    pub name: String,
    #[serde(default)]
    pub token: String,
    pub mode: PermissionMode,
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub allowlist: Vec<PathBuf>,
    /// Optional track restriction; empty means all tracks.
    #[serde(default)]
    pub tracks: Vec<String>,
    /// Optional sequence restriction; `None` means the primary sequence.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Maximum ops in one batch (default 256).
    #[serde(default)]
    pub max_batch_ops: Option<usize>,
    #[serde(default)]
    pub revoked: bool,
}

fn default_scopes() -> Vec<String> {
    vec!["*".to_owned()]
}

impl ActorConfig {
    #[must_use]
    pub fn new(name: impl Into<String>, token: impl Into<String>, mode: PermissionMode) -> Self {
        Self {
            name: name.into(),
            token: token.into(),
            mode,
            scopes: default_scopes(),
            allowlist: Vec::new(),
            tracks: Vec::new(),
            sequence: None,
            max_batch_ops: None,
            revoked: false,
        }
    }

    /// Parse `name:mode:token[:allowlist1;allowlist2]`.
    pub fn from_spec(spec: &str) -> Result<Self, String> {
        let mut parts = spec.splitn(4, ':');
        let name = parts
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "actor spec needs name:mode:token".to_owned())?;
        let mode = PermissionMode::from_str(
            parts
                .next()
                .ok_or_else(|| "actor spec needs name:mode:token".to_owned())?,
        )?;
        let token = parts
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "actor spec needs a non-empty token".to_owned())?;
        let mut actor = Self::new(name, token, mode);
        if let Some(allowlist) = parts.next() {
            actor.allowlist = allowlist
                .split(';')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .collect();
        }
        Ok(actor)
    }

    #[must_use]
    pub fn max_batch_ops(&self) -> usize {
        self.max_batch_ops.unwrap_or(256)
    }

    #[must_use]
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes
            .iter()
            .any(|entry| entry == "*" || entry == scope)
    }

    #[must_use]
    pub fn has_any_scope(&self, scopes: &[&str]) -> bool {
        self.has_scope("*") || scopes.iter().any(|scope| self.has_scope(scope))
    }

    #[must_use]
    pub fn is_admin(&self) -> bool {
        self.has_scope("admin") || self.has_scope("*")
    }

    pub fn require_scope(&self, scopes: &[&str], class: ToolClass) -> Result<(), ToolError> {
        if self.has_any_scope(scopes) {
            return Ok(());
        }
        Err(ToolError::with_details(
            "forbidden",
            format!("actor '{}' lacks required scope for {:?}", self.name, class),
            json!({"required_any": scopes, "actor_scopes": self.scopes}),
        ))
    }

    pub fn check_track(&self, track: &str) -> Result<(), ToolError> {
        if self.tracks.is_empty() || self.tracks.iter().any(|entry| entry == track) {
            return Ok(());
        }
        Err(ToolError::with_details(
            "forbidden",
            format!(
                "actor '{}' is not allowed to edit track '{track}'",
                self.name
            ),
            json!({"track": track, "allowed_tracks": self.tracks}),
        ))
    }

    pub fn check_sequence(&self, sequence: &str) -> Result<(), ToolError> {
        if self
            .sequence
            .as_deref()
            .is_none_or(|allowed| allowed == sequence)
        {
            return Ok(());
        }
        Err(ToolError::with_details(
            "forbidden",
            format!(
                "actor '{}' is scoped to sequence '{}'",
                self.name,
                self.sequence.as_deref().unwrap_or_default()
            ),
            json!({"sequence": sequence}),
        ))
    }

    /// Resolve `path` and ensure it lies inside an allowlisted folder.
    ///
    /// An empty allowlist defaults to the project bundle's parent folder.
    pub fn check_path(&self, path: &Path, bundle_path: &Path) -> Result<PathBuf, ToolError> {
        let resolved = resolve_path(path, bundle_path);
        let roots: Vec<PathBuf> = if self.allowlist.is_empty() {
            vec![canonical_best_effort(
                bundle_path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(bundle_path),
            )]
        } else {
            self.allowlist
                .iter()
                .map(|root| {
                    let based = if root.is_absolute() {
                        root.clone()
                    } else {
                        bundle_path.join(root)
                    };
                    canonical_best_effort(&based)
                })
                .collect()
        };
        let candidate = canonical_best_effort(&resolved);
        if roots.iter().any(|root| candidate.starts_with(root)) {
            Ok(candidate)
        } else {
            Err(ToolError::with_details(
                "forbidden",
                format!(
                    "path '{}' is outside the actor folder allowlist",
                    path.display()
                ),
                json!({
                    "path": path.display().to_string(),
                    "allowlist": roots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()
                }),
            ))
        }
    }
}

/// Map an actor-readable summary (never includes the token).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActorSummary {
    pub name: String,
    pub mode: PermissionMode,
    pub scopes: Vec<String>,
    pub tracks: Vec<String>,
    pub revoked: bool,
}

impl From<&ActorConfig> for ActorSummary {
    fn from(actor: &ActorConfig) -> Self {
        Self {
            name: actor.name.clone(),
            mode: actor.mode,
            scopes: actor.scopes.clone(),
            tracks: actor.tracks.clone(),
            revoked: actor.revoked,
        }
    }
}

/// Token-authenticated actor registry with a kill switch.
#[derive(Clone, Default)]
pub struct ActorRegistry {
    actors: Arc<Mutex<BTreeMap<String, ActorConfig>>>,
}

impl ActorRegistry {
    #[must_use]
    pub fn new(actors: Vec<ActorConfig>) -> Self {
        let registry = Self::default();
        for actor in actors {
            registry.add(actor);
        }
        registry
    }

    pub fn add(&self, actor: ActorConfig) {
        let mut guard = self.actors.lock().unwrap_or_else(|err| err.into_inner());
        guard.insert(actor.name.clone(), actor);
    }

    /// Authenticate a bearer token. Revoked actors are rejected as `killed`.
    pub fn authenticate(&self, token: &str) -> Result<ActorConfig, ToolError> {
        if token.trim().is_empty() {
            return Err(ToolError::new("unauthorized", "missing bearer token"));
        }
        let guard = self.actors.lock().unwrap_or_else(|err| err.into_inner());
        let Some(actor) = guard.values().find(|actor| actor.token == token) else {
            return Err(ToolError::new("unauthorized", "invalid bearer token"));
        };
        if actor.revoked {
            return Err(ToolError::with_details(
                "killed",
                format!("actor '{}' has been revoked by the kill switch", actor.name),
                json!({"actor": actor.name}),
            ));
        }
        Ok(actor.clone())
    }

    /// Kill switch: revoke an actor. Returns true when the actor exists.
    pub fn revoke(&self, name: &str) -> bool {
        let mut guard = self.actors.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(actor) = guard.get_mut(name) {
            actor.revoked = true;
            true
        } else {
            false
        }
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<ActorConfig> {
        self.actors
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(name)
            .cloned()
    }

    #[must_use]
    pub fn list(&self) -> Vec<ActorSummary> {
        self.actors
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .values()
            .map(ActorSummary::from)
            .collect()
    }
}

/// Resolve a possibly relative path against the bundle path.
#[must_use]
pub fn resolve_path(path: &Path, bundle_path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        bundle_path.join(path)
    }
}

fn canonical_best_effort(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    if let Ok(canonical) = std::fs::canonicalize(&absolute) {
        return canonical;
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut current = absolute.as_path();
    loop {
        let Some(name) = current.file_name() else {
            return absolute;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = current.parent() else {
            return absolute;
        };
        if let Ok(mut base) = std::fs::canonicalize(parent) {
            for part in suffix.iter().rev() {
                base.push(part);
            }
            return base;
        }
        current = parent;
    }
}

/// Look up a tool's class and permission/scope requirements.
#[must_use]
pub fn tool_class(tool: &str) -> Option<ToolClass> {
    let class = match tool {
        "capabilities"
        | "project_summary"
        | "project_inspect"
        | "timeline_get"
        | "clip_get"
        | "media_list"
        | "media_probe"
        | "transcript_get"
        | "scenes_get"
        | "beats_get"
        | "render_frame"
        | "render_contact_sheet"
        | "qc_report"
        | "history_list"
        | "presence_get"
        | "job_status"
        | "analysis_status"
        | "captions_export"
        | "loudness_get"
        | "branch_list"
        | "branch_get"
        | "branch_diff"
        | "lock_list"
        | "keyframe_curve_get"
        | "scopes_get"
        | "lut_list"
        | "plugin_list"
        | "skill_list"
        | "visual_search" => ToolClass::Read,
        "op_preview" => ToolClass::Preview,
        "op_apply" | "undo" | "job_cancel" | "recipe_run" | "captions_import"
        | "analysis_cancel" | "branch_create" | "branch_apply" | "branch_merge"
        | "branch_discard" | "lock_acquire" | "lock_renew" | "lock_release" | "keyframe_set"
        | "lut_register" | "lut_delete" | "skill_export" => ToolClass::Write,
        "render_start" | "render_variants" | "branch_render" => ToolClass::Render,
        "analysis_start" | "visual_index" | "subject_track" => ToolClass::Analysis,
        "media_import" | "media_relink" => ToolClass::Media,
        _ => return None,
    };
    Some(class)
}

/// Split "track_id" pairs from ops for scope enforcement.
#[must_use]
pub fn op_tracks(op: &Op) -> Vec<String> {
    match op {
        Op::AddClip { track_id, .. }
        | Op::RemoveClip { track_id, .. }
        | Op::SplitClip { track_id, .. }
        | Op::TrimClip { track_id, .. }
        | Op::AddEffect { track_id, .. }
        | Op::RemoveEffect { track_id, .. }
        | Op::UpdateEffect { track_id, .. }
        | Op::AddKeyframe { track_id, .. }
        | Op::RemoveKeyframe { track_id, .. }
        | Op::UpdateKeyframe { track_id, .. }
        | Op::AddTransition { track_id, .. }
        | Op::RemoveTransition { track_id, .. }
        | Op::SetTrackEnabled { track_id, .. }
        | Op::SetTrackAudio { track_id, .. } => vec![track_id.to_string()],
        Op::AddTrack { track } => vec![track.id.to_string()],
        Op::RemoveTrack { track_id } => vec![track_id.to_string()],
        Op::MoveClip {
            target_track_id, ..
        } => vec![target_track_id.to_string()],
        Op::AddAsset { .. }
        | Op::RemoveAsset { .. }
        | Op::RelinkAsset { .. }
        | Op::AddCaption { .. }
        | Op::RemoveCaption { .. }
        | Op::SetBrandKit { .. }
        | Op::ClearBrandKit
        | Op::AddReviewNote { .. }
        | Op::ResolveReviewNote { .. }
        | Op::RemoveReviewNote { .. }
        | Op::AddFutureRule { .. }
        | Op::RemoveFutureRule { .. }
        | Op::AddReference { .. }
        | Op::RateReference { .. }
        | Op::RemoveReference { .. }
        | Op::SetTasteSummary { .. }
        | Op::SetClipRegenLock { .. } => Vec::new(),
    }
}

/// True when an op removes or overwrites existing timeline material.
#[must_use]
pub fn is_destructive_op(op: &Op) -> bool {
    match op {
        Op::RemoveClip { .. }
        | Op::RemoveAsset { .. }
        | Op::RemoveEffect { .. }
        | Op::RemoveKeyframe { .. }
        | Op::RemoveCaption { .. }
        | Op::RemoveTrack { .. }
        | Op::RemoveTransition { .. }
        | Op::ClearBrandKit
        | Op::RemoveReviewNote { .. }
        | Op::RemoveFutureRule { .. }
        | Op::RemoveReference { .. } => true,
        Op::UpdateEffect { .. } | Op::UpdateKeyframe { .. } => false,
        Op::AddClip { overlap, .. } => *overlap != OverlapPolicy::Reject,
        Op::MoveClip { overlap, .. } => *overlap != OverlapPolicy::Reject,
        _ => false,
    }
}

/// Human-readable reason a tool is not enabled in `mode`, or `None` when it is.
#[must_use]
pub fn mode_denial(mode: PermissionMode, tool: &str, class: ToolClass) -> Option<String> {
    match mode {
        PermissionMode::ReadOnly => (class != ToolClass::Read).then(|| {
            format!(
                "read_only mode allows read tools only; '{tool}' needs {:?} access",
                class
            )
        }),
        PermissionMode::Suggest => {
            let allowed = matches!(class, ToolClass::Read | ToolClass::Preview)
                || (class == ToolClass::Write && matches!(tool, "op_apply" | "recipe_run"));
            (!allowed).then(|| {
                format!(
                    "suggest mode allows read, preview, op_apply, and recipe_run only; '{tool}' needs {:?} access",
                    class
                )
            })
        }
        PermissionMode::Edit | PermissionMode::Autopilot => None,
    }
}

/// Enforce the actor's permission mode for a tool call.
pub fn authorize_mode(actor: &ActorConfig, tool: &str, class: ToolClass) -> Result<(), ToolError> {
    if actor.revoked {
        return Err(ToolError::with_details(
            "killed",
            format!("actor '{}' has been revoked by the kill switch", actor.name),
            json!({"actor": actor.name}),
        ));
    }
    match mode_denial(actor.mode, tool, class) {
        None => Ok(()),
        Some(reason) => Err(ToolError::with_details(
            "forbidden",
            reason,
            json!({"mode": actor.mode.as_str(), "tool": tool}),
        )),
    }
}

/// Check scopes required by a tool class.
pub fn authorize_scopes(
    actor: &ActorConfig,
    class: ToolClass,
    tool: &str,
) -> Result<(), ToolError> {
    match class {
        ToolClass::Read | ToolClass::Preview => actor.require_scope(&["read"], class),
        ToolClass::Write => actor.require_scope(&["write"], class),
        ToolClass::Render => actor.require_scope(&["render", "write"], class),
        ToolClass::Analysis => actor.require_scope(&["analysis", "write"], class),
        ToolClass::Media => actor.require_scope(&["media", "write"], class),
        ToolClass::Admin => {
            if actor.is_admin() {
                Ok(())
            } else {
                Err(ToolError::with_details(
                    "forbidden",
                    format!("tool '{tool}' requires admin scope"),
                    json!({"tool": tool}),
                ))
            }
        }
    }
}

/// Suggest mode returns proposals instead of applying writes.
#[must_use]
pub fn should_propose(actor: &ActorConfig, tool: &str) -> bool {
    actor.mode == PermissionMode::Suggest && (tool == "op_apply" || tool == "recipe_run")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actor_spec_and_modes_parse() {
        let actor = ActorConfig::from_spec("agent:edit:secret:C:\\work;D:\\media").unwrap();
        assert_eq!(actor.name, "agent");
        assert_eq!(actor.mode, PermissionMode::Edit);
        assert_eq!(actor.token, "secret");
        assert_eq!(actor.allowlist.len(), 2);
        assert!(ActorConfig::from_spec("bad:mode:token").is_err());
        assert!(ActorConfig::from_spec("agent:edit").is_err());
        assert_eq!(PermissionMode::Autopilot.as_str(), "autopilot");
        assert_eq!(
            "readonly".parse::<PermissionMode>().unwrap(),
            PermissionMode::ReadOnly
        );
    }

    #[test]
    fn scope_and_destructive_helpers() {
        let mut actor = ActorConfig::new("a", "t", PermissionMode::Edit);
        actor.scopes = vec!["read".into(), "write".into()];
        actor.require_scope(&["read"], ToolClass::Read).unwrap();
        assert!(actor.require_scope(&["render"], ToolClass::Render).is_err());
        actor.tracks = vec!["V1".into()];
        actor.check_track("V1").unwrap();
        assert!(actor.check_track("A1").is_err());
        let mut caption = chamfer_model::Caption::new(
            chamfer_model::CaptionId::new("c"),
            "hi",
            chamfer_time::TimeRange::new(chamfer_time::Tick::ZERO, chamfer_time::Tick(10)).unwrap(),
        )
        .unwrap();
        caption.text = "x".into();
        let remove = Op::RemoveCaption {
            caption_id: chamfer_model::CaptionId::new("c"),
        };
        assert!(is_destructive_op(&remove));
        let add = Op::AddClip {
            track_id: chamfer_model::TrackId::new("V1"),
            clip: chamfer_model::Clip::new(
                chamfer_model::ClipId::new("clip-1"),
                "c",
                chamfer_time::Tick::ZERO,
                chamfer_time::Tick::from_seconds(1).unwrap(),
            ),
            overlap: OverlapPolicy::Override,
        };
        assert!(is_destructive_op(&add));
        assert_eq!(op_tracks(&add), vec!["V1".to_owned()]);
    }
}
