//! Color scopes (M6-04): histogram, luma waveform, and vectorscope computed
//! deterministically from an sRGB [`FrameImage`].

use crate::FrameImage;
use serde::{Deserialize, Serialize};

/// RGB and luma histogram bins (0..=255).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Histogram {
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    pub luma: Vec<u32>,
}

/// Luma waveform: `width` columns of image samples, each with 64 luma bands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waveform {
    pub columns: u32,
    pub levels: u32,
    /// Row-major `[column * levels + level]` sample counts.
    pub bins: Vec<u32>,
}

/// Vectorscope: 32x32 bins of Cb/Cr chroma coordinates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vectorscope {
    pub size: u32,
    pub bins: Vec<u32>,
}

/// Combined scopes for one frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scopes {
    pub width: u32,
    pub height: u32,
    pub histogram: Histogram,
    pub waveform: Waveform,
    pub vectorscope: Vectorscope,
}

/// Waveform columns (fixed for compact payloads).
pub const WAVEFORM_COLUMNS: u32 = 64;
/// Waveform luma bands.
pub const WAVEFORM_LEVELS: u32 = 64;
/// Vectorscope bins per axis.
pub const VECTORSCOPE_SIZE: u32 = 32;

/// Compute histogram, waveform, and vectorscope for an sRGB frame.
#[must_use]
pub fn compute_scopes(image: &FrameImage) -> Scopes {
    let mut r = vec![0u32; 256];
    let mut g = vec![0u32; 256];
    let mut b = vec![0u32; 256];
    let mut luma_hist = vec![0u32; 256];
    let columns = WAVEFORM_COLUMNS as usize;
    let levels = WAVEFORM_LEVELS as usize;
    let mut wave = vec![0u32; columns * levels];
    let vsize = VECTORSCOPE_SIZE as usize;
    let mut vector = vec![0u32; vsize * vsize];
    let width = image.width.max(1) as usize;
    for (index, pixel) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
        let x = index % width;
        let luma = 0.2126 * f32::from(pixel[0])
            + 0.7152 * f32::from(pixel[1])
            + 0.0722 * f32::from(pixel[2]);
        r[usize::from(pixel[0])] += 1;
        g[usize::from(pixel[1])] += 1;
        b[usize::from(pixel[2])] += 1;
        let luma_u8 = luma.round().clamp(0.0, 255.0) as usize;
        luma_hist[luma_u8] += 1;
        let column = (x * columns / width).min(columns - 1);
        let level = (luma_u8 * levels / 256).min(levels - 1);
        wave[column * levels + level] += 1;
        // BT.601 chroma coordinates normalized to [-0.5, 0.5].
        let cb = -0.168736 * f32::from(pixel[0]) - 0.331264 * f32::from(pixel[1])
            + 0.5 * f32::from(pixel[2]);
        let cr = 0.5 * f32::from(pixel[0])
            - 0.418688 * f32::from(pixel[1])
            - 0.081312 * f32::from(pixel[2]);
        let bx = ((cb / 255.0 + 0.5) * vsize as f32).floor() as i32;
        let by = ((cr / 255.0 + 0.5) * vsize as f32).floor() as i32;
        let bx = bx.clamp(0, vsize as i32 - 1) as usize;
        let by = by.clamp(0, vsize as i32 - 1) as usize;
        vector[by * vsize + bx] += 1;
    }
    Scopes {
        width: image.width,
        height: image.height,
        histogram: Histogram {
            r,
            g,
            b,
            luma: luma_hist,
        },
        waveform: Waveform {
            columns: WAVEFORM_COLUMNS,
            levels: WAVEFORM_LEVELS,
            bins: wave,
        },
        vectorscope: Vectorscope {
            size: VECTORSCOPE_SIZE,
            bins: vector,
        },
    }
}
