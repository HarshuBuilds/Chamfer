//! Frame and audio decoding through the FFmpeg sidecar.

use crate::backend::{frame_rate_argument, range_arguments, run_binary, MediaAsset, MediaBackend};
use crate::error::MediaError;
use crate::probe::MediaProbe;
use chamfer_time::{FrameRate, Tick, TimeRange};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Pixel format of a decoded [`Frame`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PixelFormat {
    Rgba8,
}

/// One decoded video frame in sRGB RGBA8.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    /// Requested presentation timestamp in source time.
    pub pts: Tick,
    /// Tightly packed pixel data (`width * height * 4` bytes).
    pub data: Vec<u8>,
}

impl Frame {
    /// Build a frame, validating the pixel buffer length.
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        pts: Tick,
        data: Vec<u8>,
    ) -> Result<Self, MediaError> {
        let expected = width as usize * height as usize * 4;
        if data.len() != expected {
            return Err(MediaError::UnexpectedFrameSize {
                got: data.len(),
                expected,
            });
        }
        Ok(Self {
            width,
            height,
            format,
            pts,
            data,
        })
    }

    /// A solid opaque RGBA frame.
    #[must_use]
    pub fn solid(width: u32, height: u32, rgba: [u8; 4], pts: Tick) -> Self {
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..width as usize * height as usize {
            data.extend_from_slice(&rgba);
        }
        Self {
            width,
            height,
            format: PixelFormat::Rgba8,
            pts,
            data,
        }
    }
}

/// Options for decoding a single frame.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DecodeOpts {
    /// When set, normalize variable frame rate sources onto this constant frame
    /// grid with FFmpeg's `fps` filter.
    pub target_frame_rate: Option<FrameRate>,
}

fn decode_args(asset: &MediaAsset, source_time: Tick, opts: &DecodeOpts) -> Vec<String> {
    let mut args = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    if source_time > Tick::ZERO {
        args.push("-ss".into());
        args.push(crate::backend::ticks_to_ffmpeg_seconds(source_time));
    }
    args.push("-i".into());
    args.push(asset.path.display().to_string());
    args.push("-frames:v".into());
    args.push("1".into());
    args.push("-an".into());
    args.push("-sn".into());
    if let Some(rate) = opts.target_frame_rate {
        args.push("-vf".into());
        args.push(format!("fps={}", frame_rate_argument(rate)));
    }
    args.push("-f".into());
    args.push("rawvideo".into());
    args.push("-pix_fmt".into());
    args.push("rgba".into());
    args.push("pipe:1".into());
    args
}

pub(crate) fn decode_frame_with(
    backend: &dyn MediaBackend,
    ffmpeg: &Path,
    asset: &MediaAsset,
    source_time: Tick,
    opts: &DecodeOpts,
) -> Result<Frame, MediaError> {
    let probe = if asset.probe.video.is_some() {
        asset.probe.clone()
    } else {
        backend.probe(&asset.path)?
    };
    let video = probe
        .video
        .clone()
        .ok_or_else(|| MediaError::NoVideoStream(asset.path.display().to_string()))?;
    let (width, height) = video.display_dimensions();
    if source_time < Tick::ZERO {
        return Err(MediaError::InvalidInput(format!(
            "source time must not be negative, got {}",
            source_time.0
        )));
    }
    let data = run_binary(ffmpeg, &decode_args(asset, source_time, opts), "ffmpeg")?;
    if data.is_empty() {
        return Err(MediaError::ToolFailed {
            program: "ffmpeg".into(),
            message: format!(
                "no frame decoded from '{}' at {}",
                asset.path.display(),
                source_time
            ),
        });
    }
    let expected = width as usize * height as usize * 4;
    if data.len() != expected {
        // FFmpeg autorotates; trust the byte count to derive dimensions only
        // when the probe rotation metadata was not reflected in the stream.
        return Err(MediaError::UnexpectedFrameSize {
            got: data.len(),
            expected,
        });
    }
    Frame::new(width, height, PixelFormat::Rgba8, source_time, data)
}

fn decode_audio_args(asset: &MediaAsset, range: TimeRange) -> Vec<String> {
    let mut args = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    args.extend(range_arguments(range));
    args.push("-i".into());
    args.push(asset.path.display().to_string());
    args.push("-vn".into());
    args.push("-sn".into());
    args.push("-dn".into());
    args.push("-ac".into());
    args.push(crate::backend::MIX_CHANNELS.to_string());
    args.push("-ar".into());
    args.push(crate::backend::MIX_SAMPLE_RATE.to_string());
    args.push("-f".into());
    args.push("f32le".into());
    args.push("-acodec".into());
    args.push("pcm_f32le".into());
    args.push("pipe:1".into());
    args
}

pub(crate) fn decode_audio_with(
    backend: &dyn MediaBackend,
    ffmpeg: &Path,
    asset: &MediaAsset,
    range: TimeRange,
) -> Result<crate::backend::AudioBuffer, MediaError> {
    if asset.probe.audio.is_none() {
        // Re-probe in case the caller supplied a minimal probe.
        let probe = backend.probe(&asset.path)?;
        if probe.audio.is_none() {
            return Err(MediaError::NoAudioStream(asset.path.display().to_string()));
        }
    }
    if range.duration() <= Tick::ZERO {
        return Ok(crate::backend::AudioBuffer {
            sample_rate: crate::backend::MIX_SAMPLE_RATE,
            channels: crate::backend::MIX_CHANNELS,
            samples: Vec::new(),
        });
    }
    let bytes = run_binary(ffmpeg, &decode_audio_args(asset, range), "ffmpeg")?;
    let channels = usize::from(crate::backend::MIX_CHANNELS);
    if bytes.len() % (4 * channels) != 0 {
        return Err(MediaError::UnexpectedSampleCount {
            got: bytes.len() / 4,
            channels: crate::backend::MIX_CHANNELS,
        });
    }
    let mut samples = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.as_chunks::<4>().0 {
        samples.push(f32::from_le_bytes(*chunk));
    }
    let frames = samples.len() / channels;
    samples.truncate(frames * channels);
    Ok(crate::backend::AudioBuffer {
        sample_rate: crate::backend::MIX_SAMPLE_RATE,
        channels: crate::backend::MIX_CHANNELS,
        samples,
    })
}

/// Helper to build a synthetic probe for tests without running ffprobe.
pub fn synthetic_probe(
    path: &Path,
    width: u32,
    height: u32,
    fps: FrameRate,
    duration: Tick,
) -> MediaProbe {
    MediaProbe {
        path: path.display().to_string(),
        container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
        format_long_name: "QuickTime / MOV".into(),
        duration,
        bit_rate: None,
        size_bytes: None,
        video: Some(crate::probe::VideoStreamInfo {
            index: 0,
            codec: "h264".into(),
            width,
            height,
            frame_rate: Some(fps),
            avg_frame_rate: Some(fps),
            rotation_degrees: 0,
            pixel_format: Some("yuv420p".into()),
            duration,
            frame_count: None,
            is_vfr: false,
        }),
        audio: None,
    }
}
