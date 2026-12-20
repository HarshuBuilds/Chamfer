//! Pure timeline-edit helpers: turn UI interactions into typed [`Op`]s.
//!
//! Nothing in this module mutates a [`Project`]. Callers submit the returned
//! ops to the one command bus through the UI backend, so every interaction is
//! atomic, attributed, and undoable.

use chamfer_model::{
    AssetId, Caption, CaptionId, Clip, ClipId, Effect, EffectId, Interpolation, Keyframe,
    KeyframeId, Params, Project, TrackId, TrackKind,
};
use chamfer_ops::{Op, OverlapPolicy};
use chamfer_time::{Tick, TimeRange, TICKS_PER_SECOND};
use serde_json::{json, Value};

/// Edge of a clip being trimmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimEdge {
    In,
    Out,
}

/// Convert seconds (UI boundary) into exact ticks.
#[must_use]
pub fn secs(value: f64) -> Tick {
    Tick((value * TICKS_PER_SECOND as f64).round() as i64)
}

/// Convert ticks into seconds for painting only.
#[must_use]
pub fn seconds(tick: Tick) -> f64 {
    tick.0 as f64 / TICKS_PER_SECOND as f64
}

/// Find the track that holds `clip_id`.
#[must_use]
pub fn find_clip_track<'a>(
    project: &'a Project,
    clip_id: &ClipId,
) -> Option<&'a chamfer_model::Track> {
    project.sequence().and_then(|sequence| {
        sequence
            .tracks
            .iter()
            .find(|track| track.clips.iter().any(|clip| &clip.id == clip_id))
    })
}

/// Linked A/V clips: same asset that starts and ends at the same time on
/// another video/audio track (v1 has no explicit link group field).
#[must_use]
pub fn linked_clips(project: &Project, clip_id: &ClipId) -> Vec<(TrackId, ClipId)> {
    let Some(sequence) = project.sequence() else {
        return Vec::new();
    };
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    let Some(asset_id) = &clip.asset_id else {
        return Vec::new();
    };
    let mut linked = Vec::new();
    for other_track in &sequence.tracks {
        if other_track.kind != TrackKind::Video && other_track.kind != TrackKind::Audio {
            continue;
        }
        for other in &other_track.clips {
            if &other.id == clip_id || other_track.id == track.id {
                continue;
            }
            if other.asset_id.as_ref() == Some(asset_id)
                && other.start == clip.start
                && other.duration == clip.duration
            {
                linked.push((other_track.id.clone(), other.id.clone()));
            }
        }
    }
    linked
}

fn unique_id(project: &Project, prefix: &str) -> String {
    let mut counter = 1u32;
    loop {
        let candidate = format!("{prefix}-{counter}");
        let used = project
            .sequences
            .iter()
            .flat_map(|sequence| sequence.tracks.iter())
            .flat_map(|track| track.clips.iter())
            .any(|clip| clip.id.as_str() == candidate);
        if !used {
            return candidate;
        }
        counter += 1;
    }
}

/// All snap targets: clip edges on all tracks plus the playhead and zero.
#[must_use]
pub fn snap_targets(project: &Project, playhead: Tick, exclude: &[ClipId]) -> Vec<Tick> {
    let mut targets = vec![Tick::ZERO, playhead];
    if let Some(sequence) = project.sequence() {
        for track in &sequence.tracks {
            for clip in &track.clips {
                if exclude.contains(&clip.id) {
                    continue;
                }
                targets.push(clip.start);
                targets.push(clip.end());
            }
        }
    }
    targets
}

/// Snap `tick` to the nearest target within `threshold` ticks.
#[must_use]
pub fn snap_tick(tick: Tick, targets: &[Tick], threshold: i64) -> (Tick, bool) {
    let mut best: Option<Tick> = None;
    let mut best_dist = i64::MAX;
    for target in targets {
        let dist = (target.0 - tick.0).abs();
        if dist <= threshold && dist < best_dist {
            best = Some(*target);
            best_dist = dist;
        }
    }
    match best {
        Some(target) => (target, true),
        None => (tick, false),
    }
}

