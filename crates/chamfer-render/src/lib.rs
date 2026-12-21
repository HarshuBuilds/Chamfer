//! `chamfer-render` — single timeline evaluator, frame renderer, and MP4 export.
//!
//! `eval` turns a project timeline at a tick into a [`RenderPlan`]. Preview,
//! thumbnails, contact sheets, and export all go through [`FrameRenderer`] and
//! that same evaluator (M1-10). Export mixes audio offline, pipes raw RGBA
//! frames plus a float WAV to FFmpeg, reports progress, supports cancel, and
//! can split video into concatenated chunks (M1-11).

pub mod curve;
pub mod error;
pub mod eval;
pub mod export;
pub mod image;
pub mod luts;
pub mod manifest;
pub mod qc;
pub mod render;
pub mod segment_cache;

pub use error::RenderError;
pub use eval::{
    eval, sample_keyframes, PlanCaption, PlanLayer, PlanOp, PlanTransition, RenderPlan,
};
pub use export::{export_mp4, ExportProgress, ExportResult, ExportSettings, ExportStage};
pub use image::{contact_sheet, load_png, resize_bilinear, sample_frame_times, save_png};
pub use manifest::{
    default_manifest_path, verify_export, write_export_manifest, ExportManifest, VerifyReport,
    MANIFEST_FILE_NAME, MANIFEST_KIND, MANIFEST_SCHEMA_VERSION,
};
pub use qc::{
    analyze_captions, analyze_export, analyze_frames, analyze_pcm, analyze_timeline,
    default_report_path, evaluate_qc, frame_step, human_summary, run_qc, write_qc_report,
    AudioMetrics, CaptionMetrics, ExportExpectation, ExportMetrics, FrameMetrics, FrameSample,
    QcConfig, QcEvaluation, QcFinding, QcMetrics, QcRange, QcReport, QcSummary, TimelineMetrics,
    QC_SCHEMA_VERSION,
};
pub use render::{transition_plan, FrameRenderer};
pub use segment_cache::{
    chunk_cache_key, segment_cache_dir, SegmentEncodeSpec, SEGMENT_CACHE_SCHEMA_VERSION,
};
