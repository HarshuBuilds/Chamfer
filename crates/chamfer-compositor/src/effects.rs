//! Effect catalog, parameter schemas, and 3D LUT parsing (M1-06).

use crate::{CompositorError, Crop, ResolvedEffect, Transform};
use chamfer_model::Params;
use serde_json::{json, Value};

/// A parsed layer effect: either a layer property or a pixel effect.
#[derive(Clone, Debug, PartialEq)]
pub enum ParsedEffect {
    Opacity(f32),
    Crop(Crop),
    Transform(Transform),
    Effect(ResolvedEffect),
}

/// All effect kinds supported by the v1 compositor.
pub const EFFECT_KINDS: &[&str] = &[
    "opacity",
    "crop",
    "transform",
    "brightness_contrast_saturation",
    "blur",
    "sharpen",
    "vignette",
    "grain",
    "lut3d",
    "hue_saturation",
    "color_wheels",
    "rgb_curves",
    "tint",
];

/// True when `kind` is a known effect kind.
#[must_use]
pub fn is_known_kind(kind: &str) -> bool {
    EFFECT_KINDS.contains(&kind)
}

fn number(params: &Params, key: &str) -> Result<Option<f64>, CompositorError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => {
            value
                .as_f64()
                .map(Some)
                .ok_or_else(|| CompositorError::InvalidParams {
                    kind: "effect".into(),
                    message: format!("param '{key}' is not a finite number"),
                })
        }
        Some(Value::String(text)) => {
            text.trim()
                .parse::<f64>()
                .map(Some)
                .map_err(|_| CompositorError::InvalidParams {
                    kind: "effect".into(),
                    message: format!("param '{key}' is not a number"),
                })
        }
        Some(_) => Err(CompositorError::InvalidParams {
            kind: "effect".into(),
            message: format!("param '{key}' must be a number"),
        }),
    }
}

fn f32_param(
    params: &Params,
    key: &str,
    default: f32,
    min: Option<f32>,
    max: Option<f32>,
) -> Result<f32, CompositorError> {
    let value = match number(params, key)? {
        Some(raw) => raw as f32,
        None => default,
    };
    if !value.is_finite() {
        return Err(CompositorError::InvalidParams {
            kind: "effect".into(),
            message: format!("param '{key}' must be finite"),
        });
    }
    let mut clamped = value;
    if let Some(min) = min {
        clamped = clamped.max(min);
    }
    if let Some(max) = max {
        clamped = clamped.min(max);
    }
    Ok(clamped)
}

fn bool_param(params: &Params, key: &str, default: bool) -> bool {
    match params.get(key) {
        Some(Value::Bool(value)) => *value,
        _ => default,
    }
}

