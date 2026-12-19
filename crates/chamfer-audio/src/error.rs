//! Errors from offline audio mixing.

use chamfer_media::MediaError;
use thiserror::Error;

/// Errors returned by `chamfer-audio`.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("track '{track}' references unknown asset '{asset}'")]
    UnknownAsset { track: String, asset: String },
    #[error("audio effect kind '{0}' is not supported")]
    UnknownEffect(String),
    #[error("invalid audio effect params for '{kind}': {message}")]
    InvalidParams { kind: String, message: String },
    #[error("audio mix failed: {0}")]
    Mix(String),
    #[error("invalid WAV data: {0}")]
    InvalidWav(String),
}
