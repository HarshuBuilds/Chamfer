//! sRGB transfer functions and linear colour helpers shared by the CPU and GPU
//! renderers. The WGSL shaders use the same formulas.

/// Decode one sRGB component (0..1) to linear light.
#[must_use]
pub fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// Encode one linear component (0..1) to sRGB.
#[must_use]
pub fn linear_to_srgb(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// Convert an sRGB u8 to linear light in 0..1.
#[must_use]
pub fn srgb_u8_to_linear(value: u8) -> f32 {
    srgb_to_linear(f32::from(value) / 255.0)
}

/// Convert a linear component to sRGB u8 with clamping.
#[must_use]
pub fn linear_to_srgb_u8(value: f32) -> u8 {
    let clamped = if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (linear_to_srgb(clamped) * 255.0 + 0.5) as u8
}

/// Standard luma weights (Rec. 709).
pub const LUMA_WEIGHTS: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// Smoothstep interpolation matching WGSL's `smoothstep`.
#[must_use]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < f32::EPSILON {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Deterministic grain hash, identical to the WGSL implementation.
#[must_use]
pub fn grain_hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B1).wrapping_mul(1)
        ^ y.wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    let unit = h as f32 / u32::MAX as f32;
    unit * 2.0 - 1.0
}
