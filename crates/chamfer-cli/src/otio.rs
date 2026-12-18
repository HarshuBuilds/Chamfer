//! OpenTimelineIO (OTIO) JSON export and a small validator/parser used for
//! fixture round-trip tests. OTIO uses floating-point rational-time values at
//! the interchange boundary; model time remains exact ticks.

use chamfer_model::{Asset, Clip, Project, Sequence, TrackKind};
use chamfer_time::{FrameRate, Tick};
use serde_json::{json, Value};
use thiserror::Error;

/// Errors from OTIO export/parse.
#[derive(Debug, Error)]
pub enum OtioError {
    #[error("invalid OTIO document: {0}")]
    Invalid(String),
    #[error(transparent)]
    Time(#[from] chamfer_time::TimeError),
}

/// Parsed clip from an OTIO timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedClip {
    pub name: String,
    pub clip_id: Option<String>,
    pub start_frame: i64,
    pub duration_frames: i64,
    pub source_start_frame: i64,
    pub media_url: Option<String>,
}

/// Parsed track from an OTIO timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedTrack {
    pub name: String,
    pub kind: String,
    pub clips: Vec<ParsedClip>,
    pub gap_count: usize,
}

/// Parsed summary of an OTIO timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedTimeline {
    pub name: String,
    pub tracks: Vec<ParsedTrack>,
}

fn rational_time(frames: i64, rate: FrameRate) -> Value {
    json!({
        "OTIO_SCHEMA": "RationalTime.1",
        "value": frames as f64,
        "rate": rate.as_f64(),
    })
}

fn time_range(start_frames: i64, duration_frames: i64, rate: FrameRate) -> Value {
    json!({
        "OTIO_SCHEMA": "TimeRange.1",
        "start_time": rational_time(start_frames, rate),
        "duration": rational_time(duration_frames, rate),
    })
}

fn frame_span(start: Tick, end: Tick, rate: FrameRate) -> i64 {
    let start_frame = rate.ticks_to_frame_rounded(start);
    let end_frame = rate.ticks_to_frame_rounded(end);
    (end_frame - start_frame).max(0)
}

fn asset_for_clip<'a>(project: &'a Project, clip: &Clip) -> Option<&'a Asset> {
    clip.asset_id
        .as_ref()
        .and_then(|asset_id| project.asset(asset_id))
}

fn export_track(project: &Project, rate: FrameRate, track: &chamfer_model::Track) -> Value {
    let mut children = Vec::new();
    let mut cursor = Tick::ZERO;
    let mut sorted: Vec<&Clip> = track.clips.iter().collect();
    sorted.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));

    for clip in sorted {
        if clip.start > cursor {
            let gap_duration = frame_span(cursor, clip.start, rate);
            if gap_duration > 0 {
                children.push(json!({
                    "OTIO_SCHEMA": "Gap.1",
                    "name": "",
                    "source_range": time_range(0, gap_duration, rate),
                }));
            }
        }
        let duration_frames = frame_span(clip.start, clip.end(), rate).max(1);
        let source_start_frames = rate.ticks_to_frame_rounded(clip.source_start);
        let media_reference = match asset_for_clip(project, clip) {
            Some(asset) => {
                let available_frames = frame_span(Tick::ZERO, asset.duration, rate);
                json!({
                    "OTIO_SCHEMA": "ExternalReference.1",
                    "target_url": asset.path,
                    "available_range": time_range(0, available_frames, rate),
                    "metadata": {
                        "chamfer": {
                            "asset_id": asset.id.as_str(),
                            "kind": asset.kind,
                        }
                    }
                })
            }
            None => json!({
                "OTIO_SCHEMA": "MissingReference.1",
                "metadata": {
                    "chamfer": {
                        "asset_id": Value::Null,
                    }
                }
            }),
        };
        children.push(json!({
            "OTIO_SCHEMA": "Clip.2",
            "name": clip.name,
            "source_range": time_range(source_start_frames, duration_frames, rate),
            "media_reference": media_reference,
            "metadata": {
                "chamfer": {
                    "clip_id": clip.id.as_str(),
                    "asset_id": clip.asset_id.as_ref().map(|id| id.as_str()),
                    "start_ticks": clip.start.get(),
                    "duration_ticks": clip.duration.get(),
                    "source_start_ticks": clip.source_start.get(),
                    "effect_count": clip.effects.len(),
                    "keyframe_count": clip.keyframes.len(),
                }
            }
        }));
        cursor = clip.end();
    }

    let kind = match track.kind {
        TrackKind::Video | TrackKind::Caption => "Video",
        TrackKind::Audio => "Audio",
    };
    json!({
        "OTIO_SCHEMA": "Track.1",
        "name": track.name,
        "kind": kind,
        "enabled": track.enabled,
        "children": children,
        "metadata": {
            "chamfer": {
                "track_id": track.id.as_str(),
                "track_kind": track.kind,
            }
        }
    })
}

