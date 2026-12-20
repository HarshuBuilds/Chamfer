//! Media backend for Chamfer: probing, decoding, encoding, artifacts, and the
//! decode service (ADR-002).
//!
//! All media work goes through the [`MediaBackend`] trait. The v1 backend,
//! [`FfmpegBackend`], invokes external `ffmpeg` and `ffprobe` binaries.

pub mod artifacts;
pub mod backend;
pub mod decode;
pub mod encode;
pub mod error;
pub mod probe;
pub mod service;
pub mod sidecar;

pub use artifacts::{
    content_hash, ensure_artifacts, generate_proxy, generate_thumbnail, generate_waveform,
    spawn_artifact_generation, ArtifactPaths, Artifacts, Waveform,
};
pub use backend::{
    ticks_to_ffmpeg_seconds, AudioBuffer, FfmpegBackend, FrameEncoder, MediaAsset, MediaBackend,
    MIX_CHANNELS, MIX_SAMPLE_RATE,
};
pub use decode::FrameStream;
pub use decode::{DecodeOpts, Frame, PixelFormat};
pub use encode::{
    hardware_candidates, probe_encoder, resolve_video_encoder, EncodeJob, EncoderChoice, Mp4Encoder,
};
pub use error::MediaError;
pub use probe::{
    parse_probe_json, parse_seconds_to_ticks, probe_with, validate_v1_supported, AudioStreamInfo,
    MediaProbe, VideoStreamInfo,
};
pub use service::{DecodeService, DecodeStats, FrameCache, FrameCacheKey};
pub use sidecar::{
    ffprobe_version, local_install_dir, local_search_dirs, Sidecar, DEFAULT_FFMPEG_URL,
};
