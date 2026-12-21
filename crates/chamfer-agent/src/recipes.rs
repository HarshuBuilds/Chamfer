//! Built-in skill recipes (M2-10): deterministic plans of typed ops that run
//! through the same tool and op-bus path as agent edits.

use crate::error::ToolError;
use crate::session::ProjectSession;
use crate::util::{
    all_clip_ids, allocate_clip_id, allocate_derived_id, next_numbered_id, parse_tick_value,
    resolve_asset, sequence_duration,
};
use chamfer_index::detect::{filler_ranges_from_words, FILLER_WORDS};
use chamfer_index::{analyze_kind, transcript_from_text, AnalysisData, Transcript};
use chamfer_model::{
    Asset, AssetKind, Caption, CaptionId, Clip, ClipId, Effect, EffectId, FutureRule, Keyframe,
    KeyframeId, Params, Project, ReviewNote, Track, TrackKind,
};
use chamfer_ops::{Op, OverlapPolicy};
use chamfer_time::{Tick, TimeRange};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Append open review notes and active future-build rules to a brief text.
#[must_use]
pub fn brief_with_project_context(project: &Project, base: &str) -> String {
    let mut text = base.trim().to_owned();
    let open_notes: Vec<&ReviewNote> = project
        .review_notes
        .iter()
        .filter(|note| !note.resolved)
        .collect();
    if !open_notes.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str("Open review notes:\n");
        for note in open_notes {
            text.push_str(&format!("- [{}] {}\n", note.id, note.text.trim()));
        }
    }
    let active_rules: Vec<&FutureRule> = project
        .future_rules
        .iter()
        .filter(|rule| rule.active)
        .collect();
    if !active_rules.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str("Future-build rules:\n");
        for rule in active_rules {
            text.push_str(&format!("- [{}] {}\n", rule.id, rule.text.trim()));
        }
    }
    text
}

/// Built-in recipe names.
pub const RECIPES: &[&str] = &[
    "rough-cut",
    "silence-cut",
    "caption",
    "vertical-reframe",
    "beat-sync",
    "music-duck",
    "qc-deliver",
    "filler-cut",
    "shortform",
    "directing",
    "cover",
];

/// One atomic batch of ops produced by a recipe.
#[derive(Clone, Debug)]
pub struct RecipeBatch {
    pub intent: String,
    pub ops: Vec<Op>,
}

/// Planned recipe work; application happens in the tool layer via the op bus.
#[derive(Clone, Debug)]
pub struct RecipePlan {
    pub recipe: String,
    pub batches: Vec<RecipeBatch>,
    pub warnings: Vec<String>,
    pub summary: String,
    /// Optional render job args for `qc-deliver`.
    pub render_args: Option<Map<String, Value>>,
    /// True when the recipe should evaluate QC before delivering.
    pub qc: bool,
}

/// Build a recipe plan against the current project and analysis index.
pub fn plan_recipe(
    session: &Arc<ProjectSession>,
    recipe: &str,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    match recipe {
        "rough-cut" => plan_rough_cut(&project, options),
        "silence-cut" => plan_silence_cut(session, &project, options),
        "caption" => plan_caption(session, &project, options),
        "vertical-reframe" => plan_vertical_reframe(session, &project, options),
        "beat-sync" => plan_beat_sync(session, &project, options),
        "music-duck" => plan_music_duck(&project, options),
        "qc-deliver" => plan_qc_deliver(options),
        "filler-cut" => plan_filler_cut(session, &project, options),
        "shortform" => plan_shortform(session, &project, options),
        "directing" => plan_directing(&project, options),
        "cover" => plan_cover(session, &project, options),
        other => Err(ToolError::with_details(
            "unknown_recipe",
            format!("unknown recipe '{other}'"),
            json!({"recipes": RECIPES}),
        )),
    }
}

fn opt_str(options: &Map<String, Value>, key: &str) -> Option<String> {
    options
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn opt_f64(options: &Map<String, Value>, key: &str, default: f64) -> f64 {
    options
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(default)
}

fn opt_i64(options: &Map<String, Value>, key: &str, default: i64) -> i64 {
    options.get(key).and_then(Value::as_i64).unwrap_or(default)
}

fn opt_tick(
    options: &Map<String, Value>,
    keys: &[&str],
    project: &Project,
) -> Result<Option<Tick>, ToolError> {
    for key in keys {
        if let Some(value) = options.get(*key) {
            return parse_tick_value(value, crate::util::frame_rate(project)).map(Some);
        }
    }
    Ok(None)
}

fn primary_track(project: &Project, kind: TrackKind) -> Option<&chamfer_model::Track> {
    let sequence = project.sequence()?;
    sequence
        .tracks
        .iter()
        .find(|track| track.kind == kind)
        .or_else(|| sequence.tracks.first())
}

fn first_asset_of(project: &Project, kind: AssetKind) -> Option<&Asset> {
    project
        .assets
        .iter()
        .find(|asset| asset.kind == kind)
        .or_else(|| {
            if kind == AssetKind::Video {
                project.assets.iter().find(|asset| {
                    asset.kind == AssetKind::Unknown
                        && (asset.width.is_some() || asset.duration > Tick::ZERO)
                })
            } else {
                None
            }
        })
}

fn plan_rough_cut(
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let video_track = primary_track(project, TrackKind::Video)
        .ok_or_else(|| ToolError::invalid("project has no video track"))?;
    if !video_track.clips.is_empty() {
        return Ok(RecipePlan {
            recipe: "rough-cut".into(),
            batches: Vec::new(),
            warnings: vec![format!(
                "video track '{}' already has clips; rough-cut kept the existing timeline",
                video_track.id
            )],
            summary: "no-op: timeline already populated".into(),
            render_args: None,
            qc: false,
        });
    }
    let asset = match opt_str(options, "asset_id").or_else(|| opt_str(options, "asset")) {
        Some(key) => resolve_asset(project, &key)
            .ok_or_else(|| ToolError::not_found(format!("asset '{key}' not found")))?,
        None => first_asset_of(project, AssetKind::Video)
            .or_else(|| project.assets.first())
            .ok_or_else(|| {
                ToolError::invalid(
                    "rough-cut needs at least one imported asset; call media_import first",
                )
            })?,
    };
    let cap = opt_tick(options, &["max_duration", "max_duration_ticks"], project)?
        .unwrap_or(Tick::from_seconds(60).map_err(|err| ToolError::internal(err.to_string()))?);
    let duration = match opt_tick(options, &["duration", "duration_ticks"], project)? {
        Some(requested) => requested.min(cap),
        None if asset.duration > Tick::ZERO => asset.duration.min(cap),
        None => Tick::from_seconds(10).map_err(|err| ToolError::internal(err.to_string()))?,
    };
    if duration <= Tick::ZERO {
        return Err(ToolError::invalid("rough-cut duration must be positive"));
    }
    let source_start =
        opt_tick(options, &["source_start", "source_start_ticks"], project)?.unwrap_or(Tick::ZERO);
    let mut used = all_clip_ids(project);
    let clip_id = allocate_clip_id(&mut used);
    let mut clip = Clip::new(
        ClipId::new(&clip_id),
        asset.name.clone(),
        Tick::ZERO,
        duration,
    );
    clip.asset_id = Some(asset.id.clone());
    clip.source_start = source_start;
    let mut ops = vec![Op::AddClip {
        track_id: video_track.id.clone(),
        clip,
        overlap: OverlapPolicy::Reject,
    }];
    let mut warnings = Vec::new();

    if let Some(sequence) = project.sequence() {
        if let Some(audio_track) = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Audio && track.clips.is_empty())
        {
            let audio_asset = match opt_str(options, "audio_asset_id")
                .or_else(|| opt_str(options, "audio_asset"))
            {
                Some(key) => resolve_asset(project, &key),
                None => project.assets.iter().find(|candidate| {
                    candidate.kind == AssetKind::Audio && candidate.id != asset.id
                }),
            };
            if let Some(audio_asset) = audio_asset {
                let audio_duration = if audio_asset.duration > Tick::ZERO {
                    audio_asset.duration.min(duration)
                } else {
                    duration
                };
                if audio_duration > Tick::ZERO {
                    let audio_clip_id = allocate_clip_id(&mut used);
                    let mut audio_clip = Clip::new(
                        ClipId::new(&audio_clip_id),
                        audio_asset.name.clone(),
                        Tick::ZERO,
                        audio_duration,
                    );
                    audio_clip.asset_id = Some(audio_asset.id.clone());
                    ops.push(Op::AddClip {
                        track_id: audio_track.id.clone(),
                        clip: audio_clip,
                        overlap: OverlapPolicy::Reject,
                    });
                }
            }
        } else if let Some(track) = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Audio && !track.clips.is_empty())
        {
            warnings.push(format!(
                "audio track '{}' already has clips; rough-cut left it unchanged",
                track.id
            ));
        }
    }

    Ok(RecipePlan {
        recipe: "rough-cut".into(),
        batches: vec![RecipeBatch {
            intent: format!("rough-cut: assemble clip from asset {}", asset.id),
            ops,
        }],
        warnings,
        summary: format!(
            "assembled a {} rough cut from asset '{}'",
            duration, asset.id
        ),
        render_args: None,
        qc: false,
    })
}

