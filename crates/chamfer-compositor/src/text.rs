//! Text and caption rendering with cosmic-text shaping, cached textures,
//! presets, and word-level highlight (M1-07).

use crate::{CompositorError, FrameImage};
use chamfer_model::Params;
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// Built-in text/caption presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextPreset {
    Clean,
    Bold,
    Outline,
    Shadow,
    Karaoke,
}

impl TextPreset {
    /// Parse a preset name.
    pub fn parse(name: &str) -> Result<Self, CompositorError> {
        match name.trim().to_ascii_lowercase().as_str() {
            "clean" | "default" => Ok(Self::Clean),
            "bold" => Ok(Self::Bold),
            "outline" => Ok(Self::Outline),
            "shadow" => Ok(Self::Shadow),
            "karaoke" | "highlight" => Ok(Self::Karaoke),
            other => Err(CompositorError::InvalidText(format!(
                "unknown text preset '{other}'"
            ))),
        }
    }

    /// Canonical preset name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Bold => "bold",
            Self::Outline => "outline",
            Self::Shadow => "shadow",
            Self::Karaoke => "karaoke",
        }
    }
}

/// Horizontal alignment of text lines inside the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

impl TextAlign {
    fn parse(value: &str) -> Result<Self, CompositorError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "left" | "start" => Ok(Self::Left),
            "center" | "centre" => Ok(Self::Center),
            "right" | "end" => Ok(Self::Right),
            other => Err(CompositorError::InvalidText(format!(
                "unknown text alignment '{other}'"
            ))),
        }
    }
}

/// Fully resolved style for one caption or title.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    /// Font size in pixels at the target canvas height.
    pub font_size: f32,
    pub color: [u8; 4],
    pub bold: bool,
    pub preset: TextPreset,
    pub outline_width: f32,
    pub outline_color: [u8; 4],
    pub shadow: bool,
    pub shadow_offset: [f32; 2],
    pub shadow_color: [u8; 4],
    /// Block centre in normalized canvas coordinates.
    pub position: [f32; 2],
    /// Maximum line width as a fraction of canvas width.
    pub max_width_fraction: f32,
    pub align: TextAlign,
    pub highlight_bg: [u8; 4],
    pub highlight_fg: [u8; 4],
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font_size: 64.0,
            color: [255, 255, 255, 255],
            bold: false,
            preset: TextPreset::Clean,
            outline_width: 0.0,
            outline_color: [0, 0, 0, 255],
            shadow: false,
            shadow_offset: [2.0, 2.0],
            shadow_color: [0, 0, 0, 160],
            position: [0.5, 0.85],
            max_width_fraction: 0.85,
            align: TextAlign::Center,
            highlight_bg: [255, 214, 0, 235],
            highlight_fg: [16, 16, 16, 255],
        }
    }
}

fn parse_color(value: &Value) -> Option<[u8; 4]> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            let lower = trimmed.to_ascii_lowercase();
            let named = match lower.as_str() {
                "white" => Some([255, 255, 255, 255]),
                "black" => Some([0, 0, 0, 255]),
                "red" => Some([255, 0, 0, 255]),
                "green" => Some([0, 255, 0, 255]),
                "blue" => Some([0, 0, 255, 255]),
                "yellow" => Some([255, 255, 0, 255]),
                "transparent" => Some([0, 0, 0, 0]),
                _ => None,
            };
            if named.is_some() {
                return named;
            }
            let hex = trimmed.strip_prefix('#')?;
            let parse_pair = |slice: &str| u8::from_str_radix(slice, 16).ok();
            match hex.len() {
                3 => {
                    let r = parse_pair(&hex[0..1])?;
                    let g = parse_pair(&hex[1..2])?;
                    let b = parse_pair(&hex[2..3])?;
                    Some([r * 17, g * 17, b * 17, 255])
                }
                6 => Some([
                    parse_pair(&hex[0..2])?,
                    parse_pair(&hex[2..4])?,
                    parse_pair(&hex[4..6])?,
                    255,
                ]),
                8 => Some([
                    parse_pair(&hex[0..2])?,
                    parse_pair(&hex[2..4])?,
                    parse_pair(&hex[4..6])?,
                    parse_pair(&hex[6..8])?,
                ]),
                _ => None,
            }
        }
        Value::Array(items) => {
            if items.len() != 3 && items.len() != 4 {
                return None;
            }
            let mut out = [255u8; 4];
            for (index, item) in items.iter().enumerate() {
                let raw = item.as_f64()?;
                let value = if (0.0..=1.0).contains(&raw) && raw.fract() != 0.0 {
                    raw * 255.0
                } else {
                    raw
                };
                out[index] = value.round().clamp(0.0, 255.0) as u8;
            }
            Some(out)
        }
        _ => None,
    }
}

