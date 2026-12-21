//! M1 CLI commands: effects, transitions, captions, keyframes, track audio,
//! preview frames, contact sheets, and MP4 export.

use crate::{
    find_clip, format_time, json_text, parse_time, receipt_human, resolve_track, CliError,
};
use chamfer_compositor::effects::{is_known_kind, parse_effect};
use chamfer_compositor::transitions::parse_transition;
use chamfer_compositor::Renderer as CompositorRenderer;
use chamfer_media::FfmpegBackend;
use chamfer_model::{
    Caption, CaptionId, Effect, EffectId, Interpolation, Keyframe, KeyframeId, Params, Project,
    TrackId, Transition, TransitionId,
};
use chamfer_ops::{Op, OpBatch};
use chamfer_render::{
    contact_sheet, export_mp4, sample_frame_times, save_png, ExportProgress, ExportSettings,
    ExportStage, FrameRenderer,
};
use chamfer_store::Bundle;
use chamfer_time::{Tick, TimeRange};
use clap::Args;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Debug, Args)]
pub struct EffectAddArgs {
    pub bundle: PathBuf,
    /// Clip id that receives the effect.
    #[arg(long)]
    pub clip: String,
    /// Effect kind, e.g. `opacity`, `transform`, `blur`, `audio.gain`, `audio.fades`.
    #[arg(long)]
    pub kind: String,
    /// Explicit effect id (defaults to the next `fx-N` id on the clip).
    #[arg(long)]
    pub effect_id: Option<String>,
    /// Effect parameters as a JSON object.
    #[arg(long)]
    pub params: Option<String>,
    /// Parameter pair `key=value` (value parsed as JSON when valid, else string). Repeatable.
    #[arg(long = "param")]
    pub param: Vec<String>,
}

#[derive(Debug, Args)]
pub struct TransitionAddArgs {
    pub bundle: PathBuf,
    /// Track id or name (for example `V1`).
    #[arg(long)]
    pub track: String,
    /// Transition kind: crossfade, dip_to_black, dip_to_white, wipe, slide, zoom.
    #[arg(long)]
    pub kind: String,
    /// Cut time on the timeline.
    #[arg(long)]
    pub at: String,
    /// Total transition duration.
    #[arg(long)]
    pub duration: String,
    /// Explicit transition id (defaults to the next `transition-N` id).
    #[arg(long)]
    pub transition_id: Option<String>,
    /// Transition params as a JSON object.
    #[arg(long)]
    pub params: Option<String>,
    /// Parameter pair `key=value`. Repeatable.
    #[arg(long = "param")]
    pub param: Vec<String>,
}

#[derive(Debug, Args)]
pub struct CaptionAddArgs {
    pub bundle: PathBuf,
    /// Caption text.
    #[arg(long)]
    pub text: String,
    /// Caption start time.
    #[arg(long)]
    pub start: String,
    /// Caption end time.
    #[arg(long)]
    pub end: String,
    /// Explicit caption id (defaults to the next `cap-N` id).
    #[arg(long)]
    pub caption_id: Option<String>,
    /// Style params as a JSON object (for example `{"preset":"karaoke"}`).
    #[arg(long)]
    pub style: Option<String>,
    /// Style pair `key=value`. Repeatable.
    #[arg(long = "style-param")]
    pub style_param: Vec<String>,
}

