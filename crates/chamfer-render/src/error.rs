//! Errors from evaluation, frame rendering, and export.

use chamfer_audio::AudioError;
use chamfer_compositor::CompositorError;
use chamfer_media::MediaError;
use chamfer_model::{AssetId, ClipId, TransitionId};
use thiserror::Error;

/// Errors returned by `chamfer-render`.
#[derive(Debug, Error)]
pub enum RenderError {
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error(transparent)]
    Audio(#[from] AudioError),
    #[error(transparent)]
    Compositor(#[from] CompositorError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Time(#[from] chamfer_time::TimeError),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("clip '{clip}' has no media asset")]
    ClipHasNoAsset { clip: ClipId },
    #[error("clip '{clip}' references unknown asset '{asset}'")]
    MissingAsset { clip: ClipId, asset: AssetId },
    #[error("media file for asset '{asset}' is offline: {path}")]
    MissingMedia { asset: AssetId, path: String },
    #[error(
        "transition '{transition}' at tick {at} needs clips ending and starting at the cut point"
    )]
    TransitionClipsMissing { transition: TransitionId, at: i64 },
    #[error("invalid transition: {0}")]
    InvalidTransition(String),
    #[error("keyframe property '{property}' on clip '{clip}' is not recognized: {message}")]
    InvalidKeyframe {
        clip: ClipId,
        property: String,
        message: String,
    },
    #[error("export cancelled")]
    Cancelled,
    #[error("export failed: {0}")]
    Export(String),
}
