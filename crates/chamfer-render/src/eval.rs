//! The single timeline evaluator: `eval(project, sequence, time)` → [`RenderPlan`].
//!
//! Preview, thumbnails, contact sheets, QC, and export all call this function
//! through [`crate::FrameRenderer`] so frame evaluation has one code path.

use crate::error::RenderError;
use chamfer_compositor::effects::{parse_cube, parse_effect, ParsedEffect};
use chamfer_compositor::text::{style_from_params, word_count, TextPreset};
use chamfer_compositor::transitions::{parse_transition, TransitionSpec};
use chamfer_compositor::{Crop, ResolvedEffect, Transform};
use chamfer_model::{
    Clip, Effect, Keyframe, Params, Project, Sequence, SequenceId, TrackId, TrackKind, TransitionId,
};
use chamfer_time::{FrameRate, Tick};
use serde_json::{Number, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// Resolved layer contribution from one video clip at a point in time.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanLayer {
    pub track_id: TrackId,
    pub clip_id: chamfer_model::ClipId,
    pub asset_id: chamfer_model::AssetId,
    pub source_time: Tick,
    pub transform: Transform,
    pub crop: Crop,
    pub opacity: f32,
    pub effects: Vec<ResolvedEffect>,
}

/// A resolved transition between two clips on the same video track.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanTransition {
    pub track_id: TrackId,
    pub transition_id: TransitionId,
    pub spec: TransitionSpec,
    /// `0.0` = outgoing frame, `1.0` = incoming frame.
    pub progress: f32,
    pub from: PlanLayer,
    pub to: PlanLayer,
}

/// One composition operation at a point in time.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanOp {
    Layer(PlanLayer),
    Transition(Box<PlanTransition>),
}

/// A resolved caption active at a point in time.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanCaption {
    pub caption_id: chamfer_model::CaptionId,
    pub text: String,
    pub style: Params,
    /// Zero-based active word for karaoke/word-highlight presets.
    pub highlight_word: Option<usize>,
}

/// Fully resolved render plan for one timeline tick.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderPlan {
    pub sequence_id: SequenceId,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub time: Tick,
    pub frame_index: i64,
    pub duration: Tick,
    /// Background colour in linear RGBA.
    pub background: [f32; 4],
    pub ops: Vec<PlanOp>,
    pub captions: Vec<PlanCaption>,
}

/// Evaluate keyframes of `property` at `local_time` (relative to clip start).
#[must_use]
pub fn sample_keyframes(clip: &Clip, property: &str, local_time: Tick) -> Option<f64> {
    let mut keys: Vec<&Keyframe> = clip
        .keyframes
        .iter()
        .filter(|keyframe| keyframe.property == property)
        .collect();
    if keys.is_empty() {
        return None;
    }
    keys.sort_by(|a, b| a.time.cmp(&b.time).then_with(|| a.id.cmp(&b.id)));
    let first = keys[0];
    if local_time <= first.time {
        return Some(first.value);
    }
    let last = keys[keys.len() - 1];
    if local_time >= last.time {
        return Some(last.value);
    }
    let mut previous: &Keyframe = first;
    for key in keys.iter().skip(1) {
        let current = *key;
        if local_time <= current.time {
            let span = (current.time.0 - previous.time.0) as f64;
            if span <= 0.0 {
                return Some(current.value);
            }
            let t = (local_time.0 - previous.time.0) as f64 / span;
            let eased = match previous.interpolation {
                chamfer_model::Interpolation::Hold => 0.0,
                chamfer_model::Interpolation::Linear => t,
                chamfer_model::Interpolation::Ease => t * t * (3.0 - 2.0 * t),
                chamfer_model::Interpolation::Bezier => {
                    let points = previous.bezier.unwrap_or([0.25, 0.1, 0.25, 1.0]);
                    cubic_bezier_ease(t, points)
                }
            };
            return Some(previous.value + (current.value - previous.value) * eased);
        }
        previous = current;
    }
    Some(last.value)
}

