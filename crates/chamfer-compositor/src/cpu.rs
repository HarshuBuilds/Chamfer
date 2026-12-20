//! Deterministic CPU reference renderer mirroring the WGSL shaders.

use crate::color::{grain_hash, linear_to_srgb_u8, smoothstep, srgb_u8_to_linear, LUMA_WEIGHTS};
use crate::effects::ParsedEffect;
use crate::transitions::{kind_code, Direction, TransitionKind, TransitionSpec};
use crate::{CompositorError, FrameImage, Layer, ResolvedEffect, Scene};
use std::f32::consts::PI;

/// CPU reference renderer.
#[derive(Clone, Debug, Default)]
pub struct CpuRenderer;

impl CpuRenderer {
    /// Create a CPU renderer.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Render a scene to an sRGB RGBA8 frame.
    pub fn render(&self, scene: &Scene) -> Result<FrameImage, CompositorError> {
        if scene.width == 0 || scene.height == 0 {
            return Err(CompositorError::InvalidScene(
                "scene dimensions must be positive".into(),
            ));
        }
        let width = scene.width as usize;
        let height = scene.height as usize;
        let bg = scene.background;
        // Topmost full-frame opaque identity layer with no effects needs no
        // compositing and preserves its sRGB bytes exactly.
        if let Some(layer) = scene.layers.last() {
            if layer_covers_canvas_opaque(layer, width, height) {
                return FrameImage::new(scene.width, scene.height, layer.image.pixels.clone());
            }
        }
        // Canvas is premultiplied linear RGBA.
        let mut canvas = vec![[bg[0] * bg[3], bg[1] * bg[3], bg[2] * bg[3], bg[3]]; width * height];

        for layer in &scene.layers {
            let mut buffer = render_layer(layer, width, height)?;
            for effect in &layer.effects {
                apply_effect(&mut buffer, width, height, effect);
            }
            for (index, pixel) in buffer.iter().enumerate() {
                let src = *pixel;
                let alpha = src[3].clamp(0.0, 1.0);
                let dst = canvas[index];
                let inv = 1.0 - alpha;
                canvas[index] = [
                    src[0] * alpha + dst[0] * inv,
                    src[1] * alpha + dst[1] * inv,
                    src[2] * alpha + dst[2] * inv,
                    alpha + dst[3] * inv,
                ];
            }
        }

        let mut pixels = Vec::with_capacity(width * height * 4);
        for pixel in &canvas {
            pixels.push(linear_to_srgb_u8(pixel[0]));
            pixels.push(linear_to_srgb_u8(pixel[1]));
            pixels.push(linear_to_srgb_u8(pixel[2]));
            pixels.push((pixel[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
        FrameImage::new(scene.width, scene.height, pixels)
    }

    /// Render a transition at `progress` (`0` = from, `1` = to).
    pub fn render_transition(
        &self,
        spec: &TransitionSpec,
        progress: f32,
        from: &FrameImage,
        to: &FrameImage,
    ) -> Result<FrameImage, CompositorError> {
        if from.width != to.width || from.height != to.height {
            return Err(CompositorError::InvalidScene(
                "transition inputs must have the same dimensions".into(),
            ));
        }
        let width = from.width as usize;
        let height = from.height as usize;
        let from_linear = image_to_linear(from);
        let to_linear = image_to_linear(to);
        let t = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let u = (x as f32 + 0.5) / width as f32;
                let v = (y as f32 + 0.5) / height as f32;
                // Result is straight linear RGBA.
                let out = transition_pixel(spec, t, &from_linear, &to_linear, width, height, u, v);
                let alpha = out[3].clamp(0.0, 1.0);
                let (r, g, b) = if alpha > 1e-6 {
                    (out[0], out[1], out[2])
                } else {
                    (0.0, 0.0, 0.0)
                };
                pixels.push(linear_to_srgb_u8(r));
                pixels.push(linear_to_srgb_u8(g));
                pixels.push(linear_to_srgb_u8(b));
                pixels.push((alpha * 255.0 + 0.5) as u8);
            }
        }
        FrameImage::new(from.width, from.height, pixels)
    }
}

fn image_to_linear(image: &FrameImage) -> Vec<[f32; 4]> {
    image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| {
            [
                srgb_u8_to_linear(px[0]),
                srgb_u8_to_linear(px[1]),
                srgb_u8_to_linear(px[2]),
                f32::from(px[3]) / 255.0,
            ]
        })
        .collect()
}

/// Apply one model effect to a layer while resolving layer properties.
pub fn apply_parsed_effect(
    layer: &mut Layer,
    effects: &mut Vec<ResolvedEffect>,
    parsed: ParsedEffect,
) {
    match parsed {
        ParsedEffect::Opacity(value) => layer.opacity = value,
        ParsedEffect::Crop(crop) => layer.crop = crop,
        ParsedEffect::Transform(transform) => layer.transform = transform,
        ParsedEffect::Effect(effect) => effects.push(effect),
    }
}

/// True when the layer is an opaque full-canvas image with identity
/// transform/crop and no effects, so it hides every layer below it.
fn layer_covers_canvas_opaque(layer: &Layer, out_w: usize, out_h: usize) -> bool {
    layer.transform.is_identity()
        && layer.crop.is_identity()
        && layer.opacity >= 1.0
        && layer.effects.is_empty()
        && layer.image.width as usize == out_w
        && layer.image.height as usize == out_h
        && layer
            .image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255)
}

