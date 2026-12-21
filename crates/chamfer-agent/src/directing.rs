//! Motion-graphics directing pilot (ADR-027): one original 2.5D style.
//!
//! The style is "layered paper": flat cut-out layers, a gentle parallax
//! camera, soft warm/cool light, and three bold text treatments. Every preset
//! is expressed as ordinary typed ops (`AddEffect`, `AddKeyframe`,
//! `AddCaption`), so preview, export, undo, and permissions use the same
//! evaluator and op bus as manual edits. No new runtime or dependency is used.

use crate::error::ToolError;
use chamfer_model::{
    Caption, CaptionId, Clip, Effect, EffectId, Keyframe, KeyframeId, Params, TrackId,
};
use chamfer_ops::Op;
use chamfer_time::{Tick, TimeRange};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Name of the single pilot style.
pub const STYLE_NAME: &str = "layered-paper";
/// One-line description of the pilot style.
pub const STYLE_DESCRIPTION: &str =
    "Flat cut-out layers with a gentle parallax camera, soft warm or cool light, and bold captions.";

/// Four camera-move presets.
pub const CAMERA_PRESETS: &[&str] = &["push-in", "pull-out", "pan-left", "tilt-up"];
/// Three lighting moods.
pub const LIGHTING_MOODS: &[&str] = &["warm-afternoon", "cool-evening", "soft-studio"];
/// Three text presets.
pub const TEXT_PRESETS: &[&str] = &["title-card", "lower-third", "caption-badge"];

fn camera_specs(preset: &str) -> Result<Vec<(&'static str, f64, f64)>, ToolError> {
    match preset {
        "push-in" => Ok(vec![("transform.scale", 1.0, 1.12)]),
        "pull-out" => Ok(vec![("transform.scale", 1.12, 1.0)]),
        "pan-left" => Ok(vec![
            ("transform.scale", 1.06, 1.06),
            ("transform.translate_x", 24.0, -24.0),
        ]),
        "tilt-up" => Ok(vec![
            ("transform.scale", 1.06, 1.06),
            ("transform.translate_y", 24.0, -24.0),
        ]),
        other => Err(ToolError::with_details(
            "invalid_preset",
            format!(
                "unknown camera preset '{other}'; use {}",
                CAMERA_PRESETS.join(", ")
            ),
            json!({"camera_presets": CAMERA_PRESETS}),
        )),
    }
}