#[derive(Debug, Args)]
pub struct KeyframeAddArgs {
    pub bundle: PathBuf,
    /// Clip id that owns the keyframe.
    #[arg(long)]
    pub clip: String,
    /// Keyframe property (`opacity`, `transform.translate_x`, `effect.<id>.<param>`, ...).
    #[arg(long)]
    pub property: String,
    /// Timeline time of the keyframe.
    #[arg(long)]
    pub time: String,
    /// Keyframe value.
    #[arg(long)]
    pub value: f64,
    /// Interpolation to the next keyframe: linear, hold, ease, bezier.
    #[arg(long)]
    pub interpolation: Option<String>,
    /// Bezier control points `x1,y1,x2,y2` when interpolation is bezier.
    #[arg(long)]
    pub bezier: Option<String>,
    /// Explicit keyframe id.
    #[arg(long)]
    pub keyframe_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct TrackAudioArgs {
    pub bundle: PathBuf,
    /// Track id or name (for example `A1`).
    #[arg(long)]
    pub track: String,
    /// Mute the track.
    #[arg(long)]
    pub mute: bool,
    /// Unmute the track.
    #[arg(long)]
    pub unmute: bool,
    /// Solo the track.
    #[arg(long)]
    pub solo: bool,
    /// Remove solo from the track.
    #[arg(long)]
    pub unsolo: bool,
}

#[derive(Debug, Args)]
pub struct RenderFrameArgs {
    pub bundle: PathBuf,
    /// Timeline time to render.
    #[arg(long)]
    pub time: String,
    /// Output PNG path.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Compositor preference: auto (GPU with CPU fallback), gpu, or cpu.
    #[arg(long, value_parser = ["auto", "gpu", "cpu"])]
    pub renderer: Option<String>,
}

#[derive(Debug, Args)]
pub struct ContactSheetArgs {
    pub bundle: PathBuf,
    /// Output PNG path.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Comma-separated timeline times (overrides `--count`).
    #[arg(long)]
    pub times: Option<String>,
    /// Number of evenly spaced frames when `--times` is omitted (default 6).
    #[arg(long)]
    pub count: Option<u32>,
    /// Grid columns (default 3).
    #[arg(long)]
    pub columns: Option<u32>,
    /// Thumbnail cell width in pixels (default 320).
    #[arg(long)]
    pub cell_width: Option<u32>,
    /// Thumbnail cell height in pixels (default keeps sequence aspect).
    #[arg(long)]
    pub cell_height: Option<u32>,
    /// Compositor preference: auto (GPU with CPU fallback), gpu, or cpu.
    #[arg(long, value_parser = ["auto", "gpu", "cpu"])]
    pub renderer: Option<String>,
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    pub bundle: PathBuf,
    /// Output MP4 path.
    #[arg(short, long)]
    pub output: PathBuf,
    /// Optional range start time.
    #[arg(long)]
    pub start: Option<String>,
    /// Optional range end time.
    #[arg(long)]
    pub end: Option<String>,
    /// H.264 constant rate factor (lower is better, default 20).
    #[arg(long)]
    pub crf: Option<u32>,
    /// Render video in chunks of this many frames, then concatenate.
    #[arg(long)]
    pub chunk_frames: Option<u64>,
    /// Keep the intermediate float WAV next to the output.
    #[arg(long)]
    pub keep_audio: bool,
    /// H.264 encoder preference: auto (hardware if usable), hardware, or software.
    #[arg(long, value_parser = ["auto", "hardware", "software"])]
    pub encoder: Option<String>,
    /// Compositor preference: auto (GPU with CPU fallback), gpu, or cpu.
    #[arg(long, value_parser = ["auto", "gpu", "cpu"])]
    pub renderer: Option<String>,
}

fn parse_param_pairs(pairs: &[String]) -> Result<Params, CliError> {
    let mut params = Params::new();
    for pair in pairs {
        let Some((key, value)) = pair.split_once('=') else {
            return Err(CliError::Usage(format!(
                "parameter '{pair}' must be key=value"
            )));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(CliError::Usage(format!(
                "parameter '{pair}' has an empty key"
            )));
        }
        let parsed = if value.is_empty() {
            Value::String(String::new())
        } else {
            serde_json::from_str::<Value>(value).unwrap_or_else(|_| Value::String(value.to_owned()))
        };
        params.insert(key.to_owned(), parsed);
    }
    Ok(params)
}

fn collect_params(json_text: Option<&str>, pairs: &[String]) -> Result<Params, CliError> {
    let mut params = Params::new();
    if let Some(text) = json_text {
        let value: Value = serde_json::from_str(text)?;
        let Some(object) = value.as_object() else {
            return Err(CliError::Usage("--params must be a JSON object".into()));
        };
        for (key, value) in object {
            params.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in parse_param_pairs(pairs)? {
        params.insert(key, value);
    }
    Ok(params)
}

fn next_numbered_id(existing: impl Iterator<Item = String>, prefix: &str) -> String {
    let mut max = 0u64;
    for id in existing {
        if let Some(suffix) = id.strip_prefix(prefix) {
            if let Ok(number) = suffix.parse::<u64>() {
                max = max.max(number);
            }
        }
    }
    format!("{prefix}{}", max + 1)
}

fn sequence_duration(project: &Project) -> Tick {
    project
        .sequence()
        .map(|sequence| {
            sequence
                .tracks
                .iter()
                .flat_map(|track| track.clips.iter())
                .map(|clip| clip.end())
                .max()
                .unwrap_or(Tick::ZERO)
        })
        .unwrap_or(Tick::ZERO)
}

pub(crate) fn open_frame_renderer(
    preference: Option<&str>,
    base_dir: Option<PathBuf>,
) -> Result<FrameRenderer, CliError> {
    let backend = FfmpegBackend::discover().map_err(chamfer_render::RenderError::Media)?;
    let renderer = match preference.unwrap_or("auto") {
        "auto" => CompositorRenderer::new(),
        "cpu" => CompositorRenderer::new_cpu(),
        "gpu" => CompositorRenderer::new_gpu()
            .map_err(|err| CliError::Usage(format!("{err} (use --renderer cpu)")))?,
        other => {
            return Err(CliError::Usage(format!(
                "unknown renderer '{other}' (expected auto, gpu, or cpu)"
            )));
        }
    };
    Ok(FrameRenderer::with_renderer(
        Arc::new(backend),
        base_dir,
        renderer,
    ))
}

pub(crate) fn cmd_effect_add(args: EffectAddArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let params = collect_params(args.params.as_deref(), &args.param)?;
    let (track_id, clip_id, effect_id) = {
        let project = bundle.project();
        let (track_id, clip) = find_clip(project, &args.clip)?;
        if !is_known_kind(&args.kind) && !chamfer_audio::is_audio_effect_kind(&args.kind) {
            return Err(CliError::Usage(format!(
                "unknown effect kind '{}'",
                args.kind
            )));
        }
        if is_known_kind(&args.kind) && args.kind != "lut3d" {
            parse_effect(&args.kind, &params)
                .map_err(|err| CliError::Usage(format!("invalid effect params: {err}")))?;
        }
        let effect_id = args.effect_id.clone().unwrap_or_else(|| {
            next_numbered_id(clip.effects.iter().map(|e| e.id.to_string()), "fx-")
        });
        (track_id, clip.id.clone(), effect_id)
    };
    let mut effect = Effect::new(EffectId::new(effect_id.clone()), args.kind.clone());
    effect.params = params;
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::AddEffect {
            track_id: track_id.clone(),
            clip_id: clip_id.clone(),
            effect: effect.clone(),
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "effect": effect,
            "track_id": track_id,
            "clip_id": clip_id,
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Added effect '{}' ({}) to clip '{}' on {}\n{}",
        effect.id,
        effect.kind,
        clip_id,
        track_id,
        receipt_human(&receipt)
    ))
}

pub(crate) fn cmd_transition_add(
    args: TransitionAddArgs,
    json_output: bool,
) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let params = collect_params(args.params.as_deref(), &args.param)?;
    parse_transition(&args.kind, &params)
        .map_err(|err| CliError::Usage(format!("invalid transition: {err}")))?;
    let (frame_rate, track_id, at, duration, transition_id) = {
        let project = bundle.project();
        let sequence = project.sequence().ok_or(CliError::NoSequence)?;
        let frame_rate = sequence.frame_rate;
        let track_id = resolve_track(project, &args.track)?;
        let track = sequence
            .track(&track_id)
            .ok_or_else(|| CliError::TrackNotFound(args.track.clone()))?;
        let at = parse_time(&args.at, frame_rate)?;
        let duration = parse_time(&args.duration, frame_rate)?;
        if duration <= Tick::ZERO {
            return Err(CliError::Usage(
                "transition duration must be positive".into(),
            ));
        }
        let has_outgoing = track.clips.iter().any(|clip| clip.end() == at);
        let has_incoming = track.clips.iter().any(|clip| clip.start == at);
        if !has_outgoing || !has_incoming {
            return Err(CliError::Usage(format!(
                "transition at {} must sit at a cut between two clips on track {}",
                args.at, args.track
            )));
        }
        let half = Tick(duration.0 / 2);
        let range = TimeRange::new(at - half, at + Tick(duration.0 - half.0))?;
        for existing in &track.transitions {
            if existing.enabled && existing.range().overlaps(range) {
                return Err(CliError::Usage(format!(
                    "transition overlaps existing transition '{}'",
                    existing.id
                )));
            }
        }
        let transition_id = args.transition_id.clone().unwrap_or_else(|| {
            next_numbered_id(
                project
                    .sequences
                    .iter()
                    .flat_map(|sequence| sequence.tracks.iter())
                    .flat_map(|track| track.transitions.iter())
                    .map(|transition| transition.id.to_string()),
                "transition-",
            )
        });
        (frame_rate, track_id, at, duration, transition_id)
    };
    let mut transition = Transition::new(
        TransitionId::new(transition_id.clone()),
        args.kind.clone(),
        at,
        duration,
    );
    transition.params = params;
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::AddTransition {
            track_id: track_id.clone(),
            transition: transition.clone(),
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "transition": transition,
            "track_id": track_id,
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Added transition '{}' ({}) on {} at {} (duration {})\n{}",
        transition.id,
        transition.kind,
        track_id,
        format_time(at, Some(frame_rate)),
        format_time(duration, Some(frame_rate)),
        receipt_human(&receipt)
    ))
}

