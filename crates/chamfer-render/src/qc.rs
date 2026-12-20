//! Quality-control engine (M5-01): deterministic checks for black/frozen
//! frames, silence, clipping, loudness, true peak, caption speed/line
//! length/safe area, missing media, stream/duration mismatches, and A/V drift.
//!
//! Every frame inspected by QC is produced through the single evaluator
//! (`FrameRenderer::render_at` → `eval` → compositor). Export reuses the frames
//! and audio it already produced, so QC runs on every export and writes
//! `qc_report.json` next to the output.

use crate::error::RenderError;
use crate::render::FrameRenderer;
use chamfer_audio::{measure_loudness, resolve_asset_path, sequence_duration};
use chamfer_compositor::text::{style_from_params, TextRenderer};
use chamfer_media::{MediaAsset, MediaProbe};
use chamfer_model::{Project, Sequence, TrackKind};
use chamfer_time::{FrameRate, Tick, TimeRange, TICKS_PER_SECOND};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const FONT_REGULAR: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Bold.ttf");

/// Schema version of `qc_report.json`.
pub const QC_SCHEMA_VERSION: u32 = 1;
/// Thumbnail width used for frozen-frame comparison.
pub const THUMB_WIDTH: usize = 32;
/// Thumbnail height used for frozen-frame comparison.
pub const THUMB_HEIGHT: usize = 18;

fn ms_ticks(ms: i64) -> i64 {
    Tick::from_millis(ms).map_or(0, |tick| tick.get())
}

fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

/// Time span in ticks for a QC range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QcRange {
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub duration_ticks: i64,
}

impl QcRange {
    fn new(start_ticks: i64, end_ticks: i64) -> Self {
        Self {
            start_ticks,
            end_ticks,
            duration_ticks: (end_ticks - start_ticks).max(0),
        }
    }
}

/// Thresholds and toggles for a QC run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QcConfig {
    /// Whether sampled frames are rendered/analyzed.
    pub analyze_frames: bool,
    /// Whether timeline/export audio is mixed/decoded and analyzed.
    pub analyze_audio: bool,
    /// Maximum number of frames sampled across the timeline.
    pub max_sampled_frames: u32,
    /// Mean luma (0..255) at or below which a frame is considered black.
    pub black_luma_threshold: f32,
    /// Minimum black run duration before it is reported.
    pub black_min_duration_ticks: i64,
    /// Black runs at or above this duration are errors (shorter ones warn).
    pub black_error_duration_ticks: i64,
    /// Mean absolute luma difference (0..255) at or below which consecutive
    /// sampled frames are considered identical/frozen.
    pub frozen_diff_threshold: f32,
    /// Minimum identical run duration before it is reported.
    pub frozen_min_duration_ticks: i64,
    /// Frozen runs at or above this duration are errors (shorter ones warn).
    pub frozen_error_duration_ticks: i64,
    /// RMS window level in dBFS at or below which audio is silent.
    pub silence_db: f32,
    /// Minimum silence duration before it is reported.
    pub silence_min_duration_ticks: i64,
    /// Absolute sample magnitude at or above which a sample is clipped.
    pub clipping_level: f32,
    /// True-peak ceiling in dBTP.
    pub true_peak_ceiling_db: f32,
    /// Optional integrated-loudness target in LUFS.
    pub target_lufs: Option<f32>,
    /// Allowed deviation from `target_lufs` in LU.
    pub lufs_tolerance: f32,
    /// Caption reading-speed warning threshold in characters/second.
    pub caption_max_cps: f32,
    /// Caption single-line character warning threshold.
    pub caption_max_line_chars: usize,
    /// Safe-area margin as a fraction of each canvas dimension.
    pub caption_safe_margin_fraction: f32,
    /// Allowed |video - audio| stream duration difference for exports.
    pub av_drift_tolerance_ticks: i64,
    /// Allowed exported duration deviation from the timeline duration.
    pub duration_tolerance_ticks: i64,
}

impl Default for QcConfig {
    fn default() -> Self {
        Self {
            analyze_frames: true,
            analyze_audio: true,
            max_sampled_frames: 120,
            black_luma_threshold: 20.0,
            black_min_duration_ticks: ms_ticks(250),
            black_error_duration_ticks: ms_ticks(1_000),
            frozen_diff_threshold: 1.0,
            frozen_min_duration_ticks: ms_ticks(500),
            frozen_error_duration_ticks: ms_ticks(1_000),
            silence_db: -50.0,
            silence_min_duration_ticks: ms_ticks(2_000),
            clipping_level: 0.999,
            true_peak_ceiling_db: -1.0,
            target_lufs: None,
            lufs_tolerance: 1.0,
            caption_max_cps: 25.0,
            caption_max_line_chars: 42,
            caption_safe_margin_fraction: 0.05,
            av_drift_tolerance_ticks: ms_ticks(100),
            duration_tolerance_ticks: ms_ticks(100),
        }
    }
}

/// One QC finding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QcFinding {
    pub code: String,
    pub check: String,
    pub severity: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub details: Map<String, Value>,
}

impl QcFinding {
    /// Construct one finding for a check family (`timeline`, `frames`,
    /// `audio`, `captions`, `export`).
    #[must_use]
    pub fn new(check: &str, severity: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            check: check.to_owned(),
            severity: severity.to_owned(),
            message: message.into(),
            details: Map::new(),
        }
    }

    /// Attach a structured detail field to the finding.
    #[must_use]
    pub fn detail(mut self, key: &str, value: Value) -> Self {
        self.details.insert(key.to_owned(), value);
        self
    }
}

/// Summary counts and which check families ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QcSummary {
    pub errors: usize,
    pub warnings: usize,
    pub passed: bool,
    pub checks_run: Vec<String>,
}

/// Metrics for the timeline structure check.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimelineMetrics {
    pub duration_ticks: i64,
    pub clip_count: usize,
    pub track_count: usize,
    pub asset_count: usize,
    pub missing_media: usize,
}

/// Metrics for the frame check.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameMetrics {
    pub sampled_frames: u32,
    pub black_frames: u32,
    pub black_ranges: Vec<QcRange>,
    pub frozen_segments: u32,
    pub frozen_ranges: Vec<QcRange>,
    pub min_mean_luma: f32,
    pub max_mean_luma: f32,
    pub frame_duration_ticks: i64,
}