/// Build move ops for a clip (and its linked A/V clips).
///
/// Returns the final snapped start tick and the ops.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn move_ops(
    project: &Project,
    clip_id: &ClipId,
    target_track_id: &TrackId,
    requested_start: Tick,
    overlap: OverlapPolicy,
    snap_enabled: bool,
    snap_threshold_ticks: i64,
    playhead: Tick,
) -> (Tick, Vec<Op>) {
    let Some((_, clip)) = project.find_clip(clip_id) else {
        return (requested_start, Vec::new());
    };
    let linked = linked_clips(project, clip_id);
    let mut excluded: Vec<ClipId> = linked.iter().map(|(_, id)| id.clone()).collect();
    excluded.push(clip_id.clone());
    let mut start = requested_start.max(Tick::ZERO);
    if snap_enabled {
        let targets = snap_targets(project, playhead, &excluded);
        start = snap_tick(start, &targets, snap_threshold_ticks).0;
    }
    let delta = Tick(start.0 - clip.start.0);
    let mut ops = vec![Op::MoveClip {
        clip_id: clip_id.clone(),
        target_track_id: target_track_id.clone(),
        start,
        overlap,
    }];
    for (linked_track, linked_id) in linked {
        if let Some((_, linked_clip)) = project.find_clip(&linked_id) {
            let new_start = Tick((linked_clip.start.0 + delta.0).max(0));
            ops.push(Op::MoveClip {
                clip_id: linked_id,
                target_track_id: linked_track,
                start: new_start,
                overlap,
            });
        }
    }
    (start, ops)
}

fn asset_source_limit(project: &Project, clip: &Clip) -> Option<Tick> {
    let asset = clip.asset_id.as_ref().and_then(|id| project.asset(id));
    asset.map(|asset| asset.duration)
}

fn min_clip_ticks(project: &Project) -> i64 {
    project
        .sequence()
        .and_then(|sequence| sequence.frame_rate.frame_to_ticks(1).ok())
        .map_or(1, |tick| tick.0.max(1))
}

/// Build trim ops for one edge. When `ripple` is true, later clips close the
/// gap. Linked A/V clips are trimmed with the same delta.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn trim_ops(
    project: &Project,
    clip_id: &ClipId,
    edge: TrimEdge,
    requested_time: Tick,
    ripple: bool,
) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    let min = min_clip_ticks(project);
    let asset_limit = asset_source_limit(project, clip);
    let mut ops = Vec::new();
    let linked = linked_clips(project, clip_id);
    let old_end = clip.end();

    match edge {
        TrimEdge::In => {
            let earliest = Tick((clip.start.0 - clip.source_start.0).max(0));
            let latest = Tick(clip.end().0 - min);
            let new_start = requested_time.clamp(earliest, latest);
            let delta = new_start.0 - clip.start.0;
            ops.push(Op::TrimClip {
                track_id: track.id.clone(),
                clip_id: clip_id.clone(),
                start: new_start,
                duration: Tick(clip.duration.0 - delta),
                source_start: Tick(clip.source_start.0 + delta),
            });
            for (linked_track, linked_id) in &linked {
                if let Some((_, linked_clip)) = project.find_clip(linked_id) {
                    let new_linked_start = Tick(linked_clip.start.0 + delta);
                    ops.push(Op::TrimClip {
                        track_id: linked_track.clone(),
                        clip_id: linked_id.clone(),
                        start: new_linked_start,
                        duration: Tick(linked_clip.duration.0 - delta),
                        source_start: Tick(linked_clip.source_start.0 + delta),
                    });
                }
            }
            if ripple && delta != 0 {
                append_ripple_shifts(project, track, clip, &linked, old_end, -delta, &mut ops);
            }
        }
        TrimEdge::Out => {
            let max_by_asset = asset_limit
                .map(|limit| Tick(clip.start.0 + (limit.0 - clip.source_start.0).max(min)))
                .unwrap_or(Tick(i64::MAX));
            let latest = max_by_asset.max(Tick(clip.start.0 + min));
            let earliest = Tick(clip.start.0 + min);
            let new_end = requested_time.clamp(earliest, latest);
            let new_duration = Tick(new_end.0 - clip.start.0);
            let delta = new_end.0 - old_end.0;
            ops.push(Op::TrimClip {
                track_id: track.id.clone(),
                clip_id: clip_id.clone(),
                start: clip.start,
                duration: new_duration,
                source_start: clip.source_start,
            });
            for (linked_track, linked_id) in &linked {
                if let Some((_, linked_clip)) = project.find_clip(linked_id) {
                    ops.push(Op::TrimClip {
                        track_id: linked_track.clone(),
                        clip_id: linked_id.clone(),
                        start: linked_clip.start,
                        duration: new_duration,
                        source_start: linked_clip.source_start,
                    });
                }
            }
            if ripple && delta != 0 {
                append_ripple_shifts(project, track, clip, &linked, old_end, delta, &mut ops);
            }
        }
    }
    ops
}

