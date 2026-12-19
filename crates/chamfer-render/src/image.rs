//! PNG output, image resampling, and contact sheets.

use crate::error::RenderError;
use crate::render::FrameRenderer;
use chamfer_compositor::FrameImage;
use chamfer_model::{Project, Sequence};
use chamfer_time::Tick;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;

fn png_error(err: impl std::fmt::Display) -> RenderError {
    RenderError::Export(format!("PNG error: {err}"))
}

/// Write an RGBA8 image to a PNG file, creating parent folders.
pub fn save_png(path: &Path, image: &FrameImage) -> Result<(), RenderError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file = File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png = encoder.write_header().map_err(png_error)?;
    png.write_image_data(&image.pixels).map_err(png_error)?;
    Ok(())
}

/// Read an RGBA8 PNG file into a [`FrameImage`].
pub fn load_png(path: &Path) -> Result<FrameImage, RenderError> {
    let file = File::open(path)?;
    let decoder = png::Decoder::new(BufReader::new(file));
    let mut reader = decoder.read_info().map_err(png_error)?;
    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buffer).map_err(png_error)?;
    buffer.truncate(info.buffer_size());
    FrameImage::new(info.width, info.height, buffer).map_err(RenderError::Compositor)
}

/// Bilinear resample of an RGBA image to exactly `width` x `height` pixels.
pub fn resize_bilinear(image: &FrameImage, width: u32, height: u32) -> FrameImage {
    if width == 0 || height == 0 {
        return FrameImage::new(width.max(1), height.max(1), vec![0; 4])
            .unwrap_or_else(|_| FrameImage::solid(1, 1, [0, 0, 0, 0]));
    }
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let src_w = image.width.max(1) as f32;
    let src_h = image.height.max(1) as f32;
    let sw = image.width.max(1) as usize;
    let src = &image.pixels;
    // Precompute horizontal sample taps as 8-bit fixed-point weights.
    let mut taps = Vec::with_capacity(width as usize);
    for x in 0..width {
        let fx = ((x as f32 + 0.5) * src_w / width as f32 - 0.5).clamp(0.0, src_w - 1.0);
        let x0 = fx.floor() as u32;
        let x1 = (x0 + 1).min(image.width.saturating_sub(1));
        let wx = ((fx - x0 as f32) * 256.0).round().clamp(0.0, 256.0) as u32;
        taps.push((x0 as usize, x1 as usize, wx));
    }
    for y in 0..height {
        let fy = ((y as f32 + 0.5) * src_h / height as f32 - 0.5).clamp(0.0, src_h - 1.0);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(image.height.saturating_sub(1));
        let wy = ((fy - y0 as f32) * 256.0).round().clamp(0.0, 256.0) as u32;
        let inv_wy = 256 - wy;
        let row0 = y0 as usize * sw;
        let row1 = y1 as usize * sw;
        let dst_row = y as usize * width as usize * 4;
        for (x, &(x0, x1, wx)) in taps.iter().enumerate() {
            let inv_wx = 256 - wx;
            let i00 = (row0 + x0) * 4;
            let i10 = (row0 + x1) * 4;
            let i01 = (row1 + x0) * 4;
            let i11 = (row1 + x1) * 4;
            let dst = dst_row + x * 4;
            for channel in 0..4 {
                let top =
                    u32::from(src[i00 + channel]) * inv_wx + u32::from(src[i10 + channel]) * wx;
                let bottom =
                    u32::from(src[i01 + channel]) * inv_wx + u32::from(src[i11 + channel]) * wx;
                let value = (top * inv_wy + bottom * wy + 32_768) >> 16;
                pixels[dst + channel] = value.min(255) as u8;
            }
        }
    }
    FrameImage::new(width, height, pixels).unwrap_or_else(|_| FrameImage::solid(1, 1, [0, 0, 0, 0]))
}

/// Render a grid of preview frames into one PNG contact sheet.
///
/// Every cell is rendered through [`FrameRenderer::render_at`], the same
/// evaluator path used by preview and export.
#[allow(clippy::too_many_arguments)]
pub fn contact_sheet(
    renderer: &mut FrameRenderer,
    project: &Project,
    sequence: &Sequence,
    times: &[Tick],
    columns: u32,
    cell_width: u32,
    cell_height: u32,
    gap: u32,
    output: Option<&Path>,
) -> Result<FrameImage, RenderError> {
    if times.is_empty() {
        return Err(RenderError::InvalidRequest(
            "contact sheet needs at least one frame time".into(),
        ));
    }
    if columns == 0 || cell_width == 0 || cell_height == 0 {
        return Err(RenderError::InvalidRequest(
            "contact sheet columns and cell dimensions must be positive".into(),
        ));
    }
    let columns = columns.min(times.len() as u32);
    let rows = (times.len() as u32).div_ceil(columns);
    let sheet_width = columns * cell_width + (columns + 1) * gap;
    let sheet_height = rows * cell_height + (rows + 1) * gap;
    let mut sheet = FrameImage::solid(sheet_width, sheet_height, [16, 16, 20, 255]);

    for (index, time) in times.iter().enumerate() {
        let (_plan, frame) = renderer.render_at(project, sequence, *time)?;
        let thumb = resize_bilinear(&frame, cell_width, cell_height);
        let col = index as u32 % columns;
        let row = index as u32 / columns;
        let origin_x = gap + col * (cell_width + gap);
        let origin_y = gap + row * (cell_height + gap);
        for y in 0..cell_height {
            for x in 0..cell_width {
                let src = ((y * cell_width + x) * 4) as usize;
                let dst = (((origin_y + y) * sheet_width + origin_x + x) * 4) as usize;
                sheet.pixels[dst..dst + 4].copy_from_slice(&thumb.pixels[src..src + 4]);
            }
        }
    }
    if let Some(path) = output {
        save_png(path, &sheet)?;
    }
    Ok(sheet)
}

/// Sample frame times evenly across a sequence (frame-aligned).
pub fn sample_frame_times(sequence: &Sequence, count: u32) -> Result<Vec<Tick>, RenderError> {
    if count == 0 {
        return Err(RenderError::InvalidRequest(
            "frame sample count must be positive".into(),
        ));
    }
    let duration = chamfer_audio::sequence_duration(sequence);
    if duration <= Tick::ZERO {
        return Err(RenderError::InvalidRequest("sequence has no clips".into()));
    }
    let total_frames = sequence.frame_rate.ticks_to_frame_ceil(duration).max(1);
    let mut times = Vec::with_capacity(count as usize);
    for index in 0..count {
        let frame = if count == 1 {
            0
        } else {
            i64::from(index) * total_frames / i64::from(count)
        };
        times.push(sequence.frame_rate.frame_to_ticks(frame)?);
    }
    Ok(times)
}