fn plan_silence_cut(
    session: &Arc<ProjectSession>,
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let (track_id, clip) = if let Some(clip_id) = opt_str(options, "clip_id") {
        let mut found = None;
        for track in &sequence.tracks {
            if let Some(clip) = track.clips.iter().find(|clip| clip.id.as_str() == clip_id) {
                found = Some((track.id.clone(), clip.clone()));
                break;
            }
        }
        found.ok_or_else(|| ToolError::not_found(format!("clip '{clip_id}' not found")))?
    } else {
        let track = primary_track(project, TrackKind::Video)
            .ok_or_else(|| ToolError::invalid("project has no video track"))?;
        let clip = track
            .clips
            .first()
            .cloned()
            .ok_or_else(|| ToolError::invalid("silence-cut needs a clip on the video track"))?;
        (track.id.clone(), clip)
    };
    let asset_id = clip
        .asset_id
        .clone()
        .ok_or_else(|| ToolError::invalid("silence-cut target clip has no media asset"))?;
    let asset = project
        .asset(&asset_id)
        .ok_or_else(|| ToolError::not_found(format!("asset '{asset_id}' not found")))?;
    let duration = if asset.duration > Tick::ZERO {
        asset.duration
    } else {
        Tick::from_seconds(10).map_err(|err| ToolError::internal(err.to_string()))?
    };

    let stored = {
        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
        index
            .get_typed(asset_id.as_str(), "silence")
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
    };
    let silence = match stored {
        Some(AnalysisData::Silence(silence)) => silence,
        _ => {
            let payload = if let Some(Value::Object(map)) = options.get("payload") {
                Value::Object(map.clone())
            } else if let Some(text) =
                opt_str(options, "text").or_else(|| opt_str(options, "transcript_text"))
            {
                json!({"text": text})
            } else {
                json!({})
            };
            let AnalysisData::Silence(silence) = analyze_kind("silence", duration, Some(&payload))
                .map_err(|err| ToolError::internal(format!("analysis failed: {err}")))?
            else {
                return Err(ToolError::internal("silence analysis returned wrong kind"));
            };
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .put_typed(asset_id.as_str(), &AnalysisData::Silence(silence.clone()))
                .map_err(|err| ToolError::internal(format!("cannot store silence: {err}")))?;
            silence
        }
    };

    let source_start = clip.source_start.get();
    let source_end = source_start + clip.duration.get();
    let mut gaps: Vec<(i64, i64)> = silence
        .ranges
        .iter()
        .filter_map(|range| {
            let start = range.start_ticks.max(source_start) - source_start;
            let end = range.end_ticks.min(source_end) - source_start;
            (end > start && source_end >= range.start_ticks).then_some((start, end))
        })
        .collect();
    gaps.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (start, end) in gaps {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }
    if merged.is_empty() {
        return Ok(RecipePlan {
            recipe: "silence-cut".into(),
            batches: Vec::new(),
            warnings: vec![format!(
                "no silence ranges found inside clip '{}'; nothing cut",
                clip.id
            )],
            summary: "no-op: no silence detected".into(),
            render_args: None,
            qc: false,
        });
    }
    let duration_ticks = clip.duration.get();
    let mut kept: Vec<(i64, i64)> = Vec::new();
    let mut cursor = 0i64;
    for (start, end) in &merged {
        if *start > cursor {
            kept.push((cursor, *start));
        }
        cursor = cursor.max(*end);
    }
    if cursor < duration_ticks {
        kept.push((cursor, duration_ticks));
    }
    if kept.is_empty() {
        return Err(ToolError::invalid(
            "silence-cut would remove the entire clip; refusing to delete all media",
        ));
    }
    let mut used = all_clip_ids(project);
    let mut ops = Vec::new();
    let (first_start, first_end) = kept[0];
    ops.push(Op::TrimClip {
        track_id: track_id.clone(),
        clip_id: clip.id.clone(),
        start: clip.start,
        duration: Tick(first_end - first_start),
        source_start: clip.source_start + Tick(first_start),
    });
    let mut timeline_cursor = clip.start + Tick(first_end - first_start);
    for (start, end) in kept.iter().skip(1) {
        let new_id = allocate_clip_id(&mut used);
        let mut new_clip = clip.clone();
        new_clip.id = ClipId::new(new_id);
        new_clip.start = timeline_cursor;
        new_clip.duration = Tick(end - start);
        new_clip.source_start = clip.source_start + Tick(*start);
        new_clip.keyframes.clear();
        timeline_cursor += new_clip.duration;
        ops.push(Op::AddClip {
            track_id: track_id.clone(),
            clip: new_clip,
            overlap: OverlapPolicy::Reject,
        });
    }
    let removed = (duration_ticks - kept.iter().map(|(s, e)| e - s).sum::<i64>()).max(0);
    Ok(RecipePlan {
        recipe: "silence-cut".into(),
        batches: vec![RecipeBatch {
            intent: format!(
                "silence-cut: remove {} silence gap(s) from {}",
                merged.len(),
                clip.id
            ),
            ops,
        }],
        warnings: Vec::new(),
        summary: format!(
            "removed {} silence gap(s) ({} ticks) from clip '{}'",
            merged.len(),
            removed,
            clip.id
        ),
        render_args: None,
        qc: false,
    })
}

fn parse_style(options: &Map<String, Value>) -> Params {
    let mut style = Params::new();
    match options.get("style") {
        Some(Value::Object(map)) => {
            for (key, value) in map {
                style.insert(key.clone(), value.clone());
            }
        }
        Some(Value::String(preset)) => {
            style.insert("preset".into(), Value::String(preset.clone()));
        }
        _ => {
            style.insert("preset".into(), Value::String("karaoke".into()));
        }
    }
    style
}