fn render_layer(
    layer: &Layer,
    out_w: usize,
    out_h: usize,
) -> Result<Vec<[f32; 4]>, CompositorError> {
    let src_w = layer.image.width as usize;
    let src_h = layer.image.height as usize;
    let pixels = &layer.image.pixels;
    let crop = layer.crop.normalized();
    let transform = layer.transform;
    let opacity = layer.opacity.clamp(0.0, 1.0);
    if transform.is_identity()
        && crop.is_identity()
        && src_w == out_w
        && src_h == out_h
        && pixels.len() == out_w * out_h * 4
    {
        // Fast path: pixel-aligned identity layer (bilinear at pixel centres
        // samples the source exactly).
        let mut buffer = Vec::with_capacity(out_w * out_h);
        for pixel in pixels.as_chunks::<4>().0 {
            buffer.push([
                srgb_u8_to_linear(pixel[0]),
                srgb_u8_to_linear(pixel[1]),
                srgb_u8_to_linear(pixel[2]),
                f32::from(pixel[3]) / 255.0 * opacity,
            ]);
        }
        return Ok(buffer);
    }
    let w_f = out_w as f32;
    let h_f = out_h as f32;
    let center_x = w_f * 0.5 + transform.translate_x;
    let center_y = h_f * 0.5 + transform.translate_y;
    let anchor_x = transform.anchor_x * w_f;
    let anchor_y = transform.anchor_y * h_f;
    let scale_x = if transform.scale_x.abs() < 1e-6 {
        1e-6
    } else {
        transform.scale_x
    };
    let scale_y = if transform.scale_y.abs() < 1e-6 {
        1e-6
    } else {
        transform.scale_y
    };
    // Inverse rotation.
    let theta = -transform.rotation_degrees * PI / 180.0;
    let (sin, cos) = theta.sin_cos();
    let crop_w = (1.0 - crop.left - crop.right).max(1e-6);
    let crop_h = (1.0 - crop.top - crop.bottom).max(1e-6);

    let mut buffer = vec![[0.0f32; 4]; out_w * out_h];
    for y in 0..out_h {
        for x in 0..out_w {
            let dx = x as f32 + 0.5 - center_x;
            let dy = y as f32 + 0.5 - center_y;
            let rx = cos * dx - sin * dy;
            let ry = sin * dx + cos * dy;
            let base_x = rx / scale_x + anchor_x;
            let base_y = ry / scale_y + anchor_y;
            let sp_x = base_x / w_f;
            let sp_y = base_y / h_f;
            if !(0.0..=1.0).contains(&sp_x) || !(0.0..=1.0).contains(&sp_y) {
                continue;
            }
            let src_nx = sp_x * crop_w + crop.left;
            let src_ny = sp_y * crop_h + crop.top;
            let px = src_nx * src_w as f32 - 0.5;
            let py = src_ny * src_h as f32 - 0.5;
            let x0 = px.floor() as i32;
            let y0 = py.floor() as i32;
            let fx = px - x0 as f32;
            let fy = py - y0 as f32;
            let x0c = x0.clamp(0, src_w as i32 - 1) as usize;
            let x1c = (x0 + 1).clamp(0, src_w as i32 - 1) as usize;
            let y0c = y0.clamp(0, src_h as i32 - 1) as usize;
            let y1c = (y0 + 1).clamp(0, src_h as i32 - 1) as usize;

            let sample = |sx: usize, sy: usize| -> [f32; 4] {
                let offset = (sy * src_w + sx) * 4;
                [
                    srgb_u8_to_linear(pixels[offset]),
                    srgb_u8_to_linear(pixels[offset + 1]),
                    srgb_u8_to_linear(pixels[offset + 2]),
                    f32::from(pixels[offset + 3]) / 255.0,
                ]
            };
            let p00 = sample(x0c, y0c);
            let p10 = sample(x1c, y0c);
            let p01 = sample(x0c, y1c);
            let p11 = sample(x1c, y1c);
            let mut out = [0.0f32; 4];
            for channel in 0..4 {
                let top = p00[channel] * (1.0 - fx) + p10[channel] * fx;
                let bottom = p01[channel] * (1.0 - fx) + p11[channel] * fx;
                out[channel] = top * (1.0 - fy) + bottom * fy;
            }
            out[3] *= opacity;
            buffer[y * out_w + x] = out;
        }
    }
    Ok(buffer)
}