/// Metrics for the audio check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioMetrics {
    pub analyzed: bool,
    pub integrated_lufs: f32,
    pub true_peak_db: f32,
    pub sample_peak_db: f32,
    pub clipping_samples: u64,
    pub clipping_ranges: Vec<QcRange>,
    pub silence_ranges: Vec<QcRange>,
    pub duration_ticks: i64,
}

impl Default for AudioMetrics {
    fn default() -> Self {
        Self {
            analyzed: false,
            integrated_lufs: f32::NEG_INFINITY,
            true_peak_db: f32::NEG_INFINITY,
            sample_peak_db: f32::NEG_INFINITY,
            clipping_samples: 0,
            clipping_ranges: Vec::new(),
            silence_ranges: Vec::new(),
            duration_ticks: 0,
        }
    }
}

/// Metrics for the caption check.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptionMetrics {
    pub count: usize,
    pub max_cps: f32,
    pub max_line_chars: usize,
    pub safe_area_overflows: usize,
}

/// Metrics for the exported-file stream check.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExportMetrics {
    pub container: String,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: u32,
    pub height: u32,
    pub frame_rate: Option<String>,
    pub video_duration_ticks: i64,
    pub audio_duration_ticks: i64,
    pub container_duration_ticks: i64,
    pub expected_duration_ticks: i64,
    pub duration_delta_ticks: i64,
    pub av_drift_ticks: i64,
}

/// All metric families for a report.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QcMetrics {
    pub timeline: TimelineMetrics,
    pub frames: FrameMetrics,
    pub audio: AudioMetrics,
    pub captions: CaptionMetrics,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export: Option<ExportMetrics>,
}

/// The serializable QC report written to `qc_report.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QcReport {
    pub schema_version: u32,
    pub passed: bool,
    pub summary: QcSummary,
    pub findings: Vec<QcFinding>,
    pub metrics: QcMetrics,
    pub duration_ticks: i64,
}

impl QcReport {
    /// Recompute `summary` and `passed` from the current `findings`.
    pub fn finalize(&mut self) {
        let errors = self
            .findings
            .iter()
            .filter(|finding| finding.severity == "error")
            .count();
        let warnings = self.findings.len().saturating_sub(errors);
        self.summary.errors = errors;
        self.summary.warnings = warnings;
        self.summary.passed = errors == 0;
        self.passed = errors == 0;
    }

    /// Compact JSON summary (for job results and tool read-backs).
    #[must_use]
    pub fn brief(&self) -> Value {
        serde_json::json!({
            "schema_version": self.schema_version,
            "passed": self.passed,
            "summary": self.summary,
            "finding_codes": self.findings.iter().map(|f| f.code.clone()).collect::<Vec<_>>()
        })
    }
}

/// One sampled frame's luma statistics and downsampled thumbnail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameSample {
    pub frame_index: u64,
    pub time_ticks: i64,
    pub mean_luma: f32,
    pub max_luma: f32,
    pub thumbnail: Vec<u8>,
}

impl FrameSample {
    /// Compute luma statistics and a `THUMB_WIDTH × THUMB_HEIGHT` thumbnail
    /// from an RGBA8 frame.
    #[must_use]
    pub fn from_rgba(
        frame_index: u64,
        time_ticks: i64,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Self {
        let width = width as usize;
        let height = height as usize;
        let pixel_count = width.saturating_mul(height);
        let thumb_len = THUMB_WIDTH * THUMB_HEIGHT;
        let mut thumbnail_sum = vec![0u64; thumb_len];
        let mut thumbnail_count = vec![0u64; thumb_len];
        let mut sum = 0.0f64;
        let mut max = 0.0f32;
        let mut counted = 0u64;
        if width > 0 && height > 0 && pixels.len() >= pixel_count * 4 {
            for y in 0..height {
                let ty = (y * THUMB_HEIGHT / height).min(THUMB_HEIGHT - 1);
                for x in 0..width {
                    let offset = (y * width + x) * 4;
                    let r = f32::from(pixels[offset]);
                    let g = f32::from(pixels[offset + 1]);
                    let b = f32::from(pixels[offset + 2]);
                    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    sum += f64::from(luma);
                    max = max.max(luma);
                    counted += 1;
                    let tx = (x * THUMB_WIDTH / width).min(THUMB_WIDTH - 1);
                    let index = ty * THUMB_WIDTH + tx;
                    thumbnail_sum[index] += luma.round() as u64;
                    thumbnail_count[index] += 1;
                }
            }
        }
        let thumbnail = thumbnail_sum
            .iter()
            .zip(thumbnail_count.iter())
            .map(|(total, count)| {
                if *count == 0 {
                    0u8
                } else {
                    (total / count).min(255) as u8
                }
            })
            .collect();
        Self {
            frame_index,
            time_ticks,
            mean_luma: if counted == 0 {
                0.0
            } else {
                round2((sum / counted as f64) as f32)
            },
            max_luma: round2(max),
            thumbnail,
        }
    }
}

/// Expected properties of an exported file.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportExpectation {
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub duration_ticks: Tick,
    pub expects_audio: bool,
}

/// Optional data collected by a caller (export) to avoid re-decoding.
#[derive(Default)]
pub struct QcEvaluation<'a> {
    pub frame_samples: Option<&'a [FrameSample]>,
    pub total_frames: u64,
    pub pcm: Option<(&'a [f32], u16, u32)>,
    pub export: Option<(&'a MediaProbe, &'a ExportExpectation)>,
}

/// Number of frames between QC frame samples.
#[must_use]
pub fn frame_step(total_frames: u64, max_samples: u32) -> u64 {
    if total_frames == 0 {
        return 1;
    }
    total_frames.div_ceil(u64::from(max_samples.max(1))).max(1)
}