fn plan_caption(
    session: &Arc<ProjectSession>,
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let asset = match opt_str(options, "asset_id").or_else(|| opt_str(options, "asset")) {
        Some(key) => resolve_asset(project, &key)
            .ok_or_else(|| ToolError::not_found(format!("asset '{key}' not found")))?,
        None => first_asset_of(project, AssetKind::Video)
            .or_else(|| project.assets.first())
            .ok_or_else(|| {
                ToolError::invalid(
                    "caption recipe needs an imported asset; call media_import first",
                )
            })?,
    };
    let duration = if asset.duration > Tick::ZERO {
        asset.duration
    } else {
        Tick::from_seconds(10).map_err(|err| ToolError::internal(err.to_string()))?
    };
    let transcript = {
        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
        index
            .get_typed(asset.id.as_str(), "transcript")
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
    };
    let transcript = match transcript {
        Some(AnalysisData::Transcript(transcript)) if !transcript.words.is_empty() => transcript,
        _ => {
            let text = opt_str(options, "text").or_else(|| opt_str(options, "transcript_text"));
            let Some(text) = text else {
                return Err(ToolError::with_details(
                    "analysis_missing",
                    format!(
                        "caption recipe needs a transcript for asset '{}': pass transcript_text or call analysis_start first",
                        asset.id
                    ),
                    json!({"asset_id": asset.id, "kind": "transcript"}),
                ));
            };
            let payload = json!({"text": text});
            let AnalysisData::Transcript(transcript) =
                analyze_kind("transcript", duration, Some(&payload))
                    .map_err(|err| ToolError::internal(format!("analysis failed: {err}")))?
            else {
                return Err(ToolError::internal(
                    "transcript analysis returned wrong kind",
                ));
            };
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .put_typed(
                    asset.id.as_str(),
                    &AnalysisData::Transcript(transcript.clone()),
                )
                .map_err(|err| ToolError::internal(format!("cannot store transcript: {err}")))?;
            transcript
        }
    };
    if transcript.words.is_empty() {
        return Err(ToolError::with_details(
            "analysis_missing",
            format!("transcript for asset '{}' has no words", asset.id),
            json!({"asset_id": asset.id, "kind": "transcript"}),
        ));
    }
    let words_per_caption = opt_i64(options, "words_per_caption", 5).clamp(1, 12) as usize;
    let style = parse_style(options);
    let mut used: BTreeSet<String> = project
        .captions
        .iter()
        .map(|caption| caption.id.to_string())
        .collect();
    let mut ops = Vec::new();
    for chunk in transcript.words.chunks(words_per_caption) {
        let start = chunk[0].start_ticks;
        let mut end = chunk[chunk.len() - 1].end_ticks;
        if end <= start {
            end = start + 1;
        }
        let mut index = used.len() + 1;
        let caption_id = loop {
            let candidate = format!("cap-recipe-{}", index);
            if used.insert(candidate.clone()) {
                break candidate;
            }
            index += 1;
        };
        let text = chunk
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let mut caption = Caption::new(
            CaptionId::new(caption_id),
            text,
            TimeRange::new(Tick(start), Tick(end))
                .map_err(|err| ToolError::invalid(format!("invalid caption range: {err}")))?,
        )
        .map_err(|err| ToolError::invalid(format!("invalid caption: {err}")))?;
        caption.style = style.clone();
        ops.push(Op::AddCaption { caption });
    }
    let count = ops.len();
    let words = transcript.words.len();
    Ok(RecipePlan {
        recipe: "caption".into(),
        batches: vec![RecipeBatch {
            intent: format!("caption: add {count} caption cue(s) from transcript"),
            ops,
        }],
        warnings: Vec::new(),
        summary: format!("added {count} caption cue(s) from {words} word(s)"),
        render_args: None,
        qc: false,
    })
}

/// Cover scale and clamped focus translation for a source frame in a target
/// canvas. Focus values are clamped so the frame always covers the canvas
/// (no black edges) and translate values are in output canvas pixels.
#[must_use]
pub fn cover_transform(
    src_w: f64,
    src_h: f64,
    target_w: f64,
    target_h: f64,
    focus_x: f64,
    focus_y: f64,
    explicit_scale: Option<f64>,
) -> (f64, f64, f64) {
    let cover = (target_w / src_w).max(target_h / src_h);
    let scale = explicit_scale.unwrap_or(cover).max(0.0001);
    let scaled_w = src_w * scale;
    let scaled_h = src_h * scale;
    let visible_x = (target_w / scaled_w).clamp(0.0, 1.0);
    let visible_y = (target_h / scaled_h).clamp(0.0, 1.0);
    let clamp_focus = |focus: f64, visible: f64| -> f64 {
        let half = visible * 0.5;
        focus.clamp(0.5 - half, 0.5 + half)
    };
    let fx = clamp_focus(focus_x.clamp(0.0, 1.0), visible_x);
    let fy = clamp_focus(focus_y.clamp(0.0, 1.0), visible_y);
    let translate_x = (0.5 - fx) * scaled_w;
    let translate_y = (0.5 - fy) * scaled_h;
    (scale, translate_x, translate_y)
}

fn src_dimensions(project: &Project, clip: &Clip) -> (f64, f64) {
    clip.asset_id
        .as_ref()
        .and_then(|id| project.asset(id))
        .and_then(|asset| match (asset.width, asset.height) {
            (Some(width), Some(height)) if width > 0 && height > 0 => {
                Some((f64::from(width), f64::from(height)))
            }
            _ => None,
        })
        .unwrap_or((1920.0, 1080.0))
}

fn plan_vertical_reframe(
    session: &Arc<ProjectSession>,
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let target_w = f64::from(sequence.resolution.width.max(1));
    let target_h = f64::from(sequence.resolution.height.max(1));
    let base_focus_x = opt_f64(options, "focus_x", 0.5);
    let base_focus_y = opt_f64(options, "focus_y", 0.5);
    let explicit_scale = options
        .get("scale")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0);
    let option_keyframes = options
        .get("keyframes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let option_subjects = options
        .get("subjects")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut ops = Vec::new();
    let mut warnings = Vec::new();
    let mut clip_count = 0usize;
    let mut keyframe_count = 0usize;
    for track in sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
    {
        for clip in &track.clips {
            if clip.regen_locked {
                warnings.push(format!(
                    "clip '{}' is regeneration-locked; skipped",
                    clip.id
                ));
                continue;
            }
            let (src_w, src_h) = src_dimensions(project, clip);
            let (scale, translate_x, translate_y) = cover_transform(
                src_w,
                src_h,
                target_w,
                target_h,
                base_focus_x,
                base_focus_y,
                explicit_scale,
            );
            let effect_id = next_numbered_id(
                clip.effects.iter().map(|effect| effect.id.to_string()),
                "fx-",
            );
            let mut effect = Effect::new(EffectId::new(effect_id), "transform");
            effect.params.insert("scale".into(), json!(round4(scale)));
            effect
                .params
                .insert("translate_x".into(), json!(round4(translate_x)));
            effect
                .params
                .insert("translate_y".into(), json!(round4(translate_y)));
            ops.push(Op::AddEffect {
                track_id: track.id.clone(),
                clip_id: clip.id.clone(),
                effect,
            });
            clip_count += 1;

            // Manual keyframes or stored subject hints drive translate_x/y.
            let mut hints: Vec<(i64, f64, f64)> = Vec::new();
            for keyframe in &option_keyframes {
                let time = keyframe
                    .get("time_ticks")
                    .and_then(Value::as_i64)
                    .or_else(|| {
                        keyframe
                            .get("time")
                            .and_then(|value| {
                                parse_tick_value(value, crate::util::frame_rate(project)).ok()
                            })
                            .map(|tick| tick.get())
                    })
                    .unwrap_or(0);
                let focus_x = keyframe
                    .get("focus_x")
                    .and_then(Value::as_f64)
                    .unwrap_or(base_focus_x);
                let focus_y = keyframe
                    .get("focus_y")
                    .and_then(Value::as_f64)
                    .unwrap_or(base_focus_y);
                hints.push((time.clamp(0, clip.duration.get()), focus_x, focus_y));
            }
            if hints.is_empty() {
                let mut stored = option_subjects.clone();
                if stored.is_empty() {
                    if let Some(asset_id) = &clip.asset_id {
                        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
                        if let Ok(Some(AnalysisData::Subjects(subjects))) =
                            index.get_typed(asset_id.as_str(), "subjects")
                        {
                            if let Ok(values) = serde_json::to_value(subjects.hints) {
                                if let Some(array) = values.as_array() {
                                    stored = array.clone();
                                }
                            }
                        }
                    }
                }
                for hint in overhead_subject_hints(&stored, clip) {
                    hints.push(hint);
                }
            }
            hints.sort_by_key(|(time, _, _)| *time);
            let mut used_kf: BTreeSet<String> = clip
                .keyframes
                .iter()
                .map(|keyframe| keyframe.id.to_string())
                .collect();
            for (time, focus_x, focus_y) in hints {
                let (_, tx, ty) = cover_transform(
                    src_w,
                    src_h,
                    target_w,
                    target_h,
                    focus_x,
                    focus_y,
                    explicit_scale,
                );
                for (property, value) in
                    [("transform.translate_x", tx), ("transform.translate_y", ty)]
                {
                    let mut index = used_kf.len() + 1;
                    let id = loop {
                        let candidate = format!("kf-{index}");
                        if used_kf.insert(candidate.clone()) {
                            break candidate;
                        }
                        index += 1;
                    };
                    ops.push(Op::AddKeyframe {
                        track_id: track.id.clone(),
                        clip_id: clip.id.clone(),
                        keyframe: Keyframe::new(
                            KeyframeId::new(id),
                            property,
                            Tick(time),
                            round4(value),
                        ),
                    });
                    keyframe_count += 1;
                }
            }
        }
    }
    if clip_count == 0 {
        return Err(ToolError::invalid(
            "vertical-reframe needs at least one video clip",
        ));
    }
    Ok(RecipePlan {
        recipe: "vertical-reframe".into(),
        batches: vec![RecipeBatch {
            intent: format!(
                "vertical-reframe: cover {target_w}x{target_h} on {clip_count} clip(s)"
            ),
            ops,
        }],
        warnings,
        summary: format!(
            "added cover transform to {clip_count} clip(s) for {}x{} output with {keyframe_count} crop keyframe(s)",
            target_w as u32, target_h as u32
        ),
        render_args: None,
        qc: false,
    })
}