/// Shift clips that start at or after `old_end` on the affected tracks.
fn append_ripple_shifts(
    project: &Project,
    track: &chamfer_model::Track,
    clip: &Clip,
    linked: &[(TrackId, ClipId)],
    old_end: Tick,
    delta: i64,
    ops: &mut Vec<Op>,
) {
    let mut affected: Vec<TrackId> = vec![track.id.clone()];
    for (linked_track, _) in linked {
        if !affected.contains(linked_track) {
            affected.push(linked_track.clone());
        }
    }
    let Some(sequence) = project.sequence() else {
        return;
    };
    for track_id in affected {
        let Some(owner) = sequence.track(&track_id) else {
            continue;
        };
        let mut later: Vec<&Clip> = owner
            .clips
            .iter()
            .filter(|candidate| {
                candidate.start >= old_end
                    && candidate.id != clip.id
                    && !linked.iter().any(|(_, id)| id == &candidate.id)
            })
            .collect();
        later.sort_by_key(|candidate| candidate.start);
        for candidate in later {
            let new_start = Tick((candidate.start.0 + delta).max(0));
            if new_start != candidate.start {
                ops.push(Op::MoveClip {
                    clip_id: candidate.id.clone(),
                    target_track_id: track_id.clone(),
                    start: new_start,
                    overlap: OverlapPolicy::Reject,
                });
            }
        }
    }
}

/// Split one clip at `at` (and its linked A/V clips). Returns empty when `at`
/// is not strictly inside the clip.
#[must_use]
pub fn split_ops(project: &mut Project, clip_id: &ClipId, at: Tick) -> Vec<Op> {
    let Some((track, clip)) = project
        .find_clip(clip_id)
        .map(|(t, c)| (t.clone(), c.clone()))
    else {
        return Vec::new();
    };
    if at <= clip.start || at >= clip.end() {
        return Vec::new();
    }
    let mut ops = Vec::new();
    let mut used_ids: Vec<ClipId> = project
        .sequences
        .iter()
        .flat_map(|sequence| sequence.tracks.iter())
        .flat_map(|track| track.clips.iter())
        .map(|clip| clip.id.clone())
        .collect();
    let mut next_right_id = |base: &ClipId| -> ClipId {
        let mut counter = 1u32;
        loop {
            let candidate = ClipId::new(format!("{}-r{counter}", base.as_str()));
            if !used_ids.contains(&candidate) {
                used_ids.push(candidate.clone());
                return candidate;
            }
            counter += 1;
        }
    };
    let right_id = next_right_id(&clip.id);
    ops.push(Op::SplitClip {
        track_id: track.id.clone(),
        clip_id: clip.id.clone(),
        at,
        right_clip_id: right_id.clone(),
    });

    // Resolve linked A/V partners before mutating the preview model: linkage
    // requires equal start and duration, which the split is about to change.
    let linked = linked_clips(project, clip_id);
    if let Some(seq) = project.sequence_mut() {
        if let Some(t) = seq.track_mut(&track.id) {
            if let Some(c) = t.clip_mut(&clip.id) {
                c.duration = Tick(at.0 - c.start.0);
            }
        }
    }
    for (linked_track, linked_id) in linked {
        if let Some((_, linked_clip)) = project
            .find_clip(&linked_id)
            .map(|(t, c)| (t.clone(), c.clone()))
        {
            if at > linked_clip.start && at < linked_clip.end() {
                let linked_right = next_right_id(&linked_clip.id);
                ops.push(Op::SplitClip {
                    track_id: linked_track,
                    clip_id: linked_clip.id,
                    at,
                    right_clip_id: linked_right,
                });
            }
        }
    }
    ops
}

