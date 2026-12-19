//! Local per-asset analysis index and deterministic analysis fixtures.
//!
//! Analysis results (transcripts, scene cuts, beats, silence) are stored in
//! SQLite next to the project bundle, keyed by asset id and analysis kind.
//! M2 provides deterministic fixture generation; M4 replaces the heuristics
//! with whisper, scene detection, beat tracking, and VAD while keeping the
//! stored JSON schemas stable.

use chamfer_time::{Tick, TICKS_PER_SECOND};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use thiserror::Error;

/// Errors from the analysis index.
#[derive(Debug, Error)]
pub enum IndexError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Time(#[from] chamfer_time::TimeError),
    #[error("invalid analysis payload for kind '{kind}': {message}")]
    InvalidPayload { kind: String, message: String },
}

/// One spoken word with exact tick timing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptWord {
    pub text: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// A sentence-like transcript segment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub text: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// Transcript for one asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    pub language: String,
    pub text: String,
    pub words: Vec<TranscriptWord>,
    pub segments: Vec<TranscriptSegment>,
}

/// A scene cut time with optional thumbnail reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneCut {
    pub at_ticks: i64,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

/// Scene cuts for one asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scenes {
    pub cuts: Vec<SceneCut>,
}

/// Beat grid for one asset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Beats {
    pub bpm: f64,
    pub beats_ticks: Vec<i64>,
    pub downbeats_ticks: Vec<i64>,
}

/// A detected silent range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SilenceRange {
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// Silent ranges for one asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Silence {
    pub ranges: Vec<SilenceRange>,
}

/// Typed analysis result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum AnalysisData {
    Transcript(Transcript),
    Scenes(Scenes),
    Beats(Beats),
    Silence(Silence),
}

/// SQLite-backed analysis index.
pub struct Index {
    conn: Mutex<Connection>,
}

impl Index {
    /// Open or create the index at `path` and ensure the schema exists.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, IndexError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS analyses (
                 asset_id TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 payload TEXT NOT NULL,
                 PRIMARY KEY (asset_id, kind)
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Store a raw JSON payload for an asset analysis kind.
    pub fn put(&self, asset_id: &str, kind: &str, payload: &Value) -> Result<(), IndexError> {
        let text = serde_json::to_string(payload)?;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO analyses (asset_id, kind, payload) VALUES (?1, ?2, ?3)
             ON CONFLICT(asset_id, kind) DO UPDATE SET payload = excluded.payload",
            params![asset_id, kind, text],
        )?;
        Ok(())
    }

    /// Read a raw JSON payload for an asset analysis kind.
    pub fn get(&self, asset_id: &str, kind: &str) -> Result<Option<Value>, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt =
            conn.prepare("SELECT payload FROM analyses WHERE asset_id = ?1 AND kind = ?2")?;
        let mut rows = stmt.query(params![asset_id, kind])?;
        if let Some(row) = rows.next()? {
            let text: String = row.get(0)?;
            Ok(Some(serde_json::from_str(&text)?))
        } else {
            Ok(None)
        }
    }

    /// Delete one analysis entry. Returns true when a row was removed.
    pub fn delete(&self, asset_id: &str, kind: &str) -> Result<bool, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let removed = conn.execute(
            "DELETE FROM analyses WHERE asset_id = ?1 AND kind = ?2",
            params![asset_id, kind],
        )?;
        Ok(removed > 0)
    }

    /// List the stored analysis kinds for an asset in stable order.
    pub fn list_kinds(&self, asset_id: &str) -> Result<Vec<String>, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt =
            conn.prepare("SELECT kind FROM analyses WHERE asset_id = ?1 ORDER BY kind")?;
        let rows = stmt.query_map(params![asset_id], |row| row.get::<_, String>(0))?;
        let mut kinds = Vec::new();
        for kind in rows {
            kinds.push(kind?);
        }
        Ok(kinds)
    }

    /// List all asset ids that have at least one stored analysis.
    pub fn list_assets(&self) -> Result<Vec<String>, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT DISTINCT asset_id FROM analyses ORDER BY asset_id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut ids = Vec::new();
        for id in rows {
            ids.push(id?);
        }
        Ok(ids)
    }

    /// Persist a typed analysis result.
    pub fn put_typed(&self, asset_id: &str, data: &AnalysisData) -> Result<(), IndexError> {
        let (kind, payload) = match data {
            AnalysisData::Transcript(value) => ("transcript", serde_json::to_value(value)?),
            AnalysisData::Scenes(value) => ("scenes", serde_json::to_value(value)?),
            AnalysisData::Beats(value) => ("beats", serde_json::to_value(value)?),
            AnalysisData::Silence(value) => ("silence", serde_json::to_value(value)?),
        };
        self.put(asset_id, kind, &payload)
    }

    /// Read a typed analysis result; returns `Ok(None)` when absent.
    pub fn get_typed(
        &self,
        asset_id: &str,
        kind: &str,
    ) -> Result<Option<AnalysisData>, IndexError> {
        let Some(payload) = self.get(asset_id, kind)? else {
            return Ok(None);
        };
        parse_typed(kind, payload).map(Some)
    }
}

