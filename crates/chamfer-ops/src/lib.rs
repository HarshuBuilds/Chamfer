//! Typed operations, atomic batches, undo/redo history, and overlap policies.
//!
//! Every mutation of a [`Project`] flows through an [`OpBatch`] submitted to
//! [`Engine`] or [`apply_batch`]. Batches apply completely or not at all; stale
//! `base_revision` values are rejected with structured conflict details
//! (ADR-003).

use chamfer_model::{
    Asset, AssetId, BrandKit, Caption, CaptionId, Clip, ClipId, Effect, EffectId, FutureRule,
    FutureRuleId, Interpolation, Keyframe, KeyframeId, ModelError, Params, Project, ReferenceId,
    ReferenceItem, ReviewNote, ReviewNoteId, Sequence, Track, TrackId, Transition, TransitionId,
};
use chamfer_time::Tick;
use chamfer_time::TimeRange;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Policy used when a clip is placed where existing clips already live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    /// Reject the edit if it overlaps an existing clip.
    #[default]
    Reject,
    /// Overwrite the covered timeline region, trimming or splitting existing clips.
    Override,
    /// Shift existing clips to the right to make room.
    Push,
    /// Split clips at the insertion point and ripple everything after it right.
    SplitAndInsert,
    /// Shrink the incoming clip to fit before the next clip; never move others.
    Fit,
}

impl OverlapPolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reject => "reject",
            Self::Override => "override",
            Self::Push => "push",
            Self::SplitAndInsert => "split_and_insert",
            Self::Fit => "fit",
        }
    }
}

impl fmt::Display for OverlapPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OverlapPolicy {
    type Err = OpError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.trim().to_ascii_lowercase().as_str() {
            "reject" => Ok(Self::Reject),
            "override" => Ok(Self::Override),
            "push" => Ok(Self::Push),
            "split_and_insert" | "split-insert" => Ok(Self::SplitAndInsert),
            "fit" => Ok(Self::Fit),
            other => Err(OpError::InvalidOverlapPolicy(other.to_owned())),
        }
    }
}

/// A single typed edit submitted to the command bus.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Op {
    AddAsset {
        asset: Asset,
    },
    RemoveAsset {
        asset_id: AssetId,
    },
    RelinkAsset {
        asset_id: AssetId,
        path: String,
    },
    /// Add a track to the primary sequence (for example a second audio bus
    /// for dialogue and music sidechain mixing).
    AddTrack {
        track: Track,
    },
    /// Remove an empty track from the primary sequence.
    RemoveTrack {
        track_id: TrackId,
    },
    AddClip {
        track_id: TrackId,
        clip: Clip,
        #[serde(default)]
        overlap: OverlapPolicy,
    },
    RemoveClip {
        track_id: TrackId,
        clip_id: ClipId,
    },
    SplitClip {
        track_id: TrackId,
        clip_id: ClipId,
        at: Tick,
        right_clip_id: ClipId,
    },
    TrimClip {
        track_id: TrackId,
        clip_id: ClipId,
        start: Tick,
        duration: Tick,
        source_start: Tick,
    },
    MoveClip {
        clip_id: ClipId,
        target_track_id: TrackId,
        start: Tick,
        #[serde(default)]
        overlap: OverlapPolicy,
    },
    AddEffect {
        track_id: TrackId,
        clip_id: ClipId,
        effect: Effect,
    },
    RemoveEffect {
        track_id: TrackId,
        clip_id: ClipId,
        effect_id: EffectId,
    },
    /// Update an existing effect's enabled flag and/or params in place.
    UpdateEffect {
        track_id: TrackId,
        clip_id: ClipId,
        effect_id: EffectId,
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        params: Option<Params>,
    },
    AddKeyframe {
        track_id: TrackId,
        clip_id: ClipId,
        keyframe: Keyframe,
    },
    RemoveKeyframe {
        track_id: TrackId,
        clip_id: ClipId,
        keyframe_id: KeyframeId,
    },
    /// Update an existing keyframe (value, time, interpolation, bezier handles).
    UpdateKeyframe {
        track_id: TrackId,
        clip_id: ClipId,
        keyframe_id: KeyframeId,
        value: f64,
        time: Tick,
        interpolation: Interpolation,
        #[serde(default)]
        bezier: Option<[f64; 4]>,
    },
    AddCaption {
        caption: Caption,
    },
    RemoveCaption {
        caption_id: CaptionId,
    },
    AddTransition {
        track_id: TrackId,
        transition: Transition,
    },
    RemoveTransition {
        track_id: TrackId,
        transition_id: TransitionId,
    },
    SetTrackEnabled {
        track_id: TrackId,
        enabled: bool,
    },
    SetTrackAudio {
        track_id: TrackId,
        muted: Option<bool>,
        solo: Option<bool>,
    },
    /// Set or replace the project brand kit (schema v3).
    SetBrandKit {
        kit: BrandKit,
    },
    /// Remove the project brand kit.
    ClearBrandKit,
    /// Add a review note.
    AddReviewNote {
        note: ReviewNote,
    },
    /// Mark a review note resolved (optionally recording how).
    ResolveReviewNote {
        note_id: ReviewNoteId,
        #[serde(default)]
        resolution: Option<String>,
    },
    /// Remove a review note.
    RemoveReviewNote {
        note_id: ReviewNoteId,
    },
    /// Add a rule that carries into future builds.
    AddFutureRule {
        rule: FutureRule,
    },
    /// Remove a future-build rule.
    RemoveFutureRule {
        rule_id: FutureRuleId,
    },
    /// Add a reference item to the taste profile.
    AddReference {
        reference: ReferenceItem,
    },
    /// Rate (1 to 5, or `null` to clear) and/or annotate a reference item.
    RateReference {
        reference_id: ReferenceId,
        #[serde(default)]
        rating: Option<u8>,
        #[serde(default)]
        summary: Option<String>,
    },
    /// Remove a reference item from the taste profile.
    RemoveReference {
        reference_id: ReferenceId,
    },
    /// Set the written taste summary.
    SetTasteSummary {
        summary: String,
    },
    /// Lock or unlock a clip against automatic regeneration.
    SetClipRegenLock {
        clip_id: ClipId,
        locked: bool,
    },
}

/// A batch of ops applied atomically against a document revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OpBatch {
    pub base_revision: u64,
    #[serde(default)]
    pub ops: Vec<Op>,
}

impl OpBatch {
    #[must_use]
    pub fn new(base_revision: u64, ops: Vec<Op>) -> Self {
        Self { base_revision, ops }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
}

/// What kind of commit produced a receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Apply,
    Undo,
    Redo,
}

/// Proof of an applied batch, returned to every caller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Receipt {
    pub action: ActionKind,
    pub base_revision: u64,
    pub revision: u64,
    pub applied_ops: usize,
    pub summary: Vec<String>,
}

/// Errors from validation or application of ops.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum OpError {
    #[error("stale base_revision: provided {provided}, expected {expected}")]
    StaleRevision { expected: u64, provided: u64 },
    #[error("sequence not found")]
    SequenceNotFound,
    #[error("track '{0}' not found")]
    TrackNotFound(TrackId),
    #[error("duplicate track id '{0}'")]
    DuplicateTrack(TrackId),
    #[error("track '{0}' is not empty")]
    TrackNotEmpty(TrackId),
    #[error("clip '{0}' not found")]
    ClipNotFound(ClipId),
    #[error("asset '{0}' not found")]
    AssetNotFound(AssetId),
    #[error("asset '{0}' is still referenced by a clip")]
    AssetInUse(AssetId),
    #[error("duplicate asset id '{0}'")]
    DuplicateAsset(AssetId),
    #[error("relink path for asset '{0}' must not be empty")]
    InvalidRelinkPath(AssetId),
    #[error("duplicate clip id '{0}'")]
    DuplicateClip(ClipId),
    #[error("duplicate caption id '{0}'")]
    DuplicateCaption(CaptionId),
    #[error("caption '{0}' not found")]
    CaptionNotFound(CaptionId),
    #[error("duplicate transition id '{0}' on track '{1}'")]
    DuplicateTransition(TransitionId, TrackId),
    #[error("transition '{0}' not found on track '{1}'")]
    TransitionNotFound(TransitionId, TrackId),
    #[error("duplicate effect id '{0}' on clip '{1}'")]
    DuplicateEffect(EffectId, ClipId),
    #[error("effect '{0}' not found on clip '{1}'")]
    EffectNotFound(EffectId, ClipId),
    #[error("duplicate keyframe id '{0}' on clip '{1}'")]
    DuplicateKeyframe(KeyframeId, ClipId),
    #[error("keyframe '{0}' not found on clip '{1}'")]
    KeyframeNotFound(KeyframeId, ClipId),
    #[error("duplicate review note id '{0}'")]
    DuplicateReviewNote(ReviewNoteId),
    #[error("review note '{0}' not found")]
    ReviewNoteNotFound(ReviewNoteId),
    #[error("duplicate future rule id '{0}'")]
    DuplicateFutureRule(FutureRuleId),
    #[error("future rule '{0}' not found")]
    FutureRuleNotFound(FutureRuleId),
    #[error("duplicate reference id '{0}'")]
    DuplicateReference(ReferenceId),
    #[error("reference '{0}' not found")]
    ReferenceNotFound(ReferenceId),
    #[error("reference '{0}' has invalid rating {1} (expected 1 to 5)")]
    InvalidReferenceRating(ReferenceId, u8),
    #[error("cannot split clip '{clip}' at {at}: clip range is [{start}, {end})")]
    InvalidSplit {
        clip: ClipId,
        at: i64,
        start: i64,
        end: i64,
    },
    #[error("invalid clip '{clip}': {reason}")]
    InvalidClip { clip: ClipId, reason: String },
    #[error(
        "overlap on track '{track}' with clips {existing_start}..{existing_end} while inserting {requested_start}..{requested_end}"
    )]
    Overlap {
        track: TrackId,
        requested_start: i64,
        requested_end: i64,
        existing_clip: ClipId,
        existing_start: i64,
        existing_end: i64,
    },
    #[error("fit policy has no room at tick {start} (blocked by clip '{blocker}')")]
    FitNoSpace { start: i64, blocker: ClipId },
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("nothing to redo")]
    NothingToRedo,
    #[error("revision counter overflow")]
    RevisionOverflow,
    #[error("unknown overlap policy '{0}'")]
    InvalidOverlapPolicy(String),
    #[error("batch cannot be inverted: {0}")]
    NonInvertible(String),
    #[error(transparent)]
    Time(#[from] chamfer_time::TimeError),
    #[error(transparent)]
    Model(#[from] ModelError),
}

/// One committed history entry: the forward batch, its inverse, and the receipt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub forward: OpBatch,
    pub backward: OpBatch,
    pub receipt: Receipt,
}