/// Ripple-delete or lift-delete clips (expanding linked A/V clips).
#[must_use]
pub fn delete_ops(project: &Project, clip_ids: &[ClipId], ripple: bool) -> Vec<Op> {
    let mut remove: Vec<(TrackId, ClipId)> = Vec::new();
    for clip_id in clip_ids {
        if let Some((track, clip)) = project.find_clip(clip_id) {
            if !remove.iter().any(|(_, id)| id == clip_id) {
                remove.push((track.id.clone(), clip.id.clone()));
            }
            for (linked_track, linked_id) in linked_clips(project, clip_id) {
                if !remove.iter().any(|(_, id)| id == &linked_id) {
                    remove.push((linked_track, linked_id));
                }
            }
        }
    }
    let mut ops: Vec<Op> = remove
        .iter()
        .map(|(track_id, clip_id)| Op::RemoveClip {
            track_id: track_id.clone(),
            clip_id: clip_id.clone(),
        })
        .collect();
    if !ripple {
        return ops;
    }
    let Some(sequence) = project.sequence() else {
        return ops;
    };
    for track in &sequence.tracks {
        let removed: Vec<&Clip> = track
            .clips
            .iter()
            .filter(|clip| {
                remove
                    .iter()
                    .any(|(tid, cid)| tid == &track.id && cid == &clip.id)
            })
            .collect();
        if removed.is_empty() {
            continue;
        }
        let mut remaining: Vec<&Clip> = track
            .clips
            .iter()
            .filter(|clip| !removed.iter().any(|gone| gone.id == clip.id))
            .collect();
        remaining.sort_by_key(|clip| clip.start);
        for clip in remaining {
            let shift: i64 = removed
                .iter()
                .filter(|gone| gone.end() <= clip.start)
                .map(|gone| gone.duration.0)
                .sum();
            if shift > 0 {
                ops.push(Op::MoveClip {
                    clip_id: clip.id.clone(),
                    target_track_id: track.id.clone(),
                    start: Tick((clip.start.0 - shift).max(0)),
                    overlap: OverlapPolicy::Reject,
                });
            }
        }
    }
    ops
}

/// Build an add-clip op from a media asset at the playhead.
#[must_use]
pub fn add_media_clip_ops(
    project: &Project,
    track_id: &TrackId,
    asset_id: &AssetId,
    start: Tick,
    overlap: OverlapPolicy,
) -> Vec<Op> {
    let Some(asset) = project.asset(asset_id) else {
        return Vec::new();
    };
    let duration = if asset.duration > Tick::ZERO {
        asset.duration
    } else {
        Tick(TICKS_PER_SECOND)
    };
    let id = ClipId::new(unique_id(project, "clip"));
    let mut clip = Clip::new(id, asset.name.clone(), start.max(Tick::ZERO), duration);
    clip.asset_id = Some(asset_id.clone());
    vec![Op::AddClip {
        track_id: track_id.clone(),
        clip,
        overlap,
    }]
}