/// Parse a stored payload into its typed form.
pub fn parse_typed(kind: &str, payload: Value) -> Result<AnalysisData, IndexError> {
    match kind {
        "transcript" => Ok(AnalysisData::Transcript(
            serde_json::from_value(payload).map_err(|err| IndexError::InvalidPayload {
                kind: kind.to_owned(),
                message: err.to_string(),
            })?,
        )),
        "scenes" => Ok(AnalysisData::Scenes(
            serde_json::from_value(payload).map_err(|err| IndexError::InvalidPayload {
                kind: kind.to_owned(),
                message: err.to_string(),
            })?,
        )),
        "beats" => Ok(AnalysisData::Beats(
            serde_json::from_value(payload).map_err(|err| IndexError::InvalidPayload {
                kind: kind.to_owned(),
                message: err.to_string(),
            })?,
        )),
        "silence" => Ok(AnalysisData::Silence(
            serde_json::from_value(payload).map_err(|err| IndexError::InvalidPayload {
                kind: kind.to_owned(),
                message: err.to_string(),
            })?,
        )),
        other => Err(IndexError::InvalidPayload {
            kind: other.to_owned(),
            message: "unknown analysis kind".into(),
        }),
    }
}

/// Build a deterministic word-timed transcript by spreading words evenly over
/// `[start, start + duration)`.
#[must_use]
pub fn transcript_from_text(text: &str, start: Tick, duration: Tick) -> Transcript {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut words = Vec::with_capacity(tokens.len());
    if tokens.is_empty() || duration <= Tick::ZERO {
        return Transcript {
            language: "en".into(),
            text: String::new(),
            words,
            segments: Vec::new(),
        };
    }
    let count = tokens.len() as i64;
    let total = duration.get();
    for (index, token) in tokens.iter().enumerate() {
        let begin = total * index as i64 / count;
        let end = total * (index as i64 + 1) / count;
        words.push(TranscriptWord {
            text: (*token).to_owned(),
            start_ticks: start.get() + begin,
            end_ticks: start.get() + end,
        });
    }
    // Group words into segments of up to 8 words or trailing punctuation.
    let mut segments = Vec::new();
    let mut cursor = 0usize;
    while cursor < words.len() {
        let mut end = (cursor + 8).min(words.len());
        for (offset, word) in words[cursor..end].iter().enumerate() {
            if word
                .text
                .chars()
                .last()
                .is_some_and(|c| matches!(c, '.' | '!' | '?'))
            {
                end = cursor + offset + 1;
                break;
            }
        }
        let seg_words = &words[cursor..end];
        segments.push(TranscriptSegment {
            text: seg_words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            start_ticks: seg_words[0].start_ticks,
            end_ticks: seg_words[seg_words.len() - 1].end_ticks,
        });
        cursor = end;
    }
    Transcript {
        language: "en".into(),
        text: tokens.join(" "),
        words,
        segments,
    }
}

