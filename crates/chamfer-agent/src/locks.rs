//! Multi-agent locks/leases (M6-02).
//!
//! Agents and clients acquire time-limited leases on resources (`project`,
//! `track:<id>`, `clip:<id>`, `sequence:<id>`). A batch that touches a resource
//! leased by another owner is rejected with a structured `locked` error, so two
//! concurrent agents cannot silently overwrite each other. Leases expire after
//! their TTL and are released when a WebSocket client disconnects.

use crate::audit::now_ms;
use crate::error::ToolError;
use chamfer_model::ClipId;
use chamfer_ops::Op;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

/// Default lease TTL in milliseconds.
pub const DEFAULT_LEASE_TTL_MS: u64 = 30_000;
/// Maximum lease TTL in milliseconds.
pub const MAX_LEASE_TTL_MS: u64 = 3_600_000;

/// One active lock lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub resource: String,
    pub owner: String,
    pub acquired_ms: u64,
    pub expires_ms: u64,
    pub ttl_ms: u64,
    #[serde(default)]
    pub note: Option<String>,
}

impl Lease {
    #[must_use]
    pub fn remaining_ms(&self, now: u64) -> u64 {
        self.expires_ms.saturating_sub(now)
    }
}

/// Result of an acquire/release operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockOutcome {
    pub acquired: Vec<Lease>,
    pub released: Vec<Lease>,
    pub active: Vec<Lease>,
}

#[derive(Clone, Debug, Default)]
pub struct LockManager {
    leases: BTreeMap<String, Lease>,
    default_ttl_ms: u64,
}

fn normalize_resource(resource: &str) -> String {
    let trimmed = resource.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "all" {
        "project".to_owned()
    } else {
        trimmed
    }
}

/// True when two resource names conflict.
#[must_use]
pub fn resources_conflict(locked: &str, requested: &str) -> bool {
    if locked == requested || locked == "project" || requested == "project" {
        return true;
    }
    if locked == "timeline" && (requested.starts_with("track:") || requested.starts_with("clip:")) {
        return true;
    }
    if requested == "timeline" && (locked.starts_with("track:") || locked.starts_with("clip:")) {
        return true;
    }
    false
}

/// Resource names touched by a batch of ops.
#[must_use]
pub fn resources_for_ops(ops: &[Op]) -> Vec<String> {
    let mut resources = Vec::new();
    let mut push = |resource: String| {
        if !resources.contains(&resource) {
            resources.push(resource);
        }
    };
    if ops.is_empty() {
        return vec!["project".to_owned()];
    }
    for op in ops {
        match op {
            Op::AddClip { track_id, clip, .. } => {
                push(format!("track:{}", track_id.as_str().to_ascii_lowercase()));
                push(format!("clip:{}", clip.id.as_str().to_ascii_lowercase()));
            }
            Op::RemoveClip {
                track_id, clip_id, ..
            }
            | Op::SplitClip {
                track_id, clip_id, ..
            }
            | Op::TrimClip {
                track_id, clip_id, ..
            }
            | Op::AddEffect {
                track_id, clip_id, ..
            }
            | Op::RemoveEffect {
                track_id, clip_id, ..
            }
            | Op::UpdateEffect {
                track_id, clip_id, ..
            }
            | Op::AddKeyframe {
                track_id, clip_id, ..
            }
            | Op::RemoveKeyframe {
                track_id, clip_id, ..
            }
            | Op::UpdateKeyframe {
                track_id, clip_id, ..
            } => {
                push(format!("track:{}", track_id.as_str().to_ascii_lowercase()));
                push(format!("clip:{}", clip_id.as_str().to_ascii_lowercase()));
            }
            Op::MoveClip {
                clip_id,
                target_track_id,
                ..
            } => {
                push(format!(
                    "track:{}",
                    target_track_id.as_str().to_ascii_lowercase()
                ));
                push(format!("clip:{}", clip_id.as_str().to_ascii_lowercase()));
            }
            Op::AddTrack { track } => {
                push(format!("track:{}", track.id.as_str().to_ascii_lowercase()));
            }
            Op::RemoveTrack { track_id }
            | Op::SetTrackEnabled { track_id, .. }
            | Op::SetTrackAudio { track_id, .. }
            | Op::AddTransition { track_id, .. }
            | Op::RemoveTransition { track_id, .. } => {
                push(format!("track:{}", track_id.as_str().to_ascii_lowercase()));
            }
            Op::SetClipRegenLock { clip_id, .. } => {
                push(format!("clip:{}", clip_id.as_str().to_ascii_lowercase()));
            }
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
            | Op::SetTasteSummary { .. } => {
                push("project".to_owned());
            }
        }
    }
    resources
}