pub(crate) fn cmd_caption_add(args: CaptionAddArgs, json_output: bool) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    let mut style = Params::new();
    if let Some(text) = args.style.as_deref() {
        let value: Value = serde_json::from_str(text)?;
        let Some(object) = value.as_object() else {
            return Err(CliError::Usage("--style must be a JSON object".into()));
        };
        for (key, value) in object {
            style.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in parse_param_pairs(&args.style_param)? {
        style.insert(key, value);
    }
    let (frame_rate, caption) = {
        let project = bundle.project();
        let sequence = project.sequence().ok_or(CliError::NoSequence)?;
        let frame_rate = sequence.frame_rate;
        let start = parse_time(&args.start, frame_rate)?;
        let end = parse_time(&args.end, frame_rate)?;
        if end <= start {
            return Err(CliError::Usage(
                "caption end must be after caption start".into(),
            ));
        }
        let caption_id = args.caption_id.clone().unwrap_or_else(|| {
            next_numbered_id(
                project
                    .captions
                    .iter()
                    .map(|caption| caption.id.to_string()),
                "cap-",
            )
        });
        let mut caption = Caption::new(
            CaptionId::new(caption_id.clone()),
            args.text.clone(),
            TimeRange::new(start, end)?,
        )?;
        caption.style = style;
        (frame_rate, caption)
    };
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::AddCaption {
            caption: caption.clone(),
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "caption": caption,
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Added caption '{}' ({} -> {})\n{}",
        caption.id,
        format_time(caption.range.start, Some(frame_rate)),
        format_time(caption.range.end, Some(frame_rate)),
        receipt_human(&receipt)
    ))
}