/// Authoritative document with revision, undo stack, and redo stack.
#[derive(Clone, Debug)]
pub struct Engine {
    project: Project,
    revision: u64,
    undo_stack: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
}

impl Engine {
    pub fn new(project: Project) -> Result<Self, OpError> {
        project.validate()?;
        Ok(Self {
            project,
            revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        })
    }

    /// Reconstruct an engine from persisted parts (used by `chamfer-store`).
    pub fn from_parts(
        project: Project,
        revision: u64,
        undo_stack: Vec<HistoryEntry>,
        redo_stack: Vec<HistoryEntry>,
    ) -> Result<Self, OpError> {
        project.validate()?;
        Ok(Self {
            project,
            revision,
            undo_stack,
            redo_stack,
        })
    }

    #[must_use]
    pub fn project(&self) -> &Project {
        &self.project
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn undo_stack(&self) -> &[HistoryEntry] {
        &self.undo_stack
    }

    #[must_use]
    pub fn redo_stack(&self) -> &[HistoryEntry] {
        &self.redo_stack
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Apply a batch atomically. On error the document and history are untouched.
    pub fn apply(&mut self, batch: OpBatch) -> Result<Receipt, OpError> {
        if batch.base_revision != self.revision {
            return Err(OpError::StaleRevision {
                expected: self.revision,
                provided: batch.base_revision,
            });
        }
        let before = self.project.clone();
        let mut candidate = self.project.clone();
        let summary = apply_ops_atomic(&mut candidate, &batch.ops)?;
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(OpError::RevisionOverflow)?;
        let backward = invert_batch(&before, &candidate, revision)?;
        let receipt = Receipt {
            action: ActionKind::Apply,
            base_revision: self.revision,
            revision,
            applied_ops: batch.ops.len(),
            summary,
        };
        let entry = HistoryEntry {
            forward: batch,
            backward,
            receipt: receipt.clone(),
        };
        self.project = candidate;
        self.revision = revision;
        self.undo_stack.push(entry);
        self.redo_stack.clear();
        Ok(receipt)
    }

    /// Undo the most recent committed batch.
    pub fn undo(&mut self) -> Result<Receipt, OpError> {
        let entry = self.undo_stack.pop().ok_or(OpError::NothingToUndo)?;
        let base = self.revision;
        let mut candidate = self.project.clone();
        let summary = apply_ops_atomic(&mut candidate, &entry.backward.ops)?;
        let revision = base.checked_add(1).ok_or(OpError::RevisionOverflow)?;
        let receipt = Receipt {
            action: ActionKind::Undo,
            base_revision: base,
            revision,
            applied_ops: entry.backward.ops.len(),
            summary,
        };
        self.project = candidate;
        self.revision = revision;
        self.redo_stack.push(HistoryEntry {
            receipt: receipt.clone(),
            ..entry
        });
        Ok(receipt)
    }

    /// Redo the most recently undone batch.
    pub fn redo(&mut self) -> Result<Receipt, OpError> {
        let entry = self.redo_stack.pop().ok_or(OpError::NothingToRedo)?;
        let base = self.revision;
        let mut candidate = self.project.clone();
        let summary = apply_ops_atomic(&mut candidate, &entry.forward.ops)?;
        let revision = base.checked_add(1).ok_or(OpError::RevisionOverflow)?;
        let receipt = Receipt {
            action: ActionKind::Redo,
            base_revision: base,
            revision,
            applied_ops: entry.forward.ops.len(),
            summary,
        };
        self.project = candidate;
        self.revision = revision;
        self.undo_stack.push(HistoryEntry {
            receipt: receipt.clone(),
            ..entry
        });
        Ok(receipt)
    }
}

/// Apply a batch atomically without an engine (rollback on any failure).
///
/// The caller owns revision tracking; [`Engine`] is preferred for history.
pub fn apply_batch(project: &mut Project, batch: &OpBatch) -> Result<Receipt, OpError> {
    let mut candidate = project.clone();
    let summary = apply_ops_atomic(&mut candidate, &batch.ops)?;
    let revision = batch
        .base_revision
        .checked_add(1)
        .ok_or(OpError::RevisionOverflow)?;
    let receipt = Receipt {
        action: ActionKind::Apply,
        base_revision: batch.base_revision,
        revision,
        applied_ops: batch.ops.len(),
        summary,
    };
    *project = candidate;
    Ok(receipt)
}

/// Validate a batch against `project` without mutating it.
pub fn validate_batch(project: &Project, batch: &OpBatch) -> Result<(), OpError> {
    let mut candidate = project.clone();
    apply_ops_atomic(&mut candidate, &batch.ops)?;
    Ok(())
}

/// Compute a batch that restores `after` back to `before`.
///
/// The inverse is derived from the full document diff, so overlap-policy side
/// effects (trimmed, split, pushed, or removed clips) are all restored exactly.
pub fn invert_batch(
    before: &Project,
    after: &Project,
    base_revision: u64,
) -> Result<OpBatch, OpError> {
    let mut ops = Vec::new();

    // Remove clips that were added or changed in `after`.
    for sequence in &after.sequences {
        for track in &sequence.tracks {
            for clip in &track.clips {
                let unchanged = before
                    .sequences
                    .iter()
                    .flat_map(|s| s.tracks.iter())
                    .find(|t| t.id == track.id)
                    .and_then(|t| t.clip(&clip.id))
                    .is_some_and(|old| old == clip);
                if !unchanged {
                    ops.push(Op::RemoveClip {
                        track_id: track.id.clone(),
                        clip_id: clip.id.clone(),
                    });
                }
            }
        }
    }

    // Remove captions that were added or changed.
    for caption in &after.captions {
        if !before.captions.iter().any(|old| old == caption) {
            ops.push(Op::RemoveCaption {
                caption_id: caption.id.clone(),
            });
        }
    }

    // Remove transitions that were added or changed in `after`.
    for after_seq in &after.sequences {
        for after_track in &after_seq.tracks {
            let before_track = before
                .sequence_by_id(&after_seq.id)
                .and_then(|seq| seq.track(&after_track.id));
            for transition in &after_track.transitions {
                let unchanged = before_track
                    .and_then(|track| track.transitions.iter().find(|old| old.id == transition.id))
                    .is_some_and(|old| old == transition);
                if !unchanged {
                    ops.push(Op::RemoveTransition {
                        track_id: after_track.id.clone(),
                        transition_id: transition.id.clone(),
                    });
                }
            }
        }
    }

    // Remove assets that were added.
    for asset in &after.assets {
        if !before.assets.iter().any(|old| old.id == asset.id) {
            ops.push(Op::RemoveAsset {
                asset_id: asset.id.clone(),
            });
        }
    }

    // Remove tracks that were added by the batch.
    for after_seq in &after.sequences {
        let before_seq = before.sequence_by_id(&after_seq.id);
        for after_track in &after_seq.tracks {
            let existed = before_seq.is_some_and(|seq| seq.track(&after_track.id).is_some());
            if !existed {
                ops.push(Op::RemoveTrack {
                    track_id: after_track.id.clone(),
                });
            }
        }
    }

    // Restore track enabled flags and re-add tracks removed by the batch.
    for before_seq in &before.sequences {
        let Some(after_seq) = after.sequence_by_id(&before_seq.id) else {
            return Err(OpError::NonInvertible(format!(
                "sequence '{}' is missing after the batch",
                before_seq.id
            )));
        };
        for before_track in &before_seq.tracks {
            let Some(after_track) = after_seq.track(&before_track.id) else {
                ops.push(Op::AddTrack {
                    track: before_track.clone(),
                });
                continue;
            };
            if before_track.enabled != after_track.enabled {
                ops.push(Op::SetTrackEnabled {
                    track_id: before_track.id.clone(),
                    enabled: before_track.enabled,
                });
            }
            if before_track.muted != after_track.muted || before_track.solo != after_track.solo {
                ops.push(Op::SetTrackAudio {
                    track_id: before_track.id.clone(),
                    muted: Some(before_track.muted),
                    solo: Some(before_track.solo),
                });
            }
        }
    }

    // Restore transitions that were removed or changed.
    for before_seq in &before.sequences {
        let Some(after_seq) = after.sequence_by_id(&before_seq.id) else {
            return Err(OpError::NonInvertible(format!(
                "sequence '{}' is missing after the batch",
                before_seq.id
            )));
        };
        for before_track in &before_seq.tracks {
            let Some(after_track) = after_seq.track(&before_track.id) else {
                return Err(OpError::NonInvertible(format!(
                    "track '{}' is missing after the batch",
                    before_track.id
                )));
            };
            for transition in &before_track.transitions {
                let unchanged = after_track
                    .transitions
                    .iter()
                    .find(|new| new.id == transition.id)
                    .is_some_and(|new| new == transition);
                if !unchanged {
                    ops.push(Op::AddTransition {
                        track_id: before_track.id.clone(),
                        transition: transition.clone(),
                    });
                }
            }
        }
    }

    // Re-add assets before clips that may reference them.
    for asset in &before.assets {
        if !after.assets.iter().any(|new| new.id == asset.id) {
            ops.push(Op::AddAsset {
                asset: asset.clone(),
            });
        }
    }

    // Restore asset paths that were relinked.
    for asset in &before.assets {
        if let Some(new) = after.assets.iter().find(|new| new.id == asset.id) {
            if new.path != asset.path {
                ops.push(Op::RelinkAsset {
                    asset_id: asset.id.clone(),
                    path: asset.path.clone(),
                });
            }
        }
    }

    // Re-add captions that were removed or changed.
    for caption in &before.captions {
        if !after.captions.iter().any(|new| new == caption) {
            ops.push(Op::AddCaption {
                caption: caption.clone(),
            });
        }
    }

    // Re-add removed or changed clips with their exact original contents.
    for before_seq in &before.sequences {
        let after_seq = after.sequence_by_id(&before_seq.id).ok_or_else(|| {
            OpError::NonInvertible(format!(
                "sequence '{}' is missing after the batch",
                before_seq.id
            ))
        })?;
        for before_track in &before_seq.tracks {
            let Some(after_track) = after_seq.track(&before_track.id) else {
                // The track was removed; it is re-added earlier and its clips
                // are restored unchanged.
                for clip in &before_track.clips {
                    ops.push(Op::AddClip {
                        track_id: before_track.id.clone(),
                        clip: clip.clone(),
                        overlap: OverlapPolicy::Override,
                    });
                }
                continue;
            };
            for clip in &before_track.clips {
                let unchanged = after_track.clip(&clip.id).is_some_and(|new| new == clip);
                if !unchanged {
                    ops.push(Op::AddClip {
                        track_id: before_track.id.clone(),
                        clip: clip.clone(),
                        overlap: OverlapPolicy::Reject,
                    });
                }
            }
        }
    }

    // Restore brand kit, review notes, future rules, and taste profile edits.
    if before.brand_kit != after.brand_kit {
        if let Some(kit) = &before.brand_kit {
            ops.push(Op::SetBrandKit { kit: kit.clone() });
        } else {
            ops.push(Op::ClearBrandKit);
        }
    }
    for new in &after.review_notes {
        if !before.review_notes.iter().any(|old| old == new) {
            ops.push(Op::RemoveReviewNote {
                note_id: new.id.clone(),
            });
        }
    }
    for old in &before.review_notes {
        if !after.review_notes.iter().any(|new| new == old) {
            ops.push(Op::AddReviewNote { note: old.clone() });
        }
    }
    for new in &after.future_rules {
        if !before.future_rules.iter().any(|old| old == new) {
            ops.push(Op::RemoveFutureRule {
                rule_id: new.id.clone(),
            });
        }
    }
    for old in &before.future_rules {
        if !after.future_rules.iter().any(|new| new == old) {
            ops.push(Op::AddFutureRule { rule: old.clone() });
        }
    }
    if before.taste.summary != after.taste.summary {
        ops.push(Op::SetTasteSummary {
            summary: before.taste.summary.clone(),
        });
    }
    for new in &after.taste.references {
        if !before.taste.references.iter().any(|old| old == new) {
            ops.push(Op::RemoveReference {
                reference_id: new.id.clone(),
            });
        }
    }
    for old in &before.taste.references {
        if !after.taste.references.iter().any(|new| new == old) {
            ops.push(Op::AddReference {
                reference: old.clone(),
            });
        }
    }

    Ok(OpBatch { base_revision, ops })
}

fn apply_ops_atomic(project: &mut Project, ops: &[Op]) -> Result<Vec<String>, OpError> {
    let mut candidate = project.clone();
    let mut summary = Vec::with_capacity(ops.len());
    for op in ops {
        summary.push(apply_op(&mut candidate, op)?);
    }
    candidate.validate()?;
    *project = candidate;
    Ok(summary)
}

fn first_sequence_mut(project: &mut Project) -> Result<&mut Sequence, OpError> {
    project
        .sequences
        .first_mut()
        .ok_or(OpError::SequenceNotFound)
}

fn track_mut<'a>(sequence: &'a mut Sequence, track_id: &TrackId) -> Result<&'a mut Track, OpError> {
    sequence
        .tracks
        .iter_mut()
        .find(|track| &track.id == track_id)
        .ok_or_else(|| OpError::TrackNotFound(track_id.clone()))
}

