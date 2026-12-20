//! Keyframe curve helpers (M6-03): shared bezier evaluation and sampled curve
//! previews used by the API and the desktop curve editor. Both preview and
//! export read keyframes through the same evaluator.

use crate::eval::sample_keyframes;
use chamfer_model::Clip;

/// Common cubic-bezier curve presets as `[x1, y1, x2, y2]` handles.
pub const CURVE_PRESETS: &[(&str, [f64; 4])] = &[
    ("linear", [0.0, 0.0, 1.0, 1.0]),
    ("ease", [0.25, 0.1, 0.25, 1.0]),
    ("ease_in", [0.42, 0.0, 1.0, 1.0]),
    ("ease_out", [0.0, 0.0, 0.58, 1.0]),
    ("ease_in_out", [0.42, 0.0, 0.58, 1.0]),
];

/// One sampled point on a keyframed property curve.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CurveSample {
    pub time_ticks: i64,
    pub value: f64,
}

/// Evaluate a clip property at a clip-local tick using the shared evaluator.
#[must_use]
pub fn evaluate_property(
    clip: &Clip,
    property: &str,
    local_time: chamfer_time::Tick,
) -> Option<f64> {
    sample_keyframes(clip, property, local_time)
}

/// Sample a property curve at `samples` points evenly spaced over the clip
/// duration (inclusive endpoints). Returns an empty list when the property has
/// no keyframes.
#[must_use]
pub fn sample_curve(clip: &Clip, property: &str, samples: usize) -> Vec<CurveSample> {
    if !clip
        .keyframes
        .iter()
        .any(|keyframe| keyframe.property == property)
    {
        return Vec::new();
    }
    let samples = samples.clamp(2, 2048);
    let duration = clip.duration.get().max(0);
    let mut out = Vec::with_capacity(samples);
    for index in 0..samples {
        let time = if samples <= 1 {
            0
        } else {
            duration * index as i64 / (samples - 1) as i64
        };
        if let Some(value) = sample_keyframes(clip, property, chamfer_time::Tick(time)) {
            out.push(CurveSample {
                time_ticks: time,
                value,
            });
        }
    }
    out
}

/// Evaluate the unit cubic-bezier easing at `t` in `[0, 1]` (same solver as
/// the evaluator) for curve-editor handle previews.
#[must_use]
pub fn bezier_ease(t: f64, points: [f64; 4]) -> f64 {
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
