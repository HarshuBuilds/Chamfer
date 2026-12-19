//! Built-in skill recipes (M2-10): deterministic plans of typed ops that run
//! through the same tool and op-bus path as agent edits.

use crate::error::ToolError;
use crate::session::ProjectSession;
use crate::util::{
    all_clip_ids, allocate_clip_id, allocate_derived_id, next_numbered_id, parse_tick_value,
    resolve_asset, sequence_duration,
};
use chamfer_index::{analyze_kind, AnalysisData};
use chamfer_model::{
    Asset, AssetKind, Caption, CaptionId, Clip, ClipId, Effect, EffectId, Params, Project,
    TrackKind,
};
use chamfer_ops::{Op, OverlapPolicy};
use chamfer_time::{Tick, TimeRange};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Built-in recipe names.
pub const RECIPES: &[&str] = &[
    "rough-cut",
    "silence-cut",
    "caption",
    "vertical-reframe",
    "beat-sync",
    "music-duck",
    "qc-deliver",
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
        "vertical-reframe" => plan_vertical_reframe(&project, options),
        "beat-sync" => plan_beat_sync(session, &project, options),
        "music-duck" => plan_music_duck(&project, options),
        "qc-deliver" => plan_qc_deliver(options),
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

fn plan_vertical_reframe(
    project: &Project,
    options: &Map<String, Value>,
) -> Result<RecipePlan, ToolError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| ToolError::invalid("project has no sequence"))?;
    let target_w = f64::from(sequence.resolution.width.max(1));
    let target_h = f64::from(sequence.resolution.height.max(1));
    let focus_x = opt_f64(options, "focus_x", 0.5).clamp(0.0, 1.0);
    let focus_y = opt_f64(options, "focus_y", 0.5).clamp(0.0, 1.0);
    let explicit_scale = options
        .get("scale")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0);
    let mut ops = Vec::new();
    let mut clip_count = 0usize;
    for track in sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
    {
        for clip in &track.clips {
            let (src_w, src_h) = clip
                .asset_id
                .as_ref()
                .and_then(|id| project.asset(id))
                .and_then(|asset| match (asset.width, asset.height) {
                    (Some(width), Some(height)) if width > 0 && height > 0 => {
                        Some((f64::from(width), f64::from(height)))
                    }
                    _ => None,
                })
                .unwrap_or((1920.0, 1080.0));
            let cover = (target_w / src_w).max(target_h / src_h);
            let scale = explicit_scale.unwrap_or(cover);
            let translate_x = if (focus_x - 0.5).abs() > f64::EPSILON {
                (0.5 - focus_x) * (scale - 1.0).max(0.0)
            } else {
                0.0
            };
            let translate_y = if (focus_y - 0.5).abs() > f64::EPSILON {
                (0.5 - focus_y) * (scale - 1.0).max(0.0)
            } else {
                0.0
            };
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
        warnings: Vec::new(),
        summary: format!(
            "added cover transform to {clip_count} clip(s) for {}x{} output",
            target_w as u32, target_h as u32
        ),
        render_args: None,
        qc: false,
    })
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
    for clip in &video_track.clips {
        if ops.len() >= max_splits {
            break;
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
            warnings: vec!["no beat positions fall inside video clips".into()],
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
        warnings: Vec::new(),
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
    let gain_id = format!("fx-{}", next_fx + 1);
    let mut gain = Effect::new(EffectId::new(gain_id), "audio.gain");
    gain.params.insert("gain_db".into(), json!(duck_db));
    ops.push(Op::AddEffect {
        track_id: track_id.clone(),
        clip_id: clip.id.clone(),
        effect: gain,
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