fn apply_effect(buffer: &mut [[f32; 4]], width: usize, height: usize, effect: &ResolvedEffect) {
    match effect {
        ResolvedEffect::BrightnessContrastSaturation {
            brightness,
            contrast,
            saturation,
        } => {
            let contrast_factor = 1.0 + contrast;
            for pixel in buffer.iter_mut() {
                for channel in pixel.iter_mut().take(3) {
                    *channel += brightness;
                    *channel = (*channel - 0.5) * contrast_factor + 0.5;
                }
                let luma = pixel[0] * LUMA_WEIGHTS[0]
                    + pixel[1] * LUMA_WEIGHTS[1]
                    + pixel[2] * LUMA_WEIGHTS[2];
                for channel in pixel.iter_mut().take(3) {
                    *channel = (luma + (*channel - luma) * saturation).clamp(0.0, 1.0);
                }
            }
        }
        ResolvedEffect::Blur { sigma } => {
            if *sigma > 0.05 {
                let radius = ((*sigma * 3.0).ceil() as usize).min(64);
                let weights = gaussian_weights(*sigma, radius);
                blur_separable(buffer, width, height, &weights, radius, true);
                blur_separable(buffer, width, height, &weights, radius, false);
            }
        }
        ResolvedEffect::Sharpen { amount } => {
            if *amount > 0.0 {
                let original = buffer.to_vec();
                for y in 0..height {
                    for x in 0..width {
                        let mut sum = [0.0f32; 4];
                        for (dy, row_weight) in [(-1i32, 1.0f32), (0, 2.0), (1, 1.0)] {
                            for (dx, col_weight) in [(-1i32, 1.0f32), (0, 2.0), (1, 1.0)] {
                                let sx = (x as i32 + dx).clamp(0, width as i32 - 1) as usize;
                                let sy = (y as i32 + dy).clamp(0, height as i32 - 1) as usize;
                                let weight = row_weight * col_weight;
                                let p = original[sy * width + sx];
                                for channel in 0..4 {
                                    sum[channel] += p[channel] * weight;
                                }
                            }
                        }
                        let index = y * width + x;
                        let center = original[index];
                        for channel in 0..3 {
                            let blurred = sum[channel] / 16.0;
                            buffer[index][channel] = (center[channel]
                                + amount * (center[channel] - blurred))
                                .clamp(0.0, 1.0);
                        }
                    }
                }
            }
        }
        ResolvedEffect::Vignette { amount, smoothness } => {
            let start = 1.0 - smoothness * 0.9;
            for y in 0..height {
                for x in 0..width {
                    let u = (x as f32 + 0.5) / width as f32;
                    let v = (y as f32 + 0.5) / height as f32;
                    let dx = u - 0.5;
                    let dy = v - 0.5;
                    let radial = (dx * dx + dy * dy).sqrt() * 2.0;
                    let darken = smoothstep(start, 1.45, radial);
                    let factor = 1.0 - amount * darken;
                    let pixel = &mut buffer[y * width + x];
                    for channel in pixel.iter_mut().take(3) {
                        *channel = (*channel * factor).max(0.0);
                    }
                }
            }
        }
        ResolvedEffect::Grain { amount, seed } => {
            for y in 0..height {
                for x in 0..width {
                    let noise = grain_hash(x as u32, y as u32, *seed) * amount;
                    let pixel = &mut buffer[y * width + x];
                    for channel in pixel.iter_mut().take(3) {
                        *channel = (*channel + noise).clamp(0.0, 1.0);
                    }
                }
            }
        }
        ResolvedEffect::Lut3D { size, data } => {
            for pixel in buffer.iter_mut() {
                let rgb = lut_sample(data, *size, [pixel[0], pixel[1], pixel[2]]);
                pixel[0] = rgb[0].clamp(0.0, 1.0);
                pixel[1] = rgb[1].clamp(0.0, 1.0);
                pixel[2] = rgb[2].clamp(0.0, 1.0);
            }
        }
        ResolvedEffect::ColorWheels { lift, gamma, gain } => {
            for pixel in buffer.iter_mut() {
                for channel in 0..3 {
                    let mut value = pixel[channel] * gain[channel] + lift[channel];
                    value = value.max(0.0).powf(1.0 / gamma[channel]);
                    pixel[channel] = value.clamp(0.0, 1.0);
                }
            }
        }
        ResolvedEffect::HueSaturation {
            hue_degrees,
            saturation,
        } => {
            let angle = hue_degrees.to_radians();
            let (sin_a, cos_a) = angle.sin_cos();
            let matrix = hue_rotation_matrix(cos_a, sin_a);
            for pixel in buffer.iter_mut() {
                let luma = pixel[0] * LUMA_WEIGHTS[0]
                    + pixel[1] * LUMA_WEIGHTS[1]
                    + pixel[2] * LUMA_WEIGHTS[2];
                let mut rgb = [
                    luma + (pixel[0] - luma) * saturation,
                    luma + (pixel[1] - luma) * saturation,
                    luma + (pixel[2] - luma) * saturation,
                ];
                let rotated = [
                    matrix[0] * rgb[0] + matrix[1] * rgb[1] + matrix[2] * rgb[2],
                    matrix[3] * rgb[0] + matrix[4] * rgb[1] + matrix[5] * rgb[2],
                    matrix[6] * rgb[0] + matrix[7] * rgb[1] + matrix[8] * rgb[2],
                ];
                rgb = rotated;
                for channel in 0..3 {
                    pixel[channel] = rgb[channel].clamp(0.0, 1.0);
                }
            }
        }
        ResolvedEffect::Tint { color, amount } => {
            for pixel in buffer.iter_mut() {
                for channel in 0..3 {
                    let factor = 1.0 + (color[channel] - 1.0) * amount;
                    pixel[channel] = (pixel[channel] * factor).clamp(0.0, 1.0);
                }
            }
        }
    }
}