fn parse_interpolation(input: Option<&str>) -> Result<Interpolation, CliError> {
    match input.map(str::trim) {
        None | Some("") | Some("linear") => Ok(Interpolation::Linear),
        Some("hold") | Some("step") => Ok(Interpolation::Hold),
        Some("ease") | Some("ease_in_out") => Ok(Interpolation::Ease),
        Some("bezier") => Ok(Interpolation::Bezier),
        Some(other) => Err(CliError::Usage(format!("unknown interpolation '{other}'"))),
    }
}

pub(crate) fn cmd_keyframe_add(
    args: KeyframeAddArgs,
    json_output: bool,
) -> Result<String, CliError> {
    let mut bundle = Bundle::open(&args.bundle)?;
    if !args.value.is_finite() {
        return Err(CliError::Usage(
            "keyframe value must be a finite number".into(),
        ));
    }
    let interpolation = parse_interpolation(args.interpolation.as_deref())?;
    let bezier = match args.bezier.as_deref() {
        Some(text) => {
            let parts: Vec<f64> = text
                .split(',')
                .map(|part| part.trim().parse::<f64>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| {
                    CliError::Usage("--bezier needs four comma-separated numbers".into())
                })?;
            if parts.len() != 4 || parts.iter().any(|value| !value.is_finite()) {
                return Err(CliError::Usage(
                    "--bezier needs four finite comma-separated numbers".into(),
                ));
            }
            Some([parts[0], parts[1], parts[2], parts[3]])
        }
        None => None,
    };
    if bezier.is_some() && interpolation != Interpolation::Bezier {
        return Err(CliError::Usage(
            "--bezier requires --interpolation bezier".into(),
        ));
    }
    let (track_id, clip_id, keyframe) = {
        let project = bundle.project();
        let frame_rate = project
            .sequence()
            .map(|sequence| sequence.frame_rate)
            .ok_or(CliError::NoSequence)?;
        let (track_id, clip) = find_clip(project, &args.clip)?;
        let absolute = parse_time(&args.time, frame_rate)?;
        if absolute < clip.start {
            return Err(CliError::Usage(format!(
                "keyframe time '{}' is before clip start",
                args.time
            )));
        }
        let local = absolute - clip.start;
        if local > clip.duration {
            return Err(CliError::Usage(format!(
                "keyframe time '{}' is past clip end",
                args.time
            )));
        }
        let keyframe_id = args.keyframe_id.clone().unwrap_or_else(|| {
            next_numbered_id(clip.keyframes.iter().map(|k| k.id.to_string()), "key-")
        });
        let mut keyframe = Keyframe::new(
            KeyframeId::new(keyframe_id.clone()),
            args.property.clone(),
            local,
            args.value,
        );
        keyframe.interpolation = interpolation;
        keyframe.bezier = bezier;
        (track_id, clip.id.clone(), keyframe)
    };
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::AddKeyframe {
            track_id: track_id.clone(),
            clip_id: clip_id.clone(),
            keyframe: keyframe.clone(),
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "keyframe": keyframe,
            "track_id": track_id,
            "clip_id": clip_id,
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Added keyframe '{}' on clip '{}' property '{}' (value {})\n{}",
        keyframe.id,
        clip_id,
        keyframe.property,
        keyframe.value,
        receipt_human(&receipt)
    ))
}

