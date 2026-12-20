//! Frame and audio decoding through the FFmpeg sidecar.

use crate::backend::{frame_rate_argument, range_arguments, run_binary, MediaAsset, MediaBackend};
use crate::error::MediaError;
use crate::probe::MediaProbe;
use chamfer_time::{FrameRate, Tick, TimeRange};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};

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

/// A sequential stream of decoded RGBA8 frames for one asset.
///
/// Used by preview playback and export to avoid spawning FFmpeg for every
/// frame: a single child process decodes consecutive frames through a pipe.
pub trait FrameStream: Send {
    /// Read the next frame, or `None` at end of stream.
    fn next_frame(&mut self) -> Result<Option<Frame>, MediaError>;
}

/// FFmpeg-backed sequential frame stream with a bounded read-ahead buffer so
/// decoding overlaps with compositing/encoding (and multiple streams decode in
/// parallel instead of serializing on the caller's thread).
pub struct Mp4FrameStream {
    child: Child,
    receiver: Option<std::sync::mpsc::Receiver<Result<Option<Frame>, MediaError>>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Mp4FrameStream {
    /// Start decoding `asset` from `start_time` (input seek).
    pub fn start(
        ffmpeg: &Path,
        asset: &MediaAsset,
        start_time: Tick,
        opts: &DecodeOpts,
    ) -> Result<Self, MediaError> {
        let video = asset
            .probe
            .video
            .as_ref()
            .ok_or_else(|| MediaError::NoVideoStream(asset.path.display().to_string()))?;
        let (width, height) = video.display_dimensions();
        let mut args: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
        if start_time > Tick::ZERO {
            args.push("-ss".into());
            args.push(crate::backend::ticks_to_ffmpeg_seconds(start_time));
        }
        args.push("-i".into());
        args.push(asset.path.display().to_string());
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
        let mut child = Command::new(ffmpeg)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|source| MediaError::Spawn {
                program: ffmpeg.display().to_string(),
                source,
            })?;
        let mut stdout = child.stdout.take().ok_or_else(|| MediaError::ToolFailed {
            program: "ffmpeg".into(),
            message: "failed to capture frame stream stdout".into(),
        })?;
        let expected = width as usize * height as usize * 4;
        let (sender, receiver) = std::sync::mpsc::sync_channel(4);
        let reader = std::thread::spawn(move || loop {
            let mut data = vec![0u8; expected];
            let mut filled = 0usize;
            while filled < expected {
                match stdout.read(&mut data[filled..]) {
                    Ok(0) => {
                        if filled == 0 {
                            let _ = sender.send(Ok(None));
                        } else {
                            let _ = sender.send(Err(MediaError::UnexpectedFrameSize {
                                got: filled,
                                expected,
                            }));
                        }
                        return;
                    }
                    Ok(read) => filled += read,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        let _ = sender.send(Err(err.into()));
                        return;
                    }
                }
            }
            let frame = Frame::new(width, height, PixelFormat::Rgba8, Tick::ZERO, data);
            if sender.send(frame.map(Some)).is_err() {
                return;
            }
        });
        Ok(Self {
            child,
            receiver: Some(receiver),
            reader: Some(reader),
        })
    }
}

impl FrameStream for Mp4FrameStream {
    fn next_frame(&mut self) -> Result<Option<Frame>, MediaError> {
        let receiver = self
            .receiver
            .as_ref()
            .ok_or_else(|| MediaError::ToolFailed {
                program: "ffmpeg".into(),
                message: "frame stream is closed".into(),
            })?;
        match receiver.recv() {
            Ok(result) => result,
            Err(_) => Ok(None),
        }
    }
}

impl Drop for Mp4FrameStream {
    fn drop(&mut self) {
        // Drop the receiver first so a reader blocked on send unblocks, then
        // terminate and reap FFmpeg.
        drop(self.receiver.take());
        let _ = self.child.kill();
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        let _ = self.child.wait();
    }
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