fn array_pair(params: &Params, key: &str, default: [f32; 2]) -> [f32; 2] {
    let Some(items) = params.get(key).and_then(Value::as_array) else {
        return default;
    };
    if items.len() != 2 {
        return default;
    }
    let x = items[0].as_f64().map(|v| v as f32);
    let y = items[1].as_f64().map(|v| v as f32);
    match (x, y) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => [x, y],
        _ => default,
    }
}

/// Resolve caption/title style params into a [`TextStyle`].
pub fn style_from_params(
    canvas_width: u32,
    canvas_height: u32,
    params: &Params,
) -> Result<TextStyle, CompositorError> {
    let height = canvas_height.max(1) as f32;
    let preset = match params.get("preset").and_then(Value::as_str) {
        Some(name) => TextPreset::parse(name)?,
        None => TextPreset::Clean,
    };
    let mut style = TextStyle {
        font_size: (0.06 * height).max(8.0),
        ..TextStyle::default()
    };
    style.preset = preset;
    match preset {
        TextPreset::Clean => {}
        TextPreset::Bold => {
            style.bold = true;
        }
        TextPreset::Outline => {
            style.bold = true;
            style.outline_width = (style.font_size * 0.09).max(2.0);
        }
        TextPreset::Shadow => {
            style.bold = true;
            style.shadow = true;
        }
        TextPreset::Karaoke => {
            style.bold = true;
            style.outline_width = (style.font_size * 0.06).max(1.0);
        }
    }
    if let Some(size) = params.get("font_size").and_then(Value::as_f64) {
        if size.is_finite() && size > 0.0 {
            style.font_size = if size <= 1.0 && size > 0.0 {
                size as f32 * height
            } else {
                size as f32
            };
        }
    }
    if let Some(fraction) = params.get("font_size_fraction").and_then(Value::as_f64) {
        if fraction.is_finite() && fraction > 0.0 {
            style.font_size = fraction as f32 * height;
        }
    }
    if let Some(color) = params.get("color").and_then(parse_color) {
        style.color = color;
    }
    if let Some(bold) = params.get("bold").and_then(Value::as_bool) {
        style.bold = bold;
    }
    if let Some(width) = params.get("outline_width").and_then(Value::as_f64) {
        if width.is_finite() {
            style.outline_width = width.max(0.0) as f32;
        }
    }
    if let Some(color) = params.get("outline_color").and_then(parse_color) {
        style.outline_color = color;
    }
    if let Some(shadow) = params.get("shadow").and_then(Value::as_bool) {
        style.shadow = shadow;
    }
    if let Some(offset) = params.get("shadow_offset") {
        style.shadow_offset = array_pair(params, "shadow_offset", style.shadow_offset);
        let _ = offset;
    }
    if let Some(color) = params.get("shadow_color").and_then(parse_color) {
        style.shadow_color = color;
    }
    style.position = array_pair(params, "position", style.position);
    if let Some(fraction) = params.get("max_width_fraction").and_then(Value::as_f64) {
        if fraction.is_finite() {
            style.max_width_fraction = (fraction as f32).clamp(0.1, 1.0);
        }
    }
    if let Some(align) = params.get("align").and_then(Value::as_str) {
        style.align = TextAlign::parse(align)?;
    }
    if let Some(color) = params.get("highlight_bg").and_then(parse_color) {
        style.highlight_bg = color;
    }
    if let Some(color) = params.get("highlight_fg").and_then(parse_color) {
        style.highlight_fg = color;
    }
    if (preset == TextPreset::Outline || preset == TextPreset::Karaoke)
        && style.outline_width == 0.0
    {
        style.outline_width = (style.font_size * 0.08).max(1.5);
    }
    if preset == TextPreset::Shadow && !style.shadow {
        style.shadow = true;
    }
    let _ = canvas_width;
    Ok(style)
}