fn overhead_subject_hints(hints: &[Value], clip: &Clip) -> Vec<(i64, f64, f64)> {
    let clip_start = clip.source_start.get();
    let clip_end = clip_start + clip.duration.get();
    let mut out = Vec::new();
    for hint in hints {
        let start = hint.get("start_ticks").and_then(Value::as_i64).unwrap_or(0);
        let end = hint.get("end_ticks").and_then(Value::as_i64).unwrap_or(0);
        let focus_x = hint.get("focus_x").and_then(Value::as_f64).unwrap_or(0.5);
        let focus_y = hint.get("focus_y").and_then(Value::as_f64).unwrap_or(0.5);
        let overlaps = end == 0 || start == 0 || (start < clip_end && end > clip_start);
        if !overlaps {
            continue;
        }
        let relative = (start - clip_start).clamp(0, clip.duration.get());
        out.push((relative, focus_x, focus_y));
    }
    out
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn plan_beat_sync(
    session: &Arc<ProjectSession>,
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let video_track = primary_track(project, TrackKind::Video)
        .ok_or_else(|| ToolError::invalid("project has no video track"))?;
    let max_splits = opt_i64(options, "max_splits", 8).clamp(1, 64) as usize;
    let bpm = opt_f64(options, "bpm", 120.0);
    let mut used = all_clip_ids(project);
    let mut ops = Vec::new();
    let mut warnings = Vec::new();
    for clip in &video_track.clips {
        if ops.len() >= max_splits {
            break;
        }
        if clip.regen_locked {
            warnings.push(format!(
                "clip '{}' is regeneration-locked; skipped",
                clip.id
            ));
            continue;
        }
        let asset_id = clip.asset_id.clone();
        let stored_beats = {
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            match asset_id
                .as_ref()
                .map(|id| index.get_typed(id.as_str(), "beats"))
                .transpose()
                .map_err(|err| ToolError::internal(format!("index error: {err}")))?
                .flatten()
            {
                Some(AnalysisData::Beats(beats)) => Some(beats),
                _ => None,
            }
        };
        let beats = match stored_beats {
            Some(beats) => beats,
            None => {
                let duration = asset_id.as_ref().and_then(|id| project.asset(id)).map_or(
                    clip.source_start + clip.duration,
                    |asset| {
                        if asset.duration > Tick::ZERO {
                            asset.duration
                        } else {
                            clip.source_start + clip.duration
                        }
                    },
                );
                let AnalysisData::Beats(beats) =
                    analyze_kind("beats", duration, Some(&json!({"bpm": bpm}))).map_err(|err| {
                        ToolError::internal(format!("beat analysis failed: {err}"))
                    })?
                else {
                    return Err(ToolError::internal("beat analysis returned wrong kind"));
                };
                if let Some(id) = &asset_id {
                    let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
                    index
                        .put_typed(id.as_str(), &AnalysisData::Beats(beats.clone()))
                        .map_err(|err| ToolError::internal(format!("cannot store beats: {err}")))?;
                }
                beats
            }
        };
        let source_start = clip.source_start.get();
        let source_end = source_start + clip.duration.get();
        let mut cuts: Vec<i64> = beats
            .beats_ticks
            .iter()
            .filter(|&&beat| beat > source_start && beat < source_end)
            .map(|beat| clip.start.get() + (beat - source_start))
            .filter(|&at| at > clip.start.get() && at < clip.end().get())
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut left_id = clip.id.to_string();
        for at in cuts {
            if ops.len() >= max_splits {
                break;
            }
            let right_id = allocate_derived_id(&mut used, clip.id.as_str());
            ops.push(Op::SplitClip {
                track_id: video_track.id.clone(),
                clip_id: ClipId::new(&left_id),
                at: Tick(at),
                right_clip_id: ClipId::new(right_id.clone()),
            });
            left_id = right_id;
        }
    }
    if ops.is_empty() {
        return Ok(RecipePlan {
            recipe: "beat-sync".into(),
            batches: Vec::new(),
            warnings: {
                let mut all = warnings;
                all.push("no beat positions fall inside video clips".into());
                all
            },
            summary: "no-op: no beat cuts".into(),
            render_args: None,
            qc: false,
        });
    }
    let count = ops.len();
    Ok(RecipePlan {
        recipe: "beat-sync".into(),
        batches: vec![RecipeBatch {
            intent: format!("beat-sync: split {count} cut(s) on the beat grid"),
            ops,
        }],
        warnings,
        summary: format!("split {count} cut(s) on the {bpm} BPM beat grid"),
        render_args: None,
        qc: false,
    })
}

fn plan_music_duck(
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let duck_db = opt_f64(options, "duck_db", -9.0);
    let fade_ms = opt_i64(options, "fade_ms", 300).clamp(0, 10_000);
    let mut used = all_clip_ids(project);
    let mut ops = Vec::new();
    let (track_id, clip) = if let Some(clip_id) = opt_str(options, "clip_id") {
        let mut found = None;
        for track in &sequence.tracks {
            if let Some(clip) = track.clips.iter().find(|clip| clip.id.as_str() == clip_id) {
                found = Some((track.id.clone(), clip.clone()));
                break;
            }
        }
        found.ok_or_else(|| ToolError::not_found(format!("clip '{clip_id}' not found")))?
    } else {
        let existing = sequence
            .tracks
            .iter()
            .filter(|track| track.kind == TrackKind::Audio)
            .find_map(|track| {
                track
                    .clips
                    .first()
                    .map(|clip| (track.id.clone(), clip.clone()))
            });
        if let Some(found) = existing {
            found
        } else {
            let audio_track = sequence
                .tracks
                .iter()
                .find(|track| track.kind == TrackKind::Audio)
                .ok_or_else(|| ToolError::invalid("project has no audio track"))?;
            let audio_asset = match opt_str(options, "asset_id")
                .or_else(|| opt_str(options, "asset"))
            {
                Some(key) => resolve_asset(project, &key)
                    .ok_or_else(|| ToolError::not_found(format!("asset '{key}' not found")))?,
                None => first_asset_of(project, AssetKind::Audio).ok_or_else(|| {
                    ToolError::invalid("music-duck needs an audio clip or an imported audio asset")
                })?,
            };
            let video_duration = sequence_duration(sequence);
            let asset_duration = if audio_asset.duration > Tick::ZERO {
                audio_asset.duration
            } else {
                Tick::from_seconds(10).map_err(|err| ToolError::internal(err.to_string()))?
            };
            let duration = if video_duration > Tick::ZERO {
                asset_duration.min(video_duration)
            } else {
                asset_duration
            };
            if duration <= Tick::ZERO {
                return Err(ToolError::invalid(
                    "music-duck clip duration must be positive",
                ));
            }
            let clip_id = allocate_clip_id(&mut used);
            let mut clip = Clip::new(
                ClipId::new(&clip_id),
                audio_asset.name.clone(),
                Tick::ZERO,
                duration,
            );
            clip.asset_id = Some(audio_asset.id.clone());
            let track_id = audio_track.id.clone();
            ops.push(Op::AddClip {
                track_id: track_id.clone(),
                clip: clip.clone(),
                overlap: OverlapPolicy::Reject,
            });
            (track_id, clip)
        }
    };
    let mut next_fx = 0u64;
    for effect in &clip.effects {
        if let Some(suffix) = effect.id.as_str().strip_prefix("fx-") {
            if let Ok(number) = suffix.parse::<u64>() {
                next_fx = next_fx.max(number);
            }
        }
    }
    let threshold_db = opt_f64(options, "threshold_db", -30.0);
    let attack_ms = opt_f64(options, "attack_ms", 40.0);
    let release_ms = opt_f64(options, "release_ms", 250.0);
    let gain_id = format!("fx-{}", next_fx + 1);
    let mut duck = Effect::new(EffectId::new(gain_id), "audio.duck");
    duck.params.insert("duck_db".into(), json!(duck_db));
    duck.params.insert("gain_db".into(), json!(duck_db));
    duck.params
        .insert("threshold_db".into(), json!(threshold_db));
    duck.params.insert("attack_ms".into(), json!(attack_ms));
    duck.params.insert("release_ms".into(), json!(release_ms));
    ops.push(Op::AddEffect {
        track_id: track_id.clone(),
        clip_id: clip.id.clone(),
        effect: duck,
    });
    if fade_ms > 0 {
        let fade_id = format!("fx-{}", next_fx + 2);
        let mut fades = Effect::new(EffectId::new(fade_id), "audio.fades");
        let fade_seconds = fade_ms as f64 / 1000.0;
        fades.params.insert("fade_in".into(), json!(fade_seconds));
        fades.params.insert("fade_out".into(), json!(fade_seconds));
        ops.push(Op::AddEffect {
            track_id,
            clip_id: clip.id.clone(),
            effect: fades,
        });
    }
    Ok(RecipePlan {
        recipe: "music-duck".into(),
        batches: vec![RecipeBatch {
            intent: format!("music-duck: duck '{}' by {duck_db} dB", clip.id),
            ops,
        }],
        warnings: Vec::new(),
        summary: format!("ducked music clip '{}' by {duck_db} dB", clip.id),
        render_args: None,
        qc: false,
    })
}

/// Build a JSON cut receipt for a `filler-cut` run with a pacing profile.
///
/// Returns `None` when no `pacing_profile` option is set or no stored
/// transcript exists for the target clip.
pub fn cut_receipt_for_options(
    session: &Arc<ProjectSession>,
    options: &Map<String, Value>,
) -> Result<Option<Value>, ToolError> {
    let Some(profile_value) = opt_str(options, "pacing_profile") else {
        return Ok(None);
    };
    let profile = profile_value
        .parse::<chamfer_index::pacing::PacingProfile>()
        .map_err(ToolError::invalid)?;
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let Some(sequence) = project.sequence() else {
        return Ok(None);
    };
    let clip = if let Some(clip_id) = opt_str(options, "clip_id") {
        sequence
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id.as_str() == clip_id)
    } else {
        sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Video)
            .and_then(|track| track.clips.first())
    };
    let Some(asset_id) = clip.and_then(|clip| clip.asset_id.clone()) else {
        return Ok(None);
    };
    let Some(duration) = project.asset(&asset_id).map(|asset| {
        if asset.duration > Tick::ZERO {
            asset.duration
        } else {
            Tick::from_seconds(10).unwrap_or(Tick::ZERO)
        }
    }) else {
        return Ok(None);
    };
    let stored = {
        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
        index
            .get_typed(asset_id.as_str(), "transcript")
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
    };
    let Some(AnalysisData::Transcript(transcript)) = stored else {
        return Ok(None);
    };
    let receipt = chamfer_index::pacing::plan_pacing_cuts(
        &transcript.words,
        FILLER_WORDS,
        duration,
        profile,
        None,
    );
    Ok(Some(receipt.to_json()))
}

