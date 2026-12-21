//! `MediaBackend` trait and the FFmpeg sidecar implementation.

use crate::decode::{DecodeOpts, Frame, FrameStream};
use crate::encode::{resolve_video_encoder, EncodeJob, EncoderChoice, Mp4Encoder};
use crate::error::MediaError;
use crate::probe::{parse_probe_json, probe_with, validate_v1_supported, MediaProbe};
use crate::sidecar::{run_capture, Sidecar};
use chamfer_time::{FrameRate, Tick, TimeRange, TICKS_PER_SECOND};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A media source as viewed by the backend: where it lives and what it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaAsset {
    pub path: PathBuf,
    pub probe: MediaProbe,
}

impl MediaAsset {
    /// Probe a file and wrap it as a decode-ready asset.
    pub fn open(backend: &dyn MediaBackend, path: &Path) -> Result<Self, MediaError> {
        let probe = backend.probe(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            probe,
        })
    }
}

/// Decoded audio as interleaved `f32` samples in `[-1.0, 1.0]` at 48 kHz stereo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioBuffer {
    pub sample_rate: u32,
    pub channels: u16,
    /// Interleaved samples, length is a multiple of `channels`.
    pub samples: Vec<f32>,
}

/// Target sample rate for offline audio decode and mixing.
pub const MIX_SAMPLE_RATE: u32 = 48_000;
/// Target channel count for offline audio decode and mixing.
pub const MIX_CHANNELS: u16 = 2;

/// Abstraction over probing, decoding, and encoding media.
///
/// The v1 implementation is [`FfmpegBackend`], which invokes external `ffmpeg`
/// and `ffprobe` binaries (ADR-002). An in-process library backend can replace
/// it later behind this same trait.
pub trait MediaBackend: Send + Sync {
    /// Probe and validate a file.
    fn probe(&self, path: &Path) -> Result<MediaProbe, MediaError>;

    /// Decode the frame at `source_time` to RGBA8 with rotation normalized.
    fn decode_frame(
        &self,
        asset: &MediaAsset,
        source_time: Tick,
        opts: &DecodeOpts,
    ) -> Result<Frame, MediaError>;

    /// Decode a source time range to 48 kHz stereo float PCM.
    fn decode_audio(&self, asset: &MediaAsset, range: TimeRange)
        -> Result<AudioBuffer, MediaError>;

    /// Encode in-memory frames (and optional WAV audio) to an MP4 file.
    fn encode(&self, job: &EncodeJob) -> Result<(), MediaError>;

    /// Create a streaming MP4 encoder that accepts raw RGBA frames.
    fn open_encoder(&self, job: &EncodeJob) -> Result<Box<dyn FrameEncoder>, MediaError>;

    /// Optionally open a sequential decoder starting at `start_time`.
    ///
    /// Backends that cannot stream return `Ok(None)`; callers then fall back
    /// to per-frame [`MediaBackend::decode_frame`].
    fn open_frame_stream(
        &self,
        asset: &MediaAsset,
        start_time: Tick,
        opts: &DecodeOpts,
    ) -> Result<Option<Box<dyn FrameStream>>, MediaError> {
        let _ = (asset, start_time, opts);
        Ok(None)
    }

    /// Stable identity of the encoder used for `choice` (codec and toolchain
    /// version), used to key content-addressed export segment caches.
    fn encoder_identity(&self, choice: EncoderChoice) -> Result<String, MediaError> {
        let _ = choice;
        Ok("generic".into())
    }

    /// Concatenate GOP-aligned MP4 video segments and mux optional audio.
    fn concat_segments(
        &self,
        segments: &[PathBuf],
        audio_wav: Option<&Path>,
        output: &Path,
    ) -> Result<(), MediaError> {
        let _ = (segments, audio_wav, output);
        Err(MediaError::InvalidInput(
            "backend does not support segment concatenation".into(),
        ))
    }
}

/// A streaming raw-frame encoder.
pub trait FrameEncoder: Send {
    /// Write one RGBA8 frame.
    fn write_frame(&mut self, frame: &Frame) -> Result<(), MediaError>;
    /// Flush and finalize the output file.
    fn finish(self: Box<Self>) -> Result<(), MediaError>;
    /// Abort the encode and terminate the child process.
    fn cancel(self: Box<Self>);
}

/// Sidecar FFmpeg implementation of [`MediaBackend`].
#[derive(Clone, Debug)]
pub struct FfmpegBackend {
    sidecar: Sidecar,
}

impl FfmpegBackend {
    /// Create a backend from explicit executable paths.
    #[must_use]
    pub fn new(sidecar: Sidecar) -> Self {
        Self { sidecar }
    }

    /// Discover the sidecar from the environment and `PATH`.
    pub fn discover() -> Result<Self, MediaError> {
        Ok(Self {
            sidecar: Sidecar::discover()?,
        })
    }