pub(crate) fn cmd_track_audio(args: TrackAudioArgs, json_output: bool) -> Result<String, CliError> {
    if args.mute && args.unmute {
        return Err(CliError::Usage(
            "--mute and --unmute cannot be combined".into(),
        ));
    }
    if args.solo && args.unsolo {
        return Err(CliError::Usage(
            "--solo and --unsolo cannot be combined".into(),
        ));
    }
    let muted = if args.mute {
        Some(true)
    } else if args.unmute {
        Some(false)
    } else {
        None
    };
    let solo = if args.solo {
        Some(true)
    } else if args.unsolo {
        Some(false)
    } else {
        None
    };
    if muted.is_none() && solo.is_none() {
        return Err(CliError::Usage(
            "pass at least one of --mute, --unmute, --solo, --unsolo".into(),
        ));
    }
    let mut bundle = Bundle::open(&args.bundle)?;
    let track_id: TrackId = resolve_track(bundle.project(), &args.track)?;
    let base_revision = bundle.revision();
    let receipt = bundle.apply(OpBatch::new(
        base_revision,
        vec![Op::SetTrackAudio {
            track_id: track_id.clone(),
            muted,
            solo,
        }],
    ))?;
    if json_output {
        return json_text(&json!({
            "track_id": track_id,
            "muted": muted,
            "solo": solo,
            "receipt": receipt,
            "revision": bundle.revision(),
        }));
    }
    Ok(format!(
        "Updated track {} audio (muted: {:?}, solo: {:?})\n{}",
        track_id,
        muted,
        solo,
        receipt_human(&receipt)
    ))
}

