//! wgpu compositor and deterministic CPU reference renderer for Chamfer (M1-05..M1-08).
//!
//! Linear-light compositing happens in RGBA16F; output is sRGB RGBA8. The CPU
//! renderer mirrors the GPU shader math so golden tests can run anywhere and
//! GPU output can be compared against the reference within tolerance.

pub mod color;
pub mod cpu;
pub mod effects;
pub mod gpu;
pub mod scopes;
pub mod text;
pub mod transitions;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors produced by the compositor.
#[derive(Debug, Error)]
pub enum CompositorError {
    #[error("invalid scene: {0}")]
    InvalidScene(String),
    #[error("unknown effect kind '{0}'")]
    UnknownEffect(String),
    #[error("invalid params for effect '{kind}': {message}")]
    InvalidParams { kind: String, message: String },
    #[error("unknown transition kind '{0}'")]
    UnknownTransition(String),
    #[error("invalid text style: {0}")]
    InvalidText(String),
    #[error("invalid 3D LUT: {0}")]
    InvalidLut(String),
    #[error("GPU initialization failed: {0}")]
    GpuInit(String),
    #[error("GPU render failed: {0}")]
    GpuRender(String),
}

/// Tightly packed sRGB RGBA8 image with straight alpha.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl FrameImage {
    /// Build an image, validating the pixel buffer length.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, CompositorError> {
        if width == 0 || height == 0 {
            return Err(CompositorError::InvalidScene(
                "image dimensions must be positive".into(),
            ));
        }
        let expected = width as usize * height as usize * 4;
        if pixels.len() != expected {
            return Err(CompositorError::InvalidScene(format!(
                "image buffer is {} bytes, expected {expected}",
                pixels.len()
            )));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// A solid opaque image.
    #[must_use]
    pub fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..width as usize * height as usize {
            pixels.extend_from_slice(&rgba);
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Read a pixel, or `[0, 0, 0, 0]` when out of bounds.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.pixels[offset],
            self.pixels[offset + 1],
            self.pixels[offset + 2],
            self.pixels[offset + 3],
        ]
    }

    /// Colour difference statistics against another image of the same size.
    #[must_use]
    pub fn mean_abs_diff(&self, other: &FrameImage) -> Option<f64> {
        if self.width != other.width || self.height != other.height {
            return None;
        }
        let total: u64 = self
            .pixels
            .iter()
            .zip(other.pixels.iter())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        let count = self.pixels.len().max(1) as f64;
        Some(total as f64 / count)
    }

    /// Maximum per-channel difference against another image.
    #[must_use]
    pub fn max_abs_diff(&self, other: &FrameImage) -> Option<u8> {
        if self.width != other.width || self.height != other.height {
            return None;
        }
        self.pixels
            .iter()
            .zip(other.pixels.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
    }
}

/// Affine layer transform. Translation is in output pixels; anchor is in
/// normalized source coordinates (`0.5, 0.5` is the centre).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotation_degrees: f32,
    pub anchor_x: f32,
    pub anchor_y: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translate_x: 0.0,
            translate_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation_degrees: 0.0,
            anchor_x: 0.5,
            anchor_y: 0.5,
        }
    }
}

impl Transform {
    /// True when the transform leaves the image unchanged.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.translate_x == 0.0
            && self.translate_y == 0.0
            && self.scale_x == 1.0
            && self.scale_y == 1.0
            && self.rotation_degrees == 0.0
            && self.anchor_x == 0.5
            && self.anchor_y == 0.5
    }
}

/// Crop fractions removed from each side of the source image.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        }
    }
}

impl Crop {
    /// True when no crop is applied.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.left == 0.0 && self.top == 0.0 && self.right == 0.0 && self.bottom == 0.0
    }

    /// Clamp fractions into valid bounds so a region always remains.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let clamp = |value: f32| {
            if value.is_finite() {
                value.clamp(0.0, 0.99)
            } else {
                0.0
            }
        };
        let mut left = clamp(self.left);
        let mut right = clamp(self.right);
        if left + right >= 0.99 {
            let scale = 0.98 / (left + right);
            left *= scale;
            right *= scale;
        }
        let mut top = clamp(self.top);
        let mut bottom = clamp(self.bottom);
        if top + bottom >= 0.99 {
            let scale = 0.98 / (top + bottom);
            top *= scale;
            bottom *= scale;
        }
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

