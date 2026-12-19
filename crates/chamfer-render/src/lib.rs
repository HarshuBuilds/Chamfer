//! `chamfer-render` — single timeline evaluator, frame renderer, and MP4 export.
//!
//! `eval` turns a project timeline at a tick into a [`RenderPlan`]. Preview,
//! thumbnails, contact sheets, and export all go through [`FrameRenderer`] and
//! that same evaluator (M1-10). Export mixes audio offline, pipes raw RGBA
//! frames plus a float WAV to FFmpeg, reports progress, supports cancel, and
//! can split video into concatenated chunks (M1-11).

pub mod error;
pub mod eval;
pub mod export;
pub mod image;
pub mod render;

pub use error::RenderError;
pub use eval::{
    eval, sample_keyframes, PlanCaption, PlanLayer, PlanOp, PlanTransition, RenderPlan,
};
pub use export::{export_mp4, ExportProgress, ExportResult, ExportSettings, ExportStage};
pub use image::{contact_sheet, load_png, resize_bilinear, sample_frame_times, save_png};
pub use render::{transition_plan, FrameRenderer};