/// Resource names from requested lock args (`tracks` -> `track:<id>`, `clips`
/// -> `clip:<id>`).
#[must_use]
pub fn resources_for_request(
    resources: &[String],
    tracks: &[String],
    clips: &[String],
    project: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |resource: String| {
        if !out.contains(&resource) {
            out.push(resource);
        }
    };
    if project {
        push("project".to_owned());
    }
    for resource in resources {
        push(normalize_resource(resource));
    }
    for track in tracks {
        push(format!("track:{}", track.trim().to_ascii_lowercase()));
    }
    for clip in clips {
        push(format!("clip:{}", clip.trim().to_ascii_lowercase()));
    }
    if out.is_empty() {
        out.push("project".to_owned());
    }
    out
}

impl LockManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            leases: BTreeMap::new(),
            default_ttl_ms: DEFAULT_LEASE_TTL_MS,
        }
    }

    fn purge(&mut self, now: u64) {
        self.leases.retain(|_, lease| lease.expires_ms > now);
    }

    /// Acquire or renew leases for `owner`. Fails atomically when any resource
    /// conflicts with an active lease owned by someone else.
    pub fn acquire(
        &mut self,
        owner: &str,
        resources: &[String],
        ttl_ms: Option<u64>,
        note: Option<String>,
    ) -> Result<Vec<Lease>, ToolError> {
        let now = now_ms();
        self.purge(now);
        let ttl = ttl_ms
            .unwrap_or(self.default_ttl_ms)
            .clamp(1_000, MAX_LEASE_TTL_MS);
        for requested in resources {
            if let Some(existing) = self.leases.get(requested) {
                if existing.owner != owner {
                    return Err(ToolError::with_details(
                        "locked",
                        format!(
                            "resource '{requested}' is leased by '{}' for {} ms",
                            existing.owner,
                            existing.remaining_ms(now)
                        ),
                        json!({
                            "resource": requested,
                            "owner": existing.owner,
                            "expires_ms": existing.expires_ms,
                            "ttl_ms": existing.ttl_ms
                        }),
                    ));
                }
            }
            for existing in self.leases.values() {
                if existing.owner != owner && resources_conflict(&existing.resource, requested) {
                    return Err(ToolError::with_details(
                        "locked",
                        format!(
                            "resource '{requested}' conflicts with '{}' leased by '{}'",
                            existing.resource, existing.owner
                        ),
                        json!({
                            "resource": requested,
                            "locked_resource": existing.resource,
                            "owner": existing.owner,
                            "expires_ms": existing.expires_ms
                        }),
                    ));
                }
            }
        }
        let mut acquired = Vec::new();
        for resource in resources {
            let lease = Lease {
                resource: resource.clone(),
                owner: owner.to_owned(),
                acquired_ms: self
                    .leases
                    .get(resource)
                    .filter(|lease| lease.owner == owner)
                    .map_or(now, |lease| lease.acquired_ms),
                expires_ms: now.saturating_add(ttl),
                ttl_ms: ttl,
                note: note.clone(),
            };
            self.leases.insert(resource.clone(), lease.clone());
            acquired.push(lease);
        }
        Ok(acquired)
    }

    /// Renew leases owned by `owner`. Without explicit resources, renews all.
    pub fn renew(
        &mut self,
        owner: &str,
        resources: Option<&[String]>,
        ttl_ms: Option<u64>,
    ) -> Result<Vec<Lease>, ToolError> {
        let now = now_ms();
        self.purge(now);
        let ttl = ttl_ms
            .unwrap_or(self.default_ttl_ms)
            .clamp(1_000, MAX_LEASE_TTL_MS);
        let keys: Vec<String> = self
            .leases
            .iter()
            .filter(|(_, lease)| lease.owner == owner)
            .filter(|(resource, _)| {
                resources.is_none_or(|wanted| wanted.iter().any(|item| item == *resource))
            })
            .map(|(resource, _)| resource.clone())
            .collect();
        if keys.is_empty() {
            return Err(ToolError::with_details(
                "not_found",
                format!("actor '{owner}' holds no matching leases"),
                json!({"owner": owner}),
            ));
        }
        let mut renewed = Vec::new();
        for key in keys {
            if let Some(lease) = self.leases.get_mut(&key) {
                lease.expires_ms = now.saturating_add(ttl);
                lease.ttl_ms = ttl;
                renewed.push(lease.clone());
            }
        }
        Ok(renewed)
    }

    /// Release leases owned by `owner` (all, or only the requested resources).
    pub fn release(&mut self, owner: &str, resources: Option<&[String]>) -> Vec<Lease> {
        let now = now_ms();
        self.purge(now);
        let keys: Vec<String> = self
            .leases
            .iter()
            .filter(|(_, lease)| lease.owner == owner)
            .filter(|(resource, _)| {
                resources.is_none_or(|wanted| wanted.iter().any(|item| item == *resource))
            })
            .map(|(resource, _)| resource.clone())
            .collect();
        let mut released = Vec::new();
        for key in keys {
            if let Some(lease) = self.leases.remove(&key) {
                released.push(lease);
            }
        }
        released
    }

    /// Release every lease owned by `owner` (used on disconnect).
    pub fn release_owner(&mut self, owner: &str) -> Vec<Lease> {
        self.release(owner, None)
    }

    /// Check that `owner` may touch `resources`; fails with `locked` details.
    pub fn check(&mut self, owner: &str, resources: &[String]) -> Result<(), ToolError> {
        let now = now_ms();
        self.purge(now);
        for requested in resources {
            for existing in self.leases.values() {
                if existing.owner != owner && resources_conflict(&existing.resource, requested) {
                    return Err(ToolError::with_details(
                        "locked",
                        format!(
                            "resource '{requested}' is locked by '{}' for {} ms",
                            existing.owner,
                            existing.remaining_ms(now)
                        ),
                        json!({
                            "resource": requested,
                            "locked_resource": existing.resource,
                            "owner": existing.owner,
                            "expires_ms": existing.expires_ms,
                            "remaining_ms": existing.remaining_ms(now),
                            "hint": "retry after the lease expires or ask the owner to release it"
                        }),
                    ));
                }
            }
        }
        Ok(())
    }

    /// List active leases after removing expired ones.
    pub fn list(&mut self) -> Vec<Lease> {
        let now = now_ms();
        self.purge(now);
        let mut leases: Vec<Lease> = self.leases.values().cloned().collect();
        leases.sort_by(|a, b| a.resource.cmp(&b.resource));
        leases
    }

    /// True when no active lease exists.
    pub fn is_empty(&mut self) -> bool {
        self.list().is_empty()
    }
}

