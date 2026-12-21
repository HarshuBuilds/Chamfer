//! MP4 export: offline audio mix to float WAV, sequential frame loop to
//! FFmpeg H.264/AAC, progress events, cancellation, and optional GOP chunking.

use crate::error::RenderError;
use crate::eval::eval;
use crate::qc::{
    default_report_path, evaluate_qc, frame_step, write_qc_report, ExportExpectation, FrameSample,
    QcConfig, QcEvaluation, QcFinding, QcMetrics, QcReport, QcSummary, QC_SCHEMA_VERSION,
};
use crate::render::FrameRenderer;
use crate::segment_cache::{chunk_cache_key, segment_cache_dir, SegmentEncodeSpec};
use chamfer_audio::{ticks_to_samples, AudioBuffer};
use chamfer_media::{EncodeJob, EncoderChoice, Frame, PixelFormat};
use chamfer_model::TrackKind;
use chamfer_model::{Project, Sequence};
use chamfer_time::{FrameRate, Tick, TimeRange};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Settings for one MP4 export.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSettings {
    pub output_path: PathBuf,
    pub crf: Option<u32>,
    /// Optional frame-aligned time range (defaults to the whole sequence).
    pub range: Option<TimeRange>,
    /// When set, video is rendered in segments of this many frames and then
    /// concatenated (GOP-aligned segments, audio muxed after concat).
    pub chunk_frames: Option<u64>,
    /// Keep the intermediate float WAV next to the output (`.wav`).
    pub keep_audio_wav: bool,
    /// When set, normalize the exported audio to this integrated loudness
    /// (LUFS, BS.1770).
    pub target_lufs: Option<f32>,
    /// True-peak ceiling in dBTP used when `target_lufs` is set.
    pub true_peak_db: f32,
    /// Run QC on the export and write a `qc_report.json` report.
    pub qc: bool,
    /// Where to write the QC report (defaults to `qc_report.json` next to the
    /// output file).
    pub qc_report_path: Option<PathBuf>,
    /// QC thresholds and toggles.
    pub qc_config: QcConfig,
    /// Hardware/software H.264 encoder preference.
    pub encoder: EncoderChoice,
    /// Source bundle revision recorded in `export_manifest.json` (M6-15).
    pub revision: u64,
}

impl ExportSettings {
    /// Export settings for an output MP4 path with defaults.
    #[must_use]
    pub fn new(output_path: impl Into<PathBuf>) -> Self {
        Self {
            output_path: output_path.into(),
            crf: None,
            range: None,
            chunk_frames: None,
            keep_audio_wav: false,
            target_lufs: None,
            true_peak_db: -1.0,
            qc: true,
            qc_report_path: None,
            qc_config: QcConfig::default(),
            encoder: EncoderChoice::Auto,
            revision: 0,
        }
    }
}

/// Export phase reported in progress events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportStage {
    Audio,
    Video,
    Mux,
    Done,
}

impl ExportStage {
    /// Lowercase stage name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Mux => "mux",
            Self::Done => "done",
        }
    }
}

/// One export progress event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportProgress {
    pub stage: ExportStage,
    pub frames_done: u64,
    pub total_frames: u64,
    /// Completion in `[0.0, 1.0]`.
    pub fraction: f32,
}