/// A video effect with parameters resolved for one frame.
#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedEffect {
    BrightnessContrastSaturation {
        brightness: f32,
        contrast: f32,
        saturation: f32,
    },
    Blur {
        sigma: f32,
    },
    Sharpen {
        amount: f32,
    },
    Vignette {
        amount: f32,
        smoothness: f32,
    },
    Grain {
        amount: f32,
        seed: u32,
    },
    Lut3D {
        size: u32,
        /// `size^3 * 3` linear RGB values, red index fastest.
        data: Vec<f32>,
    },
    /// Lift/gamma/gain color wheels (M6-04).
    ColorWheels {
        lift: [f32; 3],
        gamma: [f32; 3],
        gain: [f32; 3],
    },
    /// Hue rotation (degrees) plus saturation scale (M6-03).
    HueSaturation {
        hue_degrees: f32,
        saturation: f32,
    },
    /// Plugin sample tint: multiply RGB toward a color by `amount` (M6-08).
    Tint {
        color: [f32; 3],
        amount: f32,
    },
}

/// One source layer to composite.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub image: FrameImage,
    pub transform: Transform,
    pub crop: Crop,
    pub opacity: f32,
    pub effects: Vec<ResolvedEffect>,
}

impl Layer {
    /// Create an identity layer.
    #[must_use]
    pub fn new(image: FrameImage) -> Self {
        Self {
            image,
            transform: Transform::default(),
            crop: Crop::default(),
            opacity: 1.0,
            effects: Vec::new(),
        }
    }
}

/// A scene rendered to one output frame.
#[derive(Clone, Debug)]
pub struct Scene {
    pub width: u32,
    pub height: u32,
    /// Background colour in linear RGBA.
    pub background: [f32; 4],
    /// Layers composited bottom to top.
    pub layers: Vec<Layer>,
}

impl Scene {
    /// Empty scene with opaque black background.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            background: [0.0, 0.0, 0.0, 1.0],
            layers: Vec::new(),
        }
    }
}

/// Backend selection for rendering.
pub enum Renderer {
    Cpu(cpu::CpuRenderer),
    Gpu(gpu::GpuRenderer),
}

impl Renderer {
    /// Prefer the wgpu backend and fall back to the CPU reference renderer.
    #[must_use]
    pub fn new() -> Self {
        match gpu::GpuRenderer::new() {
            Ok(gpu) => Self::Gpu(gpu),
            Err(_) => Self::Cpu(cpu::CpuRenderer::new()),
        }
    }

    /// Always use the deterministic CPU reference renderer.
    #[must_use]
    pub fn new_cpu() -> Self {
        Self::Cpu(cpu::CpuRenderer::new())
    }

    /// Use the wgpu backend, or fail when no adapter is available.
    pub fn new_gpu() -> Result<Self, CompositorError> {
        Ok(Self::Gpu(gpu::GpuRenderer::new()?))
    }

    /// True when backed by wgpu.
    #[must_use]
    pub fn is_gpu(&self) -> bool {
        matches!(self, Self::Gpu(_))
    }

    /// Render a scene to an sRGB RGBA8 frame.
    pub fn render(&mut self, scene: &Scene) -> Result<FrameImage, CompositorError> {
        if scene.width == 0 || scene.height == 0 {
            return Err(CompositorError::InvalidScene(
                "scene dimensions must be positive".into(),
            ));
        }
        // Fast path for a full-canvas opaque identity layer without effects:
        // it hides every earlier layer and needs no sampling/blending/readback.
        if let Some(layer) = scene.layers.last() {
            if layer.transform.is_identity()
                && layer.crop.is_identity()
                && layer.opacity >= 1.0
                && layer.effects.is_empty()
                && layer.image.width == scene.width
                && layer.image.height == scene.height
                && layer
                    .image
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[3] == 255)
            {
                return FrameImage::new(scene.width, scene.height, layer.image.pixels.clone());
            }
        }
        match self {
            Self::Cpu(cpu) => cpu.render(scene),
            Self::Gpu(gpu) => gpu.render(scene),
        }
    }

    /// Render a transition between two frames at `progress` (`0` = from, `1` = to).
    pub fn render_transition(
        &mut self,
        spec: &transitions::TransitionSpec,
        progress: f32,
        from: &FrameImage,
        to: &FrameImage,
    ) -> Result<FrameImage, CompositorError> {
        if from.width != to.width || from.height != to.height {
            return Err(CompositorError::InvalidScene(
                "transition inputs must have the same dimensions".into(),
            ));
        }
        match self {
            Self::Cpu(cpu) => cpu.render_transition(spec, progress, from, to),
            Self::Gpu(gpu) => gpu.render_transition(spec, progress, from, to),
        }
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Convert an image to linear RGB floats for tests and diagnostics.
#[must_use]
pub fn to_linear_rgba(image: &FrameImage) -> Vec<[f32; 4]> {
    image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| {
            [
                color::srgb_to_linear(f32::from(px[0]) / 255.0),
                color::srgb_to_linear(f32::from(px[1]) / 255.0),
                color::srgb_to_linear(f32::from(px[2]) / 255.0),
                f32::from(px[3]) / 255.0,
            ]
        })
        .collect()
}