fn plan_filler_cut(
    session: &Arc<ProjectSession>,
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let (track_id, clip) = if let Some(clip_id) = opt_str(options, "clip_id") {
        let mut found = None;
        for track in &sequence.tracks {
            if let Some(clip) = track.clips.iter().find(|clip| clip.id.as_str() == clip_id) {
                found = Some((track.id.clone(), clip.clone()));
                break;
            }
        }
        found.ok_or_else(|| ToolError::not_found(format!("clip '{clip_id}' not found")))?
    } else {
        let track = primary_track(project, TrackKind::Video)
            .ok_or_else(|| ToolError::invalid("project has no video track"))?;
        let clip = track
            .clips
            .first()
            .cloned()
            .ok_or_else(|| ToolError::invalid("filler-cut needs a clip on the video track"))?;
        (track.id.clone(), clip)
    };
    let asset_id = clip
        .asset_id
        .clone()
        .ok_or_else(|| ToolError::invalid("filler-cut target clip has no media asset"))?;
    let asset = project
        .asset(&asset_id)
        .ok_or_else(|| ToolError::not_found(format!("asset '{asset_id}' not found")))?;
    let duration = if asset.duration > Tick::ZERO {
        asset.duration
    } else {
        Tick::from_seconds(10).map_err(|err| ToolError::internal(err.to_string()))?
    };
    let stored = {
        let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
        index
            .get_typed(asset_id.as_str(), "transcript")
            .map_err(|err| ToolError::internal(format!("index error: {err}")))?
    };
    let transcript = match stored {
        Some(AnalysisData::Transcript(transcript)) if !transcript.words.is_empty() => transcript,
        _ => {
            let text = opt_str(options, "text").or_else(|| opt_str(options, "transcript_text"));
            let Some(text) = text else {
                return Err(ToolError::with_details(
                    "analysis_missing",
                    format!("filler-cut needs a transcript for asset '{asset_id}'"),
                    json!({"asset_id": asset_id, "kind": "transcript"}),
                ));
            };
            let transcript = transcript_from_text(&text, Tick::ZERO, duration);
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .put_typed(
                    asset_id.as_str(),
                    &AnalysisData::Transcript(transcript.clone()),
                )
                .map_err(|err| ToolError::internal(format!("cannot store transcript: {err}")))?;
            transcript
        }
    };
    let pacing_profile = match opt_str(options, "pacing_profile") {
        Some(value) => Some(
            value
                .parse::<chamfer_index::pacing::PacingProfile>()
                .map_err(ToolError::invalid)?,
        ),
        None => None,
    };
    let absolute_ranges: Vec<(i64, i64)> = match pacing_profile {
        Some(profile) => chamfer_index::pacing::plan_pacing_cuts(
            &transcript.words,
            FILLER_WORDS,
            duration,
            profile,
            None,
        )
        .removed_ranges
        .into_iter()
        .map(|cut| (cut.start_ticks, cut.end_ticks))
        .collect(),
        None => filler_ranges_from_words(&transcript.words, FILLER_WORDS, duration)
            .ranges
            .into_iter()
            .map(|range| (range.start_ticks, range.end_ticks))
            .collect(),
    };
    let source_start = clip.source_start.get();
    let source_end = source_start + clip.duration.get();
    let mut merged: Vec<(i64, i64)> = absolute_ranges
        .into_iter()
        .filter_map(|(range_start, range_end)| {
            let start = range_start.max(source_start) - source_start;
            let end = range_end.min(source_end) - source_start;
            (end > start).then_some((start, end))
        })
        .collect();
    merged.sort_unstable();
    let mut merged_ranges: Vec<(i64, i64)> = Vec::new();
    for (start, end) in merged {
        if let Some(last) = merged_ranges.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged_ranges.push((start, end));
    }
    if merged_ranges.is_empty() {
        return Ok(RecipePlan {
            recipe: "filler-cut".into(),
            batches: Vec::new(),
            warnings: vec![format!(
                "no filler words found inside clip '{}'; nothing cut",
                clip.id
            )],
            summary: "no-op: no filler words detected".into(),
            render_args: None,
            qc: false,
        });
    }
    let duration_ticks = clip.duration.get();
    let mut kept: Vec<(i64, i64)> = Vec::new();
    let mut cursor = 0i64;
    for (start, end) in &merged_ranges {
        if *start > cursor {
            kept.push((cursor, *start));
        }
        cursor = cursor.max(*end);
    }
    if cursor < duration_ticks {
        kept.push((cursor, duration_ticks));
    }
    if kept.is_empty() {
        return Err(ToolError::invalid(
            "filler-cut would remove the entire clip; refusing to delete all media",
        ));
    }
    let mut used = all_clip_ids(project);
    let mut ops = Vec::new();
    let (first_start, first_end) = kept[0];
    ops.push(Op::TrimClip {
        track_id: track_id.clone(),
        clip_id: clip.id.clone(),
        start: clip.start,
        duration: Tick(first_end - first_start),
        source_start: clip.source_start + Tick(first_start),
    });
    let mut timeline_cursor = clip.start + Tick(first_end - first_start);
    for (start, end) in kept.iter().skip(1) {
        let new_id = allocate_clip_id(&mut used);
        let mut new_clip = clip.clone();
        new_clip.id = ClipId::new(new_id);
        new_clip.start = timeline_cursor;
        new_clip.duration = Tick(end - start);
        new_clip.source_start = clip.source_start + Tick(*start);
        new_clip.keyframes.clear();
        timeline_cursor += new_clip.duration;
        ops.push(Op::AddClip {
            track_id: track_id.clone(),
            clip: new_clip,
            overlap: OverlapPolicy::Reject,
        });
    }
    let removed = (duration_ticks - kept.iter().map(|(s, e)| e - s).sum::<i64>()).max(0);
    Ok(RecipePlan {
        recipe: "filler-cut".into(),
        batches: vec![RecipeBatch {
            intent: format!(
                "filler-cut: remove {} filler gap(s) from {}",
                merged_ranges.len(),
                clip.id
            ),
            ops,
        }],
        warnings: Vec::new(),
        summary: format!(
            "removed {} filler word gap(s) ({} ticks) from clip '{}'",
            merged_ranges.len(),
            removed,
            clip.id
        ),
        render_args: None,
        qc: false,
    })
}