pub(crate) fn cmd_render_frame(
    args: RenderFrameArgs,
    json_output: bool,
) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project().clone();
    let sequence = project.sequence().ok_or(CliError::NoSequence)?.clone();
    let time = parse_time(&args.time, sequence.frame_rate)?;
    let mut renderer =
        open_frame_renderer(args.renderer.as_deref(), Some(bundle.path().to_path_buf()))?;
    let renderer_name = if renderer.is_gpu() { "gpu" } else { "cpu" };
    let (plan, frame) = renderer.render_at(&project, &sequence, time)?;
    save_png(&args.output, &frame)?;
    let bytes = fs::metadata(&args.output)
        .map(|meta| meta.len())
        .unwrap_or(0);
    if json_output {
        return json_text(&json!({
            "output": args.output.display().to_string(),
            "time_ticks": time.get(),
            "time": format_time(time, Some(sequence.frame_rate)),
            "frame_index": plan.frame_index,
            "width": frame.width,
            "height": frame.height,
            "ops": plan.ops.len(),
            "captions": plan.captions.len(),
            "bytes": bytes,
            "renderer": renderer_name,
        }));
    }
    Ok(format!(
        "Rendered frame {} at {} to {} ({}x{}, {} bytes)\n",
        plan.frame_index,
        format_time(time, Some(sequence.frame_rate)),
        args.output.display(),
        frame.width,
        frame.height,
        bytes
    ))
}

pub(crate) fn cmd_contact_sheet(
    args: ContactSheetArgs,
    json_output: bool,
) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project().clone();
    let sequence = project.sequence().ok_or(CliError::NoSequence)?.clone();
    let times = match &args.times {
        Some(text) => {
            let mut times = Vec::new();
            for part in text.split(',').filter(|part| !part.trim().is_empty()) {
                times.push(parse_time(part.trim(), sequence.frame_rate)?);
            }
            if times.is_empty() {
                return Err(CliError::Usage(
                    "--times must list at least one time".into(),
                ));
            }
            times
        }
        None => sample_frame_times(&sequence, args.count.unwrap_or(6))?,
    };
    let columns = args.columns.unwrap_or(3);
    let cell_width = args.cell_width.unwrap_or(320);
    let default_height = (u64::from(cell_width) * u64::from(sequence.resolution.height)
        / u64::from(sequence.resolution.width.max(1)))
    .max(1) as u32;
    let cell_height = args.cell_height.unwrap_or(default_height);
    let mut renderer =
        open_frame_renderer(args.renderer.as_deref(), Some(bundle.path().to_path_buf()))?;
    let renderer_name = if renderer.is_gpu() { "gpu" } else { "cpu" };
    let sheet = contact_sheet(
        &mut renderer,
        &project,
        &sequence,
        &times,
        columns,
        cell_width,
        cell_height,
        6,
        Some(&args.output),
    )?;
    let bytes = fs::metadata(&args.output)
        .map(|meta| meta.len())
        .unwrap_or(0);
    if json_output {
        return json_text(&json!({
            "output": args.output.display().to_string(),
            "width": sheet.width,
            "height": sheet.height,
            "cells": times.len(),
            "times_ticks": times.iter().map(|t| t.get()).collect::<Vec<_>>(),
            "bytes": bytes,
            "renderer": renderer_name,
        }));
    }
    Ok(format!(
        "Wrote contact sheet ({}x{}, {} frames) to {} ({} bytes)\n",
        sheet.width,
        sheet.height,
        times.len(),
        args.output.display(),
        bytes
    ))
}