/// JSON schema for caption/title style params.
#[must_use]
pub fn style_schema() -> Value {
    json!({
        "preset": { "type": "string", "enum": ["clean", "bold", "outline", "shadow", "karaoke"], "default": "clean" },
        "font_size": { "type": "number", "description": "pixels, or a fraction <= 1 of canvas height" },
        "font_size_fraction": { "type": "number", "default": 0.06 },
        "color": { "type": "string", "description": "#RRGGBB, #RRGGBBAA or a named colour" },
        "bold": { "type": "boolean", "default": false },
        "outline_width": { "type": "number", "default": 0.0 },
        "outline_color": { "type": "string", "default": "#000000" },
        "shadow": { "type": "boolean", "default": false },
        "shadow_offset": { "type": "array", "items": { "type": "number" }, "default": [2.0, 2.0] },
        "shadow_color": { "type": "string", "default": "#000000A0" },
        "position": { "type": "array", "items": { "type": "number" }, "default": [0.5, 0.85] },
        "max_width_fraction": { "type": "number", "default": 0.85 },
        "align": { "type": "string", "enum": ["left", "center", "right"], "default": "center" },
        "highlight_bg": { "type": "string", "default": "#FFD600EB" },
        "highlight_fg": { "type": "string", "default": "#101010" }
    })
}

fn select_font_family(font_system: &mut FontSystem) {
    let preferred = [
        "Roboto",
        "Open Sans",
        "Arial",
        "Segoe UI",
        "DejaVu Sans",
        "Liberation Sans",
        "Noto Sans",
    ];
    let available: Vec<String> = font_system
        .db_mut()
        .faces()
        .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
        .collect();
    for family in preferred {
        if available
            .iter()
            .any(|name| name.eq_ignore_ascii_case(family))
        {
            font_system.db_mut().set_sans_serif_family(family);
            return;
        }
    }
    if let Some(first) = available.first() {
        font_system.db_mut().set_sans_serif_family(first.clone());
    }
}

/// Bounding box of a laid-out caption block in canvas pixels (inclusive of
/// stroke and shadow padding).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextBounds {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// Text renderer holding a font system, swash cache, and raster texture cache.
pub struct TextRenderer {
    font_system: FontSystem,
    cache: SwashCache,
    raster_cache: HashMap<String, Arc<FrameImage>>,
}

impl TextRenderer {
    /// Create a renderer using system fonts.
    #[must_use]
    pub fn new() -> Self {
        let mut font_system = FontSystem::new();
        select_font_family(&mut font_system);
        Self {
            font_system,
            cache: SwashCache::new(),
            raster_cache: HashMap::new(),
        }
    }

    /// Create a renderer with explicit font data (for deterministic golden tests).
    pub fn with_font_data(fonts: &[&[u8]]) -> Self {
        let mut font_system = FontSystem::new();
        for data in fonts {
            font_system.db_mut().load_font_data((*data).to_vec());
        }
        select_font_family(&mut font_system);
        Self {
            font_system,
            cache: SwashCache::new(),
            raster_cache: HashMap::new(),
        }
    }