fn string_param(params: &Params, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Parse one model effect kind and its params into a resolved effect.
pub fn parse_effect(kind: &str, params: &Params) -> Result<ParsedEffect, CompositorError> {
    match kind {
        "opacity" => {
            let value = f32_param(params, "value", 1.0, Some(0.0), Some(1.0))?;
            Ok(ParsedEffect::Opacity(value))
        }
        "crop" => Ok(ParsedEffect::Crop(Crop {
            left: f32_param(params, "left", 0.0, Some(0.0), Some(0.99))?,
            top: f32_param(params, "top", 0.0, Some(0.0), Some(0.99))?,
            right: f32_param(params, "right", 0.0, Some(0.0), Some(0.99))?,
            bottom: f32_param(params, "bottom", 0.0, Some(0.0), Some(0.99))?,
        })),
        "transform" => {
            let scale = f32_param(params, "scale", 1.0, Some(0.01), Some(100.0))?;
            Ok(ParsedEffect::Transform(Transform {
                translate_x: f32_param(params, "translate_x", 0.0, None, None)?,
                translate_y: f32_param(params, "translate_y", 0.0, None, None)?,
                scale_x: f32_param(params, "scale_x", scale, Some(0.01), Some(100.0))?,
                scale_y: f32_param(params, "scale_y", scale, Some(0.01), Some(100.0))?,
                rotation_degrees: f32_param(params, "rotation", 0.0, None, None)?,
                anchor_x: f32_param(params, "anchor_x", 0.5, Some(0.0), Some(1.0))?,
                anchor_y: f32_param(params, "anchor_y", 0.5, Some(0.0), Some(1.0))?,
            }))
        }
        "brightness_contrast_saturation" => {
            let brightness = f32_param(params, "brightness", 0.0, Some(-1.0), Some(1.0))?;
            let contrast = f32_param(params, "contrast", 0.0, Some(-1.0), Some(1.0))?;
            let saturation = f32_param(params, "saturation", 1.0, Some(0.0), Some(2.0))?;
            Ok(ParsedEffect::Effect(
                ResolvedEffect::BrightnessContrastSaturation {
                    brightness,
                    contrast,
                    saturation,
                },
            ))
        }
        "blur" => {
            let sigma = f32_param(params, "sigma", 4.0, Some(0.0), Some(64.0))?;
            Ok(ParsedEffect::Effect(ResolvedEffect::Blur { sigma }))
        }
        "sharpen" => {
            let amount = f32_param(params, "amount", 0.5, Some(0.0), Some(2.0))?;
            Ok(ParsedEffect::Effect(ResolvedEffect::Sharpen { amount }))
        }
        "vignette" => {
            let amount = f32_param(params, "amount", 0.5, Some(0.0), Some(1.0))?;
            let smoothness = f32_param(params, "smoothness", 0.5, Some(0.0), Some(1.0))?;
            Ok(ParsedEffect::Effect(ResolvedEffect::Vignette {
                amount,
                smoothness,
            }))
        }
        "grain" => {
            let amount = f32_param(params, "amount", 0.1, Some(0.0), Some(1.0))?;
            let seed = number(params, "seed")?
                .map(|value| value.max(0.0) as u32)
                .unwrap_or(0);
            Ok(ParsedEffect::Effect(ResolvedEffect::Grain { amount, seed }))
        }
        "lut3d" => {
            let lut = parse_lut_params(params)?;
            Ok(ParsedEffect::Effect(lut))
        }
        "hue_saturation" => {
            let hue_degrees = f32_param(params, "hue", 0.0, Some(-180.0), Some(180.0))?;
            let saturation = f32_param(params, "saturation", 1.0, Some(0.0), Some(4.0))?;
            Ok(ParsedEffect::Effect(ResolvedEffect::HueSaturation {
                hue_degrees,
                saturation,
            }))
        }
        "color_wheels" => {
            let lift = vec3_param(params, "lift", [0.0, 0.0, 0.0])?;
            let gamma = vec3_param(params, "gamma", [1.0, 1.0, 1.0])?;
            let gain = vec3_param(params, "gain", [1.0, 1.0, 1.0])?;
            Ok(ParsedEffect::Effect(ResolvedEffect::ColorWheels {
                lift: [
                    lift[0].clamp(-1.0, 1.0),
                    lift[1].clamp(-1.0, 1.0),
                    lift[2].clamp(-1.0, 1.0),
                ],
                gamma: [
                    gamma[0].clamp(0.1, 4.0),
                    gamma[1].clamp(0.1, 4.0),
                    gamma[2].clamp(0.1, 4.0),
                ],
                gain: [
                    gain[0].clamp(0.0, 4.0),
                    gain[1].clamp(0.0, 4.0),
                    gain[2].clamp(0.0, 4.0),
                ],
            }))
        }
        "rgb_curves" => {
            let r = parse_curve(params, "r")?;
            let g = parse_curve(params, "g")?;
            let b = parse_curve(params, "b")?;
            Ok(ParsedEffect::Effect(ResolvedEffect::Lut3D {
                size: 16,
                data: curves_to_lut(&r, &g, &b, 16),
            }))
        }
        "tint" => {
            let color = match string_param(params, "color") {
                Some(text) => parse_hex_color(&text)?,
                None => {
                    let r = f32_param(params, "r", 1.0, Some(0.0), Some(1.0))?;
                    let g = f32_param(params, "g", 1.0, Some(0.0), Some(1.0))?;
                    let b = f32_param(params, "b", 1.0, Some(0.0), Some(1.0))?;
                    [r, g, b]
                }
            };
            let amount = f32_param(params, "amount", 1.0, Some(0.0), Some(1.0))?;
            Ok(ParsedEffect::Effect(ResolvedEffect::Tint { color, amount }))
        }
        other => Err(CompositorError::UnknownEffect(other.to_owned())),
    }
}

fn vec3_param(params: &Params, key: &str, default: [f32; 3]) -> Result<[f32; 3], CompositorError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Array(items)) if items.len() == 3 => {
            let mut out = default;
            for (index, item) in items.iter().enumerate() {
                out[index] = item
                    .as_f64()
                    .ok_or_else(|| CompositorError::InvalidParams {
                        kind: "color_wheels".into(),
                        message: format!("param '{key}' must contain three numbers"),
                    })? as f32;
            }
            Ok(out)
        }
        Some(Value::String(text)) => {
            let parts: Vec<&str> = text.split(',').map(str::trim).collect();
            if parts.len() != 3 {
                return Err(CompositorError::InvalidParams {
                    kind: "color_wheels".into(),
                    message: format!("param '{key}' must contain three numbers"),
                });
            }
            let mut out = default;
            for (index, part) in parts.iter().enumerate() {
                out[index] = part
                    .parse::<f32>()
                    .map_err(|_| CompositorError::InvalidParams {
                        kind: "color_wheels".into(),
                        message: format!("param '{key}' is not numeric"),
                    })?;
            }
            Ok(out)
        }
        Some(_) => Err(CompositorError::InvalidParams {
            kind: "color_wheels".into(),
            message: format!("param '{key}' must be an array of three numbers"),
        }),
    }
}