/// Default parameter values for a known effect kind.
#[must_use]
pub fn default_effect_params(kind: &str) -> Params {
    let mut params = Params::new();
    let insert = |map: &mut Params, values: &[(&str, Value)]| {
        for (key, value) in values {
            map.insert((*key).to_owned(), value.clone());
        }
    };
    match kind {
        "opacity" => insert(&mut params, &[("value", json!(1.0))]),
        "crop" => insert(
            &mut params,
            &[
                ("left", json!(0.0)),
                ("top", json!(0.0)),
                ("right", json!(0.0)),
                ("bottom", json!(0.0)),
            ],
        ),
        "transform" => insert(
            &mut params,
            &[
                ("scale", json!(1.0)),
                ("translate_x", json!(0.0)),
                ("translate_y", json!(0.0)),
                ("rotation", json!(0.0)),
            ],
        ),
        "brightness_contrast_saturation" => insert(
            &mut params,
            &[
                ("brightness", json!(0.0)),
                ("contrast", json!(0.0)),
                ("saturation", json!(1.0)),
            ],
        ),
        "blur" => insert(&mut params, &[("sigma", json!(4.0))]),
        "sharpen" => insert(&mut params, &[("amount", json!(0.5))]),
        "vignette" => insert(
            &mut params,
            &[("amount", json!(0.5)), ("smoothness", json!(0.5))],
        ),
        "grain" => insert(&mut params, &[("amount", json!(0.1)), ("seed", json!(0))]),
        "audio.gain" => insert(&mut params, &[("gain", json!(1.0))]),
        "audio.fades" => insert(
            &mut params,
            &[("fade_in", json!(0.0)), ("fade_out", json!(0.0))],
        ),
        "hue_saturation" => insert(
            &mut params,
            &[("hue", json!(0.0)), ("saturation", json!(1.0))],
        ),
        "color_wheels" => insert(
            &mut params,
            &[
                ("lift", json!([0.0, 0.0, 0.0])),
                ("gamma", json!([1.0, 1.0, 1.0])),
                ("gain", json!([1.0, 1.0, 1.0])),
            ],
        ),
        "rgb_curves" => insert(
            &mut params,
            &[
                ("r", json!([0.0, 0.25, 0.5, 0.75, 1.0])),
                ("g", json!([0.0, 0.25, 0.5, 0.75, 1.0])),
                ("b", json!([0.0, 0.25, 0.5, 0.75, 1.0])),
            ],
        ),
        "tint" => insert(
            &mut params,
            &[("color", json!("#ff8040")), ("amount", json!(1.0))],
        ),
        "audio.eq" => insert(
            &mut params,
            &[
                ("frequency", json!(1000.0)),
                ("gain_db", json!(0.0)),
                ("q", json!(0.707)),
                ("mode", json!("peaking")),
            ],
        ),
        "audio.compressor" => insert(
            &mut params,
            &[
                ("threshold_db", json!(-18.0)),
                ("ratio", json!(4.0)),
                ("attack_ms", json!(10.0)),
                ("release_ms", json!(120.0)),
                ("makeup_db", json!(0.0)),
            ],
        ),
        "audio.noise_reduction" => insert(
            &mut params,
            &[("threshold_db", json!(-50.0)), ("floor_db", json!(-18.0))],
        ),
        "audio.duck" => insert(
            &mut params,
            &[
                ("sidechain_track", json!("A1")),
                ("threshold_db", json!(-24.0)),
                ("ratio", json!(4.0)),
                ("attack_ms", json!(20.0)),
                ("release_ms", json!(200.0)),
                ("lookahead_ms", json!(0.0)),
                ("highpass_hz", json!(80.0)),
            ],
        ),
        _ => {}
    }
    params
}

/// Effect kinds offered by the inspector.
pub const INSPECTOR_EFFECT_KINDS: &[&str] = &[
    "opacity",
    "crop",
    "transform",
    "brightness_contrast_saturation",
    "blur",
    "sharpen",
    "vignette",
    "grain",
    "hue_saturation",
    "color_wheels",
    "rgb_curves",
    "tint",
    "audio.gain",
    "audio.fades",
    "audio.eq",
    "audio.compressor",
    "audio.noise_reduction",
    "audio.duck",
];