/// Shared RGB hue-rotation matrix used by both the CPU and GPU renderers.
pub(crate) fn hue_rotation_matrix(cos_a: f32, sin_a: f32) -> [f32; 9] {
    [
        0.213 + cos_a * 0.787 - sin_a * 0.213,
        0.715 - cos_a * 0.715 - sin_a * 0.715,
        0.072 - cos_a * 0.072 + sin_a * 0.928,
        0.213 - cos_a * 0.213 + sin_a * 0.143,
        0.715 + cos_a * 0.285 + sin_a * 0.140,
        0.072 - cos_a * 0.072 - sin_a * 0.283,
        0.213 - cos_a * 0.213 - sin_a * 0.787,
        0.715 - cos_a * 0.715 + sin_a * 0.715,
        0.072 + cos_a * 0.928 + sin_a * 0.072,
    ]
}

fn gaussian_weights(sigma: f32, radius: usize) -> Vec<f32> {
    let mut weights = Vec::with_capacity(radius * 2 + 1);
    let mut total = 0.0f32;
    for offset in -(radius as i32)..=(radius as i32) {
        let x = offset as f32 / sigma;
        let weight = (-0.5 * x * x).exp();
        weights.push(weight);
        total += weight;
    }
    if total > 0.0 {
        for weight in &mut weights {
            *weight /= total;
        }
    }
    weights
}

