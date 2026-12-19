//! Preview panel state and frame rendering through the single evaluator.

use crate::clock::PlaybackClock;
use crate::editing::secs;
use crate::theme;
use chamfer_compositor::FrameImage;
use chamfer_media::{FfmpegBackend, MediaBackend};
use chamfer_model::{Project, Sequence};
use chamfer_render::{resize_bilinear, FrameRenderer};
use chamfer_time::{FrameRate, Tick};
use egui::{Color32, ColorImage, Rect, Sense, TextureHandle, TextureOptions, Ui};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// Texture size for proxy-quality previews (540p long edge).
pub const PROXY_PREVIEW_WIDTH: u32 = 540;

/// Preview panel state.
pub struct PreviewState {
    pub clock: PlaybackClock,
    pub texture: Option<TextureHandle>,
    /// Key of the frame currently uploaded: (revision, time, proxy, compare).
    pub rendered_key: Option<(u64, Tick, bool, bool)>,
    pub frame_size: (u32, u32),
    pub render_ms: f64,
    pub scrub_ms: f64,
    pub render_count: u64,
    pub show_safe_areas: bool,
    pub compare: bool,
    pub use_proxy: bool,
    pub show_gizmo: bool,
    pub last_error: Option<String>,
}

impl Default for PreviewState {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            clock: PlaybackClock::new(),
            texture: None,
            rendered_key: None,
            frame_size: (0, 0),
            render_ms: 0.0,
            scrub_ms: 0.0,
            render_count: 0,
            show_safe_areas: false,
            compare: false,
            use_proxy: true,
            show_gizmo: false,
            last_error: None,
        }
    }

    /// Invalidate the cached preview (called on project switch).
    pub fn reset(&mut self) {
        self.texture = None;
        self.rendered_key = None;
        self.frame_size = (0, 0);
        self.last_error = None;
        self.clock = PlaybackClock::new();
        self.render_count = 0;
    }
}

/// Owns the evaluator-backed frame renderer used by preview.
pub struct PreviewRenderer {
    renderer: Option<FrameRenderer>,
    base_dir: Option<std::path::PathBuf>,
    init_error: Option<String>,
}

impl Default for PreviewRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewRenderer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            renderer: None,
            base_dir: None,
            init_error: None,
        }
    }

    /// Reset the cached renderer (for a new project bundle).
    pub fn reset(&mut self) {
        self.renderer = None;
        self.base_dir = None;
        self.init_error = None;
    }

    fn ensure(&mut self, base_dir: Option<&Path>) -> Result<&mut FrameRenderer, String> {
        if self.renderer.is_none() {
            let backend = FfmpegBackend::discover().map_err(|err| {
                let message = format!("FFmpeg is not available for preview: {err}");
                self.init_error = Some(message.clone());
                message
            })?;
            self.base_dir = base_dir.map(Path::to_path_buf);
            self.renderer = Some(FrameRenderer::new(
                Arc::new(backend) as Arc<dyn MediaBackend>,
                self.base_dir.clone(),
            ));
        }
        Ok(self
            .renderer
            .as_mut()
            .expect("renderer was just created or already exists"))
    }

    /// Render one preview frame (and optionally its "before" compare frame).
    ///
    /// Returns `(frame, before_frame_if_compare)`. When `proxy` is true the
    /// frame is downscaled to a 540-pixel long edge for smooth playback; the
    /// pixels come from the same `FrameRenderer::render_at` path used by export.
    pub fn render(
        &mut self,
        project: &Project,
        sequence: &Sequence,
        time: Tick,
        proxy: bool,
        compare: bool,
        base_dir: Option<&Path>,
    ) -> Result<(FrameImage, Option<FrameImage>), String> {
        let frame = {
            let renderer = self.ensure(base_dir)?;
            let (_plan, frame) = renderer
                .render_at(project, sequence, time)
                .map_err(|err| format!("preview render failed: {err}"))?;
            frame
        };
        let frame = maybe_downscale(frame, proxy);
        let before = if compare {
            let mut ungraded = project.clone();
            for seq in &mut ungraded.sequences {
                for track in &mut seq.tracks {
                    for clip in &mut track.clips {
                        clip.effects.clear();
                    }
                    track.effects.clear();
                }
            }
            let before_frame = {
                let renderer = self.ensure(base_dir)?;
                let (_plan, frame) = renderer
                    .render_at(&ungraded, sequence, time)
                    .map_err(|err| format!("compare render failed: {err}"))?;
                frame
            };
            Some(maybe_downscale(before_frame, proxy))
        } else {
            None
        };
        Ok((frame, before))
    }
}