/// Summary of a completed export.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportResult {
    pub output_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub frames: u64,
    pub duration_ticks: Tick,
    pub bytes: u64,
    /// Present when `keep_audio_wav` was set.
    pub audio_wav: Option<PathBuf>,
    pub audio_peak_db: f32,
    pub limiter_gain: f32,
    /// Integrated loudness of the exported audio in LUFS.
    pub integrated_lufs: f32,
    /// Estimated true peak of the exported audio in dBTP.
    pub true_peak_db: f32,
    /// Integrated loudness before normalization (same as `integrated_lufs`
    /// when no target was set).
    pub loudness_before_lufs: f32,
    /// Gain applied by loudness normalization in dB (0 when not requested).
    pub loudness_gain_db: f32,
    /// QC report produced for the exported file.
    pub qc: QcReport,
    /// Path where the QC report JSON was written.
    pub qc_report_path: PathBuf,
    /// Path where `export_manifest.json` was written (M6-15).
    pub manifest_path: PathBuf,
    /// Number of encoded chunks in a chunked export (0 for direct exports).
    pub segments_total: u64,
    /// Chunks served from the content-keyed segment cache (M6-16).
    pub segments_reused: u64,
    /// Chunks encoded in this export (M6-16).
    pub segments_encoded: u64,
}

fn sibling_hidden(output: &Path, suffix: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = output
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("output.mp4");
    output.with_file_name(format!(".{name}.{}-{seq}.{suffix}", std::process::id()))
}

/// Remove stale hidden temp files left by an export process killed mid-write
/// (`.out.mp4.<pid>.*.tmp.*`). Returns how many files were removed.
pub fn cleanup_stale_export_temps(output: &Path) -> usize {
    let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return 0;
    };
    let file_name = output
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("output.mp4");
    let prefix = format!(".{file_name}.");
    let Ok(entries) = std::fs::read_dir(parent) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix)
            && name.contains(".tmp.")
            && entry.path().is_file()
            && std::fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Test-only crash injection for export: when
/// `CHAMFER_TEST_CRASH_EXPORT_AT` names this point in a debug build, abort the
/// process immediately to simulate a forced kill during export.
fn export_crash_point(name: &str) {
    #[cfg(debug_assertions)]
    {
        if let Ok(target) = std::env::var("CHAMFER_TEST_CRASH_EXPORT_AT") {
            if target == name {
                std::process::exit(137);
            }
        }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = name;
    }
}