fn cubic_bezier_ease(t: f64, points: [f64; 4]) -> f64 {
    let x1 = points[0].clamp(0.0, 1.0);
    let y1 = points[1];
    let x2 = points[2].clamp(0.0, 1.0);
    let y2 = points[3];
    let sample = |s: f64, p1: f64, p2: f64| {
        let inv = 1.0 - s;
        3.0 * inv * inv * s * p1 + 3.0 * inv * s * s * p2 + s * s * s
    };
    let mut low = 0.0f64;
    let mut high = 1.0f64;
    let mut s = t.clamp(0.0, 1.0);
    for _ in 0..24 {
        s = (low + high) * 0.5;
        if sample(s, x1, x2) < t {
            low = s;
        } else {
            high = s;
        }
    }
    sample(s, y1, y2)
}

fn override_effect_param(params: &mut Params, key: &str, value: f64) {
    if let Some(number) = Number::from_f64(value) {
        params.insert(key.to_owned(), Value::Number(number));
    }
}

fn effect_param_match(property: &str, effect: &Effect) -> Option<String> {
    if let Some((prefix, rest)) = property.split_once('.') {
        if prefix == effect.id.as_str() && !rest.is_empty() {
            return Some(rest.to_owned());
        }
        if prefix == effect.kind && !rest.is_empty() {
            return Some(rest.to_owned());
        }
        if prefix == "effect" {
            if let Some((target, param)) = rest.split_once('.') {
                if (target == effect.id.as_str() || target == effect.kind) && !param.is_empty() {
                    return Some(param.to_owned());
                }
            }
        }
    }
    None
}

fn apply_transform_field(transform: &mut Transform, field: &str, value: f64) -> Result<(), String> {
    let value = value as f32;
    match field {
        "translate_x" => transform.translate_x = value,
        "translate_y" => transform.translate_y = value,
        "scale_x" => transform.scale_x = value.max(0.001),
        "scale_y" => transform.scale_y = value.max(0.001),
        "scale" => {
            let scale = value.max(0.001);
            transform.scale_x = scale;
            transform.scale_y = scale;
        }
        "rotation" | "rotation_degrees" => transform.rotation_degrees = value,
        "anchor_x" => transform.anchor_x = value,
        "anchor_y" => transform.anchor_y = value,
        other => return Err(format!("unknown transform field '{other}'")),
    }
    Ok(())
}

fn apply_crop_field(crop: &mut Crop, field: &str, value: f64) -> Result<(), String> {
    let value = value as f32;
    match field {
        "left" => crop.left = value,
        "top" => crop.top = value,
        "right" => crop.right = value,
        "bottom" => crop.bottom = value,
        other => return Err(format!("unknown crop field '{other}'")),
    }
    Ok(())
}