/// Timeline structural checks: missing media, empty timeline, missing video or
/// audio, and clip source ranges beyond asset duration.
#[must_use]
pub fn analyze_timeline(
    project: &Project,
    sequence: &Sequence,
    base_dir: Option<&Path>,
    _config: &QcConfig,
) -> (Vec<QcFinding>, TimelineMetrics) {
    let mut findings = Vec::new();
    let duration = sequence_duration(sequence);
    let mut metrics = TimelineMetrics {
        duration_ticks: duration.get(),
        track_count: sequence.tracks.len(),
        asset_count: project.assets.len(),
        ..TimelineMetrics::default()
    };
    if duration <= Tick::ZERO {
        findings.push(QcFinding::new(
            "timeline",
            "error",
            "empty_timeline",
            "timeline has no clips",
        ));
    }
    let mut has_video_clip = false;
    let mut has_audio_clip = false;
    for track in &sequence.tracks {
        for clip in &track.clips {
            metrics.clip_count += 1;
            match track.kind {
                TrackKind::Video => has_video_clip = true,
                TrackKind::Audio => has_audio_clip = true,
                TrackKind::Caption => {}
            }
            let Some(asset_id) = &clip.asset_id else {
                continue;
            };
            match project.asset(asset_id) {
                None => findings.push(
                    QcFinding::new(
                        "timeline",
                        "error",
                        "missing_asset",
                        format!("clip '{}' references unknown asset '{}'", clip.id, asset_id),
                    )
                    .detail("clip_id", Value::String(clip.id.to_string()))
                    .detail("asset_id", Value::String(asset_id.to_string())),
                ),
                Some(asset) => {
                    let path = resolve_asset_path(&asset.path, base_dir);
                    if !path.is_file() {
                        metrics.missing_media += 1;
                        findings.push(
                            QcFinding::new(
                                "timeline",
                                "error",
                                "missing_media",
                                format!(
                                    "media file for asset '{}' is offline: {}",
                                    asset.id,
                                    path.display()
                                ),
                            )
                            .detail("asset_id", Value::String(asset.id.to_string()))
                            .detail("path", Value::String(path.display().to_string())),
                        );
                    }
                    if asset.duration > Tick::ZERO {
                        let source_start = clip.source_start.max(Tick::ZERO);
                        let source_end = Tick::new(
                            source_start
                                .get()
                                .saturating_add(clip.duration.get().max(0)),
                        );
                        if source_end > asset.duration {
                            findings.push(
                                QcFinding::new(
                                    "timeline",
                                    "error",
                                    "source_range_exceeds_asset",
                                    format!(
                                        "clip '{}' reads past the end of asset '{}' ({} > {} ticks)",
                                        clip.id,
                                        asset.id,
                                        source_end.get(),
                                        asset.duration.get()
                                    ),
                                )
                                .detail("clip_id", Value::String(clip.id.to_string()))
                                .detail("asset_id", Value::String(asset.id.to_string()))
                                .detail("source_end_ticks", Value::from(source_end.get()))
                                .detail("asset_duration_ticks", Value::from(asset.duration.get())),
                            );
                        }
                    }
                }
            }
        }
    }
    if !has_video_clip {
        findings.push(QcFinding::new(
            "timeline",
            "warning",
            "no_video",
            "timeline has no video clips",
        ));
    }
    if !has_audio_clip {
        findings.push(QcFinding::new(
            "timeline",
            "warning",
            "no_audio",
            "timeline has no audio clips",
        ));
    }
    (findings, metrics)
}

fn caption_seconds(range: TimeRange) -> f64 {
    range.duration().get() as f64 / TICKS_PER_SECOND as f64
}

/// Caption checks: reading speed (CPS), line length, timeline bounds, overlap,
/// and rendered safe-area overflow.
#[must_use]
pub fn analyze_captions(
    project: &Project,
    sequence: &Sequence,
    config: &QcConfig,
) -> (Vec<QcFinding>, CaptionMetrics) {
    let mut findings = Vec::new();
    let mut metrics = CaptionMetrics {
        count: project.captions.len(),
        ..CaptionMetrics::default()
    };
    let duration = sequence_duration(sequence);
    let mut captions: Vec<&chamfer_model::Caption> = project.captions.iter().collect();
    captions.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then_with(|| a.id.cmp(&b.id))
    });
    let width = sequence.resolution.width as f32;
    let height = sequence.resolution.height as f32;
    let margin_x = width * config.caption_safe_margin_fraction;
    let margin_y = height * config.caption_safe_margin_fraction;
    let mut text = TextRenderer::with_font_data(&[FONT_REGULAR, FONT_BOLD]);
    for caption in &captions {
        let chars = caption.text.chars().count();
        let seconds = caption_seconds(caption.range);
        let cps = if seconds > 0.0 {
            chars as f64 / seconds
        } else {
            0.0
        };
        metrics.max_cps = metrics.max_cps.max(cps as f32);
        if seconds > 0.0 && cps > f64::from(config.caption_max_cps) {
            findings.push(
                QcFinding::new(
                    "captions",
                    "warning",
                    "caption_reading_speed",
                    format!(
                        "caption '{}' is {:.1} chars/sec (limit {})",
                        caption.id, cps, config.caption_max_cps
                    ),
                )
                .detail("caption_id", Value::String(caption.id.to_string()))
                .detail("chars_per_second", Value::from((cps * 10.0).round() / 10.0))
                .detail("chars", Value::from(chars))
                .detail(
                    "duration_ticks",
                    Value::from(caption.range.duration().get()),
                ),
            );
        }
        for (line_index, line) in caption.text.lines().enumerate() {
            let line_chars = line.chars().count();
            metrics.max_line_chars = metrics.max_line_chars.max(line_chars);
            if line_chars > config.caption_max_line_chars {
                findings.push(
                    QcFinding::new(
                        "captions",
                        "warning",
                        "caption_line_length",
                        format!(
                            "caption '{}' line {} is {line_chars} chars (limit {})",
                            caption.id, line_index, config.caption_max_line_chars
                        ),
                    )
                    .detail("caption_id", Value::String(caption.id.to_string()))
                    .detail("line_index", Value::from(line_index))
                    .detail("chars", Value::from(line_chars)),
                );
            }
        }
        if caption.range.end > duration {
            findings.push(
                QcFinding::new(
                    "captions",
                    "warning",
                    "caption_outside_timeline",
                    format!("caption '{}' ends after the timeline", caption.id),
                )
                .detail("caption_id", Value::String(caption.id.to_string())),
            );
        }
        match style_from_params(
            sequence.resolution.width,
            sequence.resolution.height,
            &caption.style,
        ) {
            Ok(style) => match text.measure(
                &caption.text,
                sequence.resolution.width,
                sequence.resolution.height,
                &style,
            ) {
                Ok(Some(bounds)) => {
                    if bounds.x0 < margin_x
                        || bounds.x1 > width - margin_x
                        || bounds.y0 < margin_y
                        || bounds.y1 > height - margin_y
                    {
                        metrics.safe_area_overflows += 1;
                        findings.push(
                            QcFinding::new(
                                "captions",
                                "warning",
                                "caption_safe_area",
                                format!(
                                    "caption '{}' extends outside the {:.0}% safe area",
                                    caption.id,
                                    config.caption_safe_margin_fraction * 100.0
                                ),
                            )
                            .detail("caption_id", Value::String(caption.id.to_string()))
                            .detail(
                                "bounds",
                                serde_json::json!([
                                    round2(bounds.x0),
                                    round2(bounds.y0),
                                    round2(bounds.x1),
                                    round2(bounds.y1)
                                ]),
                            )
                            .detail(
                                "safe_rect",
                                serde_json::json!([
                                    round2(margin_x),
                                    round2(margin_y),
                                    round2(width - margin_x),
                                    round2(height - margin_y)
                                ]),
                            ),
                        );
                    }
                }
                Ok(None) => {}
                Err(err) => findings.push(
                    QcFinding::new(
                        "captions",
                        "warning",
                        "caption_text_invalid",
                        format!("caption '{}' could not be laid out: {err}", caption.id),
                    )
                    .detail("caption_id", Value::String(caption.id.to_string())),
                ),
            },
            Err(err) => findings.push(
                QcFinding::new(
                    "captions",
                    "warning",
                    "caption_style_invalid",
                    format!("caption '{}' has invalid style: {err}", caption.id),
                )
                .detail("caption_id", Value::String(caption.id.to_string())),
            ),
        }
    }
    for pair in captions.windows(2) {
        if pair[0].range.end > pair[1].range.start {
            findings.push(
                QcFinding::new(
                    "captions",
                    "warning",
                    "caption_overlap",
                    format!("captions '{}' and '{}' overlap", pair[0].id, pair[1].id),
                )
                .detail(
                    "caption_ids",
                    serde_json::json!([pair[0].id.to_string(), pair[1].id.to_string()]),
                ),
            );
        }
    }
    (findings, metrics)
}