fn cache_hit(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

/// Best-effort move of a freshly encoded chunk temp file into the
/// content-keyed segment cache. Returns the path to concatenate: the cache
/// entry on success, or the original temp file when the cache is unavailable.
fn store_cached_segment(temp: &Path, cache_path: &Path) -> PathBuf {
    if cache_hit(cache_path) {
        return cache_path.to_path_buf();
    }
    let Some(cache_dir) = cache_path.parent() else {
        return temp.to_path_buf();
    };
    if !cache_dir.as_os_str().is_empty() && std::fs::create_dir_all(cache_dir).is_err() {
        return temp.to_path_buf();
    }
    if std::fs::rename(temp, cache_path).is_ok() {
        return cache_path.to_path_buf();
    }
    // Cross-volume rename (or a concurrent writer): stage a copy inside the
    // cache directory and atomically rename it into place.
    let name = cache_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("segment.mp4");
    let staging = cache_dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut stored =
        std::fs::copy(temp, &staging).is_ok() && std::fs::rename(&staging, cache_path).is_ok();
    if !stored {
        let _ = std::fs::remove_file(&staging);
        stored = cache_hit(cache_path);
    }
    if stored {
        cache_path.to_path_buf()
    } else {
        temp.to_path_buf()
    }
}

fn render_frame(
    renderer: &mut FrameRenderer,
    project: &Project,
    sequence: &Sequence,
    frame_time: Tick,
) -> Result<Frame, RenderError> {
    let plan = eval(project, sequence, frame_time, renderer.base_dir())?;
    let image = renderer.render_plan(&plan, project)?;
    Frame::new(
        image.width,
        image.height,
        PixelFormat::Rgba8,
        frame_time,
        image.pixels,
    )
    .map_err(RenderError::Media)
}

/// Export a sequence to an MP4 (H.264/AAC) with progress events and cancel.
#[allow(clippy::too_many_arguments)]
pub fn export_mp4<F>(
    renderer: &mut FrameRenderer,
    project: &Project,
    sequence: &Sequence,
    settings: &ExportSettings,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<ExportResult, RenderError>
where
    F: FnMut(&ExportProgress),
{
    let width = sequence.resolution.width;
    let height = sequence.resolution.height;
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidRequest(
            "sequence resolution must be positive".into(),
        ));
    }
    let duration = chamfer_audio::sequence_duration(sequence);
    if duration <= Tick::ZERO {
        return Err(RenderError::InvalidRequest(
            "sequence has no clips to export".into(),
        ));
    }
    let (start_ticks, end_ticks) = match settings.range {
        Some(range) => {
            if range.end <= range.start {
                return Err(RenderError::InvalidRequest(
                    "export range end must be after start".into(),
                ));
            }
            let start = range.start.max(Tick::ZERO);
            let end = range.end.min(duration);
            if end <= start {
                return Err(RenderError::InvalidRequest(
                    "export range does not overlap the sequence".into(),
                ));
            }
            (start, end)
        }
        None => (Tick::ZERO, duration),
    };
    let start_frame = if start_ticks <= Tick::ZERO {
        0
    } else {
        sequence.frame_rate.ticks_to_frame_ceil(start_ticks)
    };
    let end_frame = sequence.frame_rate.ticks_to_frame_ceil(end_ticks);
    if end_frame <= start_frame {
        return Err(RenderError::InvalidRequest(
            "export range contains no frames".into(),
        ));
    }
    let total_frames = (end_frame - start_frame) as u64;
    if cancel.load(Ordering::Relaxed) {
        return Err(RenderError::Cancelled);
    }
    // Offline media must fail clearly before any temp file or encoder starts.
    for track in &sequence.tracks {
        for clip in &track.clips {
            let Some(asset_id) = &clip.asset_id else {
                continue;
            };
            let Some(asset) = project.asset(asset_id) else {
                continue;
            };
            let path = chamfer_audio::resolve_asset_path(&asset.path, renderer.base_dir());
            if !path.is_file() {
                return Err(RenderError::MissingMedia {
                    asset: asset.id.clone(),
                    path: path.display().to_string(),
                });
            }
        }
    }

    let output_path = settings.output_path.clone();
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let _ = cleanup_stale_export_temps(&output_path);
    // Encode to a hidden sibling temp file and atomically rename it onto the
    // final output only after the complete file is written, so a forced kill
    // mid-export never leaves a partial file at the output path.
    let temp_output = sibling_hidden(&output_path, "output.tmp.mp4");
    let audio_path = if settings.keep_audio_wav {
        output_path.with_extension("wav")
    } else {
        sibling_hidden(&output_path, "audio.tmp.wav")
    };
    let chunk_paths: Vec<PathBuf> = match settings.chunk_frames {
        Some(size) if size > 0 && total_frames > size => (0..total_frames.div_ceil(size))
            .map(|index| sibling_hidden(&output_path, &format!("chunk-{index:03}.tmp.mp4")))
            .collect(),
        _ => Vec::new(),
    };
    let renderer_name = if renderer.is_gpu() { "gpu" } else { "cpu" };
    let mut segments_total = 0u64;
    let mut segments_reused = 0u64;
    let mut segments_encoded = 0u64;

    let result = (|| -> Result<ExportResult, RenderError> {
        // 1. Offline audio mix to float WAV.
        on_progress(&ExportProgress {
            stage: ExportStage::Audio,
            frames_done: 0,
            total_frames,
            fraction: 0.0,
        });
        if cancel.load(Ordering::Relaxed) {
            return Err(RenderError::Cancelled);
        }
        let mix = chamfer_audio::mix_sequence(
            project,
            sequence,
            renderer.backend().as_ref(),
            renderer.base_dir(),
        )?;
        let mut audio_buffer = mix.master.clone();
        let loudness_before_lufs = mix.loudness.integrated_lufs;
        if start_ticks > Tick::ZERO || end_ticks < duration {
            let channels = usize::from(audio_buffer.channels.max(1));
            let total_samples = audio_buffer.samples.len();
            let start_sample = (ticks_to_samples(start_ticks.0) * channels).min(total_samples);
            let end_sample = (ticks_to_samples(end_ticks.0) * channels).min(total_samples);
            let mut samples = Vec::with_capacity(end_sample.saturating_sub(start_sample));
            if end_sample > start_sample {
                samples.extend_from_slice(&audio_buffer.samples[start_sample..end_sample]);
            }
            audio_buffer = AudioBuffer {
                sample_rate: audio_buffer.sample_rate,
                channels: audio_buffer.channels,
                samples,
            };
        }
        let (loudness_gain_db, loudness_before_lufs) =
            if let Some(target_lufs) = settings.target_lufs {
                let before = chamfer_audio::measure_loudness(
                    &audio_buffer.samples,
                    audio_buffer.channels,
                    audio_buffer.sample_rate,
                )
                .integrated_lufs;
                let normalization = chamfer_audio::normalize_loudness(
                    &mut audio_buffer.samples,
                    audio_buffer.channels,
                    audio_buffer.sample_rate,
                    target_lufs,
                    settings.true_peak_db,
                );
                (normalization.gain_db, before)
            } else {
                (0.0, loudness_before_lufs)
            };
        let final_loudness = chamfer_audio::measure_loudness(
            &audio_buffer.samples,
            audio_buffer.channels,
            audio_buffer.sample_rate,
        );
        chamfer_audio::write_wav_f32(&audio_path, &audio_buffer)?;
        let audio_peak_db = chamfer_audio::peak_dbfs(&audio_buffer.samples);
        export_crash_point("after_audio_mix");

        // 2. Frame loop + encode.
        let mut frames_done = 0u64;
        let mut qc_samples: Vec<FrameSample> = Vec::new();
        let qc_step = frame_step(total_frames, settings.qc_config.max_sampled_frames);
        let chunk_size = settings.chunk_frames.unwrap_or(0);
        if chunk_size > 0 && total_frames > chunk_size {
            let encoder_identity = renderer.backend().encoder_identity(settings.encoder)?;
            let segment_spec = SegmentEncodeSpec {
                width,
                height,
                frame_rate: sequence.frame_rate,
                crf: settings.crf.unwrap_or(20),
                encoder: encoder_identity,
                renderer: renderer_name.to_owned(),
            };
            let cache_dir = segment_cache_dir(renderer.base_dir(), &output_path);
            let mut segment_paths: Vec<PathBuf> = Vec::with_capacity(chunk_paths.len());
            for (chunk_index, chunk_path) in chunk_paths.iter().enumerate() {
                let chunk_start = frames_done;
                let chunk_end = (chunk_start + chunk_size).min(total_frames);
                segments_total += 1;
                let key = chunk_cache_key(
                    project,
                    sequence,
                    renderer.base_dir(),
                    start_frame,
                    chunk_start,
                    chunk_end,
                    &segment_spec,
                )?;
                let cache_path = cache_dir.join(format!("{key}.mp4"));
                if cache_hit(&cache_path) {
                    segments_reused += 1;
                    segment_paths.push(cache_path);
                    for local in chunk_start..chunk_end {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(RenderError::Cancelled);
                        }
                        // Re-render only QC sample frames so a warm export reports
                        // the same QC findings as a cold export.
                        if settings.qc && local % qc_step == 0 {
                            let frame_time = sequence
                                .frame_rate
                                .frame_to_ticks(start_frame + local as i64)?;
                            let frame = render_frame(renderer, project, sequence, frame_time)?;
                            qc_samples.push(FrameSample::from_rgba(
                                (start_frame + local as i64) as u64,
                                frame_time.get(),
                                frame.width,
                                frame.height,
                                &frame.data,
                            ));
                        }
                        frames_done += 1;
                        on_progress(&ExportProgress {
                            stage: ExportStage::Video,
                            frames_done,
                            total_frames,
                            fraction: frames_done as f32 / total_frames as f32,
                        });
                    }
                    continue;
                }
                segments_encoded += 1;
                let job = EncodeJob {
                    output_path: chunk_path.clone(),
                    width,
                    height,
                    frame_rate: sequence.frame_rate,
                    range: None,
                    audio_wav: None,
                    crf: settings.crf,
                    encoder: settings.encoder,
                    frames: Vec::new(),
                };
                let mut encoder = renderer.backend().open_encoder(&job)?;
                for local in chunk_start..chunk_end {
                    if cancel.load(Ordering::Relaxed) {
                        encoder.cancel();
                        return Err(RenderError::Cancelled);
                    }
                    let frame_time = sequence
                        .frame_rate
                        .frame_to_ticks(start_frame + local as i64)?;
                    let frame = render_frame(renderer, project, sequence, frame_time)?;
                    if settings.qc && local % qc_step == 0 {
                        qc_samples.push(FrameSample::from_rgba(
                            (start_frame + local as i64) as u64,
                            frame_time.get(),
                            frame.width,
                            frame.height,
                            &frame.data,
                        ));
                    }
                    encoder.write_frame(&frame)?;
                    frames_done += 1;
                    if frames_done == 1 {
                        export_crash_point("mid_encode");
                    }
                    on_progress(&ExportProgress {
                        stage: ExportStage::Video,
                        frames_done,
                        total_frames,
                        fraction: frames_done as f32 / total_frames as f32,
                    });
                }
                encoder.finish()?;
                segment_paths.push(store_cached_segment(chunk_path, &cache_path));
                let _ = chunk_index;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(RenderError::Cancelled);
            }
            on_progress(&ExportProgress {
                stage: ExportStage::Mux,
                frames_done,
                total_frames,
                fraction: frames_done as f32 / total_frames as f32,
            });
            renderer.backend().concat_segments(
                &segment_paths,
                Some(audio_path.as_path()),
                &temp_output,
            )?;
        } else {
            let job = EncodeJob {
                output_path: temp_output.clone(),
                width,
                height,
                frame_rate: sequence.frame_rate,
                range: None,
                audio_wav: Some(audio_path.clone()),
                crf: settings.crf,
                encoder: settings.encoder,
                frames: Vec::new(),
            };
            let mut encoder = renderer.backend().open_encoder(&job)?;
            for index in 0..total_frames {
                if cancel.load(Ordering::Relaxed) {
                    encoder.cancel();
                    return Err(RenderError::Cancelled);
                }
                let frame_time = sequence
                    .frame_rate
                    .frame_to_ticks(start_frame + index as i64)?;
                let frame = render_frame(renderer, project, sequence, frame_time)?;
                if settings.qc && index % qc_step == 0 {
                    qc_samples.push(FrameSample::from_rgba(
                        (start_frame + index as i64) as u64,
                        frame_time.get(),
                        frame.width,
                        frame.height,
                        &frame.data,
                    ));
                }
                encoder.write_frame(&frame)?;
                frames_done += 1;
                if frames_done == 1 {
                    export_crash_point("mid_encode");
                }
                on_progress(&ExportProgress {
                    stage: ExportStage::Video,
                    frames_done,
                    total_frames,
                    fraction: frames_done as f32 / total_frames as f32,
                });
            }
            on_progress(&ExportProgress {
                stage: ExportStage::Mux,
                frames_done,
                total_frames,
                fraction: frames_done as f32 / total_frames as f32,
            });
            encoder.finish()?;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(RenderError::Cancelled);
        }

        // Atomically publish the completed export. If the process is killed
        // before this rename, any previous output at `output_path` stays
        // intact and the partial temp file is cleaned up on the next export.
        export_crash_point("before_rename");
        std::fs::rename(&temp_output, &output_path)?;
        export_crash_point("after_rename");
        let bytes = std::fs::metadata(&output_path)?.len();
        let duration_ticks = sequence
            .frame_rate
            .frame_to_ticks(end_frame)?
            .saturating_sub(sequence.frame_rate.frame_to_ticks(start_frame)?);
        // 3. Quality control on the exported file (writes qc_report.json).
        let qc_report_path = settings
            .qc_report_path
            .clone()
            .unwrap_or_else(|| default_report_path(&output_path));
        let qc = if settings.qc {
            let expects_audio = sequence
                .tracks
                .iter()
                .any(|track| track.kind == TrackKind::Audio && !track.clips.is_empty());
            let expected = ExportExpectation {
                width,
                height,
                frame_rate: sequence.frame_rate,
                duration_ticks,
                expects_audio,
            };
            let mut extra_findings = Vec::new();
            let probe = match renderer.backend().probe(&output_path) {
                Ok(probe) => Some(probe),
                Err(err) => {
                    extra_findings.push(
                        QcFinding::new(
                            "export",
                            "error",
                            "export_probe_failed",
                            format!(
                                "cannot probe exported file '{}': {err}",
                                output_path.display()
                            ),
                        )
                        .detail("path", Value::String(output_path.display().to_string())),
                    );
                    None
                }
            };
            let inputs = QcEvaluation {
                frame_samples: if qc_samples.is_empty() {
                    None
                } else {
                    Some(&qc_samples)
                },
                total_frames,
                pcm: Some((
                    audio_buffer.samples.as_slice(),
                    audio_buffer.channels,
                    audio_buffer.sample_rate,
                )),
                export: probe.as_ref().map(|probe| (probe, &expected)),
            };
            let mut report = evaluate_qc(
                project,
                Some(sequence),
                renderer.base_dir(),
                &settings.qc_config,
                &inputs,
            );
            if !extra_findings.is_empty() {
                report.findings.extend(extra_findings);
                report.summary.checks_run.push("export".into());
                report.finalize();
            }
            write_qc_report(&qc_report_path, &report)?;
            report
        } else {
            QcReport {
                schema_version: QC_SCHEMA_VERSION,
                passed: true,
                summary: QcSummary {
                    errors: 0,
                    warnings: 0,
                    passed: true,
                    checks_run: Vec::new(),
                },
                findings: Vec::new(),
                metrics: QcMetrics::default(),
                duration_ticks: duration_ticks.get(),
            }
        };
        let result = ExportResult {
            output_path: output_path.clone(),
            width,
            height,
            frame_rate: sequence.frame_rate,
            frames: total_frames,
            duration_ticks,
            bytes,
            audio_wav: if settings.keep_audio_wav {
                Some(audio_path.clone())
            } else {
                None
            },
            audio_peak_db,
            limiter_gain: mix.limiter_gain,
            integrated_lufs: final_loudness.integrated_lufs,
            true_peak_db: final_loudness.true_peak_db,
            loudness_before_lufs,
            loudness_gain_db,
            qc,
            qc_report_path,
            manifest_path: PathBuf::new(),
            segments_total,
            segments_reused,
            segments_encoded,
        };
        let manifest_path = crate::manifest::write_export_manifest(
            &output_path,
            project,
            sequence,
            settings,
            &result,
            renderer_name,
        )?;
        let result = ExportResult {
            manifest_path,
            ..result
        };
        on_progress(&ExportProgress {
            stage: ExportStage::Done,
            frames_done: total_frames,
            total_frames,
            fraction: 1.0,
        });
        Ok(result)
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&temp_output);
        let _ = std::fs::remove_file(&audio_path);
        for chunk in &chunk_paths {
            let _ = std::fs::remove_file(chunk);
        }
    } else {
        for chunk in &chunk_paths {
            let _ = std::fs::remove_file(chunk);
        }
        if !settings.keep_audio_wav {
            let _ = std::fs::remove_file(&audio_path);
        }
    }
    result
}