    /// Load an additional font file into the font system.
    pub fn load_font_file(&mut self, path: &Path) -> Result<(), CompositorError> {
        let data = std::fs::read(path).map_err(|err| {
            CompositorError::InvalidText(format!("cannot read font '{}': {err}", path.display()))
        })?;
        self.font_system.db_mut().load_font_data(data);
        select_font_family(&mut self.font_system);
        Ok(())
    }

    /// Number of cached rasterized caption textures.
    #[must_use]
    pub fn cached_textures(&self) -> usize {
        self.raster_cache.len()
    }

    /// Clear the rasterized texture cache.
    pub fn clear_cache(&mut self) {
        self.raster_cache.clear();
    }

    /// Measure the canvas-pixel bounding box of a laid-out caption/title block
    /// without rasterizing it (used by QC safe-area checks).
    pub fn measure(
        &mut self,
        text: &str,
        canvas_width: u32,
        canvas_height: u32,
        style: &TextStyle,
    ) -> Result<Option<TextBounds>, CompositorError> {
        if canvas_width == 0 || canvas_height == 0 {
            return Err(CompositorError::InvalidText(
                "canvas dimensions must be positive".into(),
            ));
        }
        if text.trim().is_empty() {
            return Ok(None);
        }
        let font_size = style.font_size.clamp(1.0, canvas_height as f32 * 2.0);
        let metrics = Metrics::new(font_size, font_size * 1.25);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        let max_width = (canvas_width as f32 * style.max_width_fraction.clamp(0.05, 1.0)).max(1.0);
        buffer.set_size(Some(max_width), Some(canvas_height as f32 * 2.0));
        let mut attrs = Attrs::new().family(Family::SansSerif);
        if style.bold {
            attrs.weight = Weight::BOLD;
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for run in buffer.layout_runs() {
            let run_top = run.line_top;
            let run_bottom = run.line_top + run.line_height;
            min_y = min_y.min(run_top);
            max_y = max_y.max(run_bottom);
            if run.line_w == 0.0 && run.glyphs.is_empty() {
                continue;
            }
            let line_x0 = match style.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (max_width - run.line_w) * 0.5,
                TextAlign::Right => max_width - run.line_w,
            };
            min_x = min_x.min(line_x0);
            max_x = max_x.max(line_x0 + run.line_w);
        }
        if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
            return Ok(None);
        }
        let block_center_x = (min_x + max_x) * 0.5;
        let block_center_y = (min_y + max_y) * 0.5;
        let anchor_x = style.position[0].clamp(0.0, 1.0) * canvas_width as f32;
        let anchor_y = style.position[1].clamp(0.0, 1.0) * canvas_height as f32;
        let offset_x = (anchor_x - block_center_x).round();
        let offset_y = (anchor_y - block_center_y).round();
        let shadow_pad = if style.shadow {
            style.shadow_offset[0]
                .abs()
                .max(style.shadow_offset[1].abs())
        } else {
            0.0
        };
        let pad = style.outline_width + shadow_pad;
        Ok(Some(TextBounds {
            x0: min_x + offset_x - pad,
            y0: min_y + offset_y - pad,
            x1: max_x + offset_x + pad,
            y1: max_y + offset_y + pad,
        }))
    }

    /// Rasterize a caption/title to a transparent full-canvas RGBA8 texture.
    ///
    /// `highlight_word` selects a zero-based whitespace-separated word to draw
    /// with a rounded highlight box and contrast text (karaoke/word highlight).
    pub fn rasterize(
        &mut self,
        text: &str,
        canvas_width: u32,
        canvas_height: u32,
        style: &TextStyle,
        highlight_word: Option<usize>,
    ) -> Result<Arc<FrameImage>, CompositorError> {
        let key = format!(
            "{}x{}|{}|{:?}|{}",
            canvas_width,
            canvas_height,
            text,
            style,
            highlight_word
                .map(|index| index.to_string())
                .unwrap_or_else(|| "-".into())
        );
        if let Some(cached) = self.raster_cache.get(&key) {
            return Ok(Arc::clone(cached));
        }
        let image = Arc::new(self.rasterize_uncached(
            text,
            canvas_width,
            canvas_height,
            style,
            highlight_word,
        )?);
        if self.raster_cache.len() >= 512 {
            self.raster_cache.clear();
        }
        self.raster_cache.insert(key, Arc::clone(&image));
        Ok(image)
    }

    fn rasterize_uncached(
        &mut self,
        text: &str,
        canvas_width: u32,
        canvas_height: u32,
        style: &TextStyle,
        highlight_word: Option<usize>,
    ) -> Result<FrameImage, CompositorError> {
        if canvas_width == 0 || canvas_height == 0 {
            return Err(CompositorError::InvalidText(
                "canvas dimensions must be positive".into(),
            ));
        }
        let width = canvas_width as usize;
        let height = canvas_height as usize;
        if text.trim().is_empty() {
            return FrameImage::new(canvas_width, canvas_height, vec![0u8; width * height * 4]);
        }
        let font_size = style.font_size.clamp(1.0, height as f32 * 2.0);
        let metrics = Metrics::new(font_size, font_size * 1.25);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        let max_width = (canvas_width as f32 * style.max_width_fraction.clamp(0.05, 1.0)).max(1.0);
        buffer.set_size(Some(max_width), Some(canvas_height as f32 * 2.0));
        let mut attrs = Attrs::new().family(Family::SansSerif);
        if style.bold {
            attrs.weight = Weight::BOLD;
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);

        // Measure the layout bounding box.
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for run in buffer.layout_runs() {
            let run_top = run.line_top;
            let run_bottom = run.line_top + run.line_height;
            min_y = min_y.min(run_top);
            max_y = max_y.max(run_bottom);
            if run.line_w == 0.0 && run.glyphs.is_empty() {
                continue;
            }
            let line_x0 = match style.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (max_width - run.line_w) * 0.5,
                TextAlign::Right => max_width - run.line_w,
            };
            min_x = min_x.min(line_x0);
            max_x = max_x.max(line_x0 + run.line_w);
        }
        if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
            return FrameImage::new(canvas_width, canvas_height, vec![0u8; width * height * 4]);
        }
        let block_center_x = (min_x + max_x) * 0.5;
        let block_center_y = (min_y + max_y) * 0.5;
        let anchor_x = style.position[0].clamp(0.0, 1.0) * canvas_width as f32;
        let anchor_y = style.position[1].clamp(0.0, 1.0) * canvas_height as f32;
        let offset_x = (anchor_x - block_center_x).round() as i32;
        let offset_y = (anchor_y - block_center_y).round() as i32;

        // Find the target word byte range and the highlight geometry per run.
        let target_word = highlight_word;
        let mut word_cursor = 0usize;
        struct RunInfo<'a> {
            text: &'a str,
        }
        let runs_info: Vec<RunInfo> = buffer
            .layout_runs()
            .map(|run| RunInfo { text: run.text })
            .collect();

        // Assign word indices per run and record highlight spans.
        let mut highlight_ranges: Vec<(usize, Range<usize>)> = Vec::new();
        for (run_index, info) in runs_info.iter().enumerate() {
            for range in word_ranges(info.text) {
                if target_word == Some(word_cursor) {
                    highlight_ranges.push((run_index, range));
                }
                word_cursor += 1;
            }
        }

        // Build glyph coverage masks.
        let mut mask_normal = vec![0.0f32; width * height];
        let mut mask_highlight = vec![0.0f32; width * height];
        let mut highlight_rect: Option<(f32, f32, f32, f32)> = None;
        for (run_index, run) in buffer.layout_runs().enumerate() {
            let info = &runs_info[run_index];
            let line_x0 = match style.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (max_width - run.line_w) * 0.5,
                TextAlign::Right => max_width - run.line_w,
            };
            let highlight_range = highlight_ranges
                .iter()
                .find(|(index, _)| *index == run_index)
                .map(|(_, range)| range.clone());
            for glyph in run.glyphs {
                let physical = glyph.physical((0.0, run.line_y), 1.0);
                let in_word = highlight_range
                    .as_ref()
                    .is_some_and(|range| glyph.end > range.start && glyph.start < range.end);
                if in_word {
                    let gx0 = physical.x as f32 + line_x0;
                    let gx1 = gx0 + glyph.w;
                    let gy0 = run.line_top;
                    let gy1 = run.line_top + run.line_height;
                    highlight_rect = Some(match highlight_rect {
                        None => (gx0, gy0, gx1, gy1),
                        Some((x0, y0, x1, y1)) => {
                            (x0.min(gx0), y0.min(gy0), x1.max(gx1), y1.max(gy1))
                        }
                    });
                }
                let mask = if in_word {
                    &mut mask_highlight
                } else {
                    &mut mask_normal
                };
                self.cache.with_pixels(
                    &mut self.font_system,
                    physical.cache_key,
                    Color::rgba(255, 255, 255, 255),
                    |px, py, pixel_color| {
                        let coverage = f32::from(pixel_color.a()) / 255.0;
                        if coverage <= 0.0 {
                            return;
                        }
                        let x = physical.x + px + offset_x + line_x0.round() as i32;
                        let y = physical.y + py + offset_y;
                        if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                            return;
                        }
                        let idx = y as usize * width + x as usize;
                        if coverage > mask[idx] {
                            mask[idx] = coverage;
                        }
                    },
                );
            }
            let _ = info;
        }

        let mut canvas = vec![[0.0f32; 4]; width * height];

        // 1. Highlight box behind the active word.
        if let Some((x0, y0, x1, y1)) = highlight_rect {
            let pad = (font_size * 0.12).max(2.0);
            let left = x0 + offset_x as f32 - pad;
            let top = y0 + offset_y as f32 - pad * 0.4;
            let right = x1 + offset_x as f32 + pad;
            let bottom = y1 + offset_y as f32 + pad * 0.4;
            let radius = ((bottom - top) * 0.28).max(1.0);
            let color = style.highlight_bg;
            let color_alpha = f32::from(color[3]) / 255.0;
            let min_x = left.floor().max(0.0) as i32;
            let max_x = right.ceil().min(width as f32) as i32;
            let min_y = top.floor().max(0.0) as i32;
            let max_y = bottom.ceil().min(height as f32) as i32;
            for y in min_y..max_y {
                for x in min_x..max_x {
                    let px = x as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    // Rounded rectangle signed distance.
                    let cx = px.clamp(left + radius, right - radius);
                    let cy = py.clamp(top + radius, bottom - radius);
                    let distance = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - radius;
                    let coverage = (0.5 - distance).clamp(0.0, 1.0);
                    if coverage <= 0.0 {
                        continue;
                    }
                    blend_over(
                        &mut canvas[y as usize * width + x as usize],
                        color,
                        coverage * color_alpha,
                    );
                }
            }
        }

        // 2. Shadow from combined glyph coverage.
        if style.shadow {
            let dx = style.shadow_offset[0].round() as i32;
            let dy = style.shadow_offset[1].round() as i32;
            let shadow_alpha = f32::from(style.shadow_color[3]) / 255.0;
            for y in 0..height {
                for x in 0..width {
                    let coverage = mask_normal[y * width + x].max(mask_highlight[y * width + x]);
                    if coverage <= 0.0 {
                        continue;
                    }
                    let tx = x as i32 + dx;
                    let ty = y as i32 + dy;
                    if tx < 0 || ty < 0 || tx >= width as i32 || ty >= height as i32 {
                        continue;
                    }
                    blend_over(
                        &mut canvas[ty as usize * width + tx as usize],
                        style.shadow_color,
                        coverage * shadow_alpha,
                    );
                }
            }
        }

        // 3. Outline (dilate combined coverage by a disk).
        if style.outline_width > 0.0 {
            let radius = style.outline_width.ceil().min(24.0) as i32;
            let outline_alpha = f32::from(style.outline_color[3]) / 255.0;
            // Compute the dilated coverage into a temporary buffer.
            let mut dilated = vec![0.0f32; width * height];
            for y in 0..height {
                for x in 0..width {
                    let idx = y * width + x;
                    let coverage = mask_normal[idx].max(mask_highlight[idx]);
                    if coverage <= 0.05 {
                        continue;
                    }
                    for dy in -radius..=radius {
                        let ty = y as i32 + dy;
                        if ty < 0 || ty >= height as i32 {
                            continue;
                        }
                        for dx in -radius..=radius {
                            if dx * dx + dy * dy > radius * radius {
                                continue;
                            }
                            let tx = x as i32 + dx;
                            if tx < 0 || tx >= width as i32 {
                                continue;
                            }
                            let tidx = ty as usize * width + tx as usize;
                            // Circular falloff for soft edges.
                            let distance = ((dx * dx + dy * dy) as f32).sqrt();
                            let edge = (style.outline_width - distance + 1.0).clamp(0.0, 1.0);
                            let value = coverage * edge;
                            if value > dilated[tidx] {
                                dilated[tidx] = value;
                            }
                        }
                    }
                }
            }
            for y in 0..height {
                for x in 0..width {
                    let idx = y * width + x;
                    let coverage = dilated[idx];
                    if coverage > 0.0 {
                        blend_over(
                            &mut canvas[idx],
                            style.outline_color,
                            coverage * outline_alpha,
                        );
                    }
                }
            }
        }

        // 4. Glyph fill: normal and highlighted words.
        let fill_alpha = f32::from(style.color[3]) / 255.0;
        for y in 0..height {
            for x in 0..width {
                let idx = y * width + x;
                let normal = mask_normal[idx];
                if normal > 0.0 {
                    blend_over(&mut canvas[idx], style.color, normal * fill_alpha);
                }
                let highlighted = mask_highlight[idx];
                if highlighted > 0.0 {
                    let color = if highlight_word.is_some() {
                        style.highlight_fg
                    } else {
                        style.color
                    };
                    let alpha = f32::from(color[3]) / 255.0;
                    blend_over(&mut canvas[idx], color, highlighted * alpha);
                }
            }
        }

        let mut pixels = Vec::with_capacity(width * height * 4);
        for pixel in &canvas {
            pixels.push((pixel[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            pixels.push((pixel[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            pixels.push((pixel[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            pixels.push((pixel[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
        FrameImage::new(canvas_width, canvas_height, pixels)
    }
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

fn blend_over(dst: &mut [f32; 4], color: [u8; 4], coverage: f32) {
    let alpha = coverage.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let src = [
        f32::from(color[0]) / 255.0,
        f32::from(color[1]) / 255.0,
        f32::from(color[2]) / 255.0,
    ];
    let out_a = alpha + dst[3] * (1.0 - alpha);
    if out_a <= 1e-6 {
        return;
    }
    for channel in 0..3 {
        let premul = src[channel] * alpha + dst[channel] * dst[3] * (1.0 - alpha);
        dst[channel] = premul / out_a;
    }
    dst[3] = out_a;
}

fn word_ranges(line: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start: Option<usize> = None;
    for (index, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if let Some(word_start) = start.take() {
                ranges.push(word_start..index);
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(word_start) = start {
        ranges.push(word_start..line.len());
    }
    ranges
}

/// Convenience: rasterize text with a fresh renderer (uses `TextRenderer::new`).
pub fn rasterize_text(
    text: &str,
    canvas_width: u32,
    canvas_height: u32,
    style: &TextStyle,
    highlight_word: Option<usize>,
) -> Result<FrameImage, CompositorError> {
    let mut renderer = TextRenderer::new();
    let image = renderer.rasterize(text, canvas_width, canvas_height, style, highlight_word)?;
    Ok((*image).clone())
}

/// Count whitespace-separated words in a caption.
#[must_use]
pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}