fn is_black(sample: &FrameSample, config: &QcConfig) -> bool {
    sample.mean_luma <= config.black_luma_threshold
        && sample.max_luma <= config.black_luma_threshold * 4.0
}

fn thumbnail_diff(a: &FrameSample, b: &FrameSample) -> f32 {
    if a.thumbnail.is_empty() || a.thumbnail.len() != b.thumbnail.len() {
        return (a.mean_luma - b.mean_luma).abs();
    }
    let total: u64 = a
        .thumbnail
        .iter()
        .zip(b.thumbnail.iter())
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    total as f32 / a.thumbnail.len() as f32
}

fn thumbnail_peak_diff(a: &FrameSample, b: &FrameSample) -> f32 {
    if a.thumbnail.is_empty() || a.thumbnail.len() != b.thumbnail.len() {
        return (a.mean_luma - b.mean_luma).abs();
    }
    a.thumbnail
        .iter()
        .zip(b.thumbnail.iter())
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .map_or(0.0, f32::from)
}

/// True when two sampled frames are near-identical. Both the average thumbnail
/// difference (rejects global flicker/noise) and the peak cell difference
/// (catches small moving elements such as a cursor or a thin line on a static
/// background) must be within the configured threshold.
fn frames_match(a: &FrameSample, b: &FrameSample, threshold: f32) -> bool {
    thumbnail_diff(a, b) <= threshold && thumbnail_peak_diff(a, b) <= threshold
}

/// Frame checks over sampled frames (black and frozen runs).
#[must_use]
pub fn analyze_frames(
    samples: &[FrameSample],
    frame_duration_ticks: i64,
    duration_ticks: i64,
    config: &QcConfig,
) -> (Vec<QcFinding>, FrameMetrics) {
    let mut findings = Vec::new();
    let mut ordered: Vec<&FrameSample> = samples.iter().collect();
    ordered.sort_by_key(|sample| sample.frame_index);
    let frame_duration_ticks = frame_duration_ticks.max(1);
    let max_end = if duration_ticks > 0 {
        duration_ticks
    } else {
        i64::MAX
    };
    let mut metrics = FrameMetrics {
        sampled_frames: u32::try_from(ordered.len()).unwrap_or(u32::MAX),
        frame_duration_ticks,
        min_mean_luma: f32::INFINITY,
        max_mean_luma: f32::NEG_INFINITY,
        ..FrameMetrics::default()
    };
    for sample in &ordered {
        metrics.min_mean_luma = metrics.min_mean_luma.min(sample.mean_luma);
        metrics.max_mean_luma = metrics.max_mean_luma.max(sample.mean_luma);
    }
    if ordered.is_empty() {
        metrics.min_mean_luma = 0.0;
        metrics.max_mean_luma = 0.0;
    }
    metrics.min_mean_luma = round2(metrics.min_mean_luma);
    metrics.max_mean_luma = round2(metrics.max_mean_luma);

    // Black runs.
    let mut index = 0usize;
    while index < ordered.len() {
        if !is_black(ordered[index], config) {
            index += 1;
            continue;
        }
        let start_index = index;
        while index < ordered.len() && is_black(ordered[index], config) {
            index += 1;
        }
        let last = ordered[index - 1];
        let start = ordered[start_index].time_ticks;
        let end = last
            .time_ticks
            .saturating_add(frame_duration_ticks)
            .min(max_end);
        let range = QcRange::new(start, end);
        let black_count = (index - start_index) as u32;
        metrics.black_frames += black_count;
        if range.duration_ticks >= config.black_min_duration_ticks {
            metrics.black_ranges.push(range);
            let severity = if range.duration_ticks >= config.black_error_duration_ticks {
                "error"
            } else {
                "warning"
            };
            findings.push(
                QcFinding::new(
                    "frames",
                    severity,
                    "black_frames",
                    format!(
                        "black frames from {} to {} ticks ({:.2}s)",
                        range.start_ticks,
                        range.end_ticks,
                        range.duration_ticks as f64 / TICKS_PER_SECOND as f64
                    ),
                )
                .detail("start_ticks", Value::from(range.start_ticks))
                .detail("end_ticks", Value::from(range.end_ticks))
                .detail("duration_ticks", Value::from(range.duration_ticks))
                .detail("sampled_frames", Value::from(black_count)),
            );
        }
    }

    // Frozen runs (consecutive sampled frames with near-zero difference).
    let mut index = 0usize;
    while index + 1 < ordered.len() {
        if !frames_match(
            ordered[index],
            ordered[index + 1],
            config.frozen_diff_threshold,
        ) {
            index += 1;
            continue;
        }
        let start_index = index;
        let mut last_index = index + 1;
        while last_index + 1 < ordered.len()
            && frames_match(
                ordered[last_index],
                ordered[last_index + 1],
                config.frozen_diff_threshold,
            )
        {
            last_index += 1;
        }
        let start = ordered[start_index].time_ticks;
        let end = ordered[last_index]
            .time_ticks
            .saturating_add(frame_duration_ticks)
            .min(max_end);
        let range = QcRange::new(start, end);
        if range.duration_ticks >= config.frozen_min_duration_ticks {
            metrics.frozen_ranges.push(range);
            let severity = if range.duration_ticks >= config.frozen_error_duration_ticks {
                "error"
            } else {
                "warning"
            };
            findings.push(
                QcFinding::new(
                    "frames",
                    severity,
                    "frozen_frames",
                    format!(
                        "frozen picture from {} to {} ticks ({:.2}s)",
                        range.start_ticks,
                        range.end_ticks,
                        range.duration_ticks as f64 / TICKS_PER_SECOND as f64
                    ),
                )
                .detail("start_ticks", Value::from(range.start_ticks))
                .detail("end_ticks", Value::from(range.end_ticks))
                .detail("duration_ticks", Value::from(range.duration_ticks))
                .detail(
                    "sampled_frames",
                    Value::from((last_index - start_index + 1) as u32),
                ),
            );
        }
        index = last_index;
    }
    metrics.frozen_segments = metrics.frozen_ranges.len() as u32;
    (findings, metrics)
}