/// Parse an RGB curve: either `[[x, y], ...]` control points or a list of
/// evenly spaced values, always including endpoints 0 and 1.
fn parse_curve(params: &Params, key: &str) -> Result<Vec<(f32, f32)>, CompositorError> {
    let identity = vec![(0.0f32, 0.0f32), (1.0, 1.0)];
    let Some(value) = params.get(key) else {
        return Ok(identity);
    };
    let Some(items) = value.as_array() else {
        return Err(CompositorError::InvalidParams {
            kind: "rgb_curves".into(),
            message: format!("curve '{key}' must be an array"),
        });
    };
    if items.is_empty() {
        return Ok(identity);
    }
    let mut points: Vec<(f32, f32)> = Vec::new();
    let pair_style = items
        .first()
        .is_some_and(|item| item.as_array().is_some_and(|pair| pair.len() == 2));
    if pair_style {
        for item in items {
            let pair = item
                .as_array()
                .ok_or_else(|| CompositorError::InvalidParams {
                    kind: "rgb_curves".into(),
                    message: format!("curve '{key}' points must be [x, y] pairs"),
                })?;
            let x = pair[0].as_f64().unwrap_or(0.0) as f32;
            let y = pair[1].as_f64().unwrap_or(0.0) as f32;
            points.push((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
        }
    } else {
        let count = items.len();
        for (index, item) in items.iter().enumerate() {
            let y = item
                .as_f64()
                .ok_or_else(|| CompositorError::InvalidParams {
                    kind: "rgb_curves".into(),
                    message: format!("curve '{key}' values must be numbers"),
                })? as f32;
            let x = if count == 1 {
                0.5
            } else {
                index as f32 / (count - 1) as f32
            };
            points.push((x, y.clamp(0.0, 1.0)));
        }
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    if points.first().is_none_or(|point| point.0 > 0.0) {
        points.insert(0, (0.0, 0.0));
    }
    if points.last().is_none_or(|point| point.0 < 1.0) {
        points.push((1.0, 1.0));
    }
    Ok(points)
}

fn eval_curve(points: &[(f32, f32)], x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if points.is_empty() {
        return x;
    }
    if x <= points[0].0 {
        return points[0].1;
    }
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if x <= x1 {
            if (x1 - x0).abs() <= f32::EPSILON {
                return y1;
            }
            let t = (x - x0) / (x1 - x0);
            return y0 + (y1 - y0) * t;
        }
    }
    points[points.len() - 1].1
}

fn curves_to_lut(r: &[(f32, f32)], g: &[(f32, f32)], b: &[(f32, f32)], size: u32) -> Vec<f32> {
    let n = size as usize;
    let mut data = vec![0.0f32; n * n * n * 3];
    let max = (n - 1) as f32;
    for bi in 0..n {
        for gi in 0..n {
            for ri in 0..n {
                let index = (ri + gi * n + bi * n * n) * 3;
                data[index] = eval_curve(r, ri as f32 / max);
                data[index + 1] = eval_curve(g, gi as f32 / max);
                data[index + 2] = eval_curve(b, bi as f32 / max);
            }
        }
    }
    data
}

fn parse_hex_color(text: &str) -> Result<[f32; 3], CompositorError> {
    let hex = text.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(CompositorError::InvalidParams {
            kind: "tint".into(),
            message: "param 'color' must be a 6-digit hex color".into(),
        });
    }
    let channel = |range: std::ops::Range<usize>| -> Result<f32, CompositorError> {
        u8::from_str_radix(&hex[range], 16)
            .map(|value| f32::from(value) / 255.0)
            .map_err(|_| CompositorError::InvalidParams {
                kind: "tint".into(),
                message: "param 'color' must be a 6-digit hex color".into(),
            })
    };
    Ok([channel(0..2)?, channel(2..4)?, channel(4..6)?])
}

fn parse_lut_params(params: &Params) -> Result<ResolvedEffect, CompositorError> {
    // Either a `.cube` text payload or pre-parsed size/data.
    if let Some(text) = string_param(params, "cube") {
        let lut = parse_cube(&text)?;
        return Ok(lut);
    }
    let size_value = params.get("size").and_then(Value::as_f64).ok_or_else(|| {
        CompositorError::InvalidParams {
            kind: "lut3d".into(),
            message: "lut3d needs 'size' and 'data' (or a 'cube' text)".into(),
        }
    })?;
    if !(2.0..=64.0).contains(&size_value) {
        return Err(CompositorError::InvalidLut(format!(
            "size {size_value} must be between 2 and 64"
        )));
    }
    let size = size_value.round() as u32;
    let expected = (size * size * size * 3) as usize;
    let data_value = params
        .get("data")
        .ok_or_else(|| CompositorError::InvalidParams {
            kind: "lut3d".into(),
            message: "missing 'data' array".into(),
        })?;
    let data = parse_lut_data(data_value, expected)?;
    Ok(ResolvedEffect::Lut3D { size, data })
}

fn parse_lut_data(value: &Value, expected: usize) -> Result<Vec<f32>, CompositorError> {
    let mut data = Vec::with_capacity(expected);
    match value {
        Value::Array(entries) => {
            for entry in entries {
                match entry {
                    Value::Number(number) => {
                        let v = number.as_f64().ok_or_else(|| {
                            CompositorError::InvalidLut("non-finite value".into())
                        })?;
                        data.push(v as f32);
                    }
                    Value::Array(triplet) => {
                        if triplet.len() != 3 {
                            return Err(CompositorError::InvalidLut(
                                "each LUT row must have 3 components".into(),
                            ));
                        }
                        for component in triplet {
                            let v = component.as_f64().ok_or_else(|| {
                                CompositorError::InvalidLut("non-numeric LUT row".into())
                            })?;
                            data.push(v as f32);
                        }
                    }
                    _ => {
                        return Err(CompositorError::InvalidLut(
                            "LUT data must be numbers or [r,g,b] rows".into(),
                        ))
                    }
                }
            }
        }
        _ => {
            return Err(CompositorError::InvalidLut(
                "LUT data must be an array".into(),
            ))
        }
    }
    if data.len() != expected {
        return Err(CompositorError::InvalidLut(format!(
            "LUT has {} values, expected {expected}",
            data.len()
        )));
    }
    Ok(data)
}

/// Parse an Adobe `.cube` 3D LUT (size 2..64, domain 0..1).
pub fn parse_cube(text: &str) -> Result<ResolvedEffect, CompositorError> {
    let mut size: Option<u32> = None;
    let mut data: Vec<f32> = Vec::new();
    for (line_number, raw_line) in text.lines().enumerate() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let first = parts.next().unwrap_or("");
        let upper = first.to_ascii_uppercase();
        if upper == "TITLE" || upper == "LUT_1D_SIZE" {
            continue;
        }
        if upper == "LUT_3D_SIZE" {
            let parsed = parts
                .next()
                .and_then(|text| text.parse::<u32>().ok())
                .ok_or_else(|| {
                    CompositorError::InvalidLut(format!(
                        "line {}: invalid LUT_3D_SIZE",
                        line_number + 1
                    ))
                })?;
            if !(2..=64).contains(&parsed) {
                return Err(CompositorError::InvalidLut(format!(
                    "LUT size {parsed} must be between 2 and 64"
                )));
            }
            size = Some(parsed);
            continue;
        }
        if upper == "DOMAIN_MIN" || upper == "DOMAIN_MAX" {
            let expected = if upper == "DOMAIN_MIN" { 0.0 } else { 1.0 };
            for value in parts.take(3) {
                let parsed = value.parse::<f32>().map_err(|_| {
                    CompositorError::InvalidLut(format!(
                        "line {}: invalid {upper} value",
                        line_number + 1
                    ))
                })?;
                if (parsed - expected).abs() > 1e-4 {
                    return Err(CompositorError::InvalidLut(format!(
                        "{upper} must be {expected} for v1 LUTs"
                    )));
                }
            }
            continue;
        }
        // LUT data row.
        let r = first.parse::<f32>().map_err(|_| {
            CompositorError::InvalidLut(format!("line {}: expected r g b", line_number + 1))
        })?;
        let g = parts
            .next()
            .and_then(|text| text.parse::<f32>().ok())
            .ok_or_else(|| {
                CompositorError::InvalidLut(format!("line {}: expected r g b", line_number + 1))
            })?;
        let b = parts
            .next()
            .and_then(|text| text.parse::<f32>().ok())
            .ok_or_else(|| {
                CompositorError::InvalidLut(format!("line {}: expected r g b", line_number + 1))
            })?;
        data.extend_from_slice(&[r, g, b]);
    }
    let size = size.ok_or_else(|| CompositorError::InvalidLut("missing LUT_3D_SIZE".into()))?;
    let expected = (size * size * size * 3) as usize;
    if data.len() != expected {
        return Err(CompositorError::InvalidLut(format!(
            "LUT has {} values, expected {expected}",
            data.len()
        )));
    }
    Ok(ResolvedEffect::Lut3D { size, data })
}