fn blur_separable(
    buffer: &mut [[f32; 4]],
    width: usize,
    height: usize,
    weights: &[f32],
    radius: usize,
    horizontal: bool,
) {
    let source = buffer.to_vec();
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0.0f32; 4];
            for (index, weight) in weights.iter().enumerate() {
                let offset = index as i32 - radius as i32;
                let (sx, sy) = if horizontal {
                    ((x as i32 + offset).clamp(0, width as i32 - 1) as usize, y)
                } else {
                    (x, (y as i32 + offset).clamp(0, height as i32 - 1) as usize)
                };
                let p = source[sy * width + sx];
                for channel in 0..4 {
                    sum[channel] += p[channel] * weight;
                }
            }
            buffer[y * width + x] = sum;
        }
    }
}

fn lut_lookup(data: &[f32], size: u32, r: i32, g: i32, b: i32) -> [f32; 3] {
    let n = size as i32;
    let rc = r.clamp(0, n - 1);
    let gc = g.clamp(0, n - 1);
    let bc = b.clamp(0, n - 1);
    let index = ((rc + gc * n + bc * n * n) * 3) as usize;
    if index + 2 < data.len() {
        [data[index], data[index + 1], data[index + 2]]
    } else {
        [0.0, 0.0, 0.0]
    }
}

fn lut_sample(data: &[f32], size: u32, rgb: [f32; 3]) -> [f32; 3] {
    let max = (size as f32 - 1.0).max(1.0);
    let scaled = [
        rgb[0].clamp(0.0, 1.0) * max,
        rgb[1].clamp(0.0, 1.0) * max,
        rgb[2].clamp(0.0, 1.0) * max,
    ];
    let low = [
        scaled[0].floor() as i32,
        scaled[1].floor() as i32,
        scaled[2].floor() as i32,
    ];
    let frac = [
        scaled[0] - low[0] as f32,
        scaled[1] - low[1] as f32,
        scaled[2] - low[2] as f32,
    ];
    let c000 = lut_lookup(data, size, low[0], low[1], low[2]);
    let c100 = lut_lookup(data, size, low[0] + 1, low[1], low[2]);
    let c010 = lut_lookup(data, size, low[0], low[1] + 1, low[2]);
    let c110 = lut_lookup(data, size, low[0] + 1, low[1] + 1, low[2]);
    let c001 = lut_lookup(data, size, low[0], low[1], low[2] + 1);
    let c101 = lut_lookup(data, size, low[0] + 1, low[1], low[2] + 1);
    let c011 = lut_lookup(data, size, low[0], low[1] + 1, low[2] + 1);
    let c111 = lut_lookup(data, size, low[0] + 1, low[1] + 1, low[2] + 1);
    let mut out = [0.0f32; 3];
    for channel in 0..3 {
        let x00 = c000[channel] + (c100[channel] - c000[channel]) * frac[0];
        let x10 = c010[channel] + (c110[channel] - c010[channel]) * frac[0];
        let x01 = c001[channel] + (c101[channel] - c001[channel]) * frac[0];
        let x11 = c011[channel] + (c111[channel] - c011[channel]) * frac[0];
        let y0 = x00 + (x10 - x00) * frac[1];
        let y1 = x01 + (x11 - x01) * frac[1];
        out[channel] = y0 + (y1 - y0) * frac[2];
    }
    out
}