/// Export a project sequence as an OTIO `Timeline.1` JSON value.
pub fn export_otio(project: &Project, sequence: &Sequence) -> Result<Value, OtioError> {
    let rate = sequence.frame_rate;
    let tracks: Vec<Value> = sequence
        .tracks
        .iter()
        .map(|track| export_track(project, rate, track))
        .collect();
    Ok(json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": project.name,
        "global_start_time": Value::Null,
        "metadata": {
            "chamfer": {
                "project_id": project.id.as_str(),
                "sequence_id": sequence.id.as_str(),
                "sequence_name": sequence.name,
                "frame_rate_num": rate.num,
                "frame_rate_den": rate.den,
                "width": sequence.resolution.width,
                "height": sequence.resolution.height,
                "duration_ticks": project.duration().get(),
            }
        },
        "tracks": {
            "OTIO_SCHEMA": "Stack.1",
            "name": "tracks",
            "children": tracks,
        }
    }))
}

fn schema_is(value: &Value, expected: &[&str]) -> bool {
    value
        .get("OTIO_SCHEMA")
        .and_then(Value::as_str)
        .is_some_and(|schema| expected.contains(&schema))
}

fn number_field(value: &Value, field: &str) -> Result<f64, OtioError> {
    value
        .get(field)
        .and_then(Value::as_f64)
        .ok_or_else(|| OtioError::Invalid(format!("missing numeric field '{field}'")))
}

fn parse_rational_time(value: &Value) -> Result<(f64, f64), OtioError> {
    if !schema_is(value, &["RationalTime.1", "RationalTime.0"]) {
        return Err(OtioError::Invalid("expected RationalTime schema".into()));
    }
    Ok((number_field(value, "value")?, number_field(value, "rate")?))
}

fn parse_time_range(value: &Value) -> Result<(f64, f64), OtioError> {
    if !schema_is(value, &["TimeRange.1", "TimeRange.0"]) {
        return Err(OtioError::Invalid("expected TimeRange schema".into()));
    }
    let start = value
        .get("start_time")
        .ok_or_else(|| OtioError::Invalid("TimeRange missing start_time".into()))?;
    let duration = value
        .get("duration")
        .ok_or_else(|| OtioError::Invalid("TimeRange missing duration".into()))?;
    let (start_value, _) = parse_rational_time(start)?;
    let (duration_value, _) = parse_rational_time(duration)?;
    Ok((start_value, duration_value))
}

/// Parse and validate an OTIO timeline JSON value into a comparison summary.
pub fn parse_otio(value: &Value) -> Result<ParsedTimeline, OtioError> {
    if !schema_is(value, &["Timeline.1"]) {
        return Err(OtioError::Invalid("expected Timeline.1".into()));
    }
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| OtioError::Invalid("timeline missing name".into()))?
        .to_owned();
    let tracks_value = value
        .get("tracks")
        .ok_or_else(|| OtioError::Invalid("timeline missing tracks".into()))?;
    if !schema_is(tracks_value, &["Stack.1"]) {
        return Err(OtioError::Invalid("tracks must be Stack.1".into()));
    }
    let children = tracks_value
        .get("children")
        .and_then(Value::as_array)
        .ok_or_else(|| OtioError::Invalid("stack missing children".into()))?;
    let mut tracks = Vec::new();
    for track_value in children {
        if !schema_is(track_value, &["Track.1"]) {
            return Err(OtioError::Invalid("stack child must be Track.1".into()));
        }
        let track_name = track_value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| OtioError::Invalid("track missing name".into()))?
            .to_owned();
        let kind = track_value
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| OtioError::Invalid("track missing kind".into()))?;
        if kind != "Video" && kind != "Audio" {
            return Err(OtioError::Invalid(format!(
                "track kind '{kind}' must be Video or Audio"
            )));
        }
        let children = track_value
            .get("children")
            .and_then(Value::as_array)
            .ok_or_else(|| OtioError::Invalid("track missing children".into()))?;
        let mut clips = Vec::new();
        let mut gap_count = 0usize;
        let mut cursor = 0i64;
        for child in children {
            if schema_is(child, &["Gap.1"]) {
                let range = child
                    .get("source_range")
                    .ok_or_else(|| OtioError::Invalid("gap missing source_range".into()))?;
                let (_, duration) = parse_time_range(range)?;
                cursor += duration.round() as i64;
                gap_count += 1;
            } else if schema_is(child, &["Clip.2", "Clip.1"]) {
                let clip_name = child
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| OtioError::Invalid("clip missing name".into()))?
                    .to_owned();
                let range = child
                    .get("source_range")
                    .ok_or_else(|| OtioError::Invalid("clip missing source_range".into()))?;
                let (source_start, duration) = parse_time_range(range)?;
                let duration_frames = duration.round() as i64;
                let media_url = child
                    .get("media_reference")
                    .filter(|media| schema_is(media, &["ExternalReference.1"]))
                    .and_then(|media| media.get("target_url"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let clip_id = child
                    .get("metadata")
                    .and_then(|meta| meta.get("chamfer"))
                    .and_then(|chamfer| chamfer.get("clip_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                clips.push(ParsedClip {
                    name: clip_name,
                    clip_id,
                    start_frame: cursor,
                    duration_frames,
                    source_start_frame: source_start.round() as i64,
                    media_url,
                });
                cursor += duration_frames;
            } else {
                return Err(OtioError::Invalid("track child must be Clip or Gap".into()));
            }
        }
        tracks.push(ParsedTrack {
            name: track_name,
            kind: kind.to_owned(),
            clips,
            gap_count,
        });
    }
    Ok(ParsedTimeline { name, tracks })
}

/// Validate that an exported value has the required OTIO entry fields.
pub fn validate_otio(value: &Value) -> Result<(), OtioError> {
    parse_otio(value)?;
    Ok(())
}