fn plan_shortform(
    session: &Arc<ProjectSession>,
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let video_asset = match opt_str(options, "video_asset_id")
        .or_else(|| opt_str(options, "video_asset"))
        .or_else(|| opt_str(options, "asset_id"))
        .or_else(|| opt_str(options, "asset"))
    {
        Some(key) => resolve_asset(project, &key)
            .ok_or_else(|| ToolError::not_found(format!("asset '{key}' not found")))?,
        None => first_asset_of(project, AssetKind::Video)
            .or_else(|| project.assets.first())
            .ok_or_else(|| {
                ToolError::invalid(
                    "shortform needs an imported video asset; call media_import first",
                )
            })?,
    };
    let requested = opt_tick(options, &["duration", "max_duration"], project)?
        .unwrap_or(Tick::from_seconds(60).map_err(|err| ToolError::internal(err.to_string()))?);
    let available = if video_asset.duration > Tick::ZERO {
        video_asset.duration
    } else {
        requested
    };
    let duration = requested.min(available);
    if duration <= Tick::ZERO {
        return Err(ToolError::invalid("shortform duration must be positive"));
    }
    let source_start =
        opt_tick(options, &["source_start", "source_start_ticks"], project)?.unwrap_or(Tick::ZERO);
    let mut used = all_clip_ids(project);
    let mut warnings = Vec::new();
    let mut ops: Vec<Op> = Vec::new();
    let video_track_id = sequence
        .tracks
        .iter()
        .find(|track| track.kind == TrackKind::Video)
        .ok_or_else(|| ToolError::invalid("project has no video track"))?
        .id
        .clone();
    let existing_video = sequence
        .tracks
        .iter()
        .find(|track| track.kind == TrackKind::Video)
        .and_then(|track| track.clips.first().cloned());
    let video_clip = if let Some(clip) = existing_video {
        warnings.push(format!(
            "video track already has clip '{}'; shortform kept it",
            clip.id
        ));
        clip
    } else {
        let clip_id = allocate_clip_id(&mut used);
        let mut clip = Clip::new(
            ClipId::new(&clip_id),
            video_asset.name.clone(),
            Tick::ZERO,
            duration,
        );
        clip.asset_id = Some(video_asset.id.clone());
        clip.source_start = source_start;
        ops.push(Op::AddClip {
            track_id: video_track_id.clone(),
            clip: clip.clone(),
            overlap: OverlapPolicy::Reject,
        });
        clip
    };
    let audio_tracks: Vec<&Track> = sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .collect();

    // Dialogue / voice bus from the video asset (first audio track).
    let voice_asset_id = opt_str(options, "voice_asset_id")
        .or_else(|| opt_str(options, "voice_asset"))
        .and_then(|key| resolve_asset(project, &key).map(|asset| asset.id.clone()))
        .unwrap_or_else(|| video_asset.id.clone());
    let voice_asset = project
        .asset(&voice_asset_id)
        .ok_or_else(|| ToolError::not_found(format!("asset '{voice_asset_id}' not found")))?;
    let voice_enabled = options
        .get("voice")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if voice_enabled {
        if let Some(track) = audio_tracks.first() {
            if track.clips.is_empty() {
                let voice_duration = if voice_asset.duration > Tick::ZERO {
                    duration.min(voice_asset.duration - source_start)
                } else {
                    duration
                };
                if voice_duration > Tick::ZERO {
                    let clip_id = allocate_clip_id(&mut used);
                    let mut clip = Clip::new(
                        ClipId::new(&clip_id),
                        voice_asset.name.clone(),
                        Tick::ZERO,
                        voice_duration,
                    );
                    clip.asset_id = Some(voice_asset.id.clone());
                    clip.source_start = source_start;
                    ops.push(Op::AddClip {
                        track_id: track.id.clone(),
                        clip,
                        overlap: OverlapPolicy::Reject,
                    });
                }
            } else {
                warnings.push(format!(
                    "audio track '{}' already has clips; shortform kept voice bus unchanged",
                    track.id
                ));
            }
        }
    }

    // Music bus on a second audio track with sidechain ducking + fades.
    let music_asset = match opt_str(options, "music_asset_id")
        .or_else(|| opt_str(options, "music_asset"))
        .or_else(|| opt_str(options, "audio_asset_id"))
        .or_else(|| opt_str(options, "audio_asset"))
    {
        Some(key) => Some(
            resolve_asset(project, &key)
                .ok_or_else(|| ToolError::not_found(format!("asset '{key}' not found")))?,
        ),
        None => project
            .assets
            .iter()
            .find(|asset| asset.kind == AssetKind::Audio)
            .or_else(|| {
                project
                    .assets
                    .iter()
                    .find(|asset| asset.id != video_asset.id && asset.kind != AssetKind::Video)
            }),
    };
    let mut music_clip_count = 0usize;
    if let Some(music_asset) = music_asset {
        let music_track_id = if let Some(second) = audio_tracks.get(1) {
            second.id.clone()
        } else {
            let existing_ids: BTreeSet<String> = sequence
                .tracks
                .iter()
                .map(|track| track.id.to_string())
                .collect();
            let mut number = 2u64;
            let track_id = loop {
                let candidate = format!("A{number}");
                if !existing_ids.contains(&candidate) {
                    break candidate;
                }
                number += 1;
            };
            ops.push(Op::AddTrack {
                track: Track::new(
                    chamfer_model::TrackId::new(track_id.clone()),
                    track_id.clone(),
                    TrackKind::Audio,
                ),
            });
            chamfer_model::TrackId::new(track_id)
        };
        let track_has_clips = sequence
            .tracks
            .iter()
            .find(|track| track.id == music_track_id)
            .is_some_and(|track| !track.clips.is_empty());
        if track_has_clips {
            warnings.push(format!(
                "music track '{music_track_id}' already has clips; shortform kept it"
            ));
        } else {
            let music_duration = if music_asset.duration > Tick::ZERO {
                duration.min(music_asset.duration)
            } else {
                duration
            };
            if music_duration > Tick::ZERO {
                let clip_id = allocate_clip_id(&mut used);
                let mut clip = Clip::new(
                    ClipId::new(&clip_id),
                    music_asset.name.clone(),
                    Tick::ZERO,
                    music_duration,
                );
                clip.asset_id = Some(music_asset.id.clone());
                let duck_db = opt_f64(options, "duck_db", -12.0);
                let fade_ms = opt_i64(options, "fade_ms", 300).clamp(0, 10_000);
                let fade_seconds = fade_ms as f64 / 1000.0;
                ops.push(Op::AddClip {
                    track_id: music_track_id.clone(),
                    clip: clip.clone(),
                    overlap: OverlapPolicy::Reject,
                });
                let mut duck = Effect::new(EffectId::new("fx-1"), "audio.duck");
                duck.params.insert("duck_db".into(), json!(duck_db));
                duck.params.insert(
                    "threshold_db".into(),
                    json!(opt_f64(options, "threshold_db", -30.0)),
                );
                duck.params.insert(
                    "attack_ms".into(),
                    json!(opt_f64(options, "attack_ms", 40.0)),
                );
                duck.params.insert(
                    "release_ms".into(),
                    json!(opt_f64(options, "release_ms", 250.0)),
                );
                ops.push(Op::AddEffect {
                    track_id: music_track_id.clone(),
                    clip_id: clip.id.clone(),
                    effect: duck,
                });
                if fade_seconds > 0.0 {
                    let mut fades = Effect::new(EffectId::new("fx-2"), "audio.fades");
                    fades.params.insert("fade_in".into(), json!(fade_seconds));
                    fades.params.insert("fade_out".into(), json!(fade_seconds));
                    ops.push(Op::AddEffect {
                        track_id: music_track_id,
                        clip_id: clip.id.clone(),
                        effect: fades,
                    });
                }
                music_clip_count += 1;
            }
        }
    }

    // Vertical reframe on the video clip.
    let vertical = options
        .get("vertical")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if vertical && video_clip.regen_locked {
        warnings.push(format!(
            "clip '{}' is regeneration-locked; kept its effects unchanged",
            video_clip.id
        ));
    } else if vertical {
        let target_w = f64::from(sequence.resolution.width.max(1));
        let target_h = f64::from(sequence.resolution.height.max(1));
        let (src_w, src_h) = src_dimensions(project, &video_clip);
        let (scale, tx, ty) = cover_transform(
            src_w,
            src_h,
            target_w,
            target_h,
            opt_f64(options, "focus_x", 0.5),
            opt_f64(options, "focus_y", 0.5),
            None,
        );
        let effect_id = next_numbered_id(
            video_clip
                .effects
                .iter()
                .map(|effect| effect.id.to_string()),
            "fx-",
        );
        let mut transform = Effect::new(EffectId::new(effect_id), "transform");
        transform
            .params
            .insert("scale".into(), json!(round4(scale)));
        transform
            .params
            .insert("translate_x".into(), json!(round4(tx)));
        transform
            .params
            .insert("translate_y".into(), json!(round4(ty)));
        ops.push(Op::AddEffect {
            track_id: video_track_id.clone(),
            clip_id: video_clip.id.clone(),
            effect: transform,
        });
    }

    // Captions from the stored transcript, text hint, or brief.
    let captions_enabled = options
        .get("captions")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mut caption_count = 0usize;
    if captions_enabled && project.captions.is_empty() {
        let stored = {
            let index = session.index.lock().unwrap_or_else(|err| err.into_inner());
            index
                .get_typed(video_asset.id.as_str(), "transcript")
                .map_err(|err| ToolError::internal(format!("index error: {err}")))?
        };
        let transcript: Option<Transcript> = match stored {
            Some(AnalysisData::Transcript(transcript)) if !transcript.words.is_empty() => {
                Some(transcript)
            }
            _ => opt_str(options, "text")
                .or_else(|| opt_str(options, "transcript_text"))
                .or_else(|| opt_str(options, "brief"))
                .map(|text| {
                    let text = brief_with_project_context(project, &text);
                    transcript_from_text(&text, Tick::ZERO, duration)
                }),
        };
        match transcript {
            Some(transcript) if !transcript.words.is_empty() => {
                let words_per_caption = opt_i64(options, "words_per_caption", 5).clamp(1, 12) as usize;
                let style = parse_style(options);
                let mut used_caption_ids: BTreeSet<String> = project
                    .captions
                    .iter()
                    .map(|caption| caption.id.to_string())
                    .collect();
                for chunk in transcript.words.chunks(words_per_caption) {
                    let start = chunk[0].start_ticks;
                    let mut end = chunk[chunk.len() - 1].end_ticks;
                    if end <= start {
                        end = start + 1;
                    }
                    let mut index = used_caption_ids.len() + 1;
                    let caption_id = loop {
                        let candidate = format!("cap-{index}");
                        if used_caption_ids.insert(candidate.clone()) {
                            break candidate;
                        }
                        index += 1;
                    };
                    let mut caption = Caption::new(
                        CaptionId::new(caption_id),
                        chunk
                            .iter()
                            .map(|word| word.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                        TimeRange::new(Tick(start), Tick(end))
                            .map_err(|err| ToolError::invalid(format!("invalid caption range: {err}")))?,
                    )
                    .map_err(|err| ToolError::invalid(format!("invalid caption: {err}")))?;
                    caption.style = style.clone();
                    ops.push(Op::AddCaption { caption });
                    caption_count += 1;
                }
            }
            _ => warnings.push(
                "no transcript or text hint found; shortform added no captions (run analysis_start with text or whisper first)".into(),
            ),
        }
    } else if captions_enabled {
        warnings.push("project already has captions; shortform kept them".into());
    }

    let seconds = duration.as_seconds_f64();
    let mut render_args = Map::new();
    if let Some(output) = opt_str(options, "output") {
        render_args.insert("output".into(), Value::String(output));
        for key in ["crf", "preset", "chunk_frames"] {
            if let Some(value) = options.get(key) {
                render_args.insert(key.to_owned(), value.clone());
            }
        }
        render_args.insert(
            "target_lufs".into(),
            json!(opt_f64(options, "target_lufs", -14.0)),
        );
        render_args.insert(
            "true_peak_db".into(),
            json!(opt_f64(options, "true_peak_db", -1.0)),
        );
    }
    let summary = format!(
        "assembled {:.1}s shortform cut from '{}' with {} caption(s), {} music track(s), vertical={}",
        seconds, video_asset.id, caption_count, music_clip_count, vertical
    );
    Ok(RecipePlan {
        recipe: "shortform".into(),
        batches: vec![RecipeBatch {
            intent: format!("shortform: {summary}"),
            ops,
        }],
        warnings,
        summary,
        render_args: (!render_args.is_empty()).then_some(render_args),
        qc: false,
    })
}

fn plan_qc_deliver(options: &Map<String, Value>) -> Result<RecipePlan, ToolError> {
    let mut render_args = Map::new();
    if let Some(output) = opt_str(options, "output") {
        render_args.insert("output".into(), Value::String(output));
        for key in [
            "crf",
            "chunk_frames",
            "preset",
            "start_ticks",
            "end_ticks",
            "start",
            "end",
            "target_lufs",
            "true_peak_db",
        ] {
            if let Some(value) = options.get(key) {
                render_args.insert(key.to_owned(), value.clone());
            }
        }
    }
    Ok(RecipePlan {
        recipe: "qc-deliver".into(),
        batches: Vec::new(),
        warnings: Vec::new(),
        summary: if render_args.is_empty() {
            "ran QC report".into()
        } else {
            "ran QC and queued export".into()
        },
        render_args: (!render_args.is_empty()).then_some(render_args),
        qc: true,
    })
}

fn plan_directing(
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let camera = opt_str(options, "camera");
    let mood = opt_str(options, "mood");
    let text = opt_str(options, "text").or_else(|| opt_str(options, "title"));
    if camera.is_none() && mood.is_none() && text.is_none() {
        return Err(ToolError::invalid(
            "directing needs at least one of: camera, mood, text",
        ));
    }
    let text_preset = opt_str(options, "text_preset").unwrap_or_else(|| "lower-third".into());
    let mut used_captions: BTreeSet<String> = project
        .captions
        .iter()
        .map(|caption| caption.id.to_string())
        .collect();
    let mut brand_overrides = Params::new();
    if let Some(kit) = &project.brand_kit {
        if let Some(preset) = &kit.caption_style {
            brand_overrides.insert("preset".into(), json!(preset));
        }
        for (key, value) in &kit.params {
            if matches!(
                key.as_str(),
                "color"
                    | "outline_color"
                    | "highlight_bg"
                    | "highlight_fg"
                    | "font_size_fraction"
                    | "font_size"
                    | "align"
                    | "position"
                    | "shadow"
                    | "bold"
                    | "outline_width"
                    | "max_width_fraction"
            ) {
                brand_overrides.insert(key.clone(), value.clone());
            }
        }
    }
    let brand_overrides = (!brand_overrides.is_empty()).then_some(&brand_overrides);
    let mut ops = Vec::new();
    let mut warnings = Vec::new();
    let mut applied = 0usize;
    let mut text_placed = false;
    for track in sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
    {
        for clip in &track.clips {
            if clip.regen_locked {
                warnings.push(format!(
                    "clip '{}' is regeneration-locked; skipped",
                    clip.id
                ));
                continue;
            }
            let mut preset_options = Map::new();
            if let Some(camera) = &camera {
                preset_options.insert("camera".into(), json!(camera));
            }
            if let Some(mood) = &mood {
                preset_options.insert("mood".into(), json!(mood));
            }
            preset_options.insert("text_preset".into(), json!(text_preset));
            let caption = if !text_placed {
                if let Some(text) = &text {
                    let mut index = used_captions.len() + 1;
                    let id = loop {
                        let candidate = format!("cap-{index}");
                        if used_captions.insert(candidate.clone()) {
                            break candidate;
                        }
                        index += 1;
                    };
                    text_placed = true;
                    Some((CaptionId::new(id), text.as_str()))
                } else {
                    None
                }
            } else {
                None
            };
            let (caption_id, caption_text) = match caption {
                Some((id, text)) => (Some(id), Some(text)),
                None => (None, None),
            };
            let clip_ops = crate::directing::preset_ops(
                &track.id,
                clip,
                &preset_options,
                caption_id,
                caption_text,
                brand_overrides,
            )?;
            if !clip_ops.is_empty() {
                applied += 1;
                ops.extend(clip_ops);
            }
        }
    }
    if ops.is_empty() {
        return Ok(RecipePlan {
            recipe: "directing".into(),
            batches: Vec::new(),
            warnings,
            summary: "no-op: no unlocked video clips to direct".into(),
            render_args: None,
            qc: false,
        });
    }
    let summary = format!(
        "applied directing presets to {applied} clip(s) (style: {})",
        crate::directing::STYLE_NAME
    );
    Ok(RecipePlan {
        recipe: "directing".into(),
        batches: vec![RecipeBatch {
            intent: format!("directing: {summary}"),
            ops,
        }],
        warnings,
        summary,
        render_args: None,
        qc: false,
    })
}

/// Resolve the render arguments for the `cover` recipe.
pub fn cover_render_args(
    session: &Arc<ProjectSession>,
    options: &Map<String, Value>,
) -> Result<Map<String, Value>, ToolError> {
    let project = session
        .bundle
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .project()
        .clone();
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let duration = sequence_duration(sequence);
    if duration <= Tick::ZERO {
        return Err(ToolError::invalid("sequence has no clips to render"));
    }
    let time = match opt_tick(options, &["time_ticks", "time", "at"], &project)? {
        Some(tick) => tick,
        None => Tick(duration.get() / 2),
    };
    if time < Tick::ZERO || time >= duration {
        return Err(ToolError::invalid(format!(
            "cover time {} is outside [0, {})",
            time.get(),
            duration.get()
        )));
    }
    let mut args = Map::new();
    args.insert("time_ticks".into(), json!(time.get()));
    for key in ["width", "height"] {
        if let Some(value) = options.get(key) {
            args.insert(key.to_owned(), value.clone());
        }
    }
    Ok(args)
}

fn plan_cover(
    session: &Arc<ProjectSession>,
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let args = cover_render_args(session, options)?;
    let time_ticks = args.get("time_ticks").and_then(Value::as_i64).unwrap_or(0);
    let mut ops = Vec::new();
    let mut warnings = Vec::new();
    if let Some(text) = opt_str(options, "text") {
        let sequence = project
            .sequence()
            .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
        let duration = sequence_duration(sequence);
        let start = Tick(time_ticks.max(0).min(duration.get()));
        let end = Tick(
            (start.get() + Tick::from_seconds(1).unwrap_or(Tick::ZERO).get()).min(duration.get()),
        );
        if end > start {
            let used: BTreeSet<String> = project
                .captions
                .iter()
                .map(|caption| caption.id.to_string())
                .collect();
            let mut index = used.len() + 1;
            let id = loop {
                let candidate = format!("cap-{index}");
                if !used.contains(&candidate) {
                    break candidate;
                }
                index += 1;
            };
            let preset = opt_str(options, "text_preset").unwrap_or_else(|| "title-card".into());
            let range = TimeRange::new(start, end)
                .map_err(|err| ToolError::invalid(format!("invalid cover text range: {err}")))?;
            ops.extend(crate::directing::text_preset_ops(
                &preset,
                &text,
                range,
                CaptionId::new(id),
                None,
            )?);
        } else {
            warnings.push("cover text was skipped: no room at the chosen time".into());
        }
    }
    Ok(RecipePlan {
        recipe: "cover".into(),
        batches: if ops.is_empty() {
            Vec::new()
        } else {
            vec![RecipeBatch {
                intent: format!("cover: add text preset for the still at tick {time_ticks}"),
                ops,
            }]
        },
        warnings,
        summary: format!("cover still at tick {time_ticks}"),
        render_args: None,
        qc: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_model::{FutureRuleId, ReviewNoteId};

    #[test]
    fn brief_includes_open_notes_and_active_rules_only() {
        let mut project = Project::new("BriefTest");
        project.review_notes.push(ReviewNote {
            id: ReviewNoteId::new("note-1"),
            author: "Alex".into(),
            text: "Trim the intro".into(),
            at: None,
            clip_id: None,
            resolved: false,
            resolution: None,
        });
        project.review_notes.push(ReviewNote {
            id: ReviewNoteId::new("note-2"),
            author: "Alex".into(),
            text: "Old resolved note".into(),
            at: None,
            clip_id: None,
            resolved: true,
            resolution: Some("done".into()),
        });
        project.future_rules.push(FutureRule {
            id: FutureRuleId::new("rule-1"),
            text: "Keep captions short".into(),
            active: true,
        });
        project.future_rules.push(FutureRule {
            id: FutureRuleId::new("rule-2"),
            text: "Inactive rule".into(),
            active: false,
        });
        let brief = brief_with_project_context(&project, "Make a hook");
        assert!(brief.starts_with("Make a hook"));
        assert!(brief.contains("[note-1] Trim the intro"), "{brief}");
        assert!(!brief.contains("Old resolved note"), "{brief}");
        assert!(brief.contains("[rule-1] Keep captions short"), "{brief}");
        assert!(!brief.contains("Inactive rule"), "{brief}");
        assert_eq!(brief_with_project_context(&Project::new("Empty"), "  "), "");
    }
}