// Pixel transition helper takes all resolved transition fields explicitly.
#[allow(clippy::too_many_arguments)]
fn transition_pixel(
    spec: &TransitionSpec,
    t: f32,
    from: &[[f32; 4]],
    to: &[[f32; 4]],
    width: usize,
    height: usize,
    u: f32,
    v: f32,
) -> [f32; 4] {
    match spec.kind {
        TransitionKind::Crossfade => mix_straight(
            sample_linear(from, width, height, u, v),
            sample_linear(to, width, height, u, v),
            t,
        ),
        TransitionKind::DipToBlack | TransitionKind::DipToWhite => {
            let color = if spec.kind == TransitionKind::DipToWhite {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            };
            if t < 0.5 {
                mix_straight(
                    sample_linear(from, width, height, u, v),
                    color,
                    (t * 2.0).clamp(0.0, 1.0),
                )
            } else {
                mix_straight(
                    color,
                    sample_linear(to, width, height, u, v),
                    ((t - 0.5) * 2.0).clamp(0.0, 1.0),
                )
            }
        }
        TransitionKind::Wipe => {
            let incoming = match spec.direction {
                Direction::Left => u < t,
                Direction::Right => u > 1.0 - t,
                Direction::Up => v < t,
                Direction::Down => v > 1.0 - t,
            };
            if incoming {
                sample_linear(to, width, height, u, v)
            } else {
                sample_linear(from, width, height, u, v)
            }
        }
        TransitionKind::Slide => {
            let (du_to, dv_to, du_from, dv_from) = match spec.direction {
                Direction::Left => (1.0 - t, 0.0, -t, 0.0),
                Direction::Right => (-(1.0 - t), 0.0, t, 0.0),
                Direction::Up => (0.0, 1.0 - t, 0.0, -t),
                Direction::Down => (0.0, -(1.0 - t), 0.0, t),
            };
            let to_px = sample_linear(to, width, height, u + du_to, v + dv_to);
            let from_px = sample_linear(from, width, height, u + du_from, v + dv_from);
            composite_over_straight(to_px, from_px)
        }
        TransitionKind::Zoom => {
            let scale_from = 1.0 + spec.zoom_amount * t;
            let scale_to = 1.0 + spec.zoom_amount * (1.0 - t);
            let u_from = (u - 0.5) / scale_from + 0.5;
            let v_from = (v - 0.5) / scale_from + 0.5;
            let u_to = (u - 0.5) / scale_to + 0.5;
            let v_to = (v - 0.5) / scale_to + 0.5;
            let from_px = sample_linear(from, width, height, u_from, v_from);
            let to_px = sample_linear(to, width, height, u_to, v_to);
            mix_straight(from_px, to_px, t)
        }
    }
}

fn mix_straight(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    // Mix premultiplied colour, keep straight alpha output.
    let alpha = a[3] + (b[3] - a[3]) * t;
    let mut out = [0.0f32; 4];
    for channel in 0..3 {
        let premul = a[channel] * a[3] * (1.0 - t) + b[channel] * b[3] * t;
        out[channel] = if alpha > 1e-6 { premul / alpha } else { 0.0 };
    }
    out[3] = alpha;
    out
}

fn composite_over_straight(top: [f32; 4], bottom: [f32; 4]) -> [f32; 4] {
    let alpha = top[3] + bottom[3] * (1.0 - top[3]);
    let mut out = [0.0f32; 4];
    for channel in 0..3 {
        let premul = top[channel] * top[3] + bottom[channel] * bottom[3] * (1.0 - top[3]);
        out[channel] = if alpha > 1e-6 { premul / alpha } else { 0.0 };
    }
    out[3] = alpha;
    out
}

fn sample_linear(image: &[[f32; 4]], width: usize, height: usize, u: f32, v: f32) -> [f32; 4] {
    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let px = u * width as f32 - 0.5;
    let py = v * height as f32 - 0.5;
    let x0 = px.floor() as i32;
    let y0 = py.floor() as i32;
    let fx = px - x0 as f32;
    let fy = py - y0 as f32;
    let x0c = x0.clamp(0, width as i32 - 1) as usize;
    let x1c = (x0 + 1).clamp(0, width as i32 - 1) as usize;
    let y0c = y0.clamp(0, height as i32 - 1) as usize;
    let y1c = (y0 + 1).clamp(0, height as i32 - 1) as usize;
    let p00 = image[y0c * width + x0c];
    let p10 = image[y0c * width + x1c];
    let p01 = image[y1c * width + x0c];
    let p11 = image[y1c * width + x1c];
    let mut out = [0.0f32; 4];
    for channel in 0..4 {
        let top = p00[channel] * (1.0 - fx) + p10[channel] * fx;
        let bottom = p01[channel] * (1.0 - fx) + p11[channel] * fx;
        out[channel] = top * (1.0 - fy) + bottom * fy;
    }
    out
}

/// Expose linear-to-sRGB conversion for tests.
#[must_use]
pub fn encode_srgb(linear: f32) -> u8 {
    linear_to_srgb_u8(linear)
}

/// Expose transition code helper for tests.
#[must_use]
pub fn transition_code(kind: TransitionKind) -> u32 {
    kind_code(kind)
}