fn next_effect_id(clip: &Clip) -> EffectId {
    let mut counter = clip.effects.len() as u32 + 1;
    loop {
        let candidate = EffectId::new(format!("fx-{counter}"));
        if !clip.effects.iter().any(|effect| effect.id == candidate) {
            return candidate;
        }
        counter += 1;
    }
}

/// Add an effect with default params to a clip.
#[must_use]
pub fn add_effect_ops(project: &Project, clip_id: &ClipId, kind: &str) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    let mut effect = Effect::new(next_effect_id(clip), kind);
    effect.params = default_effect_params(kind);
    vec![Op::AddEffect {
        track_id: track.id.clone(),
        clip_id: clip.id.clone(),
        effect,
    }]
}

/// Remove an effect from a clip.
#[must_use]
pub fn remove_effect_ops(project: &Project, clip_id: &ClipId, effect_id: &EffectId) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    if !clip.effects.iter().any(|effect| &effect.id == effect_id) {
        return Vec::new();
    }
    vec![Op::RemoveEffect {
        track_id: track.id.clone(),
        clip_id: clip.id.clone(),
        effect_id: effect_id.clone(),
    }]
}

/// Replace one effect parameter value through a remove+add pair.
#[must_use]
pub fn set_effect_param_ops(
    project: &Project,
    clip_id: &ClipId,
    effect_id: &EffectId,
    key: &str,
    value: Value,
) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    let Some(effect) = clip.effects.iter().find(|effect| &effect.id == effect_id) else {
        return Vec::new();
    };
    let mut updated = effect.clone();
    updated.params.insert(key.to_owned(), value);
    vec![
        Op::RemoveEffect {
            track_id: track.id.clone(),
            clip_id: clip.id.clone(),
            effect_id: effect_id.clone(),
        },
        Op::AddEffect {
            track_id: track.id.clone(),
            clip_id: clip.id.clone(),
            effect: updated,
        },
    ]
}

/// Replace multiple effect params at once (used by the transform gizmo).
#[must_use]
pub fn set_effect_params_ops(
    project: &Project,
    clip_id: &ClipId,
    effect_id: &EffectId,
    updates: &[(&str, Value)],
) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    let Some(effect) = clip.effects.iter().find(|effect| &effect.id == effect_id) else {
        return Vec::new();
    };
    let mut updated = effect.clone();
    for (key, value) in updates {
        updated.params.insert((*key).to_owned(), value.clone());
    }
    vec![
        Op::RemoveEffect {
            track_id: track.id.clone(),
            clip_id: clip.id.clone(),
            effect_id: effect_id.clone(),
        },
        Op::AddEffect {
            track_id: track.id.clone(),
            clip_id: clip.id.clone(),
            effect: updated,
        },
    ]
}

/// Add a keyframe to a clip.
#[must_use]
pub fn add_keyframe_ops(
    project: &Project,
    clip_id: &ClipId,
    property: &str,
    local_time: Tick,
    value: f64,
) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    let mut counter = clip.keyframes.len() as u32 + 1;
    let id = loop {
        let candidate = KeyframeId::new(format!("kf-{counter}"));
        if !clip
            .keyframes
            .iter()
            .any(|keyframe| keyframe.id == candidate)
        {
            break candidate;
        }
        counter += 1;
    };
    let clamped_time = local_time.clamp(Tick::ZERO, clip.duration);
    vec![Op::AddKeyframe {
        track_id: track.id.clone(),
        clip_id: clip.id.clone(),
        keyframe: Keyframe::new(id, property, clamped_time, value),
    }]
}