pub(crate) fn cmd_export(args: ExportArgs, json_output: bool) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project().clone();
    let sequence = project.sequence().ok_or(CliError::NoSequence)?.clone();
    let frame_rate = sequence.frame_rate;
    let duration = sequence_duration(&project);
    let start = match &args.start {
        Some(input) => parse_time(input, frame_rate)?,
        None => Tick::ZERO,
    };
    let end = match &args.end {
        Some(input) => parse_time(input, frame_rate)?,
        None => duration,
    };
    let range = if args.start.is_some() || args.end.is_some() {
        Some(TimeRange::new(start, end)?)
    } else {
        None
    };
    let encoder = match args.encoder.as_deref() {
        None | Some("auto") => chamfer_media::EncoderChoice::Auto,
        Some("hardware") => chamfer_media::EncoderChoice::Hardware,
        Some("software") => chamfer_media::EncoderChoice::Software,
        Some(other) => {
            return Err(CliError::Usage(format!(
                "unknown encoder '{other}' (expected auto, hardware, or software)"
            )));
        }
    };
    let settings = ExportSettings {
        output_path: args.output.clone(),
        crf: args.crf,
        range,
        chunk_frames: args.chunk_frames,
        keep_audio_wav: args.keep_audio,
        target_lufs: None,
        true_peak_db: -1.0,
        encoder,
        revision: bundle.revision(),
        ..ExportSettings::new(args.output.clone())
    };
    let mut renderer =
        open_frame_renderer(args.renderer.as_deref(), Some(bundle.path().to_path_buf()))?;
    let renderer_name = if renderer.is_gpu() { "gpu" } else { "cpu" };
    let cancel = AtomicBool::new(false);
    let mut progress_events = 0usize;
    let mut last_bucket: Option<(ExportStage, u32)> = None;
    let result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &settings,
        &cancel,
        |progress: &ExportProgress| {
            progress_events += 1;
            if json_output {
                return;
            }
            let bucket = progress
                .frames_done
                .saturating_mul(10)
                .checked_div(progress.total_frames)
                .unwrap_or(10) as u32;
            let marker = (progress.stage, bucket);
            let should_print = progress.stage != ExportStage::Video
                || last_bucket != Some(marker)
                || progress.frames_done == progress.total_frames;
            last_bucket = Some(marker);
            if should_print {
                eprintln!(
                    "progress: {} {}/{} ({:.0}%)",
                    progress.stage.as_str(),
                    progress.frames_done,
                    progress.total_frames,
                    progress.fraction * 100.0
                );
            }
        },
    )?;
    if json_output {
        return json_text(&json!({
            "output": result.output_path.display().to_string(),
            "width": result.width,
            "height": result.height,
            "frame_rate": format!("{}/{}", result.frame_rate.num, result.frame_rate.den),
            "frames": result.frames,
            "duration_ticks": result.duration_ticks.get(),
            "duration": format_time(result.duration_ticks, Some(frame_rate)),
            "bytes": result.bytes,
            "audio_peak_db": result.audio_peak_db,
            "limiter_gain": result.limiter_gain,
            "audio_wav": result.audio_wav.as_ref().map(|p| p.display().to_string()),
            "progress_events": progress_events,
            "renderer": renderer_name,
            "qc_report": result.qc_report_path.display().to_string(),
            "qc": result.qc.brief(),
            "manifest": result.manifest_path.display().to_string(),
            "segments_total": result.segments_total,
            "segments_reused": result.segments_reused,
            "segments_encoded": result.segments_encoded,
        }));
    }
    let segments_line = if result.segments_total > 0 {
        format!(
            "  segments: {} total, {} reused, {} encoded\n",
            result.segments_total, result.segments_reused, result.segments_encoded
        )
    } else {
        String::new()
    };
    Ok(format!(
        "Exported {} ({}x{}, {}/{} fps, {} frames, {})\n  bytes: {}\n  audio peak: {:.2} dBFS (limiter gain {:.3})\n  QC: {} ({} error(s), {} warning(s)) -> {}\n  manifest: {}\n{}",
        result.output_path.display(),
        result.width,
        result.height,
        result.frame_rate.num,
        result.frame_rate.den,
        result.frames,
        format_time(result.duration_ticks, Some(frame_rate)),
        result.bytes,
        result.audio_peak_db,
        result.limiter_gain,
        if result.qc.passed { "PASS" } else { "FAIL" },
        result.qc.summary.errors,
        result.qc.summary.warnings,
        result.qc_report_path.display(),
        result.manifest_path.display(),
        segments_line
    ))
}

