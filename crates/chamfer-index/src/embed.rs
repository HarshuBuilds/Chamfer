//! Deterministic visual embeddings for shot search (M6-09).
//!
//! The embedding is a 64-dimensional descriptor: a 4x4 spatial grid with mean
//! red, green, blue, and local luma contrast per cell, L2-normalized so cosine
//! similarity ranks visually similar shots. It is deterministic across machines
//! and needs no model weights.

use serde::{Deserialize, Serialize};

/// Embedding dimension for [`frame_embedding`].
pub const EMBEDDING_DIM: usize = 64;

/// One stored embedding for an asset at a timeline/source time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingRecord {
    pub asset_id: String,
    pub time_ticks: i64,
    pub vector: Vec<f32>,
    #[serde(default)]
    pub label: Option<String>,
}

/// One ranked visual-search hit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingHit {
    pub asset_id: String,
    pub time_ticks: i64,
    pub score: f32,
    #[serde(default)]
    pub label: Option<String>,
}

/// Compute a normalized 64-dimensional embedding from tight RGBA8 pixels.
#[must_use]
pub fn frame_embedding(width: u32, height: u32, rgba: &[u8]) -> Vec<f32> {
    let mut out = vec![0.0f32; EMBEDDING_DIM];
    if width == 0 || height == 0 {
        return out;
    }
    let w = width as usize;
    let h = height as usize;
    if rgba.len() < w * h * 4 {
        return out;
    }
    let grid = 4usize;
    let mut sums = [[0.0f64; 4]; 16];
    let mut counts = [0u64; 16];
    let luma_at = |x: usize, y: usize| -> f32 {
        let offset = (y * w + x) * 4;
        0.2126 * f32::from(rgba[offset])
            + 0.7152 * f32::from(rgba[offset + 1])
            + 0.0722 * f32::from(rgba[offset + 2])
    };
    for y in 0..h {
        for x in 0..w {
            let cell = (y * grid / h).min(grid - 1) * grid + (x * grid / w).min(grid - 1);
            let offset = (y * w + x) * 4;
            let r = f32::from(rgba[offset]) / 255.0;
            let g = f32::from(rgba[offset + 1]) / 255.0;
            let b = f32::from(rgba[offset + 2]) / 255.0;
            let center = luma_at(x, y);
            let right = if x + 1 < w { luma_at(x + 1, y) } else { center };
            let down = if y + 1 < h { luma_at(x, y + 1) } else { center };
            let contrast = ((right - center).abs() + (down - center).abs()) / 510.0;
            sums[cell][0] += f64::from(r);
            sums[cell][1] += f64::from(g);
            sums[cell][2] += f64::from(b);
            sums[cell][3] += f64::from(contrast);
            counts[cell] += 1;
        }
    }
    for cell in 0..16 {
        let count = counts[cell].max(1) as f64;
        for channel in 0..4 {
            out[cell * 4 + channel] = (sums[cell][channel] / count) as f32;
        }
    }
    normalize(&mut out);
    out
}

/// Normalize a vector in place to unit L2 length.
pub fn normalize(vector: &mut [f32]) {
    let norm = vector
        .iter()
        .map(|value| f64::from(*value) * f64::from(*value))
        .sum::<f64>()
        .sqrt();
    if norm > 1e-12 {
        let norm = norm as f32;
        for value in vector.iter_mut() {
            *value /= norm;
        }
    }
}

/// Cosine similarity in `[-1, 1]`; returns `0` for mismatched or empty vectors.
#[must_use]
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut norm_a = 0.0f64;
    let mut norm_b = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        let x = f64::from(*x);
        let y = f64::from(*y);
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    if norm_a <= 1e-12 || norm_b <= 1e-12 {
        return 0.0;
    }
    (dot / (norm_a.sqrt() * norm_b.sqrt())) as f32
}

/// Encode a float vector as little-endian bytes for SQLite storage.
#[must_use]
pub fn encode_vector(vector: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Decode little-endian float bytes back into a vector.
#[must_use]
pub fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect()
}