/// Remove a keyframe from a clip.
#[must_use]
pub fn remove_keyframe_ops(
    project: &Project,
    clip_id: &ClipId,
    keyframe_id: &KeyframeId,
) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    if !clip
        .keyframes
        .iter()
        .any(|keyframe| &keyframe.id == keyframe_id)
    {
        return Vec::new();
    }
    vec![Op::RemoveKeyframe {
        track_id: track.id.clone(),
        clip_id: clip.id.clone(),
        keyframe_id: keyframe_id.clone(),
    }]
}

/// Update a keyframe's value, time, interpolation, or bezier handles through
/// the typed `UpdateKeyframe` op (used by the curve editor).
#[must_use]
pub fn update_keyframe_ops(
    project: &Project,
    clip_id: &ClipId,
    keyframe_id: &KeyframeId,
    value: f64,
    local_time: Tick,
    interpolation: &str,
    bezier: Option<[f64; 4]>,
) -> Vec<Op> {
    let Some((track, clip)) = project.find_clip(clip_id) else {
        return Vec::new();
    };
    if !clip
        .keyframes
        .iter()
        .any(|keyframe| &keyframe.id == keyframe_id)
    {
        return Vec::new();
    }
    let interpolation = match interpolation.trim().to_ascii_lowercase().as_str() {
        "hold" | "step" => Interpolation::Hold,
        "ease" | "ease_in_out" => Interpolation::Ease,
        "bezier" => Interpolation::Bezier,
        _ => Interpolation::Linear,
    };
    let clamped_time = local_time.clamp(Tick::ZERO, clip.duration);
    vec![Op::UpdateKeyframe {
        track_id: track.id.clone(),
        clip_id: clip.id.clone(),
        keyframe_id: keyframe_id.clone(),
        value,
        time: clamped_time,
        interpolation,
        bezier: if interpolation == Interpolation::Bezier {
            bezier
        } else {
            None
        },
    }]
}

/// Update a caption (text, range, style) through remove+add ops.
#[must_use]
pub fn update_caption_ops(
    project: &Project,
    caption_id: &CaptionId,
    text: &str,
    start: Tick,
    end: Tick,
    style_updates: &[(&str, Value)],
) -> Vec<Op> {
    let Some(existing) = project.captions.iter().find(|c| &c.id == caption_id) else {
        return Vec::new();
    };
    let end = if end > start {
        end
    } else {
        start.saturating_add(existing.range.duration())
    };
    let Ok(range) = TimeRange::new(start.max(Tick::ZERO), end) else {
        return Vec::new();
    };
    let mut updated = existing.clone();
    updated.text = text.to_owned();
    updated.range = range;
    for (key, value) in style_updates {
        updated.style.insert((*key).to_owned(), value.clone());
    }
    vec![
        Op::RemoveCaption {
            caption_id: caption_id.clone(),
        },
        Op::AddCaption { caption: updated },
    ]
}

/// Add a new caption to the project.
#[must_use]
pub fn add_caption_ops(project: &Project, text: &str, start: Tick, end: Tick) -> Vec<Op> {
    let mut counter = project.captions.len() as u32 + 1;
    let id = loop {
        let candidate = CaptionId::new(format!("cap-{counter}"));
        if !project
            .captions
            .iter()
            .any(|caption| caption.id == candidate)
        {
            break candidate;
        }
        counter += 1;
    };
    let Ok(range) = TimeRange::new(start, end.max(start.saturating_add(Tick(1)))) else {
        return Vec::new();
    };
    let Ok(caption) = Caption::new(id, text, range) else {
        return Vec::new();
    };
    vec![Op::AddCaption { caption }]
}

/// Remove a caption.
#[must_use]
pub fn remove_caption_ops(project: &Project, caption_id: &CaptionId) -> Vec<Op> {
    if project
        .captions
        .iter()
        .any(|caption| &caption.id == caption_id)
    {
        vec![Op::RemoveCaption {
            caption_id: caption_id.clone(),
        }]
    } else {
        Vec::new()
    }
}