/// Deterministic scene cuts every `interval` ticks starting after zero.
#[must_use]
pub fn scenes_for(duration: Tick, interval: Tick) -> Scenes {
    let mut cuts = Vec::new();
    if interval > Tick::ZERO {
        let mut at = interval;
        while at < duration {
            cuts.push(SceneCut {
                at_ticks: at.get(),
                thumbnail: None,
            });
            at = at.saturating_add(interval);
        }
    }
    Scenes { cuts }
}

/// Deterministic beat grid at `bpm`, with downbeats every fourth beat.
#[must_use]
pub fn beats_for(duration: Tick, bpm: f64) -> Beats {
    let bpm = if bpm.is_finite() && bpm > 0.0 {
        bpm
    } else {
        120.0
    };
    let interval = (TICKS_PER_SECOND as f64 * 60.0 / bpm).round() as i64;
    let interval = interval.max(1);
    let mut beats_ticks = Vec::new();
    let mut downbeats_ticks = Vec::new();
    let mut index = 0i64;
    loop {
        let at = index * interval;
        if at >= duration.get() {
            break;
        }
        beats_ticks.push(at);
        if index % 4 == 0 {
            downbeats_ticks.push(at);
        }
        index += 1;
    }
    Beats {
        bpm,
        beats_ticks,
        downbeats_ticks,
    }
}

/// Derive silent ranges from transcript word gaps at least `min_gap` long.
#[must_use]
pub fn silence_from_words(words: &[TranscriptWord], duration: Tick, min_gap: Tick) -> Silence {
    let mut ranges = Vec::new();
    let mut cursor = 0i64;
    for word in words {
        if word.start_ticks - cursor >= min_gap.get() {
            ranges.push(SilenceRange {
                start_ticks: cursor,
                end_ticks: word.start_ticks,
            });
        }
        cursor = cursor.max(word.end_ticks);
    }
    if duration.get() - cursor >= min_gap.get() && duration.get() > cursor {
        ranges.push(SilenceRange {
            start_ticks: cursor,
            end_ticks: duration.get(),
        });
    }
    Silence { ranges }
}

