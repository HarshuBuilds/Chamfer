//! Typed errors for media probing, decoding, encoding, and artifacts.

use thiserror::Error;

/// Errors produced by the media layer.
#[derive(Debug, Error)]
pub enum MediaError {
    #[error("FFmpeg sidecar not found: {0}")]
    SidecarNotFound(String),
    #[error("failed to start {program}: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{program} failed: {message}")]
    ToolFailed { program: String, message: String },
    #[error("invalid ffprobe output: {0}")]
    InvalidProbe(String),
    #[error("unsupported container '{container}' in {path}")]
    UnsupportedContainer { path: String, container: String },
    #[error("unsupported video codec '{codec}' in {path} (v1 supports H.264)")]
    UnsupportedVideoCodec { path: String, codec: String },
    #[error("unsupported audio codec '{codec}' in {path} (v1 supports AAC/PCM/MP3/FLAC)")]
    UnsupportedAudioCodec { path: String, codec: String },
    #[error("'{0}' has no video stream")]
    NoVideoStream(String),
    #[error("'{0}' has no audio stream")]
    NoAudioStream(String),
    #[error("'{0}' has no decodable media")]
    NoMediaStreams(String),
    #[error("invalid media input: {0}")]
    InvalidInput(String),
    #[error("decoded frame has {got} bytes, expected {expected}")]
    UnexpectedFrameSize { got: usize, expected: usize },
    #[error("decoded audio has {got} samples, which is not a multiple of {channels} channels")]
    UnexpectedSampleCount { got: usize, channels: u16 },
    #[error("operation cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Time(#[from] chamfer_time::TimeError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