/// Relink a missing/external media asset to a new path.
#[must_use]
pub fn relink_ops(project: &Project, asset_id: &AssetId, new_path: &str) -> Vec<Op> {
    if project.asset(asset_id).is_some() && !new_path.trim().is_empty() {
        vec![Op::RelinkAsset {
            asset_id: asset_id.clone(),
            path: new_path.to_owned(),
        }]
    } else {
        Vec::new()
    }
}

/// Toggle track enabled state.
#[must_use]
pub fn track_enabled_ops(project: &Project, track_id: &TrackId, enabled: bool) -> Vec<Op> {
    if project
        .sequence()
        .is_some_and(|seq| seq.track(track_id).is_some())
    {
        vec![Op::SetTrackEnabled {
            track_id: track_id.clone(),
            enabled,
        }]
    } else {
        Vec::new()
    }
}

/// Set track mute/solo flags.
#[must_use]
pub fn track_audio_ops(
    project: &Project,
    track_id: &TrackId,
    muted: Option<bool>,
    solo: Option<bool>,
) -> Vec<Op> {
    if project
        .sequence()
        .is_some_and(|seq| seq.track(track_id).is_some())
    {
        vec![Op::SetTrackAudio {
            track_id: track_id.clone(),
            muted,
            solo,
        }]
    } else {
        Vec::new()
    }
}

/// True when the asset path resolves to an existing file.
#[must_use]
pub fn asset_exists(asset: &chamfer_model::Asset, base_dir: Option<&std::path::Path>) -> bool {
    chamfer_audio::resolve_asset_path(&asset.path, base_dir).is_file()
}

/// Descriptor for one editable numeric effect parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectParamSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub default: f64,
}

/// Editable numeric parameters for each inspector effect kind.
#[must_use]
pub fn parse_effect_param_specs(kind: &str) -> Vec<EffectParamSpec> {
    let spec = |key, label, min, max, step, default| EffectParamSpec {
        key,
        label,
        min,
        max,
        step,
        default,
    };
    match kind {
        "opacity" => vec![spec("value", "Opacity", 0.0, 1.0, 0.01, 1.0)],
        "crop" => vec![
            spec("left", "Left", 0.0, 0.99, 0.01, 0.0),
            spec("top", "Top", 0.0, 0.99, 0.01, 0.0),
            spec("right", "Right", 0.0, 0.99, 0.01, 0.0),
            spec("bottom", "Bottom", 0.0, 0.99, 0.01, 0.0),
        ],
        "transform" => vec![
            spec("scale", "Scale", 0.05, 10.0, 0.01, 1.0),
            spec("translate_x", "Translate X", -2.0, 2.0, 0.01, 0.0),
            spec("translate_y", "Translate Y", -2.0, 2.0, 0.01, 0.0),
            spec("rotation", "Rotation°", -180.0, 180.0, 0.5, 0.0),
        ],
        "brightness_contrast_saturation" => vec![
            spec("brightness", "Brightness", -1.0, 1.0, 0.01, 0.0),
            spec("contrast", "Contrast", -1.0, 1.0, 0.01, 0.0),
            spec("saturation", "Saturation", 0.0, 2.0, 0.01, 1.0),
        ],
        "blur" => vec![spec("sigma", "Sigma", 0.0, 64.0, 0.1, 4.0)],
        "sharpen" => vec![spec("amount", "Amount", 0.0, 2.0, 0.01, 0.5)],
        "vignette" => vec![
            spec("amount", "Amount", 0.0, 1.0, 0.01, 0.5),
            spec("smoothness", "Smoothness", 0.0, 1.0, 0.01, 0.5),
        ],
        "grain" => vec![spec("amount", "Amount", 0.0, 1.0, 0.01, 0.1)],
        "audio.gain" => vec![spec("gain", "Gain", 0.0, 4.0, 0.01, 1.0)],
        "audio.fades" => vec![
            spec("fade_in", "Fade in s", 0.0, 5.0, 0.05, 0.0),
            spec("fade_out", "Fade out s", 0.0, 5.0, 0.05, 0.0),
        ],
        _ => Vec::new(),
    }
}