fn resolve_layer(
    clip: &Clip,
    track_id: &TrackId,
    time: Tick,
    base_dir: Option<&Path>,
) -> Result<PlanLayer, RenderError> {
    let asset_id = clip
        .asset_id
        .clone()
        .ok_or_else(|| RenderError::ClipHasNoAsset {
            clip: clip.id.clone(),
        })?;
    let local_time = time.saturating_sub(clip.start);
    let property_names: BTreeSet<String> = clip
        .keyframes
        .iter()
        .map(|keyframe| keyframe.property.clone())
        .collect();
    let sampled: HashMap<String, f64> = property_names
        .iter()
        .filter_map(|property| {
            sample_keyframes(clip, property, local_time).map(|value| (property.clone(), value))
        })
        .collect();

    let mut transform = Transform::default();
    let mut crop = Crop::default();
    let mut opacity = 1.0f32;
    let mut effects = Vec::new();
    let mut resolved_properties: BTreeSet<String> = BTreeSet::new();

    for effect in &clip.effects {
        if !effect.enabled {
            continue;
        }
        let mut params = effect.params.clone();
        for (property, value) in &sampled {
            if let Some(param_key) = effect_param_match(property, effect) {
                if !value.is_finite() {
                    return Err(RenderError::InvalidKeyframe {
                        clip: clip.id.clone(),
                        property: property.clone(),
                        message: "keyframe value is not finite".into(),
                    });
                }
                override_effect_param(&mut params, &param_key, *value);
                resolved_properties.insert(property.clone());
            }
        }
        let parsed = if effect.kind == "lut3d" && !params.contains_key("cube") {
            if let Some(path) = params.get("path").and_then(Value::as_str) {
                let resolved = chamfer_audio::resolve_asset_path(path, base_dir);
                let text = std::fs::read_to_string(&resolved)?;
                ParsedEffect::Effect(parse_cube(&text)?)
            } else if let Some(name) = params.get("lut_name").and_then(Value::as_str) {
                let base = base_dir.ok_or_else(|| {
                    RenderError::InvalidRequest("lut_name requires a bundle directory".into())
                })?;
                let resolved = crate::luts::lut_path(base, name).ok_or_else(|| {
                    RenderError::InvalidRequest(format!("managed LUT '{name}' not found"))
                })?;
                let text = std::fs::read_to_string(&resolved)?;
                ParsedEffect::Effect(parse_cube(&text)?)
            } else {
                parse_effect(&effect.kind, &params)?
            }
        } else {
            parse_effect(&effect.kind, &params)?
        };
        match parsed {
            ParsedEffect::Opacity(value) => opacity = value,
            ParsedEffect::Crop(value) => crop = value,
            ParsedEffect::Transform(value) => transform = value,
            ParsedEffect::Effect(value) => effects.push(value),
        }
    }

    for (property, value) in &sampled {
        if resolved_properties.contains(property) {
            continue;
        }
        let matched = match property.as_str() {
            "opacity" => {
                opacity = (*value as f32).clamp(0.0, 1.0);
                true
            }
            _ => {
                if let Some((prefix, field)) = property.split_once('.') {
                    match prefix {
                        "transform" => {
                            apply_transform_field(&mut transform, field, *value).map_err(
                                |message| RenderError::InvalidKeyframe {
                                    clip: clip.id.clone(),
                                    property: property.clone(),
                                    message,
                                },
                            )?;
                            true
                        }
                        "crop" => {
                            apply_crop_field(&mut crop, field, *value).map_err(|message| {
                                RenderError::InvalidKeyframe {
                                    clip: clip.id.clone(),
                                    property: property.clone(),
                                    message,
                                }
                            })?;
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            }
        };
        if !matched {
            return Err(RenderError::InvalidKeyframe {
                clip: clip.id.clone(),
                property: property.clone(),
                message:
                    "use 'opacity', 'transform.<field>', 'crop.<side>', or an effect param path"
                        .into(),
            });
        }
        resolved_properties.insert(property.clone());
    }

    let source_time = clip
        .source_start
        .saturating_add(time.saturating_sub(clip.start))
        .max(Tick::ZERO);
    Ok(PlanLayer {
        track_id: track_id.clone(),
        clip_id: clip.id.clone(),
        asset_id,
        source_time,
        transform,
        crop,
        opacity: opacity.clamp(0.0, 1.0),
        effects,
    })
}

/// Evaluate the timeline at `time` into a [`RenderPlan`].
///
/// `base_dir` resolves relative asset paths (for `.cube` LUT files).
pub fn eval(
    project: &Project,
    sequence: &Sequence,
    time: Tick,
    base_dir: Option<&Path>,
) -> Result<RenderPlan, RenderError> {
    if time < Tick::ZERO {
        return Err(RenderError::InvalidRequest(format!(
            "evaluation time must not be negative, got {}",
            time.0
        )));
    }
    if sequence.resolution.width == 0 || sequence.resolution.height == 0 {
        return Err(RenderError::InvalidRequest(
            "sequence resolution must be positive".into(),
        ));
    }
    let asset_ids: BTreeSet<&str> = project
        .assets
        .iter()
        .map(|asset| asset.id.as_str())
        .collect();
    let duration = sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .map(Clip::end)
        .max()
        .unwrap_or(Tick::ZERO);
    let mut ops = Vec::new();

    for track in &sequence.tracks {
        if track.kind != TrackKind::Video || !track.enabled {
            continue;
        }
        let active_transitions: Vec<&chamfer_model::Transition> = track
            .transitions
            .iter()
            .filter(|transition| {
                transition.enabled
                    && transition.duration > Tick::ZERO
                    && transition.range().contains(time)
            })
            .collect();
        if active_transitions.len() > 1 {
            return Err(RenderError::InvalidTransition(format!(
                "track '{}' has overlapping active transitions at {}",
                track.id, time.0
            )));
        }
        if let Some(transition) = active_transitions.first() {
            let previous = track
                .clips
                .iter()
                .find(|clip| clip.end() == transition.at)
                .ok_or_else(|| RenderError::TransitionClipsMissing {
                    transition: transition.id.clone(),
                    at: transition.at.0,
                })?;
            let next = track
                .clips
                .iter()
                .find(|clip| clip.start == transition.at)
                .ok_or_else(|| RenderError::TransitionClipsMissing {
                    transition: transition.id.clone(),
                    at: transition.at.0,
                })?;
            let spec = parse_transition(&transition.kind, &transition.params)?;
            let range = transition.range();
            let progress = ((time.0 - range.start.0) as f64 / transition.duration.0 as f64)
                .clamp(0.0, 1.0) as f32;
            let from = resolve_layer(previous, &track.id, time, base_dir)?;
            let to = resolve_layer(next, &track.id, time, base_dir)?;
            if !asset_ids.contains(from.asset_id.as_str()) {
                return Err(RenderError::MissingAsset {
                    clip: from.clip_id.clone(),
                    asset: from.asset_id.clone(),
                });
            }
            if !asset_ids.contains(to.asset_id.as_str()) {
                return Err(RenderError::MissingAsset {
                    clip: to.clip_id.clone(),
                    asset: to.asset_id.clone(),
                });
            }
            ops.push(PlanOp::Transition(Box::new(PlanTransition {
                track_id: track.id.clone(),
                transition_id: transition.id.clone(),
                spec,
                progress,
                from,
                to,
            })));
            continue;
        }
        if let Some(clip) = track
            .clips
            .iter()
            .find(|clip| clip.start <= time && time < clip.end())
        {
            let layer = resolve_layer(clip, &track.id, time, base_dir)?;
            if !asset_ids.contains(layer.asset_id.as_str()) {
                return Err(RenderError::MissingAsset {
                    clip: layer.clip_id.clone(),
                    asset: layer.asset_id.clone(),
                });
            }
            ops.push(PlanOp::Layer(layer));
        }
    }

    let mut captions = Vec::new();
    for caption in &project.captions {
        if !(caption.range.start <= time && time < caption.range.end) {
            continue;
        }
        let style = style_from_params(
            sequence.resolution.width,
            sequence.resolution.height,
            &caption.style,
        )?;
        let highlight_word = if style.preset == TextPreset::Karaoke {
            let total_words = word_count(&caption.text);
            if total_words == 0 {
                None
            } else {
                let span = caption.range.duration().0.max(1) as f64;
                let progress = ((time.0 - caption.range.start.0) as f64 / span).clamp(0.0, 1.0);
                let index = ((progress * total_words as f64).floor() as usize)
                    .min(total_words.saturating_sub(1));
                Some(index)
            }
        } else {
            None
        };
        captions.push(PlanCaption {
            caption_id: caption.id.clone(),
            text: caption.text.clone(),
            style: caption.style.clone(),
            highlight_word,
        });
    }

    Ok(RenderPlan {
        sequence_id: sequence.id.clone(),
        width: sequence.resolution.width,
        height: sequence.resolution.height,
        frame_rate: sequence.frame_rate,
        time,
        frame_index: sequence.frame_rate.ticks_to_frame(time),
        duration,
        background: [0.0, 0.0, 0.0, 1.0],
        ops,
        captions,
    })
}