#[derive(Debug, Args)]
pub struct QcArgs {
    pub bundle: PathBuf,
    /// Verify this exported MP4 (stream, duration, and A/V drift checks).
    #[arg(long)]
    pub export: Option<PathBuf>,
    /// Where to write the JSON report (defaults to `qc_report.json` next to
    /// the export, or `<bundle>/logs/qc_report.json`).
    #[arg(long)]
    pub report: Option<PathBuf>,
    /// Skip sampled-frame black/frozen checks.
    #[arg(long)]
    pub no_frames: bool,
    /// Skip audio loudness/clipping/silence checks.
    #[arg(long)]
    pub no_audio: bool,
    /// Integrated loudness target in LUFS.
    #[arg(long)]
    pub target_lufs: Option<f32>,
    /// True-peak ceiling in dBTP.
    #[arg(long)]
    pub true_peak_db: Option<f32>,
    /// Maximum number of sampled frames.
    #[arg(long)]
    pub max_frames: Option<u32>,
    /// Return a non-zero exit code when QC reports blocking errors.
    #[arg(long)]
    pub fail_on_error: bool,
    /// Compositor preference: auto (GPU with CPU fallback), gpu, or cpu.
    #[arg(long, value_parser = ["auto", "gpu", "cpu"])]
    pub renderer: Option<String>,
}

pub(crate) fn cmd_qc(args: QcArgs, json_output: bool) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project().clone();
    let sequence = project.sequence().cloned().ok_or(CliError::NoSequence)?;
    let mut config = chamfer_render::QcConfig {
        analyze_frames: !args.no_frames,
        analyze_audio: !args.no_audio,
        ..chamfer_render::QcConfig::default()
    };
    if let Some(max) = args.max_frames {
        config.max_sampled_frames = max.max(1);
    }
    if let Some(target) = args.target_lufs {
        config.target_lufs = Some(target);
    }
    if let Some(ceiling) = args.true_peak_db {
        config.true_peak_ceiling_db = ceiling;
    }
    let mut renderer =
        open_frame_renderer(args.renderer.as_deref(), Some(bundle.path().to_path_buf()))?;
    let renderer_name = if renderer.is_gpu() { "gpu" } else { "cpu" };
    let report = chamfer_render::run_qc(
        &mut renderer,
        &project,
        &sequence,
        args.export.as_deref(),
        &config,
        None,
    )?;
    let report_path = args.report.unwrap_or_else(|| {
        args.export.as_deref().map_or_else(
            || bundle.path().join("logs/qc_report.json"),
            chamfer_render::default_report_path,
        )
    });
    chamfer_render::write_qc_report(&report_path, &report)?;
    if args.fail_on_error && !report.passed {
        return Err(CliError::Usage(format!(
            "QC failed with {} error(s); report: {}",
            report.summary.errors,
            report_path.display()
        )));
    }
    if json_output {
        let mut value = serde_json::to_value(&report)?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "report_path".into(),
                Value::String(report_path.display().to_string()),
            );
            object.insert(
                "human_summary".into(),
                Value::String(chamfer_render::human_summary(&report)),
            );
            object.insert("renderer".into(), Value::String(renderer_name.into()));
        }
        return json_text(&value);
    }
    Ok(format!(
        "{}report: {}\n",
        chamfer_render::human_summary(&report),
        report_path.display()
    ))
}