/// Generate a deterministic analysis result for `kind` on an asset.
pub fn analyze_kind(
    kind: &str,
    duration: Tick,
    payload: Option<&Value>,
) -> Result<AnalysisData, IndexError> {
    let duration = if duration > Tick::ZERO {
        duration
    } else {
        Tick::from_seconds(10)?
    };
    match kind {
        "transcript" => {
            if let Some(value) = payload {
                if let Some(text) = value
                    .get("text")
                    .or_else(|| value.get("transcript_text"))
                    .and_then(Value::as_str)
                {
                    let start = value
                        .get("start_ticks")
                        .and_then(Value::as_i64)
                        .map_or(Tick::ZERO, Tick);
                    return Ok(AnalysisData::Transcript(transcript_from_text(
                        text, start, duration,
                    )));
                }
                if value.get("words").is_some() {
                    let transcript: Transcript =
                        serde_json::from_value(value.clone()).map_err(|err| {
                            IndexError::InvalidPayload {
                                kind: kind.to_owned(),
                                message: err.to_string(),
                            }
                        })?;
                    return Ok(AnalysisData::Transcript(transcript));
                }
            }
            Ok(AnalysisData::Transcript(Transcript {
                language: "en".into(),
                text: String::new(),
                words: Vec::new(),
                segments: Vec::new(),
            }))
        }
        "scenes" => {
            if let Some(value) = payload {
                if value.get("cuts").is_some() {
                    let scenes: Scenes = serde_json::from_value(value.clone()).map_err(|err| {
                        IndexError::InvalidPayload {
                            kind: kind.to_owned(),
                            message: err.to_string(),
                        }
                    })?;
                    return Ok(AnalysisData::Scenes(scenes));
                }
                let interval_seconds = value
                    .get("interval_seconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(5.0);
                let interval_ticks = (interval_seconds * TICKS_PER_SECOND as f64).round() as i64;
                return Ok(AnalysisData::Scenes(scenes_for(
                    duration,
                    Tick(interval_ticks.max(1)),
                )));
            }
            Ok(AnalysisData::Scenes(scenes_for(
                duration,
                Tick::from_seconds(5)?,
            )))
        }
        "beats" => {
            let bpm = payload
                .and_then(|value| value.get("bpm"))
                .and_then(Value::as_f64)
                .unwrap_or(120.0);
            if let Some(value) = payload {
                if value.get("beats_ticks").is_some() {
                    let mut beats: Beats =
                        serde_json::from_value(value.clone()).map_err(|err| {
                            IndexError::InvalidPayload {
                                kind: kind.to_owned(),
                                message: err.to_string(),
                            }
                        })?;
                    if beats.downbeats_ticks.is_empty() {
                        beats.downbeats_ticks =
                            beats.beats_ticks.iter().step_by(4).copied().collect();
                    }
                    return Ok(AnalysisData::Beats(beats));
                }
            }
            Ok(AnalysisData::Beats(beats_for(duration, bpm)))
        }
        "silence" => {
            if let Some(value) = payload {
                if value.get("ranges").is_some() {
                    let silence: Silence =
                        serde_json::from_value(value.clone()).map_err(|err| {
                            IndexError::InvalidPayload {
                                kind: kind.to_owned(),
                                message: err.to_string(),
                            }
                        })?;
                    return Ok(AnalysisData::Silence(silence));
                }
                if let Some(text) = value.get("text").and_then(Value::as_str) {
                    let transcript = transcript_from_text(text, Tick::ZERO, duration);
                    return Ok(AnalysisData::Silence(silence_from_words(
                        &transcript.words,
                        duration,
                        Tick::from_millis(500)?,
                    )));
                }
            }
            Ok(AnalysisData::Silence(Silence { ranges: Vec::new() }))
        }
        other => Err(IndexError::InvalidPayload {
            kind: other.to_owned(),
            message: "kind must be one of transcript, scenes, beats, silence".into(),
        }),
    }
}

/// Stable schema description for the analysis tools (used by capabilities).
#[must_use]
pub fn analysis_schemas() -> Value {
    json!({
        "transcript": {
            "type": "object",
            "properties": {
                "language": {"type": "string"},
                "text": {"type": "string"},
                "words": {"type": "array", "items": {"type": "object", "properties": {
                    "text": {"type": "string"},
                    "start_ticks": {"type": "integer"},
                    "end_ticks": {"type": "integer"}
                }}},
                "segments": {"type": "array", "items": {"type": "object", "properties": {
                    "text": {"type": "string"},
                    "start_ticks": {"type": "integer"},
                    "end_ticks": {"type": "integer"}
                }}}
            },
            "required": ["language", "text", "words", "segments"]
        },
        "scenes": {
            "type": "object",
            "properties": {"cuts": {"type": "array", "items": {"type": "object", "properties": {
                "at_ticks": {"type": "integer"},
                "thumbnail": {"type": ["string", "null"]}
            }}}},
            "required": ["cuts"]
        },
        "beats": {
            "type": "object",
            "properties": {
                "bpm": {"type": "number"},
                "beats_ticks": {"type": "array", "items": {"type": "integer"}},
                "downbeats_ticks": {"type": "array", "items": {"type": "integer"}}
            },
            "required": ["bpm", "beats_ticks", "downbeats_ticks"]
        },
        "silence": {
            "type": "object",
            "properties": {"ranges": {"type": "array", "items": {"type": "object", "properties": {
                "start_ticks": {"type": "integer"},
                "end_ticks": {"type": "integer"}
            }}}},
            "required": ["ranges"]
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(value: i64) -> Tick {
        Tick::from_seconds(value).unwrap()
    }

    #[test]
    fn index_round_trips_and_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let index = Index::open(&path).unwrap();
            let transcript = transcript_from_text("hello chamfer world.", Tick::ZERO, secs(3));
            index
                .put_typed("asset-1", &AnalysisData::Transcript(transcript.clone()))
                .unwrap();
            let scenes = scenes_for(secs(20), secs(5));
            index
                .put_typed("asset-1", &AnalysisData::Scenes(scenes.clone()))
                .unwrap();
            assert_eq!(
                index.list_kinds("asset-1").unwrap(),
                vec!["scenes".to_owned(), "transcript".to_owned()]
            );
        }
        let index = Index::open(&path).unwrap();
        let Some(AnalysisData::Transcript(loaded)) =
            index.get_typed("asset-1", "transcript").unwrap()
        else {
            panic!("transcript missing after reopen");
        };
        assert_eq!(loaded.words.len(), 3);
        assert_eq!(loaded.words[0].start_ticks, 0);
        assert_eq!(loaded.words[2].end_ticks, secs(3).get());
        assert_eq!(index.list_assets().unwrap(), vec!["asset-1".to_owned()]);
        assert!(index.delete("asset-1", "transcript").unwrap());
        assert!(!index.delete("asset-1", "transcript").unwrap());
    }

    #[test]
    fn fixtures_for_scenes_beats_and_silence_are_stable() {
        let scenes = analyze_kind("scenes", secs(20), None).unwrap();
        let AnalysisData::Scenes(scenes) = scenes else {
            panic!("expected scenes");
        };
        let cuts: Vec<i64> = scenes.cuts.iter().map(|cut| cut.at_ticks).collect();
        assert_eq!(cuts, vec![secs(5).get(), secs(10).get(), secs(15).get()]);

        let beats = analyze_kind("beats", secs(2), None).unwrap();
        let AnalysisData::Beats(beats) = beats else {
            panic!("expected beats");
        };
        assert_eq!(beats.bpm, 120.0);
        assert_eq!(beats.beats_ticks.len(), 4);
        assert_eq!(beats.downbeats_ticks, vec![0]);

        let transcript = transcript_from_text("one two three four five", Tick::ZERO, secs(5));
        let silence = silence_from_words(&transcript.words, secs(5), secs(1));
        assert!(silence.ranges.is_empty());
        let gapped = vec![
            TranscriptWord {
                text: "hi".into(),
                start_ticks: secs(2).get(),
                end_ticks: secs(3).get(),
            },
            TranscriptWord {
                text: "bye".into(),
                start_ticks: secs(4).get(),
                end_ticks: secs(5).get(),
            },
        ];
        let silence = silence_from_words(&gapped, secs(6), secs(1));
        assert_eq!(silence.ranges.len(), 3);
        assert_eq!(silence.ranges[0].start_ticks, 0);
        assert_eq!(silence.ranges[0].end_ticks, secs(2).get());
        assert_eq!(silence.ranges[1].start_ticks, secs(3).get());
        assert_eq!(silence.ranges[1].end_ticks, secs(4).get());
        assert_eq!(silence.ranges[2].start_ticks, secs(5).get());
        assert_eq!(silence.ranges[2].end_ticks, secs(6).get());
    }

    #[test]
    fn payload_fixtures_override_defaults() {
        let payload = json!({"text": "hook line one two three"});
        let AnalysisData::Transcript(transcript) =
            analyze_kind("transcript", secs(4), Some(&payload)).unwrap()
        else {
            panic!("expected transcript");
        };
        assert_eq!(transcript.text, "hook line one two three");
        assert_eq!(transcript.words.len(), 5);
        assert!(!transcript.segments.is_empty());

        let payload = json!({"bpm": 90.0});
        let AnalysisData::Beats(beats) = analyze_kind("beats", secs(4), Some(&payload)).unwrap()
        else {
            panic!("expected beats");
        };
        assert_eq!(beats.bpm, 90.0);
        assert!(beats.beats_ticks.len() >= 6);

        let payload = json!({"ranges": [{"start_ticks": 10, "end_ticks": 20}]});
        let AnalysisData::Silence(silence) =
            analyze_kind("silence", secs(4), Some(&payload)).unwrap()
        else {
            panic!("expected silence");
        };
        assert_eq!(silence.ranges.len(), 1);
        assert!(analyze_kind("unknown", secs(4), None).is_err());
        assert!(analysis_schemas().get("transcript").is_some());
    }
}