/// Pull a clip id out of an op (used by tests and callers that lock clips).
#[must_use]
pub fn clip_id_of_op(op: &Op) -> Option<ClipId> {
    match op {
        Op::AddClip { clip, .. } => Some(clip.id.clone()),
        Op::RemoveClip { clip_id, .. }
        | Op::SplitClip { clip_id, .. }
        | Op::TrimClip { clip_id, .. }
        | Op::MoveClip { clip_id, .. }
        | Op::AddEffect { clip_id, .. }
        | Op::RemoveEffect { clip_id, .. }
        | Op::UpdateEffect { clip_id, .. }
        | Op::AddKeyframe { clip_id, .. }
        | Op::RemoveKeyframe { clip_id, .. }
        | Op::UpdateKeyframe { clip_id, .. } => Some(clip_id.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leases_conflict_and_release_on_owner() {
        let mut locks = LockManager::new();
        let resources = vec!["track:v1".to_owned()];
        let acquired = locks
            .acquire("agent-a", &resources, Some(60_000), None)
            .unwrap();
        assert_eq!(acquired.len(), 1);
        let err = locks
            .acquire("agent-b", &resources, None, None)
            .unwrap_err();
        assert_eq!(err.code, "locked");
        // Same owner renews.
        locks
            .acquire("agent-a", &resources, Some(60_000), None)
            .unwrap();
        // Project lock conflicts with track locks.
        let err = locks
            .acquire("agent-b", &["project".to_owned()], None, None)
            .unwrap_err();
        assert_eq!(err.code, "locked");
        // Owner check passes for itself and fails for another.
        locks.check("agent-a", &resources).unwrap();
        assert_eq!(
            locks.check("agent-b", &resources).unwrap_err().code,
            "locked"
        );
        let released = locks.release_owner("agent-a");
        assert_eq!(released.len(), 1);
        assert!(locks.is_empty());
        locks.acquire("agent-b", &resources, None, None).unwrap();
    }

    #[test]
    fn resources_for_ops_maps_tracks_and_clips() {
        let ops = vec![
            Op::SetTrackEnabled {
                track_id: chamfer_model::TrackId::new("V1"),
                enabled: false,
            },
            Op::RemoveClip {
                track_id: chamfer_model::TrackId::new("V1"),
                clip_id: ClipId::new("clip-1"),
            },
        ];
        let resources = resources_for_ops(&ops);
        assert!(resources.contains(&"track:v1".to_owned()));
        assert!(resources.contains(&"clip:clip-1".to_owned()));
    }
}