/// Build a simple identity LUT for tests.
#[must_use]
pub fn identity_lut(size: u32) -> ResolvedEffect {
    let mut data = Vec::with_capacity((size * size * size * 3) as usize);
    let divisor = (size - 1).max(1) as f32;
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                data.push(r as f32 / divisor);
                data.push(g as f32 / divisor);
                data.push(b as f32 / divisor);
            }
        }
    }
    ResolvedEffect::Lut3D { size, data }
}

/// JSON Schema-style description of an effect's parameters.
#[must_use]
pub fn param_schema(kind: &str) -> Option<Value> {
    let schema = match kind {
        "opacity" => json!({
            "kind": "opacity",
            "properties": {
                "value": { "type": "number", "default": 1.0, "min": 0.0, "max": 1.0 }
            }
        }),
        "crop" => json!({
            "kind": "crop",
            "properties": {
                "left": { "type": "number", "default": 0.0, "min": 0.0, "max": 0.99 },
                "top": { "type": "number", "default": 0.0, "min": 0.0, "max": 0.99 },
                "right": { "type": "number", "default": 0.0, "min": 0.0, "max": 0.99 },
                "bottom": { "type": "number", "default": 0.0, "min": 0.0, "max": 0.99 }
            }
        }),
        "transform" => json!({
            "kind": "transform",
            "properties": {
                "translate_x": { "type": "number", "default": 0.0 },
                "translate_y": { "type": "number", "default": 0.0 },
                "scale": { "type": "number", "default": 1.0, "min": 0.01, "max": 100.0 },
                "scale_x": { "type": "number", "default": 1.0, "min": 0.01, "max": 100.0 },
                "scale_y": { "type": "number", "default": 1.0, "min": 0.01, "max": 100.0 },
                "rotation": { "type": "number", "default": 0.0 },
                "anchor_x": { "type": "number", "default": 0.5, "min": 0.0, "max": 1.0 },
                "anchor_y": { "type": "number", "default": 0.5, "min": 0.0, "max": 1.0 }
            }
        }),
        "brightness_contrast_saturation" => json!({
            "kind": "brightness_contrast_saturation",
            "properties": {
                "brightness": { "type": "number", "default": 0.0, "min": -1.0, "max": 1.0 },
                "contrast": { "type": "number", "default": 0.0, "min": -1.0, "max": 1.0 },
                "saturation": { "type": "number", "default": 1.0, "min": 0.0, "max": 2.0 }
            }
        }),
        "blur" => json!({
            "kind": "blur",
            "properties": {
                "sigma": { "type": "number", "default": 4.0, "min": 0.0, "max": 64.0 }
            }
        }),
        "sharpen" => json!({
            "kind": "sharpen",
            "properties": {
                "amount": { "type": "number", "default": 0.5, "min": 0.0, "max": 2.0 }
            }
        }),
        "vignette" => json!({
            "kind": "vignette",
            "properties": {
                "amount": { "type": "number", "default": 0.5, "min": 0.0, "max": 1.0 },
                "smoothness": { "type": "number", "default": 0.5, "min": 0.0, "max": 1.0 }
            }
        }),
        "grain" => json!({
            "kind": "grain",
            "properties": {
                "amount": { "type": "number", "default": 0.1, "min": 0.0, "max": 1.0 },
                "seed": { "type": "integer", "default": 0, "min": 0 }
            }
        }),
        "lut3d" => json!({
            "kind": "lut3d",
            "properties": {
                "size": { "type": "integer", "default": 17, "min": 2, "max": 64 },
                "data": { "type": "array", "description": "size^3 RGB triplets, red index fastest" },
                "cube": { "type": "string", "description": "Adobe .cube LUT text" }
            }
        }),
        "hue_saturation" => json!({
            "kind": "hue_saturation",
            "properties": {
                "hue": { "type": "number", "default": 0.0, "min": -180.0, "max": 180.0 },
                "saturation": { "type": "number", "default": 1.0, "min": 0.0, "max": 4.0 }
            }
        }),
        "color_wheels" => json!({
            "kind": "color_wheels",
            "properties": {
                "lift": { "type": "array", "default": [0.0, 0.0, 0.0], "description": "Shadow lift [r, g, b]" },
                "gamma": { "type": "array", "default": [1.0, 1.0, 1.0], "description": "Midtone gamma [r, g, b]" },
                "gain": { "type": "array", "default": [1.0, 1.0, 1.0], "description": "Highlight gain [r, g, b]" }
            }
        }),
        "rgb_curves" => json!({
            "kind": "rgb_curves",
            "properties": {
                "r": { "type": "array", "description": "Red control points [[x, y], ...] or evenly spaced values" },
                "g": { "type": "array", "description": "Green control points [[x, y], ...] or evenly spaced values" },
                "b": { "type": "array", "description": "Blue control points [[x, y], ...] or evenly spaced values" }
            }
        }),
        "tint" => json!({
            "kind": "tint",
            "properties": {
                "color": { "type": "string", "default": "#ffffff", "description": "Hex color (#rrggbb)" },
                "r": { "type": "number", "default": 1.0, "min": 0.0, "max": 1.0 },
                "g": { "type": "number", "default": 1.0, "min": 0.0, "max": 1.0 },
                "b": { "type": "number", "default": 1.0, "min": 0.0, "max": 1.0 },
                "amount": { "type": "number", "default": 1.0, "min": 0.0, "max": 1.0 }
            }
        }),
        _ => return None,
    };
    Some(schema)
}

/// Parse helper for boolean params used by callers.
#[must_use]
pub fn get_bool(params: &Params, key: &str, default: bool) -> bool {
    bool_param(params, key, default)
}