fn frame_to_ticks(frame: usize, sample_rate: u32) -> i64 {
    if sample_rate == 0 {
        return 0;
    }
    ((frame as i128 * i128::from(TICKS_PER_SECOND)) / i128::from(sample_rate)) as i64
}

/// Audio checks: loudness, true peak, clipping, and silence ranges.
#[must_use]
pub fn analyze_pcm(
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
    duration_ticks: Tick,
    config: &QcConfig,
) -> (Vec<QcFinding>, AudioMetrics) {
    let mut findings = Vec::new();
    let channels = usize::from(channels.max(1));
    let frames = samples.len() / channels;
    let measurement = measure_loudness(samples, channels as u16, sample_rate);
    let mut metrics = AudioMetrics {
        analyzed: true,
        integrated_lufs: round2(measurement.integrated_lufs),
        true_peak_db: round2(measurement.true_peak_db),
        sample_peak_db: round2(measurement.sample_peak_db),
        clipping_samples: 0,
        clipping_ranges: Vec::new(),
        silence_ranges: Vec::new(),
        duration_ticks: duration_ticks.get(),
    };

    // Clipping detection over frames (any channel over the clipping level).
    let mut clipping_start: Option<usize> = None;
    let mut clipping_end = 0usize;
    for frame in 0..frames {
        let mut clipped = false;
        for channel in 0..channels {
            let value = samples[frame * channels + channel];
            if value.is_finite() && value.abs() >= config.clipping_level {
                metrics.clipping_samples += 1;
                clipped = true;
            }
        }
        if clipped {
            if clipping_start.is_none() {
                clipping_start = Some(frame);
            }
            clipping_end = frame + 1;
        } else if let Some(start) = clipping_start {
            // Close the run once we leave a small 10 ms merge gap.
            let gap = frame.saturating_sub(clipping_end);
            let merge_gap = (u64::from(sample_rate) / 100) as usize;
            if gap > merge_gap {
                let range = QcRange::new(
                    frame_to_ticks(start, sample_rate),
                    frame_to_ticks(clipping_end, sample_rate),
                );
                metrics.clipping_ranges.push(range);
                clipping_start = None;
            }
        }
    }
    if let Some(start) = clipping_start {
        let range = QcRange::new(
            frame_to_ticks(start, sample_rate),
            frame_to_ticks(clipping_end, sample_rate),
        );
        metrics.clipping_ranges.push(range);
    }
    if metrics.clipping_samples > 0 {
        findings.push(
            QcFinding::new(
                "audio",
                "error",
                "audio_clipping",
                format!(
                    "audio clips: {} samples at or above {:.3}",
                    metrics.clipping_samples, config.clipping_level
                ),
            )
            .detail("clipping_samples", Value::from(metrics.clipping_samples))
            .detail(
                "clipping_ranges",
                serde_json::to_value(&metrics.clipping_ranges).unwrap_or(Value::Null),
            ),
        );
    }

    // Silence detection with 50 ms RMS windows and 200 ms gap merging.
    if sample_rate > 0 {
        let window = ((u64::from(sample_rate) * 50) / 1000).max(1) as usize;
        let merge_gap_windows = 4usize;
        let threshold = 10f64.powf(f64::from(config.silence_db) / 20.0);
        let mut silent_start: Option<usize> = None;
        let mut silent_end = 0usize;
        let mut open_gap = 0usize;
        let total_windows = frames / window;
        for window_index in 0..total_windows {
            let start = window_index * window * channels;
            let end = start + window * channels;
            let mut sum = 0.0f64;
            for value in &samples[start..end] {
                let value = f64::from(*value);
                sum += value * value;
            }
            let rms = (sum / (window * channels) as f64).sqrt();
            let silent = rms <= threshold;
            if silent {
                if silent_start.is_none() {
                    silent_start = Some(window_index);
                }
                silent_end = window_index + 1;
                open_gap = 0;
            } else if silent_start.is_some() {
                open_gap += 1;
                if open_gap > merge_gap_windows {
                    if let Some(start_window) = silent_start.take() {
                        let range = QcRange::new(
                            frame_to_ticks(start_window * window, sample_rate),
                            frame_to_ticks(silent_end * window, sample_rate),
                        );
                        metrics.silence_ranges.push(range);
                    }
                    open_gap = 0;
                }
            }
        }
        if let Some(start_window) = silent_start {
            let range = QcRange::new(
                frame_to_ticks(start_window * window, sample_rate),
                frame_to_ticks(silent_end * window, sample_rate),
            );
            metrics.silence_ranges.push(range);
        }
    }
    let long_silence: Vec<QcRange> = metrics
        .silence_ranges
        .iter()
        .copied()
        .filter(|range| range.duration_ticks >= config.silence_min_duration_ticks)
        .collect();
    for range in &long_silence {
        findings.push(
            QcFinding::new(
                "audio",
                "warning",
                "audio_silence",
                format!(
                    "silence from {} to {} ticks ({:.2}s)",
                    range.start_ticks,
                    range.end_ticks,
                    range.duration_ticks as f64 / TICKS_PER_SECOND as f64
                ),
            )
            .detail("start_ticks", Value::from(range.start_ticks))
            .detail("end_ticks", Value::from(range.end_ticks))
            .detail("duration_ticks", Value::from(range.duration_ticks)),
        );
    }
    metrics.silence_ranges = long_silence;

    if measurement.true_peak_db > config.true_peak_ceiling_db + 0.05 {
        findings.push(
            QcFinding::new(
                "audio",
                "error",
                "true_peak_exceeded",
                format!(
                    "true peak {:.2} dBTP exceeds ceiling {:.2} dBTP",
                    measurement.true_peak_db, config.true_peak_ceiling_db
                ),
            )
            .detail(
                "true_peak_db",
                Value::from(round2(measurement.true_peak_db)),
            )
            .detail(
                "ceiling_db",
                Value::from(round2(config.true_peak_ceiling_db)),
            ),
        );
    }
    if let Some(target) = config.target_lufs {
        let deviation = (measurement.integrated_lufs - target).abs();
        if !measurement.integrated_lufs.is_finite() || deviation > config.lufs_tolerance {
            findings.push(
                QcFinding::new(
                    "audio",
                    "error",
                    "loudness_out_of_range",
                    format!(
                        "integrated loudness {:.2} LUFS is outside {:.2} ± {:.2} LU",
                        measurement.integrated_lufs, target, config.lufs_tolerance
                    ),
                )
                .detail(
                    "integrated_lufs",
                    Value::from(round2(measurement.integrated_lufs)),
                )
                .detail("target_lufs", Value::from(round2(target)))
                .detail("tolerance_lu", Value::from(round2(config.lufs_tolerance))),
            );
        }
    }
    (findings, metrics)
}

