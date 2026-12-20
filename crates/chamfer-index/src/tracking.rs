//! Subject tracking for guided reframing (M6-09).
//!
//! Subject hints come from a deterministic saliency estimate: compare every
//! pixel to the frame's border background and take the weighted centroid. The
//! result feeds `vertical-reframe` focus keyframes.

use crate::{SubjectHint, Subjects};

/// One decoded frame sample used for subject tracking.
#[derive(Clone, Debug)]
pub struct SampleFrame {
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub width: u32,
    pub height: u32,
    /// Tight RGBA8 pixels.
    pub rgba: Vec<u8>,
}

/// Estimate the subject focus for one RGBA frame.
///
/// Returns `(focus_x, focus_y, confidence)` with focus normalized to `[0, 1]`.
#[must_use]
pub fn subject_focus(width: u32, height: u32, rgba: &[u8]) -> (f32, f32, f32) {
    if width == 0 || height == 0 {
        return (0.5, 0.5, 0.0);
    }
    let w = width as usize;
    let h = height as usize;
    if rgba.len() < w * h * 4 {
        return (0.5, 0.5, 0.0);
    }
    // Background estimate from the frame border.
    let mut bg = [0.0f64; 3];
    let mut bg_count = 0.0f64;
    let mut add_border = |x: usize, y: usize| {
        let offset = (y * w + x) * 4;
        bg[0] += f64::from(rgba[offset]);
        bg[1] += f64::from(rgba[offset + 1]);
        bg[2] += f64::from(rgba[offset + 2]);
        bg_count += 1.0;
    };
    for x in 0..w {
        add_border(x, 0);
        add_border(x, h - 1);
    }
    for y in 0..h {
        add_border(0, y);
        add_border(w - 1, y);
    }
    if bg_count > 0.0 {
        for channel in &mut bg {
            *channel /= bg_count;
        }
    }
    let mut sum_weight = 0.0f64;
    let mut sum_x = 0.0f64;
    let mut sum_y = 0.0f64;
    let max_distance = 441.67294f64;
    for y in 0..h {
        for x in 0..w {
            let offset = (y * w + x) * 4;
            let dr = f64::from(rgba[offset]) - bg[0];
            let dg = f64::from(rgba[offset + 1]) - bg[1];
            let db = f64::from(rgba[offset + 2]) - bg[2];
            let distance = (dr * dr + dg * dg + db * db).sqrt() / max_distance;
            // Sharpen the weight so strong foreground dominates mild noise.
            let weight = (distance * distance).clamp(0.0, 1.0);
            sum_weight += weight;
            sum_x += weight * (x as f64 + 0.5);
            sum_y += weight * (y as f64 + 0.5);
        }
    }
    if sum_weight <= 1e-9 {
        return (0.5, 0.5, 0.0);
    }
    let focus_x = (sum_x / sum_weight / w as f64) as f32;
    let focus_y = (sum_y / sum_weight / h as f64) as f32;
    let foreground_fraction = sum_weight / (w as f64 * h as f64);
    let confidence = (foreground_fraction * 4.0).clamp(0.0, 1.0) as f32;
    (focus_x.clamp(0.0, 1.0), focus_y.clamp(0.0, 1.0), confidence)
}

/// Build subject hints for a sequence of sampled frames.
#[must_use]
pub fn track_subject(samples: &[SampleFrame]) -> Subjects {
    let mut hints = Vec::with_capacity(samples.len());
    for sample in samples {
        let (focus_x, focus_y, confidence) =
            subject_focus(sample.width, sample.height, &sample.rgba);
        hints.push(SubjectHint {
            label: "subject".into(),
            start_ticks: sample.start_ticks,
            end_ticks: sample.end_ticks,
            focus_x,
            focus_y,
            asset_id: None,
        });
        if confidence <= 0.0 && hints.len() == 1 && samples.len() > 1 {
            // Keep going; later samples may have a clear subject.
        }
    }
    Subjects { hints }
}
