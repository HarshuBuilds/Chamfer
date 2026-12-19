//! Activity feed, live presence, agent-change pulses, and proposals.

use chamfer_agent::PresenceEntry;
use chamfer_ops::Op;
use chamfer_time::{Tick, TICKS_PER_SECOND};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// Maximum number of activity entries retained in memory.
pub const MAX_ACTIVITY_ENTRIES: usize = 200;

/// One entry in the activity feed (human or agent action).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub revision: Option<u64>,
    pub actor: String,
    pub action: String,
    pub intent: Option<String>,
    pub summary: String,
    pub verified: Option<bool>,
    pub timestamp_ms: u64,
    pub job_id: Option<String>,
}

/// A proposal submitted by a `suggest`-mode agent, waiting for human approval.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub actor: String,
    pub tool: String,
    pub intent: Option<String>,
    pub base_revision: u64,
    pub batches: Vec<Vec<Op>>,
    pub summary: String,
    pub timestamp_ms: u64,
}

/// Live collaboration state kept by the UI client.
#[derive(Clone, Debug, Default)]
pub struct ActivityState {
    pub entries: VecDeque<ActivityEntry>,
    pub presence: BTreeMap<String, PresenceEntry>,
    pub proposals: Vec<Proposal>,
    /// Revision -> actor for per-agent undo controls.
    pub revision_actors: BTreeMap<u64, String>,
    /// Number of live events processed (for tests/diagnostics).
    pub events_processed: u64,
}

impl ActivityState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an activity entry and request actor attribution for its revision.
    pub fn push_entry(&mut self, entry: ActivityEntry) {
        if let (Some(revision), false) = (entry.revision, entry.actor.is_empty()) {
            self.revision_actors.insert(revision, entry.actor.clone());
        }
        self.entries.push_front(entry);
        while self.entries.len() > MAX_ACTIVITY_ENTRIES {
            self.entries.pop_back();
        }
    }

    /// Actor that produced a revision, if known.
    #[must_use]
    pub fn actor_for_revision(&self, revision: u64) -> Option<&str> {
        self.revision_actors.get(&revision).map(String::as_str)
    }

    /// Latest applied batch revision by `actor` (excluding undo/redo markers).
    #[must_use]
    pub fn latest_apply_revision_by(&self, actor: &str) -> Option<u64> {
        self.entries
            .iter()
            .filter(|entry| {
                entry.actor == actor && entry.action == "apply" && entry.revision.is_some()
            })
            .filter_map(|entry| entry.revision)
            .max()
    }

    /// Pending proposals from agents.
    #[must_use]
    pub fn pending_proposals(&self) -> &[Proposal] {
        &self.proposals
    }

    /// Remove a proposal by id.
    pub fn remove_proposal(&mut self, id: &str) {
        self.proposals.retain(|proposal| proposal.id != id);
    }

    /// Handle one broadcast event from the session.
    ///
    /// Returns `Some(revision)` when the authoritative document changed and the
    /// UI should refresh its snapshot.
    pub fn handle_event(
        &mut self,
        event: &Value,
        human_actor: &str,
        follow_agent: Option<&str>,
    ) -> Option<u64> {
        self.events_processed = self.events_processed.saturating_add(1);
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "ops" => {
                let revision = event.get("revision").and_then(Value::as_u64);
                let actor = event
                    .get("actor")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let action = event
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("apply")
                    .to_owned();
                let intent = event
                    .get("intent")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let summary = summarize_event(event);
                let verified = event.get("verified").and_then(Value::as_bool);
                self.push_entry(ActivityEntry {
                    revision,
                    actor,
                    action,
                    intent,
                    summary,
                    verified,
                    timestamp_ms: now_ms(),
                    job_id: None,
                });
                revision
            }
            "presence" => {
                if let Some(value) = event.get("presence") {
                    if let Ok(entry) = serde_json::from_value::<PresenceEntry>(value.clone()) {
                        self.presence.insert(entry.actor.clone(), entry);
                    }
                }
                None
            }
            "proposal" => {
                self.handle_proposal(event);
                None
            }
            "job" => {
                let job_id = event
                    .get("job_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let status = event
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("update");
                let actor = event
                    .get("actor")
                    .and_then(Value::as_str)
                    .unwrap_or("system")
                    .to_owned();
                if matches!(status, "done" | "failed" | "cancelled") {
                    self.push_entry(ActivityEntry {
                        revision: None,
                        actor,
                        action: "job".to_owned(),
                        intent: None,
                        summary: format!("render job {job_id} {status}"),
                        verified: None,
                        timestamp_ms: now_ms(),
                        job_id: Some(job_id),
                    });
                }
                None
            }
            _ => {
                let _ = (human_actor, follow_agent);
                None
            }
        }
    }

    fn handle_proposal(&mut self, event: &Value) {
        let id = event
            .get("proposal_id")
            .and_then(Value::as_str)
            .unwrap_or("proposal")
            .to_owned();
        let actor = event
            .get("actor")
            .and_then(Value::as_str)
            .unwrap_or("agent")
            .to_owned();
        let tool = event
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("op_apply")
            .to_owned();
        let intent = event
            .get("intent")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let base_revision = event
            .get("base_revision")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let mut batches: Vec<Vec<Op>> = Vec::new();
        if let Some(ops) = event.get("ops") {
            if let Ok(parsed) = serde_json::from_value::<Vec<Op>>(ops.clone()) {
                batches.push(parsed);
            }
        }
        if let Some(entries) = event.get("batches").and_then(Value::as_array) {
            for entry in entries {
                if let Some(ops) = entry.get("ops") {
                    if let Ok(parsed) = serde_json::from_value::<Vec<Op>>(ops.clone()) {
                        batches.push(parsed);
                    }
                }
            }
        }
        let summary = match event.get("recipe").and_then(Value::as_str) {
            Some(recipe) => format!("recipe {recipe}"),
            None => summarize_event(event),
        };
        self.proposals.retain(|proposal| proposal.id != id);
        self.proposals.push(Proposal {
            id,
            actor,
            tool,
            intent,
            base_revision,
            batches,
            summary,
            timestamp_ms: now_ms(),
        });
    }
}