/// Export stream/duration/drift checks against the expected sequence format.
#[must_use]
pub fn analyze_export(
    probe: &MediaProbe,
    expected: &ExportExpectation,
    config: &QcConfig,
) -> (Vec<QcFinding>, ExportMetrics) {
    let mut findings = Vec::new();
    let mut metrics = ExportMetrics {
        container: probe.container.clone(),
        has_video: probe.video.is_some(),
        has_audio: probe.audio.is_some(),
        container_duration_ticks: probe.duration.get(),
        expected_duration_ticks: expected.duration_ticks.get(),
        ..ExportMetrics::default()
    };
    let mut video_duration = 0i64;
    match &probe.video {
        None => findings.push(
            QcFinding::new(
                "export",
                "error",
                "stream_mismatch",
                "exported file has no video stream",
            )
            .detail("stream", Value::String("video".into())),
        ),
        Some(video) => {
            metrics.width = video.width;
            metrics.height = video.height;
            video_duration = if video.duration > Tick::ZERO {
                video.duration.get()
            } else {
                probe.duration.get()
            };
            metrics.video_duration_ticks = video_duration;
            metrics.frame_rate = video
                .frame_rate
                .map(|rate| format!("{}/{}", rate.num, rate.den));
            if video.width != expected.width || video.height != expected.height {
                findings.push(
                    QcFinding::new(
                        "export",
                        "error",
                        "stream_mismatch",
                        format!(
                            "video is {}x{} but sequence expects {}x{}",
                            video.width, video.height, expected.width, expected.height
                        ),
                    )
                    .detail("stream", Value::String("video".into()))
                    .detail("field", Value::String("resolution".into()))
                    .detail(
                        "expected",
                        Value::String(format!("{}x{}", expected.width, expected.height)),
                    )
                    .detail(
                        "actual",
                        Value::String(format!("{}x{}", video.width, video.height)),
                    ),
                );
            }
            let rate_matches = |rate: FrameRate| {
                i128::from(rate.num) * i128::from(expected.frame_rate.den)
                    == i128::from(expected.frame_rate.num) * i128::from(rate.den)
            };
            let frame_rate_ok = video
                .frame_rate
                .or(video.avg_frame_rate)
                .is_some_and(rate_matches);
            if !frame_rate_ok {
                let actual_rate = video
                    .frame_rate
                    .or(video.avg_frame_rate)
                    .map(|rate| format!("{}/{}", rate.num, rate.den))
                    .unwrap_or_else(|| "unknown".into());
                findings.push(
                    QcFinding::new(
                        "export",
                        "error",
                        "stream_mismatch",
                        format!(
                            "video frame rate {actual_rate} does not match expected {}/{}",
                            expected.frame_rate.num, expected.frame_rate.den
                        ),
                    )
                    .detail("stream", Value::String("video".into()))
                    .detail("field", Value::String("frame_rate".into()))
                    .detail(
                        "expected",
                        Value::String(format!(
                            "{}/{}",
                            expected.frame_rate.num, expected.frame_rate.den
                        )),
                    )
                    .detail("actual", Value::String(actual_rate)),
                );
            }
        }
    }
    if expected.expects_audio {
        match &probe.audio {
            None => findings.push(
                QcFinding::new(
                    "export",
                    "error",
                    "stream_mismatch",
                    "exported file has no audio stream",
                )
                .detail("stream", Value::String("audio".into())),
            ),
            Some(audio) => {
                let audio_duration = if audio.duration > Tick::ZERO {
                    audio.duration.get()
                } else {
                    probe.duration.get()
                };
                metrics.audio_duration_ticks = audio_duration;
                let drift = (video_duration - audio_duration).abs();
                metrics.av_drift_ticks = drift;
                if video_duration > 0 && drift > config.av_drift_tolerance_ticks {
                    findings.push(
                        QcFinding::new(
                            "export",
                            "error",
                            "av_drift",
                            format!(
                                "audio/video drift is {:.3}s (limit {:.3}s)",
                                drift as f64 / TICKS_PER_SECOND as f64,
                                config.av_drift_tolerance_ticks as f64 / TICKS_PER_SECOND as f64
                            ),
                        )
                        .detail("video_duration_ticks", Value::from(video_duration))
                        .detail("audio_duration_ticks", Value::from(audio_duration))
                        .detail("drift_ticks", Value::from(drift))
                        .detail(
                            "tolerance_ticks",
                            Value::from(config.av_drift_tolerance_ticks),
                        ),
                    );
                }
            }
        }
    }
    let actual_duration = if video_duration > 0 {
        video_duration
    } else {
        probe.duration.get()
    };
    let delta = (actual_duration - expected.duration_ticks.get()).abs();
    metrics.duration_delta_ticks = delta;
    if delta > config.duration_tolerance_ticks {
        findings.push(
            QcFinding::new(
                "export",
                "error",
                "duration_mismatch",
                format!(
                    "exported duration {:.3}s differs from expected {:.3}s",
                    actual_duration as f64 / TICKS_PER_SECOND as f64,
                    expected.duration_ticks.get() as f64 / TICKS_PER_SECOND as f64
                ),
            )
            .detail(
                "expected_duration_ticks",
                Value::from(expected.duration_ticks.get()),
            )
            .detail("actual_duration_ticks", Value::from(actual_duration))
            .detail("delta_ticks", Value::from(delta))
            .detail(
                "tolerance_ticks",
                Value::from(config.duration_tolerance_ticks),
            ),
        );
    }
    (findings, metrics)
}