fn allocate_id(used: &mut BTreeSet<String>, prefix: &str) -> String {
    let mut index = used.len() + 1;
    loop {
        let candidate = format!("{prefix}{index}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        index += 1;
    }
}

fn used_effects(clip: &Clip) -> BTreeSet<String> {
    clip.effects
        .iter()
        .map(|effect| effect.id.to_string())
        .collect()
}

fn used_keyframes(clip: &Clip) -> BTreeSet<String> {
    clip.keyframes
        .iter()
        .map(|keyframe| keyframe.id.to_string())
        .collect()
}

/// Build ops that add a camera-move preset to one clip.
pub fn camera_preset_ops(
    track_id: &TrackId,
    clip: &Clip,
    preset: &str,
) -> Result<Vec<Op>, ToolError> {
    let mut effects = used_effects(clip);
    let mut keyframes = used_keyframes(clip);
    camera_preset_ops_with_used(track_id, clip, preset, &mut effects, &mut keyframes)
}

fn camera_preset_ops_with_used(
    track_id: &TrackId,
    clip: &Clip,
    preset: &str,
    used_effects: &mut BTreeSet<String>,
    used_kf: &mut BTreeSet<String>,
) -> Result<Vec<Op>, ToolError> {
    let duration = clip.duration.get();
    if duration <= 0 {
        return Err(ToolError::invalid("clip duration must be positive"));
    }
    let specs = camera_specs(preset)?;
    let effect_id = allocate_id(used_effects, "fx-");
    let mut effect = Effect::new(EffectId::new(effect_id), "transform");
    let base_scale = specs
        .iter()
        .find(|(property, _, _)| *property == "transform.scale")
        .map_or(1.0, |(_, start, _)| *start);
    let base_x = specs
        .iter()
        .find(|(property, _, _)| *property == "transform.translate_x")
        .map_or(0.0, |(_, start, _)| *start);
    let base_y = specs
        .iter()
        .find(|(property, _, _)| *property == "transform.translate_y")
        .map_or(0.0, |(_, start, _)| *start);
    effect.params.insert("scale".into(), json!(base_scale));
    effect.params.insert("translate_x".into(), json!(base_x));
    effect.params.insert("translate_y".into(), json!(base_y));
    let mut ops = vec![Op::AddEffect {
        track_id: track_id.clone(),
        clip_id: clip.id.clone(),
        effect,
    }];
    for (property, start, end) in specs {
        for (time, value) in [(0i64, start), (duration, end)] {
            let id = allocate_id(used_kf, "kf-");
            ops.push(Op::AddKeyframe {
                track_id: track_id.clone(),
                clip_id: clip.id.clone(),
                keyframe: Keyframe::new(KeyframeId::new(id), property, Tick(time), round4(value)),
            });
        }
    }
    Ok(ops)
}

fn lighting_effects(mood: &str) -> Result<Vec<(&'static str, Value)>, ToolError> {
    match mood {
        "warm-afternoon" => Ok(vec![
            (
                "brightness_contrast_saturation",
                json!({"brightness": 0.06, "contrast": 0.08, "saturation": 1.12}),
            ),
            ("tint", json!({"color": "#ffb46b", "amount": 0.18})),
        ]),
        "cool-evening" => Ok(vec![
            (
                "brightness_contrast_saturation",
                json!({"brightness": -0.04, "contrast": 0.10, "saturation": 0.92}),
            ),
            ("tint", json!({"color": "#6b8cff", "amount": 0.22})),
        ]),
        "soft-studio" => Ok(vec![
            (
                "brightness_contrast_saturation",
                json!({"brightness": 0.10, "contrast": -0.04, "saturation": 1.02}),
            ),
            ("tint", json!({"color": "#fff1e0", "amount": 0.08})),
        ]),
        other => Err(ToolError::with_details(
            "invalid_preset",
            format!(
                "unknown lighting mood '{other}'; use {}",
                LIGHTING_MOODS.join(", ")
            ),
            json!({"lighting_moods": LIGHTING_MOODS}),
        )),
    }
}

/// Build ops that add a lighting mood to one clip.
pub fn lighting_preset_ops(
    track_id: &TrackId,
    clip: &Clip,
    mood: &str,
) -> Result<Vec<Op>, ToolError> {
    let mut used = used_effects(clip);
    lighting_preset_ops_with_used(track_id, clip, mood, &mut used)
}

fn lighting_preset_ops_with_used(
    track_id: &TrackId,
    clip: &Clip,
    mood: &str,
    used: &mut BTreeSet<String>,
) -> Result<Vec<Op>, ToolError> {
    let effects = lighting_effects(mood)?;
    let mut ops = Vec::new();
    for (kind, params) in effects {
        let id = allocate_id(used, "fx-");
        let mut effect = Effect::new(EffectId::new(id), kind);
        if let Some(map) = params.as_object() {
            for (key, value) in map {
                effect.params.insert(key.clone(), value.clone());
            }
        }
        ops.push(Op::AddEffect {
            track_id: track_id.clone(),
            clip_id: clip.id.clone(),
            effect,
        });
    }
    Ok(ops)
}

/// Style params for one text preset, ready for `Caption.style`.
pub fn text_preset_style(preset: &str) -> Result<Params, ToolError> {
    let mut style = Params::new();
    match preset {
        "title-card" => {
            style.insert("preset".into(), json!("bold"));
            style.insert("font_size_fraction".into(), json!(0.12));
            style.insert("color".into(), json!("#ffffff"));
            style.insert("shadow".into(), json!(true));
            style.insert("position".into(), json!([0.5, 0.42]));
            style.insert("align".into(), json!("center"));
            style.insert("max_width_fraction".into(), json!(0.86));
        }
        "lower-third" => {
            style.insert("preset".into(), json!("clean"));
            style.insert("bold".into(), json!(true));
            style.insert("font_size_fraction".into(), json!(0.055));
            style.insert("color".into(), json!("#ffffff"));
            style.insert("outline_width".into(), json!(2.0));
            style.insert("outline_color".into(), json!("#000000"));
            style.insert("position".into(), json!([0.5, 0.82]));
            style.insert("align".into(), json!("center"));
        }
        "caption-badge" => {
            style.insert("preset".into(), json!("outline"));
            style.insert("font_size_fraction".into(), json!(0.07));
            style.insert("color".into(), json!("#ffffff"));
            style.insert("outline_width".into(), json!(3.0));
            style.insert("outline_color".into(), json!("#101010"));
            style.insert("highlight_bg".into(), json!("#f5a623"));
            style.insert("highlight_fg".into(), json!("#111111"));
            style.insert("position".into(), json!([0.5, 0.78]));
        }
        other => {
            return Err(ToolError::with_details(
                "invalid_preset",
                format!(
                    "unknown text preset '{other}'; use {}",
                    TEXT_PRESETS.join(", ")
                ),
                json!({"text_presets": TEXT_PRESETS}),
            ));
        }
    }
    Ok(style)
}

/// Build the caption op for a text preset over `range`, with optional
/// overrides (for example `BrandKit.caption_style`) merged on top.
pub fn text_preset_ops(
    preset: &str,
    text: &str,
    range: TimeRange,
    caption_id: CaptionId,
    overrides: Option<&Params>,
) -> Result<Vec<Op>, ToolError> {
    let mut style = text_preset_style(preset)?;
    if let Some(overrides) = overrides {
        for (key, value) in overrides {
            style.insert(key.clone(), value.clone());
        }
    }
    let mut caption = Caption::new(caption_id, text, range)
        .map_err(|err| ToolError::invalid(format!("invalid caption: {err}")))?;
    caption.style = style;
    Ok(vec![Op::AddCaption { caption }])
}

/// Build the full pilot preset plan for one clip (camera + lighting, optional text).
pub fn preset_ops(
    track_id: &TrackId,
    clip: &Clip,
    options: &serde_json::Map<String, Value>,
    caption_id: Option<CaptionId>,
    caption_text: Option<&str>,
    style_overrides: Option<&Params>,
) -> Result<Vec<Op>, ToolError> {
    let mut ops = Vec::new();
    let mut effects = used_effects(clip);
    let mut keyframes = used_keyframes(clip);
    if let Some(camera) = options.get("camera").and_then(Value::as_str) {
        ops.extend(camera_preset_ops_with_used(
            track_id,
            clip,
            camera,
            &mut effects,
            &mut keyframes,
        )?);
    }
    if let Some(mood) = options.get("mood").and_then(Value::as_str) {
        ops.extend(lighting_preset_ops_with_used(
            track_id,
            clip,
            mood,
            &mut effects,
        )?);
    }
    if let Some(text) = caption_text {
        let preset = options
            .get("text_preset")
            .and_then(Value::as_str)
            .unwrap_or("lower-third");
        let caption_id =
            caption_id.ok_or_else(|| ToolError::internal("missing caption id for text preset"))?;
        let range = TimeRange::from_start_duration(clip.start, clip.duration)
            .map_err(|err| ToolError::invalid(format!("invalid caption range: {err}")))?;
        ops.extend(text_preset_ops(
            preset,
            text,
            range,
            caption_id,
            style_overrides,
        )?);
    }
    Ok(ops)
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

/// Capability listing for `capabilities` output and docs.
#[must_use]
pub fn capabilities() -> Value {
    json!({
        "style": STYLE_NAME,
        "description": STYLE_DESCRIPTION,
        "camera_presets": CAMERA_PRESETS,
        "lighting_moods": LIGHTING_MOODS,
        "text_presets": TEXT_PRESETS
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_model::{ClipId, Project};
    use chamfer_ops::apply_batch;

    fn sample_clip() -> Clip {
        Clip::new(
            ClipId::new("clip-1"),
            "Clip",
            Tick::from_seconds(1).unwrap(),
            Tick::from_seconds(2).unwrap(),
        )
    }

    #[test]
    fn preset_counts_match_the_pilot_scope() {
        assert_eq!(STYLE_NAME, "layered-paper");
        assert_eq!(CAMERA_PRESETS.len(), 4);
        assert_eq!(LIGHTING_MOODS.len(), 3);
        assert_eq!(TEXT_PRESETS.len(), 3);
        let caps = capabilities();
        assert_eq!(caps["style"], "layered-paper");
        assert_eq!(caps["camera_presets"].as_array().unwrap().len(), 4);
        assert_eq!(caps["lighting_moods"].as_array().unwrap().len(), 3);
        assert_eq!(caps["text_presets"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn every_camera_mood_and_text_preset_builds_valid_ops() {
        let track = TrackId::new("V1");
        let clip = sample_clip();
        let mut project = Project::new("Directing");
        let sequence = project.sequence_mut().unwrap();
        let track_mut = sequence.track_mut(&track).unwrap();
        track_mut.clips.push(clip.clone());
        let mut value = serde_json::Map::new();
        for camera in CAMERA_PRESETS {
            value.insert("camera".into(), json!(camera));
            let ops = camera_preset_ops(&track, &clip, camera).expect("camera ops");
            assert!(ops.len() >= 3, "camera {camera} ops: {ops:?}");
            let mut candidate = project.clone();
            apply_batch(&mut candidate, &chamfer_ops::OpBatch::new(0, ops))
                .unwrap_or_else(|err| panic!("camera {camera} batch failed: {err}"));
        }
        for mood in LIGHTING_MOODS {
            let ops = lighting_preset_ops(&track, &clip, mood).expect("lighting ops");
            assert_eq!(ops.len(), 2);
            let mut candidate = project.clone();
            apply_batch(&mut candidate, &chamfer_ops::OpBatch::new(0, ops))
                .unwrap_or_else(|err| panic!("mood {mood} batch failed: {err}"));
        }
        for preset in TEXT_PRESETS {
            let style = text_preset_style(preset).expect("style");
            assert!(
                style.contains_key("preset"),
                "style for {preset}: {style:?}"
            );
            let range = TimeRange::from_start_duration(clip.start, clip.duration).unwrap();
            let ops = text_preset_ops(preset, "Hello", range, CaptionId::new("cap-1"), None)
                .expect("text ops");
            let mut candidate = project.clone();
            apply_batch(&mut candidate, &chamfer_ops::OpBatch::new(0, ops))
                .unwrap_or_else(|err| panic!("text {preset} batch failed: {err}"));
        }
        value.insert("camera".into(), json!("push-in"));
        value.insert("mood".into(), json!("warm-afternoon"));
        value.insert("text_preset".into(), json!("title-card"));
        let mut brand_style = Params::new();
        brand_style.insert("color".into(), json!("#123456"));
        let combined = preset_ops(
            &track,
            &clip,
            &value,
            Some(CaptionId::new("cap-1")),
            Some("Title"),
            Some(&brand_style),
        )
        .expect("combined ops");
        let mut candidate = project.clone();
        apply_batch(&mut candidate, &chamfer_ops::OpBatch::new(0, combined))
            .expect("combined batch");
        let rendered = candidate.sequence().unwrap().tracks[0].clips[0].clone();
        assert!(rendered.effects.len() >= 3);
        assert!(rendered.keyframes.len() >= 2);
        assert_eq!(candidate.captions.len(), 1);
        assert_eq!(candidate.captions[0].style["preset"], "bold");
        assert_eq!(candidate.captions[0].style["color"], "#123456");
        // Deterministic: the same preset options give the same ops.
        let again = preset_ops(
            &track,
            &clip,
            &value,
            Some(CaptionId::new("cap-1")),
            Some("Title"),
            Some(&brand_style),
        )
        .unwrap();
        let first = preset_ops(
            &track,
            &clip,
            &value,
            Some(CaptionId::new("cap-1")),
            Some("Title"),
            Some(&brand_style),
        )
        .unwrap();
        assert_eq!(first, again);
    }

    #[test]
    fn unknown_presets_are_rejected() {
        let track = TrackId::new("V1");
        let clip = sample_clip();
        assert!(camera_preset_ops(&track, &clip, "spin").is_err());
        assert!(lighting_preset_ops(&track, &clip, "disco").is_err());
        assert!(text_preset_style("neon").is_err());
    }
}
