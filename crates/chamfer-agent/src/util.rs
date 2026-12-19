//! Shared helpers for time parsing, id allocation, and timeline queries.

use crate::error::ToolError;
use chamfer_model::{Asset, AssetKind, Project, Sequence};
use chamfer_time::{FrameRate, Tick, Timecode, TICKS_PER_SECOND};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// End of the latest clip on a sequence.
#[must_use]
pub fn sequence_duration(sequence: &Sequence) -> Tick {
    sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .map(|clip| clip.end())
        .max()
        .unwrap_or(Tick::ZERO)
}

/// End of the latest clip in the primary sequence.
#[must_use]
pub fn project_duration(project: &Project) -> Tick {
    project.sequence().map_or(Tick::ZERO, duration_for_sequence)
}

#[must_use]
fn duration_for_sequence(sequence: &Sequence) -> Tick {
    sequence_duration(sequence)
}

/// Primary sequence frame rate (falls back to 30 fps).
#[must_use]
pub fn frame_rate(project: &Project) -> FrameRate {
    project
        .sequence()
        .map_or(FrameRate::FPS_30, |sequence| sequence.frame_rate)
}

/// All clip ids in the project.
#[must_use]
pub fn all_clip_ids(project: &Project) -> BTreeSet<String> {
    project
        .sequences
        .iter()
        .flat_map(|sequence| sequence.tracks.iter())
        .flat_map(|track| track.clips.iter())
        .map(|clip| clip.id.to_string())
        .collect()
}

/// Allocate the next free `clip-N` id.
#[must_use]
pub fn allocate_clip_id(used: &mut BTreeSet<String>) -> String {
    let mut max = 0u64;
    for id in used.iter() {
        if let Some(suffix) = id.strip_prefix("clip-") {
            if let Ok(number) = suffix.parse::<u64>() {
                max = max.max(number);
            }
        }
    }
    let mut next = max + 1;
    loop {
        let candidate = format!("clip-{next}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        next += 1;
    }
}

/// Allocate a unique id derived from `base` (`base-2`, `base-3`, ...).
#[must_use]
pub fn allocate_derived_id(used: &mut BTreeSet<String>, base: &str) -> String {
    let mut suffix = 2u64;
    loop {
        let candidate = format!("{base}-{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Allocate the next free `asset-N` id.
#[must_use]
pub fn next_asset_id(project: &Project) -> String {
    let used: BTreeSet<String> = project
        .assets
        .iter()
        .map(|asset| asset.id.to_string())
        .collect();
    let mut max = 0u64;
    for id in &used {
        if let Some(suffix) = id.strip_prefix("asset-") {
            if let Ok(number) = suffix.parse::<u64>() {
                max = max.max(number);
            }
        }
    }
    let mut next = max + 1;
    loop {
        let candidate = format!("asset-{next}");
        if !used.contains(&candidate) {
            return candidate;
        }
        next += 1;
    }
}

/// Next numbered id for a prefix (for example `fx-1`, `fx-2`).
#[must_use]
pub fn next_numbered_id(existing: impl Iterator<Item = String>, prefix: &str) -> String {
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

/// Guess an asset kind from a file extension.
#[must_use]
pub fn kind_from_path(path: &Path) -> AssetKind {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => AssetKind::Video,
        "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" => AssetKind::Audio,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" => AssetKind::Image,
        _ => AssetKind::Unknown,
    }
}

/// True when the path looks like supported media (used when expanding folders).
#[must_use]
pub fn is_media_path(path: &Path) -> bool {
    kind_from_path(path) != AssetKind::Unknown
}

/// Resolve an asset by id, name, or stored path.
#[must_use]
pub fn resolve_asset<'a>(project: &'a Project, key: &str) -> Option<&'a Asset> {
    project
        .find_asset(key)
        .or_else(|| project.assets.iter().find(|asset| asset.id.as_str() == key))
}

/// Parse a CLI-style time string into exact ticks.
pub fn parse_tick_text(input: &str, rate: FrameRate) -> Result<Tick, ToolError> {
    let text = input.trim();
    if text.is_empty() {
        return Err(ToolError::invalid("time value must not be empty"));
    }
    let tick = if text.contains(':') {
        Timecode::non_drop(rate)
            .parse(text)
            .map_err(|err| ToolError::invalid(format!("invalid timecode '{input}': {err}")))?
    } else if let Some(value) = text.strip_suffix("ms") {
        let millis = value
            .trim()
            .parse::<i64>()
            .map_err(|_| ToolError::invalid(format!("invalid milliseconds '{input}'")))?;
        Tick::from_millis(millis)
            .map_err(|err| ToolError::invalid(format!("invalid time '{input}': {err}")))?
    } else if let Some(value) = text.strip_suffix('s') {
        if let Ok(seconds) = value.trim().parse::<i64>() {
            Tick::from_seconds(seconds)
                .map_err(|err| ToolError::invalid(format!("invalid time '{input}': {err}")))?
        } else {
            let seconds = value
                .trim()
                .parse::<f64>()
                .map_err(|_| ToolError::invalid(format!("invalid seconds '{input}'")))?;
            if !seconds.is_finite() || seconds < 0.0 {
                return Err(ToolError::invalid(format!(
                    "seconds '{input}' must be a non-negative finite number"
                )));
            }
            let ticks = (seconds * TICKS_PER_SECOND as f64).round();
            if !ticks.is_finite() || ticks > i64::MAX as f64 {
                return Err(ToolError::invalid(format!("seconds '{input}' overflow")));
            }
            Tick::new(ticks as i64)
        }
    } else if let Some(value) = text.strip_suffix('t') {
        Tick::new(
            value
                .trim()
                .parse::<i64>()
                .map_err(|_| ToolError::invalid(format!("invalid ticks '{input}'")))?,
        )
    } else {
        Tick::new(
            text.parse::<i64>()
                .map_err(|_| ToolError::invalid(format!("invalid ticks '{input}'")))?,
        )
    };
    if tick < Tick::ZERO {
        return Err(ToolError::invalid(format!(
            "time '{input}' must not be negative"
        )));
    }
    Ok(tick)
}

/// Parse a JSON value (integer ticks or CLI-style string) into ticks.
pub fn parse_tick_value(value: &Value, rate: FrameRate) -> Result<Tick, ToolError> {
    match value {
        Value::Number(number) => {
            if let Some(ticks) = number.as_i64() {
                if ticks < 0 {
                    return Err(ToolError::invalid("time must not be negative"));
                }
                Ok(Tick::new(ticks))
            } else {
                Err(ToolError::invalid("time ticks must be an integer"))
            }
        }
        Value::String(text) => parse_tick_text(text, rate),
        _ => Err(ToolError::invalid(
            "time must be an integer tick value or a time string",
        )),
    }
}