/// Evaluate all QC checks from already-collected inputs.
#[must_use]
pub fn evaluate_qc(
    project: &Project,
    sequence: Option<&Sequence>,
    base_dir: Option<&Path>,
    config: &QcConfig,
    inputs: &QcEvaluation<'_>,
) -> QcReport {
    let Some(sequence) = sequence else {
        let finding = QcFinding::new(
            "timeline",
            "error",
            "missing_sequence",
            "project has no sequence",
        );
        return QcReport {
            schema_version: QC_SCHEMA_VERSION,
            passed: false,
            summary: QcSummary {
                errors: 1,
                warnings: 0,
                passed: false,
                checks_run: vec!["timeline".into()],
            },
            findings: vec![finding],
            metrics: QcMetrics::default(),
            duration_ticks: 0,
        };
    };
    let duration = sequence_duration(sequence);
    let (mut findings, timeline_metrics) = analyze_timeline(project, sequence, base_dir, config);
    let (caption_findings, caption_metrics) = analyze_captions(project, sequence, config);
    findings.extend(caption_findings);
    let mut checks_run = vec!["timeline".to_owned(), "captions".to_owned()];
    let mut metrics = QcMetrics {
        timeline: timeline_metrics,
        captions: caption_metrics,
        ..QcMetrics::default()
    };
    if config.analyze_frames {
        if let Some(samples) = inputs.frame_samples {
            let frame_duration = sequence
                .frame_rate
                .frame_to_ticks(1)
                .map_or(1, |tick| tick.get());
            let (frame_findings, frame_metrics) =
                analyze_frames(samples, frame_duration, duration.get(), config);
            findings.extend(frame_findings);
            metrics.frames = frame_metrics;
            checks_run.push("frames".into());
        }
    }
    if config.analyze_audio {
        if let Some((samples, channels, sample_rate)) = inputs.pcm {
            let (audio_findings, audio_metrics) =
                analyze_pcm(samples, channels, sample_rate, duration, config);
            findings.extend(audio_findings);
            metrics.audio = audio_metrics;
            checks_run.push("audio".into());
        }
    }
    if let Some((probe, expected)) = inputs.export {
        let (export_findings, export_metrics) = analyze_export(probe, expected, config);
        findings.extend(export_findings);
        metrics.export = Some(export_metrics);
        checks_run.push("export".into());
    }
    let mut report = QcReport {
        schema_version: QC_SCHEMA_VERSION,
        passed: true,
        summary: QcSummary {
            errors: 0,
            warnings: 0,
            passed: true,
            checks_run,
        },
        findings,
        metrics,
        duration_ticks: duration.get(),
    };
    report.finalize();
    report
}

/// True when the timeline references media that cannot be decoded (missing
/// asset or offline file), in which case frame/audio analysis is skipped.
fn has_missing_media(project: &Project, sequence: &Sequence, base_dir: Option<&Path>) -> bool {
    for track in &sequence.tracks {
        for clip in &track.clips {
            let Some(asset_id) = &clip.asset_id else {
                continue;
            };
            let Some(asset) = project.asset(asset_id) else {
                return true;
            };
            let path = resolve_asset_path(&asset.path, base_dir);
            if !path.is_file() {
                return true;
            }
        }
    }
    false
}

fn has_audio_clips(sequence: &Sequence) -> bool {
    sequence
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Audio && !track.clips.is_empty())
}