fn summarize_event(event: &Value) -> String {
    if let Some(summary) = event.get("summary").and_then(Value::as_array) {
        let parts: Vec<String> = summary
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if !parts.is_empty() {
            return parts.join("; ");
        }
    }
    if let Some(intent) = event.get("intent").and_then(Value::as_str) {
        return intent.to_owned();
    }
    let action = event
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("change");
    let count = event
        .get("applied_ops")
        .and_then(Value::as_u64)
        .or_else(|| event.get("op_count").and_then(Value::as_u64))
        .unwrap_or(0);
    format!("{action} ({count} ops)")
}

/// Best-effort clip ids referenced by a summary string.
#[must_use]
pub fn clips_mentioned(summary: &str, clip_ids: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for id in clip_ids {
        if summary.contains(id.as_str()) && !found.contains(id) {
            found.push(id.clone());
        }
    }
    found
}

/// Current UTC-ish millisecond timestamp for display ordering.
#[must_use]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Format a tick as HH:MM:SS:FF for activity display.
#[must_use]
pub fn format_tick(tick: Tick, fps: f64) -> String {
    let total_seconds = tick.0 as f64 / TICKS_PER_SECOND as f64;
    let hours = (total_seconds / 3600.0).floor() as u64;
    let minutes = ((total_seconds % 3600.0) / 60.0).floor() as u64;
    let seconds = (total_seconds % 60.0).floor() as u64;
    let frames =
        ((total_seconds - (hours * 3600 + minutes * 60 + seconds) as f64) * fps).floor() as u64;
    format!("{hours:02}:{minutes:02}:{seconds:02}:{frames:02}")
}