    /// Access the discovered sidecar paths.
    #[must_use]
    pub fn sidecar(&self) -> &Sidecar {
        &self.sidecar
    }
}

impl MediaBackend for FfmpegBackend {
    fn probe(&self, path: &Path) -> Result<MediaProbe, MediaError> {
        probe_with(&self.sidecar.ffprobe, path)
    }

    fn decode_frame(
        &self,
        asset: &MediaAsset,
        source_time: Tick,
        opts: &DecodeOpts,
    ) -> Result<Frame, MediaError> {
        crate::decode::decode_frame_with(self, &self.sidecar.ffmpeg, asset, source_time, opts)
    }

    fn decode_audio(
        &self,
        asset: &MediaAsset,
        range: TimeRange,
    ) -> Result<AudioBuffer, MediaError> {
        crate::decode::decode_audio_with(self, &self.sidecar.ffmpeg, asset, range)
    }

    fn encode(&self, job: &EncodeJob) -> Result<(), MediaError> {
        let mut encoder = self.open_encoder(job)?;
        for frame in &job.frames {
            encoder.write_frame(frame)?;
        }
        encoder.finish()
    }

    fn open_encoder(&self, job: &EncodeJob) -> Result<Box<dyn FrameEncoder>, MediaError> {
        let encoder = Mp4Encoder::start(&self.sidecar.ffmpeg, job)?;
        Ok(Box::new(encoder))
    }

    fn open_frame_stream(
        &self,
        asset: &MediaAsset,
        start_time: Tick,
        opts: &DecodeOpts,
    ) -> Result<Option<Box<dyn FrameStream>>, MediaError> {
        let stream =
            crate::decode::Mp4FrameStream::start(&self.sidecar.ffmpeg, asset, start_time, opts)?;
        Ok(Some(Box::new(stream)))
    }

    fn encoder_identity(&self, choice: EncoderChoice) -> Result<String, MediaError> {
        let codec = resolve_video_encoder(&self.sidecar.ffmpeg, choice)?;
        let version = self
            .sidecar
            .ffmpeg_version()
            .unwrap_or_else(|_| "unknown".to_owned());
        Ok(format!("{codec}@{version}"))
    }

    fn concat_segments(
        &self,
        segments: &[PathBuf],
        audio_wav: Option<&Path>,
        output: &Path,
    ) -> Result<(), MediaError> {
        crate::encode::concat_segments(&self.sidecar.ffmpeg, segments, audio_wav, output)
    }
}

/// Format a fraction of the tick clock as decimal seconds for FFmpeg arguments.
///
/// This is a boundary conversion only (ADR-007): the model never stores
/// floating-point seconds.
pub fn ticks_to_ffmpeg_seconds(tick: Tick) -> String {
    let negative = tick.0 < 0;
    let value = tick.0.unsigned_abs();
    let tps = TICKS_PER_SECOND as u64;
    let seconds = value / tps;
    let remainder = value % tps;
    // 9 decimal digits is sub-nanosecond precision at the tick base.
    let nanos = (u128::from(remainder) * 1_000_000_000u128) / u128::from(tps);
    let sign = if negative { "-" } else { "" };
    format!("{sign}{seconds}.{nanos:09}")
}

/// Build an ffmpeg input argument for a source time range.
pub(crate) fn range_arguments(range: TimeRange) -> Vec<String> {
    let mut args = Vec::new();
    if range.start > Tick::ZERO {
        args.push("-ss".into());
        args.push(ticks_to_ffmpeg_seconds(range.start));
    }
    if range.duration() > Tick::ZERO {
        args.push("-t".into());
        args.push(ticks_to_ffmpeg_seconds(range.duration()));
    }
    args
}

/// Format a rational frame rate for FFmpeg (`num/den`).
pub(crate) fn frame_rate_argument(rate: FrameRate) -> String {
    format!("{}/{}", rate.num, rate.den)
}

/// Run ffprobe and return the raw JSON value (used by tests and diagnostics).
pub fn probe_json(ffprobe: &Path, path: &Path) -> Result<serde_json::Value, MediaError> {
    let output = run_capture(
        ffprobe,
        &[
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            &path.display().to_string(),
        ],
    )?;
    Ok(serde_json::from_str(&output)?)
}

/// Decode arbitrary raw bytes by running a command with stdout captured.
pub(crate) fn run_binary(
    program: &Path,
    args: &[String],
    program_label: &str,
) -> Result<Vec<u8>, MediaError> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|source| MediaError::Spawn {
            program: program_label.to_owned(),
            source,
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(MediaError::ToolFailed {
            program: program_label.to_owned(),
            message: stderr.trim().to_owned(),
        });
    }
    Ok(output.stdout)
}

/// Re-export used by tests to parse probe JSON strings.
pub fn parse_probe_value(path: &Path, value: &serde_json::Value) -> Result<MediaProbe, MediaError> {
    let probe = parse_probe_json(path, value)?;
    validate_v1_supported(path, &probe)?;
    Ok(probe)
}