/// Analyze one export file (or the timeline) through the single evaluator.
///
/// When `export_path` is supplied, the file is probed for stream/duration/A-V
/// drift checks and its audio stream is decoded for loudness/clipping checks.
pub fn run_qc(
    renderer: &mut FrameRenderer,
    project: &Project,
    sequence: &Sequence,
    export_path: Option<&Path>,
    config: &QcConfig,
    cancel: Option<&AtomicBool>,
) -> Result<QcReport, RenderError> {
    let duration = sequence_duration(sequence);
    let base_dir = renderer.base_dir().map(Path::to_path_buf);
    let mut extra_findings = Vec::new();
    let mut export_probe: Option<MediaProbe> = None;
    let mut expectation: Option<ExportExpectation> = None;
    if let Some(path) = export_path {
        match renderer.backend().probe(path) {
            Ok(probe) => {
                expectation = Some(ExportExpectation {
                    width: sequence.resolution.width,
                    height: sequence.resolution.height,
                    frame_rate: sequence.frame_rate,
                    duration_ticks: duration,
                    expects_audio: has_audio_clips(sequence),
                });
                export_probe = Some(probe);
            }
            Err(err) => extra_findings.push(
                QcFinding::new(
                    "export",
                    "error",
                    "export_probe_failed",
                    format!("cannot probe exported file '{}': {err}", path.display()),
                )
                .detail("path", Value::String(path.display().to_string())),
            ),
        }
    }

    let blocking = has_missing_media(project, sequence, base_dir.as_deref());
    let mut frame_samples: Vec<FrameSample> = Vec::new();
    let mut total_frames = 0u64;
    if config.analyze_frames && !blocking && duration > Tick::ZERO {
        let total = sequence.frame_rate.ticks_to_frame_ceil(duration).max(0) as u64;
        total_frames = total;
        if total > 0 {
            let step = frame_step(total, config.max_sampled_frames);
            for frame_index in (0..total).step_by(step as usize) {
                if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    return Err(RenderError::Cancelled);
                }
                let time = sequence
                    .frame_rate
                    .frame_to_ticks(frame_index as i64)
                    .map_err(RenderError::Time)?;
                match renderer.render_at(project, sequence, time) {
                    Ok((_, image)) => {
                        frame_samples.push(FrameSample::from_rgba(
                            frame_index,
                            time.get(),
                            image.width,
                            image.height,
                            &image.pixels,
                        ));
                    }
                    Err(err) => {
                        extra_findings.push(QcFinding::new(
                            "frames",
                            "error",
                            "render_failed",
                            format!("cannot render frame {frame_index} for QC: {err}"),
                        ));
                        break;
                    }
                }
            }
        }
    }

    // Audio: prefer the decoded exported stream; otherwise mix the timeline.
    let mut pcm_owned: Option<(Vec<f32>, u16, u32)> = None;
    if config.analyze_audio {
        if let (Some(probe), Some(path)) = (&export_probe, export_path) {
            if has_audio_clips(sequence) && probe.audio.is_some() {
                let audio_duration = probe
                    .audio
                    .as_ref()
                    .map(|audio| {
                        if audio.duration > Tick::ZERO {
                            audio.duration
                        } else {
                            probe.duration
                        }
                    })
                    .unwrap_or(duration)
                    .max(Tick::ZERO);
                let range = TimeRange::new(Tick::ZERO, audio_duration);
                match range {
                    Ok(range) => {
                        let media = MediaAsset {
                            path: path.to_path_buf(),
                            probe: probe.clone(),
                        };
                        match renderer.backend().decode_audio(&media, range) {
                            Ok(buffer) => {
                                pcm_owned =
                                    Some((buffer.samples, buffer.channels, buffer.sample_rate));
                            }
                            Err(err) => extra_findings.push(QcFinding::new(
                                "audio",
                                "error",
                                "audio_decode_failed",
                                format!("cannot decode exported audio for QC: {err}"),
                            )),
                        }
                    }
                    Err(err) => extra_findings.push(QcFinding::new(
                        "audio",
                        "error",
                        "audio_decode_failed",
                        format!("cannot decode exported audio for QC: {err}"),
                    )),
                }
            }
        }
        if pcm_owned.is_none() && !blocking && has_audio_clips(sequence) {
            match chamfer_audio::mix_sequence(
                project,
                sequence,
                renderer.backend().as_ref(),
                renderer.base_dir(),
            ) {
                Ok(mix) => {
                    pcm_owned = Some((
                        mix.master.samples,
                        mix.master.channels,
                        mix.master.sample_rate,
                    ));
                }
                Err(err) => extra_findings.push(QcFinding::new(
                    "audio",
                    "error",
                    "audio_mix_failed",
                    format!("cannot mix timeline audio for QC: {err}"),
                )),
            }
        }
    }

    let inputs = QcEvaluation {
        frame_samples: if frame_samples.is_empty() {
            None
        } else {
            Some(&frame_samples)
        },
        total_frames,
        pcm: pcm_owned
            .as_ref()
            .map(|(samples, channels, rate)| (samples.as_slice(), *channels, *rate)),
        export: export_probe.as_ref().zip(expectation.as_ref()),
    };
    let mut report = evaluate_qc(
        project,
        Some(sequence),
        base_dir.as_deref(),
        config,
        &inputs,
    );
    if !extra_findings.is_empty() {
        report.findings.extend(extra_findings);
        if !report
            .summary
            .checks_run
            .iter()
            .any(|check| check == "export")
            && export_path.is_some()
        {
            report.summary.checks_run.push("export".into());
        }
        report.finalize();
    }
    Ok(report)
}

/// Default report path for an export (`qc_report.json` next to the output).
#[must_use]
pub fn default_report_path(output: &Path) -> PathBuf {
    match output.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join("qc_report.json"),
        _ => PathBuf::from("qc_report.json"),
    }
}

/// Atomically write a QC report as pretty JSON.
pub fn write_qc_report(path: &Path, report: &QcReport) -> Result<(), RenderError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut bytes = serde_json::to_vec_pretty(report)
        .map_err(|err| RenderError::Export(format!("cannot serialize QC report: {err}")))?;
    bytes.push(b'\n');
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("qc_report.json");
    use std::sync::atomic::{AtomicU64, Ordering};
    static REPORT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = REPORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!(".{file_name}.{}-{seq}.tmp", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    let mut last_err = None;
    for attempt in 0..5 {
        match std::fs::rename(&temp, path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
    }
    let _ = std::fs::remove_file(&temp);
    Err(last_err
        .unwrap_or_else(|| std::io::Error::other("failed to publish QC report"))
        .into())
}

/// Human-readable QC summary (one line per finding plus totals).
#[must_use]
pub fn human_summary(report: &QcReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "QC {}: {} error(s), {} warning(s), checks: {}\n",
        if report.passed { "PASS" } else { "FAIL" },
        report.summary.errors,
        report.summary.warnings,
        report.summary.checks_run.join(", ")
    ));
    for finding in &report.findings {
        out.push_str(&format!(
            "  [{}] {} ({}): {}\n",
            finding.severity, finding.code, finding.check, finding.message
        ));
    }
    out
}