fn maybe_downscale(frame: FrameImage, proxy: bool) -> FrameImage {
    if !proxy || frame.width <= PROXY_PREVIEW_WIDTH {
        return frame;
    }
    let width = PROXY_PREVIEW_WIDTH;
    let height = ((u64::from(frame.height) * u64::from(width)) / u64::from(frame.width.max(1)))
        .max(1) as u32;
    resize_bilinear(&frame, width, height)
}

/// Upload a rendered frame (and compare split) to an egui texture.
pub fn upload_frame(
    ctx: &egui::Context,
    frame: &FrameImage,
    before: Option<&FrameImage>,
) -> TextureHandle {
    let mut pixels = frame.pixels.clone();
    if let Some(other) = before {
        if other.width == frame.width && other.height == frame.height {
            let split = frame.width / 2;
            for y in 0..frame.height {
                for x in 0..split {
                    let index = ((y * frame.width + x) * 4) as usize;
                    pixels[index..index + 4].copy_from_slice(&other.pixels[index..index + 4]);
                }
            }
        }
    }
    let image =
        ColorImage::from_rgba_unmultiplied([frame.width as usize, frame.height as usize], &pixels);
    ctx.load_texture("chamfer-preview", image, TextureOptions::LINEAR)
}

/// Draw the preview canvas with the uploaded texture and overlays.
pub fn draw_preview_canvas(
    ui: &mut Ui,
    preview: &PreviewState,
    sequence: &Sequence,
    selected_has_transform: bool,
) -> Rect {
    let available = ui.available_size();
    let bar_height = 44.0;
    let canvas_size = egui::vec2(available.x.max(64.0), (available.y - bar_height).max(64.0));
    let (canvas, response) = ui.allocate_exact_size(canvas_size, Sense::hover());
    let painter = ui.painter_at(canvas);
    painter.rect_filled(
        canvas,
        egui::CornerRadius::same(6),
        Color32::from_rgb(12, 13, 16),
    );

    // Fit the sequence aspect ratio inside the canvas.
    let aspect = sequence.resolution.width as f32 / sequence.resolution.height.max(1) as f32;
    let mut frame_w = canvas.width() - 24.0;
    let mut frame_h = frame_w / aspect.max(0.01);
    if frame_h > canvas.height() - 24.0 {
        frame_h = canvas.height() - 24.0;
        frame_w = frame_h * aspect;
    }
    let frame_rect = Rect::from_center_size(canvas.center(), egui::vec2(frame_w, frame_h));

    if let Some(texture) = &preview.texture {
        painter.image(
            texture.id(),
            frame_rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.rect_stroke(
            frame_rect,
            egui::CornerRadius::same(4),
            egui::Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
        let message = preview
            .last_error
            .clone()
            .unwrap_or_else(|| "No preview frame yet".to_owned());
        painter.text(
            frame_rect.center(),
            egui::Align2::CENTER_CENTER,
            message,
            egui::FontId::proportional(13.0),
            theme::MUTED,
        );
    }

    if preview.show_safe_areas {
        draw_safe_areas(&painter, frame_rect);
    }
    if preview.compare {
        let x = frame_rect.center().x;
        painter.line_segment(
            [
                egui::pos2(x, frame_rect.top()),
                egui::pos2(x, frame_rect.bottom()),
            ],
            egui::Stroke::new(2.0, theme::ACCENT),
        );
        painter.text(
            egui::pos2(frame_rect.left() + 8.0, frame_rect.top() + 8.0),
            egui::Align2::LEFT_TOP,
            "BEFORE",
            egui::FontId::proportional(11.0),
            theme::TEXT,
        );
        painter.text(
            egui::pos2(frame_rect.right() - 8.0, frame_rect.top() + 8.0),
            egui::Align2::RIGHT_TOP,
            "AFTER",
            egui::FontId::proportional(11.0),
            theme::TEXT,
        );
    }
    if preview.show_gizmo && selected_has_transform {
        draw_gizmo(&painter, frame_rect);
    }
    let _ = response;
    frame_rect
}

fn draw_safe_areas(painter: &egui::Painter, frame: Rect) {
    // Title-safe (90%) and action-safe (80%) guides.
    for (name, fraction, color) in [
        ("action safe", 0.9, Color32::from_rgb(242, 169, 59)),
        ("title safe", 0.8, Color32::from_rgb(76, 201, 167)),
    ] {
        let inset = frame.width().min(frame.height()) * (1.0 - fraction) * 0.5;
        let rect = frame.shrink(inset);
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(2),
            egui::Stroke::new(1.0, color.gamma_multiply(0.7)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            egui::pos2(rect.left() + 4.0, rect.top() + 3.0),
            egui::Align2::LEFT_TOP,
            name,
            egui::FontId::proportional(10.0),
            color,
        );
    }
    // Social aspect-ratio guide centered inside the frame (9:16, 1:1, 4:5).
    for aspect in [9.0 / 16.0, 1.0, 4.0 / 5.0] {
        let height = frame.height() * 0.92;
        let width = height * aspect;
        if width <= frame.width() {
            let rect = Rect::from_center_size(frame.center(), egui::vec2(width, height));
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(2),
                egui::Stroke::new(1.0, theme::ACCENT_2.gamma_multiply(0.35)),
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn draw_gizmo(painter: &egui::Painter, frame: Rect) {
    let center = frame.center();
    let arm = frame.width().min(frame.height()) * 0.18;
    let color = theme::ACCENT;
    painter.line_segment(
        [
            egui::pos2(center.x - arm, center.y),
            egui::pos2(center.x + arm, center.y),
        ],
        egui::Stroke::new(1.5, color),
    );
    painter.line_segment(
        [
            egui::pos2(center.x, center.y - arm),
            egui::pos2(center.x, center.y + arm),
        ],
        egui::Stroke::new(1.5, color),
    );
    painter.circle(
        center,
        6.0,
        Color32::TRANSPARENT,
        egui::Stroke::new(1.5, color),
    );
    painter.rect_stroke(
        frame.shrink(arm * 0.5),
        egui::CornerRadius::same(2),
        egui::Stroke::new(1.0, color.gamma_multiply(0.6)),
        egui::StrokeKind::Inside,
    );
}

/// Safe-area label list for tests/tooltips.
#[must_use]
pub fn safe_area_presets() -> &'static [&'static str] {
    &["9:16", "1:1", "4:5", "action safe", "title safe"]
}

/// Convert a playhead into a frame-aligned time for stepping.
#[must_use]
pub fn frame_ticks(rate: FrameRate) -> Tick {
    rate.frame_to_ticks(1).unwrap_or_else(|_| secs(1.0 / 30.0))
}

/// Measure the time taken to render a frame (helper for latency tests).
#[must_use]
pub fn timed_render<F, T>(work: F) -> (T, f64)
where
    F: FnOnce() -> T,
{
    let start = Instant::now();
    let value = work();
    (value, start.elapsed().as_secs_f64() * 1000.0)
}