fn clip_in_track_mut<'a>(track: &'a mut Track, clip_id: &ClipId) -> Result<&'a mut Clip, OpError> {
    track
        .clips
        .iter_mut()
        .find(|clip| &clip.id == clip_id)
        .ok_or_else(|| OpError::ClipNotFound(clip_id.clone()))
}

fn validate_new_clip(clip: &Clip) -> Result<(), OpError> {
    if clip.duration <= Tick::ZERO {
        return Err(ModelError::InvalidClipDuration(clip.id.clone(), clip.duration.0).into());
    }
    if clip.start < Tick::ZERO {
        return Err(ModelError::NegativeClipStart(clip.id.clone(), clip.start.0).into());
    }
    if clip.source_start < Tick::ZERO {
        return Err(ModelError::NegativeSourceStart(clip.id.clone(), clip.source_start.0).into());
    }
    Ok(())
}

fn next_unique_id(used: &mut BTreeSet<ClipId>, base: &ClipId) -> ClipId {
    let mut suffix = 2u32;
    loop {
        let candidate = ClipId::new(format!("{}-s{suffix}", base.as_str()));
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn keyframes_for_fragment(clip: &Clip, offset: Tick, duration: Tick) -> Vec<Keyframe> {
    clip.keyframes
        .iter()
        .filter(|keyframe| keyframe.time >= offset && keyframe.time <= offset + duration)
        .map(|keyframe| {
            let mut shifted = keyframe.clone();
            shifted.time = keyframe.time - offset;
            shifted
        })
        .collect()
}

fn insert_with_policy(
    track: &mut Track,
    mut clip: Clip,
    policy: OverlapPolicy,
) -> Result<(), OpError> {
    validate_new_clip(&clip)?;
    match policy {
        OverlapPolicy::Reject => {
            let range = clip.timeline_range();
            if let Some(existing) = track
                .clips
                .iter()
                .find(|c| c.timeline_range().overlaps(range))
            {
                return Err(OpError::Overlap {
                    track: track.id.clone(),
                    requested_start: range.start.0,
                    requested_end: range.end.0,
                    existing_clip: existing.id.clone(),
                    existing_start: existing.start.0,
                    existing_end: existing.end().0,
                });
            }
            track.clips.push(clip);
        }
        OverlapPolicy::Override => {
            let new_range = clip.timeline_range();
            let mut used: BTreeSet<ClipId> = track.clips.iter().map(|c| c.id.clone()).collect();
            used.insert(clip.id.clone());
            let old_clips = std::mem::take(&mut track.clips);
            let mut result = Vec::with_capacity(old_clips.len() + 1);
            for existing in old_clips {
                let range = existing.timeline_range();
                if !range.overlaps(new_range) {
                    result.push(existing);
                    continue;
                }
                let original = existing.clone();
                let has_left = original.start < clip.start;
                let has_right = original.end() > clip.end();
                if has_left {
                    let mut left = original.clone();
                    left.duration = clip.start - original.start;
                    left.keyframes = keyframes_for_fragment(&original, Tick::ZERO, left.duration);
                    result.push(left);
                }
                if has_right {
                    let offset = clip.end() - original.start;
                    let right_duration = original.end() - clip.end();
                    let mut right = original.clone();
                    if has_left {
                        right.id = next_unique_id(&mut used, &right.id);
                    }
                    right.start = clip.end();
                    right.duration = right_duration;
                    right.source_start = original.source_start + offset;
                    right.keyframes = keyframes_for_fragment(&original, offset, right_duration);
                    result.push(right);
                }
            }
            result.push(clip);
            track.clips = result;
        }
        OverlapPolicy::Push => {
            let new_range = clip.timeline_range();
            let mut sorted = std::mem::take(&mut track.clips);
            sorted.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
            let mut cursor = new_range.end;
            let mut result = Vec::with_capacity(sorted.len() + 1);
            for mut existing in sorted {
                if existing.start < cursor && existing.end() > new_range.start {
                    existing.start = cursor;
                    cursor = existing.start + existing.duration;
                }
                result.push(existing);
            }
            result.push(clip);
            track.clips = result;
        }
        OverlapPolicy::SplitAndInsert => {
            let start = clip.start;
            let duration = clip.duration;
            let mut used: BTreeSet<ClipId> = track.clips.iter().map(|c| c.id.clone()).collect();
            used.insert(clip.id.clone());
            let old_clips = std::mem::take(&mut track.clips);
            let mut result = Vec::with_capacity(old_clips.len() + 2);
            for mut existing in old_clips {
                if existing.start < start && existing.end() > start {
                    let left_duration = start - existing.start;
                    let right_duration = existing.end() - start;
                    let mut left = existing.clone();
                    left.duration = left_duration;
                    left.keyframes = keyframes_for_fragment(&existing, Tick::ZERO, left_duration);
                    let mut right = existing.clone();
                    right.id = next_unique_id(&mut used, &right.id);
                    right.start = start + duration;
                    right.duration = right_duration;
                    right.source_start = existing.source_start + left_duration;
                    right.keyframes =
                        keyframes_for_fragment(&existing, left_duration, right_duration);
                    result.push(left);
                    result.push(right);
                } else if existing.start >= start {
                    existing.start += duration;
                    result.push(existing);
                } else {
                    result.push(existing);
                }
            }
            result.push(clip);
            track.clips = result;
        }
        OverlapPolicy::Fit => {
            let start = clip.start;
            if let Some(blocker) = track
                .clips
                .iter()
                .find(|existing| existing.start < start && existing.end() > start)
            {
                return Err(OpError::FitNoSpace {
                    start: start.0,
                    blocker: blocker.id.clone(),
                });
            }
            let next_start = track
                .clips
                .iter()
                .filter(|existing| existing.start >= start)
                .map(|existing| existing.start)
                .min();
            if let Some(next_start) = next_start {
                let room = next_start - start;
                if room <= Tick::ZERO {
                    let blocker = track
                        .clips
                        .iter()
                        .find(|existing| existing.start == next_start)
                        .map_or_else(|| ClipId::new("unknown"), |existing| existing.id.clone());
                    return Err(OpError::FitNoSpace {
                        start: start.0,
                        blocker,
                    });
                }
                if clip.duration > room {
                    clip.duration = room;
                }
            }
            if clip.duration <= Tick::ZERO {
                return Err(OpError::FitNoSpace {
                    start: start.0,
                    blocker: ClipId::new("zero-room"),
                });
            }
            track.clips.push(clip);
        }
    }
    track.sort_clips();
    Ok(())
}

fn apply_op(project: &mut Project, op: &Op) -> Result<String, OpError> {
    match op {
        Op::AddAsset { asset } => {
            if project
                .assets
                .iter()
                .any(|existing| existing.id == asset.id)
            {
                return Err(OpError::DuplicateAsset(asset.id.clone()));
            }
            project.assets.push(asset.clone());
            Ok(format!("add_asset {}", asset.id))
        }
        Op::RemoveAsset { asset_id } => {
            let referenced = project.sequences.iter().any(|s| {
                s.tracks.iter().any(|t| {
                    t.clips
                        .iter()
                        .any(|c| c.asset_id.as_ref() == Some(asset_id))
                })
            });
            if referenced {
                return Err(OpError::AssetInUse(asset_id.clone()));
            }
            let position = project
                .assets
                .iter()
                .position(|asset| &asset.id == asset_id)
                .ok_or_else(|| OpError::AssetNotFound(asset_id.clone()))?;
            project.assets.remove(position);
            Ok(format!("remove_asset {asset_id}"))
        }
        Op::RelinkAsset { asset_id, path } => {
            if path.trim().is_empty() {
                return Err(OpError::InvalidRelinkPath(asset_id.clone()));
            }
            let asset = project
                .assets
                .iter_mut()
                .find(|asset| &asset.id == asset_id)
                .ok_or_else(|| OpError::AssetNotFound(asset_id.clone()))?;
            asset.path = path.clone();
            Ok(format!("relink_asset {asset_id}"))
        }
        Op::AddTrack { track } => {
            let sequence = first_sequence_mut(project)?;
            if sequence
                .tracks
                .iter()
                .any(|existing| existing.id == track.id)
            {
                return Err(OpError::DuplicateTrack(track.id.clone()));
            }
            if track.id.as_str().trim().is_empty() {
                return Err(OpError::TrackNotFound(track.id.clone()));
            }
            sequence.tracks.push(track.clone());
            Ok(format!("add_track {}", track.id))
        }
        Op::RemoveTrack { track_id } => {
            let sequence = first_sequence_mut(project)?;
            let position = sequence
                .tracks
                .iter()
                .position(|track| &track.id == track_id)
                .ok_or_else(|| OpError::TrackNotFound(track_id.clone()))?;
            let track = &sequence.tracks[position];
            if !track.clips.is_empty() || !track.transitions.is_empty() {
                return Err(OpError::TrackNotEmpty(track_id.clone()));
            }
            sequence.tracks.remove(position);
            Ok(format!("remove_track {track_id}"))
        }
        Op::AddClip {
            track_id,
            clip,
            overlap,
        } => {
            validate_new_clip(clip)?;
            let sequence = first_sequence_mut(project)?;
            if sequence
                .tracks
                .iter()
                .any(|track| track.clips.iter().any(|c| c.id == clip.id))
            {
                return Err(OpError::DuplicateClip(clip.id.clone()));
            }
            let track = track_mut(sequence, track_id)?;
            insert_with_policy(track, clip.clone(), *overlap)?;
            Ok(format!("add_clip {} on {}", clip.id, track_id))
        }
        Op::RemoveClip { track_id, clip_id } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let position = track
                .clips
                .iter()
                .position(|clip| &clip.id == clip_id)
                .ok_or_else(|| OpError::ClipNotFound(clip_id.clone()))?;
            track.clips.remove(position);
            Ok(format!("remove_clip {} from {}", clip_id, track_id))
        }
        Op::SplitClip {
            track_id,
            clip_id,
            at,
            right_clip_id,
        } => {
            let sequence = first_sequence_mut(project)?;
            if sequence
                .tracks
                .iter()
                .any(|track| track.clips.iter().any(|clip| &clip.id == right_clip_id))
            {
                return Err(OpError::DuplicateClip(right_clip_id.clone()));
            }
            let track = track_mut(sequence, track_id)?;
            let position = track
                .clips
                .iter()
                .position(|clip| &clip.id == clip_id)
                .ok_or_else(|| OpError::ClipNotFound(clip_id.clone()))?;
            let original = track.clips[position].clone();
            if *at <= original.start || *at >= original.end() {
                return Err(OpError::InvalidSplit {
                    clip: clip_id.clone(),
                    at: at.0,
                    start: original.start.0,
                    end: original.end().0,
                });
            }
            let left_duration = *at - original.start;
            let right_duration = original.end() - *at;
            let mut left = original.clone();
            left.duration = left_duration;
            left.keyframes = keyframes_for_fragment(&original, Tick::ZERO, left_duration);
            let right_keyframes = keyframes_for_fragment(&original, left_duration, right_duration);
            let mut right = original;
            right.id = right_clip_id.clone();
            right.start = *at;
            right.duration = right_duration;
            right.source_start += left_duration;
            right.keyframes = right_keyframes;
            track.clips[position] = left;
            track.clips.push(right);
            track.sort_clips();
            Ok(format!(
                "split_clip {} at {} -> {}",
                clip_id, at.0, right_clip_id
            ))
        }
        Op::TrimClip {
            track_id,
            clip_id,
            start,
            duration,
            source_start,
        } => {
            if *duration <= Tick::ZERO {
                return Err(ModelError::InvalidClipDuration(clip_id.clone(), duration.0).into());
            }
            if *start < Tick::ZERO {
                return Err(ModelError::NegativeClipStart(clip_id.clone(), start.0).into());
            }
            if *source_start < Tick::ZERO {
                return Err(
                    ModelError::NegativeSourceStart(clip_id.clone(), source_start.0).into(),
                );
            }
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let position = track
                .clips
                .iter()
                .position(|clip| &clip.id == clip_id)
                .ok_or_else(|| OpError::ClipNotFound(clip_id.clone()))?;
            let range = TimeRange::from_start_duration(*start, *duration)?;
            if let Some(existing) = track
                .clips
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != position)
                .map(|(_, clip)| clip)
                .find(|clip| clip.timeline_range().overlaps(range))
            {
                return Err(OpError::Overlap {
                    track: track.id.clone(),
                    requested_start: range.start.0,
                    requested_end: range.end.0,
                    existing_clip: existing.id.clone(),
                    existing_start: existing.start.0,
                    existing_end: existing.end().0,
                });
            }
            let clip = &mut track.clips[position];
            clip.start = *start;
            clip.duration = *duration;
            clip.source_start = *source_start;
            let clip_duration = clip.duration;
            clip.keyframes
                .retain(|keyframe| keyframe.time <= clip_duration);
            track.sort_clips();
            Ok(format!("trim_clip {}", clip_id))
        }
        Op::MoveClip {
            clip_id,
            target_track_id,
            start,
            overlap,
        } => {
            let sequence = first_sequence_mut(project)?;
            let target_index = sequence
                .tracks
                .iter()
                .position(|track| &track.id == target_track_id)
                .ok_or_else(|| OpError::TrackNotFound(target_track_id.clone()))?;
            let (source_index, clip_index) = sequence
                .tracks
                .iter()
                .enumerate()
                .find_map(|(track_index, track)| {
                    track
                        .clips
                        .iter()
                        .position(|clip| &clip.id == clip_id)
                        .map(|clip_index| (track_index, clip_index))
                })
                .ok_or_else(|| OpError::ClipNotFound(clip_id.clone()))?;
            let mut clip = sequence.tracks[source_index].clips.remove(clip_index);
            clip.start = *start;
            insert_with_policy(&mut sequence.tracks[target_index], clip, *overlap)?;
            Ok(format!("move_clip {} to {}", clip_id, target_track_id))
        }
        Op::AddEffect {
            track_id,
            clip_id,
            effect,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let clip = clip_in_track_mut(track, clip_id)?;
            if clip.effects.iter().any(|existing| existing.id == effect.id) {
                return Err(OpError::DuplicateEffect(effect.id.clone(), clip_id.clone()));
            }
            clip.effects.push(effect.clone());
            Ok(format!("add_effect {} to {}", effect.id, clip_id))
        }
        Op::RemoveEffect {
            track_id,
            clip_id,
            effect_id,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let clip = clip_in_track_mut(track, clip_id)?;
            let position = clip
                .effects
                .iter()
                .position(|effect| &effect.id == effect_id)
                .ok_or_else(|| OpError::EffectNotFound(effect_id.clone(), clip_id.clone()))?;
            clip.effects.remove(position);
            Ok(format!("remove_effect {} from {}", effect_id, clip_id))
        }
        Op::UpdateEffect {
            track_id,
            clip_id,
            effect_id,
            enabled,
            params,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let clip = clip_in_track_mut(track, clip_id)?;
            let effect = clip
                .effects
                .iter_mut()
                .find(|effect| &effect.id == effect_id)
                .ok_or_else(|| OpError::EffectNotFound(effect_id.clone(), clip_id.clone()))?;
            if let Some(enabled) = enabled {
                effect.enabled = *enabled;
            }
            if let Some(params) = params {
                effect.params = params.clone();
            }
            Ok(format!("update_effect {} on {}", effect_id, clip_id))
        }
        Op::AddKeyframe {
            track_id,
            clip_id,
            keyframe,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let clip = clip_in_track_mut(track, clip_id)?;
            if clip
                .keyframes
                .iter()
                .any(|existing| existing.id == keyframe.id)
            {
                return Err(OpError::DuplicateKeyframe(
                    keyframe.id.clone(),
                    clip_id.clone(),
                ));
            }
            if keyframe.time < Tick::ZERO {
                return Err(ModelError::NegativeKeyframeTime {
                    clip: clip_id.clone(),
                    keyframe: keyframe.id.clone(),
                    time: keyframe.time.0,
                }
                .into());
            }
            if keyframe.time > clip.duration {
                return Err(ModelError::KeyframeOutOfRange {
                    clip: clip_id.clone(),
                    keyframe: keyframe.id.clone(),
                    duration: clip.duration.0,
                }
                .into());
            }
            clip.keyframes.push(keyframe.clone());
            clip.keyframes
                .sort_by(|a, b| a.time.cmp(&b.time).then_with(|| a.id.cmp(&b.id)));
            Ok(format!("add_keyframe {} to {}", keyframe.id, clip_id))
        }
        Op::RemoveKeyframe {
            track_id,
            clip_id,
            keyframe_id,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let clip = clip_in_track_mut(track, clip_id)?;
            let position = clip
                .keyframes
                .iter()
                .position(|keyframe| &keyframe.id == keyframe_id)
                .ok_or_else(|| OpError::KeyframeNotFound(keyframe_id.clone(), clip_id.clone()))?;
            clip.keyframes.remove(position);
            Ok(format!("remove_keyframe {} from {}", keyframe_id, clip_id))
        }
        Op::UpdateKeyframe {
            track_id,
            clip_id,
            keyframe_id,
            value,
            time,
            interpolation,
            bezier,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let clip = clip_in_track_mut(track, clip_id)?;
            if *time < Tick::ZERO {
                return Err(ModelError::NegativeKeyframeTime {
                    clip: clip_id.clone(),
                    keyframe: keyframe_id.clone(),
                    time: time.0,
                }
                .into());
            }
            if *time > clip.duration {
                return Err(ModelError::KeyframeOutOfRange {
                    clip: clip_id.clone(),
                    keyframe: keyframe_id.clone(),
                    duration: clip.duration.0,
                }
                .into());
            }
            let keyframe = clip
                .keyframes
                .iter_mut()
                .find(|keyframe| &keyframe.id == keyframe_id)
                .ok_or_else(|| OpError::KeyframeNotFound(keyframe_id.clone(), clip_id.clone()))?;
            keyframe.value = *value;
            keyframe.time = *time;
            keyframe.interpolation = *interpolation;
            keyframe.bezier = *bezier;
            clip.keyframes
                .sort_by(|a, b| a.time.cmp(&b.time).then_with(|| a.id.cmp(&b.id)));
            Ok(format!("update_keyframe {} on {}", keyframe_id, clip_id))
        }
        Op::AddCaption { caption } => {
            if caption.range.duration() <= Tick::ZERO {
                return Err(ModelError::InvalidCaptionRange(caption.id.clone()).into());
            }
            if project
                .captions
                .iter()
                .any(|existing| existing.id == caption.id)
            {
                return Err(OpError::DuplicateCaption(caption.id.clone()));
            }
            project.captions.push(caption.clone());
            Ok(format!("add_caption {}", caption.id))
        }
        Op::RemoveCaption { caption_id } => {
            let position = project
                .captions
                .iter()
                .position(|caption| &caption.id == caption_id)
                .ok_or_else(|| OpError::CaptionNotFound(caption_id.clone()))?;
            project.captions.remove(position);
            Ok(format!("remove_caption {caption_id}"))
        }
        Op::SetTrackEnabled { track_id, enabled } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            track.enabled = *enabled;
            Ok(format!("set_track_enabled {} {}", track_id, enabled))
        }
        Op::SetTrackAudio {
            track_id,
            muted,
            solo,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            if let Some(muted) = muted {
                track.muted = *muted;
            }
            if let Some(solo) = solo {
                track.solo = *solo;
            }
            Ok(format!("set_track_audio {track_id}"))
        }
        Op::SetBrandKit { kit } => {
            project.brand_kit = Some(kit.clone());
            Ok(format!("set_brand_kit {}", kit.name))
        }
        Op::ClearBrandKit => {
            project.brand_kit = None;
            Ok("clear_brand_kit".to_owned())
        }
        Op::AddReviewNote { note } => {
            if project
                .review_notes
                .iter()
                .any(|existing| existing.id == note.id)
            {
                return Err(OpError::DuplicateReviewNote(note.id.clone()));
            }
            project.review_notes.push(note.clone());
            Ok(format!("add_review_note {}", note.id))
        }
        Op::ResolveReviewNote {
            note_id,
            resolution,
        } => {
            let note = project
                .review_notes
                .iter_mut()
                .find(|note| &note.id == note_id)
                .ok_or_else(|| OpError::ReviewNoteNotFound(note_id.clone()))?;
            note.resolved = true;
            note.resolution = resolution.clone();
            Ok(format!("resolve_review_note {note_id}"))
        }
        Op::RemoveReviewNote { note_id } => {
            let position = project
                .review_notes
                .iter()
                .position(|note| &note.id == note_id)
                .ok_or_else(|| OpError::ReviewNoteNotFound(note_id.clone()))?;
            project.review_notes.remove(position);
            Ok(format!("remove_review_note {note_id}"))
        }
        Op::AddFutureRule { rule } => {
            if project
                .future_rules
                .iter()
                .any(|existing| existing.id == rule.id)
            {
                return Err(OpError::DuplicateFutureRule(rule.id.clone()));
            }
            project.future_rules.push(rule.clone());
            Ok(format!("add_future_rule {}", rule.id))
        }
        Op::RemoveFutureRule { rule_id } => {
            let position = project
                .future_rules
                .iter()
                .position(|rule| &rule.id == rule_id)
                .ok_or_else(|| OpError::FutureRuleNotFound(rule_id.clone()))?;
            project.future_rules.remove(position);
            Ok(format!("remove_future_rule {rule_id}"))
        }
        Op::AddReference { reference } => {
            if project
                .taste
                .references
                .iter()
                .any(|existing| existing.id == reference.id)
            {
                return Err(OpError::DuplicateReference(reference.id.clone()));
            }
            project.taste.references.push(reference.clone());
            Ok(format!("add_reference {}", reference.id))
        }
        Op::RateReference {
            reference_id,
            rating,
            summary,
        } => {
            let reference = project
                .taste
                .references
                .iter_mut()
                .find(|reference| &reference.id == reference_id)
                .ok_or_else(|| OpError::ReferenceNotFound(reference_id.clone()))?;
            if let Some(rating) = rating {
                if !(1..=5).contains(rating) {
                    return Err(OpError::InvalidReferenceRating(
                        reference_id.clone(),
                        *rating,
                    ));
                }
                reference.rating = Some(*rating);
            } else {
                reference.rating = None;
            }
            if let Some(summary) = summary {
                reference.summary = summary.clone();
            }
            Ok(format!("rate_reference {reference_id}"))
        }
        Op::RemoveReference { reference_id } => {
            let position = project
                .taste
                .references
                .iter()
                .position(|reference| &reference.id == reference_id)
                .ok_or_else(|| OpError::ReferenceNotFound(reference_id.clone()))?;
            project.taste.references.remove(position);
            Ok(format!("remove_reference {reference_id}"))
        }
        Op::SetTasteSummary { summary } => {
            project.taste.summary = summary.clone();
            Ok("set_taste_summary".to_owned())
        }
        Op::SetClipRegenLock { clip_id, locked } => {
            let clip = project
                .find_clip_mut(clip_id)
                .ok_or_else(|| OpError::ClipNotFound(clip_id.clone()))?;
            clip.regen_locked = *locked;
            Ok(format!("set_clip_regen_lock {} {}", clip_id, locked))
        }
        Op::AddTransition {
            track_id,
            transition,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            if track
                .transitions
                .iter()
                .any(|existing| existing.id == transition.id)
            {
                return Err(OpError::DuplicateTransition(
                    transition.id.clone(),
                    track_id.clone(),
                ));
            }
            if transition.duration <= Tick::ZERO {
                return Err(ModelError::InvalidTransition(
                    transition.id.clone(),
                    track_id.clone(),
                    "duration must be positive".into(),
                )
                .into());
            }
            if transition.at < Tick::ZERO {
                return Err(ModelError::InvalidTransition(
                    transition.id.clone(),
                    track_id.clone(),
                    "time must not be negative".into(),
                )
                .into());
            }
            track.transitions.push(transition.clone());
            track
                .transitions
                .sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
            Ok(format!("add_transition {} on {}", transition.id, track_id))
        }
        Op::RemoveTransition {
            track_id,
            transition_id,
        } => {
            let sequence = first_sequence_mut(project)?;
            let track = track_mut(sequence, track_id)?;
            let position = track
                .transitions
                .iter()
                .position(|transition| &transition.id == transition_id)
                .ok_or_else(|| {
                    OpError::TransitionNotFound(transition_id.clone(), track_id.clone())
                })?;
            track.transitions.remove(position);
            Ok(format!("remove_transition {transition_id} from {track_id}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_model::{AssetKind, Interpolation, Params, Resolution, SequenceId, TrackKind};
    use chamfer_time::{FrameRate, TimeRange};

    fn secs(value: i64) -> Tick {
        Tick::from_seconds(value).unwrap()
    }

    fn project() -> Project {
        Project::new("Ops Test")
    }

    fn clip(id: &str, start: i64, duration: i64) -> Clip {
        Clip::new(ClipId::new(id), id, secs(start), secs(duration))
    }

    fn add_clip_op(track: &str, clip: Clip, overlap: OverlapPolicy) -> Op {
        Op::AddClip {
            track_id: TrackId::new(track),
            clip,
            overlap,
        }
    }

    fn engine() -> Engine {
        Engine::new(project()).unwrap()
    }

    #[test]
    fn apply_add_split_trim_and_inspect() {
        let mut engine = engine();
        let batch = OpBatch::new(
            0,
            vec![
                add_clip_op("V1", clip("clip-1", 0, 10), OverlapPolicy::Reject),
                Op::SplitClip {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    at: secs(4),
                    right_clip_id: ClipId::new("clip-2"),
                },
                Op::TrimClip {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    start: secs(1),
                    duration: secs(2),
                    source_start: secs(1),
                },
            ],
        );
        let receipt = engine.apply(batch).unwrap();
        assert_eq!(receipt.action, ActionKind::Apply);
        assert_eq!(receipt.base_revision, 0);
        assert_eq!(receipt.revision, 1);
        assert_eq!(receipt.applied_ops, 3);
        assert_eq!(engine.revision(), 1);

        let track = engine.project().find_track("V1").unwrap();
        assert_eq!(track.clips.len(), 2);
        assert_eq!(track.clips[0].id, ClipId::new("clip-1"));
        assert_eq!(track.clips[0].start, secs(1));
        assert_eq!(track.clips[0].duration, secs(2));
        assert_eq!(track.clips[0].source_start, secs(1));
        assert_eq!(track.clips[1].id, ClipId::new("clip-2"));
        assert_eq!(track.clips[1].start, secs(4));
        assert_eq!(track.clips[1].duration, secs(6));
        assert_eq!(track.clips[1].source_start, secs(4));
        assert!(track.is_sorted_and_disjoint());
    }

    #[test]
    fn apply_asset_effect_keyframe_caption_and_track_ops() {
        let mut engine = engine();
        let asset = Asset {
            id: AssetId::new("asset-1"),
            name: "a.mp4".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            duration: secs(30),
            frame_rate: Some(FrameRate::FPS_30),
            width: Some(1920),
            height: Some(1080),
            sample_rate: Some(chamfer_time::SampleRate::HZ_48_000),
            channels: Some(2),
            size_bytes: Some(12),
        };
        let mut with_asset = clip("clip-1", 0, 5);
        with_asset.asset_id = Some(AssetId::new("asset-1"));
        let effect = Effect::new(EffectId::new("fx-1"), "brightness");
        let keyframe = Keyframe::new(KeyframeId::new("kf-1"), "opacity", secs(1), 0.5);
        let caption = Caption::new(
            CaptionId::new("cap-1"),
            "Hi",
            TimeRange::new(secs(1), secs(3)).unwrap(),
        )
        .unwrap();
        let batch = OpBatch::new(
            0,
            vec![
                Op::AddAsset {
                    asset: asset.clone(),
                },
                add_clip_op("V1", with_asset, OverlapPolicy::Reject),
                Op::AddEffect {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    effect: effect.clone(),
                },
                Op::AddKeyframe {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    keyframe: keyframe.clone(),
                },
                Op::AddCaption {
                    caption: caption.clone(),
                },
                Op::SetTrackEnabled {
                    track_id: TrackId::new("A1"),
                    enabled: false,
                },
            ],
        );
        engine.apply(batch).unwrap();
        let project = engine.project();
        assert_eq!(project.assets, vec![asset]);
        assert_eq!(project.captions, vec![caption]);
        let track = project.find_track("V1").unwrap();
        assert_eq!(track.clips[0].effects, vec![effect]);
        assert_eq!(track.clips[0].keyframes, vec![keyframe]);
        assert!(!project.find_track("A1").unwrap().enabled);

        // Removing an asset in use is rejected and rolled back.
        let before = engine.project().clone();
        let err = engine
            .apply(OpBatch::new(
                1,
                vec![Op::RemoveAsset {
                    asset_id: AssetId::new("asset-1"),
                }],
            ))
            .unwrap_err();
        assert_eq!(err, OpError::AssetInUse(AssetId::new("asset-1")));
        assert_eq!(engine.project(), &before);
        assert_eq!(engine.revision(), 1);

        // Removing the effect, keyframe, caption, and then asset works.
        engine
            .apply(OpBatch::new(
                1,
                vec![
                    Op::RemoveEffect {
                        track_id: TrackId::new("V1"),
                        clip_id: ClipId::new("clip-1"),
                        effect_id: EffectId::new("fx-1"),
                    },
                    Op::RemoveKeyframe {
                        track_id: TrackId::new("V1"),
                        clip_id: ClipId::new("clip-1"),
                        keyframe_id: KeyframeId::new("kf-1"),
                    },
                    Op::RemoveCaption {
                        caption_id: CaptionId::new("cap-1"),
                    },
                ],
            ))
            .unwrap();
        engine
            .apply(OpBatch::new(
                2,
                vec![
                    Op::RemoveClip {
                        track_id: TrackId::new("V1"),
                        clip_id: ClipId::new("clip-1"),
                    },
                    Op::RemoveAsset {
                        asset_id: AssetId::new("asset-1"),
                    },
                ],
            ))
            .unwrap();
        assert!(engine.project().assets.is_empty());
        assert!(engine.project().captions.is_empty());
    }

    #[test]
    fn invalid_batch_rolls_back_atomically() {
        let mut engine = engine();
        let before = engine.project().clone();
        let batch = OpBatch::new(
            0,
            vec![
                add_clip_op("V1", clip("clip-1", 0, 5), OverlapPolicy::Reject),
                // Second clip overlaps -> reject, whole batch must roll back.
                add_clip_op("V1", clip("clip-2", 4, 5), OverlapPolicy::Reject),
            ],
        );
        let err = engine.apply(batch).unwrap_err();
        assert!(matches!(err, OpError::Overlap { .. }));
        assert_eq!(engine.project(), &before);
        assert_eq!(engine.revision(), 0);
        assert!(engine.undo_stack().is_empty());
        assert!(engine.redo_stack().is_empty());

        // Model-level failure also rolls back.
        let batch = OpBatch::new(
            0,
            vec![
                add_clip_op("V1", clip("clip-1", 0, 5), OverlapPolicy::Reject),
                Op::AddClip {
                    track_id: TrackId::new("V1"),
                    clip: Clip::new(ClipId::new("clip-2"), "bad", secs(10), Tick::ZERO),
                    overlap: OverlapPolicy::Reject,
                },
            ],
        );
        assert!(engine.apply(batch).is_err());
        assert_eq!(engine.project(), &before);
        assert_eq!(engine.revision(), 0);
    }

    #[test]
    fn stale_revision_is_rejected_with_structured_details() {
        let mut engine = engine();
        engine
            .apply(OpBatch::new(
                0,
                vec![add_clip_op(
                    "V1",
                    clip("clip-1", 0, 5),
                    OverlapPolicy::Reject,
                )],
            ))
            .unwrap();
        let before = engine.project().clone();
        let err = engine
            .apply(OpBatch::new(
                0,
                vec![add_clip_op(
                    "V1",
                    clip("clip-2", 5, 5),
                    OverlapPolicy::Reject,
                )],
            ))
            .unwrap_err();
        assert_eq!(
            err,
            OpError::StaleRevision {
                expected: 1,
                provided: 0
            }
        );
        assert_eq!(engine.project(), &before);
        assert_eq!(engine.revision(), 1);
    }

    #[test]
    fn inverse_restores_prior_state_for_undo_and_redo() {
        let mut engine = engine();
        let initial = engine.project().clone();
        let batch1 = OpBatch::new(
            0,
            vec![
                add_clip_op("V1", clip("clip-1", 0, 10), OverlapPolicy::Reject),
                Op::AddEffect {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    effect: Effect::new(EffectId::new("fx-1"), "blur"),
                },
            ],
        );
        engine.apply(batch1).unwrap();
        let after1 = engine.project().clone();
        let batch2 = OpBatch::new(
            1,
            vec![
                Op::SplitClip {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    at: secs(3),
                    right_clip_id: ClipId::new("clip-2"),
                },
                Op::TrimClip {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-2"),
                    start: secs(4),
                    duration: secs(2),
                    source_start: secs(4),
                },
            ],
        );
        engine.apply(batch2).unwrap();
        let after2 = engine.project().clone();

        let undo2 = engine.undo().unwrap();
        assert_eq!(undo2.action, ActionKind::Undo);
        assert_eq!(undo2.revision, 3);
        assert_eq!(engine.project(), &after1);
        let undo1 = engine.undo().unwrap();
        assert_eq!(undo1.revision, 4);
        assert_eq!(engine.project(), &initial);
        assert_eq!(engine.undo().unwrap_err(), OpError::NothingToUndo);

        let redo1 = engine.redo().unwrap();
        assert_eq!(redo1.action, ActionKind::Redo);
        assert_eq!(redo1.revision, 5);
        assert_eq!(engine.project(), &after1);
        let redo2 = engine.redo().unwrap();
        assert_eq!(redo2.revision, 6);
        assert_eq!(engine.project(), &after2);
        assert_eq!(engine.redo().unwrap_err(), OpError::NothingToRedo);

        // A fresh apply clears the redo stack.
        engine.undo().unwrap();
        assert!(engine.can_redo());
        engine
            .apply(OpBatch::new(
                engine.revision(),
                vec![Op::SetTrackEnabled {
                    track_id: TrackId::new("V1"),
                    enabled: false,
                }],
            ))
            .unwrap();
        assert!(!engine.can_redo());
    }

    #[test]
    fn schema_v3_metadata_ops_apply_and_undo() {
        let mut engine = engine();
        engine
            .apply(OpBatch::new(
                0,
                vec![add_clip_op(
                    "V1",
                    clip("clip-1", 0, 4),
                    OverlapPolicy::Reject,
                )],
            ))
            .unwrap();
        let with_clip = engine.project().clone();
        let batch = OpBatch::new(
            engine.revision(),
            vec![
                Op::SetBrandKit {
                    kit: BrandKit {
                        name: "Studio".into(),
                        palette: vec!["#ffcc00".into()],
                        caption_style: Some("karaoke".into()),
                        ..BrandKit::default()
                    },
                },
                Op::AddReviewNote {
                    note: ReviewNote {
                        id: ReviewNoteId::new("note-1"),
                        author: "Alex".into(),
                        text: "Trim the intro".into(),
                        at: Some(secs(1)),
                        clip_id: Some(ClipId::new("clip-1")),
                        resolved: false,
                        resolution: None,
                    },
                },
                Op::ResolveReviewNote {
                    note_id: ReviewNoteId::new("note-1"),
                    resolution: Some("Cut to two seconds".into()),
                },
                Op::AddFutureRule {
                    rule: FutureRule {
                        id: FutureRuleId::new("rule-1"),
                        text: "Keep captions short".into(),
                        active: true,
                    },
                },
                Op::AddReference {
                    reference: ReferenceItem {
                        id: ReferenceId::new("ref-1"),
                        title: "Hook example".into(),
                        source: "https://example.com/video".into(),
                        kind: Some("url".into()),
                        tags: vec!["hook".into()],
                        rating: None,
                        summary: String::new(),
                        metadata: Params::default(),
                    },
                },
                Op::RateReference {
                    reference_id: ReferenceId::new("ref-1"),
                    rating: Some(5),
                    summary: Some("Fast first frame".into()),
                },
                Op::SetTasteSummary {
                    summary: "Punchy hooks".into(),
                },
                Op::SetClipRegenLock {
                    clip_id: ClipId::new("clip-1"),
                    locked: true,
                },
            ],
        );
        engine.apply(batch).unwrap();
        let after = engine.project().clone();
        assert_eq!(after.brand_kit.as_ref().unwrap().name, "Studio");
        assert!(after.review_notes[0].resolved);
        assert_eq!(
            after.review_notes[0].resolution.as_deref(),
            Some("Cut to two seconds")
        );
        assert_eq!(after.future_rules.len(), 1);
        assert_eq!(after.taste.references[0].rating, Some(5));
        assert_eq!(after.taste.summary, "Punchy hooks");
        assert!(after.sequence().unwrap().tracks[0].clips[0].regen_locked);
        assert_eq!(engine.undo().unwrap().action, ActionKind::Undo);
        assert_eq!(engine.project(), &with_clip);
        assert_eq!(engine.redo().unwrap().action, ActionKind::Redo);
        assert_eq!(engine.project(), &after);

        let removals = OpBatch::new(
            engine.revision(),
            vec![
                Op::ClearBrandKit,
                Op::RemoveReviewNote {
                    note_id: ReviewNoteId::new("note-1"),
                },
                Op::RemoveFutureRule {
                    rule_id: FutureRuleId::new("rule-1"),
                },
                Op::RemoveReference {
                    reference_id: ReferenceId::new("ref-1"),
                },
                Op::SetClipRegenLock {
                    clip_id: ClipId::new("clip-1"),
                    locked: false,
                },
            ],
        );
        engine.apply(removals).unwrap();
        let cleared = engine.project().clone();
        assert!(cleared.brand_kit.is_none());
        assert!(cleared.review_notes.is_empty());
        assert!(cleared.future_rules.is_empty());
        assert!(cleared.taste.references.is_empty());
        assert_eq!(cleared.taste.summary, "Punchy hooks");
        assert!(!cleared.sequence().unwrap().tracks[0].clips[0].regen_locked);
        assert_eq!(engine.undo().unwrap().action, ActionKind::Undo);
        assert_eq!(engine.project(), &after);
    }

    #[test]
    fn standalone_apply_batch_and_validate_batch() {
        let mut project = project();
        let batch = OpBatch::new(
            0,
            vec![add_clip_op(
                "V1",
                clip("clip-1", 0, 5),
                OverlapPolicy::Reject,
            )],
        );
        validate_batch(&project, &batch).unwrap();
        assert!(project.find_track("V1").unwrap().clips.is_empty());
        let receipt = apply_batch(&mut project, &batch).unwrap();
        assert_eq!(receipt.revision, 1);
        assert_eq!(project.find_track("V1").unwrap().clips.len(), 1);

        let before = project.clone();
        let bad = OpBatch::new(
            1,
            vec![
                add_clip_op("V1", clip("clip-2", 6, 2), OverlapPolicy::Reject),
                Op::RemoveClip {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("missing"),
                },
            ],
        );
        assert!(validate_batch(&project, &bad).is_err());
        assert!(apply_batch(&mut project, &bad).is_err());
        assert_eq!(project, before);
    }

    #[test]
    fn move_clip_between_tracks_and_undo() {
        let mut engine = engine();
        engine
            .apply(OpBatch::new(
                0,
                vec![
                    add_clip_op("V1", clip("clip-1", 0, 5), OverlapPolicy::Reject),
                    add_clip_op("A1", clip("clip-a", 0, 5), OverlapPolicy::Reject),
                ],
            ))
            .unwrap();
        let before = engine.project().clone();
        engine
            .apply(OpBatch::new(
                1,
                vec![Op::MoveClip {
                    clip_id: ClipId::new("clip-1"),
                    target_track_id: TrackId::new("A1"),
                    start: secs(10),
                    overlap: OverlapPolicy::Reject,
                }],
            ))
            .unwrap();
        assert!(engine.project().find_track("V1").unwrap().clips.is_empty());
        let a1 = engine.project().find_track("A1").unwrap();
        assert_eq!(a1.clips.len(), 2);
        assert_eq!(a1.clips[1].start, secs(10));
        engine.undo().unwrap();
        assert_eq!(engine.project(), &before);
    }

    #[test]
    fn serde_round_trip_for_op_batch_receipt() {
        let batch = OpBatch::new(
            0,
            vec![
                Op::AddClip {
                    track_id: TrackId::new("V1"),
                    clip: clip("clip-1", 0, 5),
                    overlap: OverlapPolicy::Push,
                },
                Op::TrimClip {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    start: secs(1),
                    duration: secs(2),
                    source_start: secs(1),
                },
                Op::SetTrackEnabled {
                    track_id: TrackId::new("V1"),
                    enabled: true,
                },
            ],
        );
        let json = serde_json::to_string(&batch).unwrap();
        let decoded: OpBatch = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, batch);
        let receipt = Receipt {
            action: ActionKind::Apply,
            base_revision: 0,
            revision: 1,
            applied_ops: 3,
            summary: vec!["a".into()],
        };
        let decoded: Receipt =
            serde_json::from_str(&serde_json::to_string(&receipt).unwrap()).unwrap();
        assert_eq!(decoded, receipt);
        assert_eq!(
            OverlapPolicy::SplitAndInsert.to_string(),
            "split_and_insert"
        );
        assert_eq!(
            "split_and_insert".parse::<OverlapPolicy>().unwrap(),
            OverlapPolicy::SplitAndInsert
        );
        assert!("bogus".parse::<OverlapPolicy>().is_err());
    }

    #[test]
    fn split_and_trim_reject_invalid_ranges() {
        let mut engine = engine();
        engine
            .apply(OpBatch::new(
                0,
                vec![add_clip_op(
                    "V1",
                    clip("clip-1", 0, 5),
                    OverlapPolicy::Reject,
                )],
            ))
            .unwrap();
        for at in [secs(0), secs(5), secs(9)] {
            let err = engine
                .apply(OpBatch::new(
                    1,
                    vec![Op::SplitClip {
                        track_id: TrackId::new("V1"),
                        clip_id: ClipId::new("clip-1"),
                        at,
                        right_clip_id: ClipId::new("clip-2"),
                    }],
                ))
                .unwrap_err();
            assert!(matches!(err, OpError::InvalidSplit { .. }));
        }
        // Duplicate right id is rejected.
        engine
            .apply(OpBatch::new(
                1,
                vec![add_clip_op(
                    "V1",
                    clip("clip-2", 5, 1),
                    OverlapPolicy::Reject,
                )],
            ))
            .unwrap();
        let err = engine
            .apply(OpBatch::new(
                2,
                vec![Op::SplitClip {
                    track_id: TrackId::new("V1"),
                    clip_id: ClipId::new("clip-1"),
                    at: secs(2),
                    right_clip_id: ClipId::new("clip-2"),
                }],
            ))
            .unwrap_err();
        assert_eq!(err, OpError::DuplicateClip(ClipId::new("clip-2")));

        // Unknown track and clip errors.
        let err = engine
            .apply(OpBatch::new(
                2,
                vec![Op::RemoveClip {
                    track_id: TrackId::new("V9"),
                    clip_id: ClipId::new("clip-1"),
                }],
            ))
            .unwrap_err();
        assert_eq!(err, OpError::TrackNotFound(TrackId::new("V9")));
    }

    #[test]
    fn custom_sequence_and_resolution_can_be_engine_document() {
        let mut project = Project::new_with_rate(
            "Custom",
            FrameRate::FPS_23_976,
            Resolution {
                width: 1080,
                height: 1920,
            },
        );
        let seq = project.sequence().unwrap();
        assert_eq!(seq.id, SequenceId::new("seq-1"));
        assert_eq!(seq.frame_rate, FrameRate::FPS_23_976);
        let mut track = Track::new(TrackId::new("T2"), "T2", TrackKind::Caption);
        track
            .clips
            .push(Clip::new(ClipId::new("clip-1"), "c", secs(0), secs(1)));
        let mut caption = Caption::new(
            CaptionId::new("cap-1"),
            "hi",
            TimeRange::new(secs(0), secs(1)).unwrap(),
        )
        .unwrap();
        caption.style = Params::new();
        let _ = Interpolation::Hold;
        project.sequence_mut().unwrap().tracks.push(track);
        project.validate().unwrap();
        let engine = Engine::new(project).unwrap();
        assert_eq!(engine.revision(), 0);
    }

    // ------------------------------------------------------------ M0-06 policies

    fn policy_engine_with(initial: Vec<Clip>) -> Engine {
        let mut engine = engine();
        if !initial.is_empty() {
            let ops = initial
                .into_iter()
                .map(|c| add_clip_op("V1", c, OverlapPolicy::Reject))
                .collect();
            engine.apply(OpBatch::new(0, ops)).unwrap();
        }
        engine
    }

    fn apply_one(
        engine: &mut Engine,
        clip: Clip,
        policy: OverlapPolicy,
    ) -> Result<Receipt, OpError> {
        let revision = engine.revision();
        engine.apply(OpBatch::new(
            revision,
            vec![add_clip_op("V1", clip, policy)],
        ))
    }

    #[test]
    fn policy_reject_refuses_overlap_and_keeps_invariants() {
        let mut engine = policy_engine_with(vec![clip("a", 0, 10), clip("b", 12, 4)]);
        let before = engine.project().clone();
        let err = apply_one(&mut engine, clip("new", 5, 3), OverlapPolicy::Reject).unwrap_err();
        assert!(matches!(err, OpError::Overlap { .. }));
        assert_eq!(engine.project(), &before);
        // Non-overlapping add succeeds.
        apply_one(&mut engine, clip("new", 16, 3), OverlapPolicy::Reject).unwrap();
        engine.project().validate().unwrap();
        assert!(engine
            .project()
            .find_track("V1")
            .unwrap()
            .is_sorted_and_disjoint());
    }

    #[test]
    fn policy_override_trims_splits_and_removes_covered_clips() {
        let mut engine = policy_engine_with(vec![clip("a", 0, 10), clip("b", 12, 4)]);
        let before = engine.project().clone();
        // New clip [4,14): splits a (left [0,4), right [14,16)? a ends 10 so right none;
        // a is [0,10) -> left [0,4) only), fully covers b [12,16)? no b right [16,16) none,
        // so b fully covered? b is 12..16 and new 4..14 -> right [14,16) survives.
        apply_one(&mut engine, clip("new", 4, 10), OverlapPolicy::Override).unwrap();
        engine.project().validate().unwrap();
        let track = engine.project().find_track("V1").unwrap();
        assert!(track.is_sorted_and_disjoint());
        let clips = &track.clips;
        // a-left [0,4), new [4,14), b-right [14,16)
        assert_eq!(clips.len(), 3);
        assert_eq!(clips[0].id, ClipId::new("a"));
        assert_eq!(clips[0].start, secs(0));
        assert_eq!(clips[0].duration, secs(4));
        assert_eq!(clips[1].id, ClipId::new("new"));
        assert_eq!(clips[1].start, secs(4));
        assert_eq!(clips[1].duration, secs(10));
        assert_eq!(clips[2].id, ClipId::new("b"));
        assert_eq!(clips[2].start, secs(14));
        assert_eq!(clips[2].duration, secs(2));
        // Source in-point of the right fragment advanced by the covered offset (2s).
        assert_eq!(clips[2].source_start, secs(2));
        // Undo restores exact prior state.
        engine.undo().unwrap();
        assert_eq!(engine.project(), &before);

        // Splitting an existing clip in the middle creates a new fragment id.
        let mut engine = policy_engine_with(vec![clip("a", 0, 10)]);
        let before = engine.project().clone();
        apply_one(&mut engine, clip("new", 3, 2), OverlapPolicy::Override).unwrap();
        engine.project().validate().unwrap();
        let clips = &engine.project().find_track("V1").unwrap().clips;
        assert_eq!(clips.len(), 3);
        assert_eq!(clips[0].id, ClipId::new("a"));
        assert_eq!(clips[0].duration, secs(3));
        assert_eq!(clips[1].start, secs(3));
        assert_eq!(clips[1].duration, secs(2));
        assert_eq!(clips[2].start, secs(5));
        assert_eq!(clips[2].duration, secs(5));
        assert_eq!(clips[2].source_start, secs(5));
        engine.undo().unwrap();
        assert_eq!(engine.project(), &before);

        // Fully covering a clip removes it.
        let mut engine = policy_engine_with(vec![clip("a", 2, 3)]);
        apply_one(&mut engine, clip("new", 0, 10), OverlapPolicy::Override).unwrap();
        assert_eq!(engine.project().find_track("V1").unwrap().clips.len(), 1);
        assert_eq!(
            engine.project().find_track("V1").unwrap().clips[0].id,
            ClipId::new("new")
        );
    }

    #[test]
    fn policy_push_shifts_overlapping_and_cascades() {
        let mut engine =
            policy_engine_with(vec![clip("before", 0, 2), clip("a", 2, 3), clip("b", 5, 4)]);
        let before = engine.project().clone();
        // Insert [2,4): pushes a to [4,7), then b (originally 5) pushes to [7,11).
        apply_one(&mut engine, clip("new", 2, 2), OverlapPolicy::Push).unwrap();
        engine.project().validate().unwrap();
        let track = engine.project().find_track("V1").unwrap();
        assert!(track.is_sorted_and_disjoint());
        assert_eq!(track.clips.len(), 4);
        assert_eq!(
            (track.clips[0].id.as_str(), track.clips[0].start.get()),
            ("before", secs(0).get())
        );
        assert_eq!(
            (track.clips[1].id.as_str(), track.clips[1].start.get()),
            ("new", secs(2).get())
        );
        assert_eq!(
            (track.clips[2].id.as_str(), track.clips[2].start.get()),
            ("a", secs(4).get())
        );
        assert_eq!(track.clips[2].duration, secs(3));
        assert_eq!(
            (track.clips[3].id.as_str(), track.clips[3].start.get()),
            ("b", secs(7).get())
        );
        assert_eq!(track.clips[3].duration, secs(4));
        engine.undo().unwrap();
        assert_eq!(engine.project(), &before);
    }

    #[test]
    fn policy_split_and_insert_splits_crossing_clip_and_ripples() {
        let mut engine = policy_engine_with(vec![clip("a", 0, 10), clip("b", 12, 3)]);
        let before = engine.project().clone();
        // Insert [4,6): splits a at 4 into [0,4) + [10,14), shifts b [12,15) -> [16,19).
        apply_one(
            &mut engine,
            clip("new", 4, 2),
            OverlapPolicy::SplitAndInsert,
        )
        .unwrap();
        engine.project().validate().unwrap();
        let track = engine.project().find_track("V1").unwrap();
        assert!(track.is_sorted_and_disjoint());
        assert_eq!(track.clips.len(), 4);
        assert_eq!(track.clips[0].id, ClipId::new("a"));
        assert_eq!(track.clips[0].start, secs(0));
        assert_eq!(track.clips[0].duration, secs(4));
        assert_eq!(track.clips[1].id, ClipId::new("new"));
        assert_eq!(track.clips[1].start, secs(4));
        assert_eq!(track.clips[1].duration, secs(2));
        let right = &track.clips[2];
        assert_eq!(right.start, secs(6));
        assert_eq!(right.duration, secs(6));
        assert_eq!(right.source_start, secs(4));
        assert_eq!(track.clips[3].id, ClipId::new("b"));
        assert_eq!(track.clips[3].start, secs(14));
        assert_eq!(track.clips[3].duration, secs(3));
        engine.undo().unwrap();
        assert_eq!(engine.project(), &before);
    }

    #[test]
    fn policy_fit_truncates_and_rejects_no_space() {
        let mut engine = policy_engine_with(vec![clip("a", 0, 4), clip("b", 10, 3)]);
        let before = engine.project().clone();
        // Fit [5,15) before b at 10 -> duration becomes 5.
        apply_one(&mut engine, clip("new", 5, 10), OverlapPolicy::Fit).unwrap();
        engine.project().validate().unwrap();
        let track = engine.project().find_track("V1").unwrap();
        assert!(track.is_sorted_and_disjoint());
        let fitted = track.clip(&ClipId::new("new")).unwrap();
        assert_eq!(fitted.start, secs(5));
        assert_eq!(fitted.duration, secs(5));
        engine.undo().unwrap();
        assert_eq!(engine.project(), &before);

        // No room when start touches the next clip.
        let err = apply_one(&mut engine, clip("bad", 10, 2), OverlapPolicy::Fit).unwrap_err();
        assert!(matches!(err, OpError::FitNoSpace { .. }));
        // No room when start is inside an existing clip.
        let err = apply_one(&mut engine, clip("bad", 1, 2), OverlapPolicy::Fit).unwrap_err();
        assert!(matches!(err, OpError::FitNoSpace { .. }));
        // Fits exactly in a gap.
        apply_one(&mut engine, clip("gap", 4, 6), OverlapPolicy::Fit).unwrap();
        engine.project().validate().unwrap();
        assert_eq!(
            engine
                .project()
                .find_track("V1")
                .unwrap()
                .clip(&ClipId::new("gap"))
                .unwrap()
                .duration,
            secs(6)
        );
    }

    #[test]
    fn every_policy_preserves_invariants_with_random_insertions() {
        let policies = [
            OverlapPolicy::Reject,
            OverlapPolicy::Override,
            OverlapPolicy::Push,
            OverlapPolicy::SplitAndInsert,
            OverlapPolicy::Fit,
        ];
        for (index, policy) in policies.into_iter().enumerate() {
            let mut engine = engine();
            for step in 0..25i64 {
                let start = (step * 7 + index as i64 * 3) % 40;
                let duration = (step % 5) + 1;
                let id = format!("c-{index}-{step}");
                let _ = apply_one(&mut engine, clip(&id, start, duration), policy);
                engine.project().validate().unwrap();
                for track in &engine.project().sequence().unwrap().tracks {
                    assert!(
                        track.is_sorted_and_disjoint(),
                        "policy {policy} broke track"
                    );
                }
            }
            // Unwind everything back to the empty project.
            while engine.can_undo() {
                engine.undo().unwrap();
                engine.project().validate().unwrap();
            }
            assert!(engine.project().find_track("V1").unwrap().clips.is_empty());
        }
    }
}
