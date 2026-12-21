//! Local per-asset analysis index and deterministic analysis fixtures.
//!
//! Analysis results (transcripts, scene cuts, beats, silence) are stored in
//! SQLite next to the project bundle, keyed by asset id and analysis kind.
//! M2 provides deterministic fixture generation; M4 adds content-hash keyed
//! jobs, whisper/VAD/scene/beat helpers, caption import/export, and FTS5
//! transcript search while keeping the stored JSON schemas stable.

pub mod captions;
pub mod detect;
pub mod embed;
pub mod pacing;
pub mod tracking;
pub mod whisper;

pub use embed::{EmbeddingHit, EmbeddingRecord};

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

/// Subject hints (people/products) for guided reframing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubjectHint {
    pub label: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
    /// Normalized horizontal focus in `[0, 1]` (0 = left, 1 = right).
    pub focus_x: f32,
    /// Normalized vertical focus in `[0, 1]` (0 = top, 1 = bottom).
    pub focus_y: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
}

impl Default for SubjectHint {
    fn default() -> Self {
        Self {
            label: String::new(),
            start_ticks: 0,
            end_ticks: 0,
            focus_x: 0.5,
            focus_y: 0.5,
            asset_id: None,
        }
    }
}

/// Subject hints for one asset.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subjects {
    pub hints: Vec<SubjectHint>,
}

/// Typed analysis result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum AnalysisData {
    Transcript(Transcript),
    Scenes(Scenes),
    Beats(Beats),
    Silence(Silence),
    Subjects(Subjects),
}

/// Beat estimate plus a confidence score in `[0, 1]`.
#[derive(Clone, Debug, PartialEq)]
pub struct BeatResult {
    pub beats: Beats,
    pub confidence: f64,
}

/// Analysis job status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
    Interrupted,
}

impl JobStatus {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Done => "done",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
            JobStatus::Interrupted => "interrupted",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text {
            "running" => JobStatus::Running,
            "done" => JobStatus::Done,
            "failed" => JobStatus::Failed,
            "cancelled" => JobStatus::Cancelled,
            "interrupted" => JobStatus::Interrupted,
            _ => JobStatus::Queued,
        }
    }

    /// Jobs in this state can be claimed by a worker.
    #[must_use]
    pub fn claimable(self) -> bool {
        matches!(self, JobStatus::Queued | JobStatus::Interrupted)
    }
}

/// Durable analysis job keyed by asset content hash, kind, and options hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisJob {
    pub job_key: String,
    pub asset_id: String,
    pub kind: String,
    pub content_hash: String,
    pub options_hash: String,
    pub status: JobStatus,
    pub progress: i32,
    #[serde(default)]
    pub message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One full-text transcript search hit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSearchHit {
    pub asset_id: String,
    pub snippet: String,
}

/// BLAKE3 content hash of a byte slice, as lowercase hex.
#[must_use]
pub fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// BLAKE3 content hash of a file.
pub fn content_hash_file(path: impl AsRef<Path>) -> Result<String, IndexError> {
    let bytes = std::fs::read(path)?;
    Ok(content_hash(&bytes))
}

/// Deterministic job key from content hash, kind, and options hash.
#[must_use]
pub fn job_key(content_hash: &str, kind: &str, options_hash: &str) -> String {
    content_hash_of_parts(&[content_hash, kind, options_hash])
}

fn content_hash_of_parts(parts: &[&str]) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update(&[0]);
    }
    hasher.finalize().to_hex().to_string()
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}

fn upsert_transcript_fts(
    conn: &Connection,
    asset_id: &str,
    payload: &str,
) -> Result<(), IndexError> {
    conn.execute(
        "DELETE FROM transcript_fts WHERE asset_id = ?1",
        params![asset_id],
    )?;
    if let Ok(transcript) = serde_json::from_str::<Transcript>(payload) {
        let words = transcript
            .words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        conn.execute(
            "INSERT INTO transcript_fts (asset_id, text, words) VALUES (?1, ?2, ?3)",
            params![asset_id, transcript.text, words],
        )?;
    }
    Ok(())
}

fn row_to_job(row: &rusqlite::Row<'_>) -> Result<AnalysisJob, rusqlite::Error> {
    let status: String = row.get(5)?;
    Ok(AnalysisJob {
        job_key: row.get(0)?,
        asset_id: row.get(1)?,
        kind: row.get(2)?,
        content_hash: row.get(3)?,
        options_hash: row.get(4)?,
        status: JobStatus::parse(&status),
        progress: row.get(6)?,
        message: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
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
             );
             CREATE TABLE IF NOT EXISTS analysis_jobs (
                 job_key TEXT PRIMARY KEY,
                 asset_id TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 content_hash TEXT NOT NULL,
                 options_hash TEXT NOT NULL,
                 status TEXT NOT NULL,
                 progress INTEGER NOT NULL DEFAULT 0,
                 message TEXT,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS analysis_jobs_asset ON analysis_jobs (asset_id, kind);
             CREATE VIRTUAL TABLE IF NOT EXISTS transcript_fts USING fts5(
                 asset_id UNINDEXED,
                 text,
                 words,
                 tokenize = 'unicode61'
             );
             CREATE TABLE IF NOT EXISTS visual_embeddings (
                 asset_id TEXT NOT NULL,
                 time_ticks INTEGER NOT NULL,
                 vector BLOB NOT NULL,
                 dim INTEGER NOT NULL,
                 label TEXT,
                 PRIMARY KEY (asset_id, time_ticks)
             );",
        )?;
        // Backfill transcript search for indexes created before FTS existed.
        {
            let mut stmt = conn.prepare(
                "SELECT asset_id, payload FROM analyses
                 WHERE kind = 'transcript'
                   AND asset_id NOT IN (SELECT asset_id FROM transcript_fts)",
            )?;
            let rows: Vec<(String, String)> = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            for (asset_id, payload) in rows {
                upsert_transcript_fts(&conn, &asset_id, &payload)?;
            }
        }
        // A running job cannot survive a process restart; make it resumable.
        conn.execute(
            "UPDATE analysis_jobs SET status = 'interrupted', updated_at = ?1
             WHERE status = 'running'",
            params![now_seconds()],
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
        if kind == "transcript" {
            upsert_transcript_fts(&conn, asset_id, &text)?;
        }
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
        if kind == "transcript" {
            conn.execute(
                "DELETE FROM transcript_fts WHERE asset_id = ?1",
                params![asset_id],
            )?;
        }
        Ok(removed > 0)
    }

    /// Full-text search across stored transcripts. Query terms are matched as
    /// a prefix query and results are ranked by BM25.
    pub fn search_transcripts(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TranscriptSearchHit>, IndexError> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|term| {
                term.chars()
                    .filter(|c| c.is_alphanumeric() || *c == '_')
                    .collect::<String>()
            })
            .filter(|term| !term.is_empty())
            .take(8)
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let match_query = terms
            .iter()
            .map(|term| format!("\"{}\"*", term.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" AND ");
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT asset_id, snippet(transcript_fts, 1, '[', ']', '…', 12)
             FROM transcript_fts
             WHERE transcript_fts MATCH ?1
             ORDER BY bm25(transcript_fts)
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![match_query, limit as i64], |row| {
            Ok(TranscriptSearchHit {
                asset_id: row.get(0)?,
                snippet: row.get(1)?,
            })
        })?;
        let mut hits = Vec::new();
        for hit in rows {
            hits.push(hit?);
        }
        Ok(hits)
    }

    /// Enqueue (or re-queue) a content-hash keyed analysis job.
    ///
    /// A job that already finished with the same key stays `done` so repeat
    /// requests are idempotent. Failed, cancelled, and interrupted jobs are
    /// put back in the queue.
    pub fn enqueue_job(
        &self,
        asset_id: &str,
        kind: &str,
        content_hash: &str,
        options_hash: &str,
    ) -> Result<AnalysisJob, IndexError> {
        let key = job_key(content_hash, kind, options_hash);
        let now = now_seconds();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO analysis_jobs
                 (job_key, asset_id, kind, content_hash, options_hash, status, progress, message, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'queued', 0, NULL, ?6, ?6)
             ON CONFLICT(job_key) DO UPDATE SET
                 asset_id = excluded.asset_id,
                 status = CASE WHEN analysis_jobs.status = 'done' THEN 'done' ELSE 'queued' END,
                 message = CASE WHEN analysis_jobs.status = 'done' THEN analysis_jobs.message ELSE NULL END,
                 progress = CASE WHEN analysis_jobs.status = 'done' THEN analysis_jobs.progress ELSE 0 END,
                 updated_at = excluded.updated_at",
            params![key, asset_id, kind, content_hash, options_hash, now],
        )?;
        drop(conn);
        self.get_job(&key)?
            .ok_or_else(|| IndexError::InvalidPayload {
                kind: kind.to_owned(),
                message: "job was not stored".into(),
            })
    }

    /// Read one job by key.
    pub fn get_job(&self, job_key: &str) -> Result<Option<AnalysisJob>, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT job_key, asset_id, kind, content_hash, options_hash, status, progress, message, created_at, updated_at
             FROM analysis_jobs WHERE job_key = ?1",
        )?;
        let mut rows = stmt.query(params![job_key])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row_to_job(row)?))
        } else {
            Ok(None)
        }
    }

    /// List jobs, optionally filtered by asset id, newest first.
    pub fn list_jobs(&self, asset_id: Option<&str>) -> Result<Vec<AnalysisJob>, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut jobs = Vec::new();
        match asset_id {
            Some(asset_id) => {
                let mut stmt = conn.prepare(
                    "SELECT job_key, asset_id, kind, content_hash, options_hash, status, progress, message, created_at, updated_at
                     FROM analysis_jobs WHERE asset_id = ?1 ORDER BY created_at DESC, job_key",
                )?;
                let rows = stmt.query_map(params![asset_id], row_to_job)?;
                for job in rows {
                    jobs.push(job?);
                }
            }
            None => {
                let mut stmt = conn.prepare(
                    "SELECT job_key, asset_id, kind, content_hash, options_hash, status, progress, message, created_at, updated_at
                     FROM analysis_jobs ORDER BY created_at DESC, job_key",
                )?;
                let rows = stmt.query_map([], row_to_job)?;
                for job in rows {
                    jobs.push(job?);
                }
            }
        }
        Ok(jobs)
    }

    /// Jobs that can be picked up after a restart: queued, interrupted, or
    /// left over as running.
    pub fn resumable_jobs(&self) -> Result<Vec<AnalysisJob>, IndexError> {
        let jobs = self.list_jobs(None)?;
        Ok(jobs
            .into_iter()
            .filter(|job| job.status.claimable() || job.status == JobStatus::Running)
            .collect())
    }

    /// Claim a queued/interrupted job. Returns true when the caller owns it.
    pub fn claim_job(&self, job_key: &str) -> Result<bool, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn.execute(
            "UPDATE analysis_jobs SET status = 'running', updated_at = ?1
             WHERE job_key = ?2 AND status IN ('queued', 'interrupted', 'running')",
            params![now_seconds(), job_key],
        )?;
        Ok(changed > 0)
    }

    /// Record progress in the range 0..=100 for a running job.
    pub fn update_job_progress(&self, job_key: &str, progress: i32) -> Result<bool, IndexError> {
        let progress = progress.clamp(0, 100);
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn.execute(
            "UPDATE analysis_jobs SET progress = ?1, updated_at = ?2 WHERE job_key = ?3",
            params![progress, now_seconds(), job_key],
        )?;
        Ok(changed > 0)
    }

    /// Mark a job finished and store its result summary.
    pub fn complete_job(&self, job_key: &str, message: &str) -> Result<bool, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn.execute(
            "UPDATE analysis_jobs
             SET status = 'done', progress = 100, message = ?1, updated_at = ?2
             WHERE job_key = ?3",
            params![message, now_seconds(), job_key],
        )?;
        Ok(changed > 0)
    }

    /// Mark a job failed with an error message.
    pub fn fail_job(&self, job_key: &str, message: &str) -> Result<bool, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn.execute(
            "UPDATE analysis_jobs
             SET status = 'failed', message = ?1, updated_at = ?2
             WHERE job_key = ?3",
            params![message, now_seconds(), job_key],
        )?;
        Ok(changed > 0)
    }

    /// Cancel a queued, running, or interrupted job.
    pub fn cancel_job(&self, job_key: &str) -> Result<bool, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn.execute(
            "UPDATE analysis_jobs
             SET status = 'cancelled', message = 'cancelled', updated_at = ?1
             WHERE job_key = ?2 AND status IN ('queued', 'running', 'interrupted') AND status != 'done'",
            params![now_seconds(), job_key],
        )?;
        Ok(changed > 0)
    }

    /// Force a job back to `queued` (used when re-running a done job).
    pub fn restart_job(&self, job_key: &str) -> Result<bool, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn.execute(
            "UPDATE analysis_jobs
             SET status = 'queued', progress = 0, message = NULL, updated_at = ?1
             WHERE job_key = ?2",
            params![now_seconds(), job_key],
        )?;
        Ok(changed > 0)
    }

    /// Put a cancelled, failed, or interrupted job back in the queue.
    pub fn resume_job(&self, job_key: &str) -> Result<bool, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn.execute(
            "UPDATE analysis_jobs
             SET status = 'queued', progress = 0, message = NULL, updated_at = ?1
             WHERE job_key = ?2 AND status IN ('cancelled', 'failed', 'interrupted')",
            params![now_seconds(), job_key],
        )?;
        Ok(changed > 0)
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
            AnalysisData::Subjects(value) => ("subjects", serde_json::to_value(value)?),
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

    /// Store or replace a visual embedding for an asset time.
    pub fn put_embedding(
        &self,
        asset_id: &str,
        time_ticks: i64,
        vector: &[f32],
        label: Option<&str>,
    ) -> Result<(), IndexError> {
        let bytes = embed::encode_vector(vector);
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO visual_embeddings (asset_id, time_ticks, vector, dim, label)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(asset_id, time_ticks) DO UPDATE SET
                 vector = excluded.vector, dim = excluded.dim, label = excluded.label",
            params![asset_id, time_ticks, bytes, vector.len() as i64, label],
        )?;
        Ok(())
    }

    /// List stored embeddings, optionally for one asset.
    pub fn list_embeddings(
        &self,
        asset_id: Option<&str>,
    ) -> Result<Vec<EmbeddingRecord>, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut records = Vec::new();
        let read_row = |row: &rusqlite::Row<'_>| -> Result<EmbeddingRecord, rusqlite::Error> {
            let bytes: Vec<u8> = row.get(2)?;
            Ok(EmbeddingRecord {
                asset_id: row.get(0)?,
                time_ticks: row.get(1)?,
                vector: embed::decode_vector(&bytes),
                label: row.get(3)?,
            })
        };
        match asset_id {
            Some(asset_id) => {
                let mut stmt = conn.prepare(
                    "SELECT asset_id, time_ticks, vector, label FROM visual_embeddings
                     WHERE asset_id = ?1 ORDER BY time_ticks",
                )?;
                let rows = stmt.query_map(params![asset_id], read_row)?;
                for row in rows {
                    records.push(row?);
                }
            }
            None => {
                let mut stmt = conn.prepare(
                    "SELECT asset_id, time_ticks, vector, label FROM visual_embeddings
                     ORDER BY asset_id, time_ticks",
                )?;
                let rows = stmt.query_map([], read_row)?;
                for row in rows {
                    records.push(row?);
                }
            }
        }
        Ok(records)
    }

    /// Remove all embeddings for an asset. Returns the number of rows removed.
    pub fn clear_embeddings(&self, asset_id: &str) -> Result<usize, IndexError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let removed = conn.execute(
            "DELETE FROM visual_embeddings WHERE asset_id = ?1",
            params![asset_id],
        )?;
        Ok(removed)
    }

    /// Rank stored embeddings by cosine similarity to a query vector.
    pub fn search_embeddings(
        &self,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<EmbeddingHit>, IndexError> {
        let records = self.list_embeddings(None)?;
        let mut hits: Vec<EmbeddingHit> = records
            .into_iter()
            .map(|record| EmbeddingHit {
                asset_id: record.asset_id,
                time_ticks: record.time_ticks,
                score: embed::cosine_similarity(query, &record.vector),
                label: record.label,
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.asset_id.cmp(&b.asset_id))
                .then_with(|| a.time_ticks.cmp(&b.time_ticks))
        });
        hits.truncate(limit.max(1));
        Ok(hits)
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
        "subjects" => Ok(AnalysisData::Subjects(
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
        "subjects" => {
            if let Some(value) = payload {
                let hints = value.get("hints").cloned().unwrap_or_else(|| value.clone());
                let subjects: Subjects = serde_json::from_value(json!({ "hints": hints }))
                    .map_err(|err| IndexError::InvalidPayload {
                        kind: kind.to_owned(),
                        message: err.to_string(),
                    })?;
                return Ok(AnalysisData::Subjects(subjects));
            }
            Ok(AnalysisData::Subjects(Subjects::default()))
        }
        other => Err(IndexError::InvalidPayload {
            kind: other.to_owned(),
            message: "kind must be one of transcript, scenes, beats, silence, subjects".into(),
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
        },
        "subjects": {
            "type": "object",
            "properties": {"hints": {"type": "array", "items": {"type": "object", "properties": {
                "label": {"type": "string"},
                "start_ticks": {"type": "integer"},
                "end_ticks": {"type": "integer"},
                "focus_x": {"type": "number"},
                "focus_y": {"type": "number"},
                "asset_id": {"type": ["string", "null"]}
            }}}},
            "required": ["hints"]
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
        assert!(analysis_schemas().get("subjects").is_some());
    }

    #[test]
    fn fts_search_finds_transcripts_and_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let index = Index::open(&path).unwrap();
            let first = transcript_from_text(
                "the quick brown fox jumps over the lazy dog",
                Tick::ZERO,
                secs(5),
            );
            let second =
                transcript_from_text("a slow blue heron stands in the river", Tick::ZERO, secs(5));
            index
                .put_typed("asset-1", &AnalysisData::Transcript(first))
                .unwrap();
            index
                .put_typed("asset-2", &AnalysisData::Transcript(second))
                .unwrap();
            let hits = index.search_transcripts("brown fox", 10).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].asset_id, "asset-1");
            assert!(hits[0].snippet.contains("brown"));
            assert!(index.search_transcripts("", 10).unwrap().is_empty());
            assert!(index
                .search_transcripts("zzzznomatch", 10)
                .unwrap()
                .is_empty());
        }
        let index = Index::open(&path).unwrap();
        let hits = index.search_transcripts("heron", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].asset_id, "asset-2");
        assert!(index.delete("asset-2", "transcript").unwrap());
        assert!(index.search_transcripts("heron", 10).unwrap().is_empty());
    }

    #[test]
    fn jobs_are_content_hash_keyed_resumable_and_cancellable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        let hash = content_hash(b"rush clip bytes");
        let key = {
            let index = Index::open(&path).unwrap();
            let job = index
                .enqueue_job("asset-1", "transcript", &hash, "options-a")
                .unwrap();
            assert_eq!(job.status, JobStatus::Queued);
            assert_eq!(job.job_key, job_key(&hash, "transcript", "options-a"));
            assert!(index.claim_job(&job.job_key).unwrap());
            assert_eq!(
                index.get_job(&job.job_key).unwrap().unwrap().status,
                JobStatus::Running
            );
            assert!(index.update_job_progress(&job.job_key, 40).unwrap());
            job.job_key
        };
        // Reopen: a running job becomes interrupted and is resumable.
        {
            let index = Index::open(&path).unwrap();
            let job = index.get_job(&key).unwrap().unwrap();
            assert_eq!(job.status, JobStatus::Interrupted);
            assert_eq!(job.progress, 40);
            assert_eq!(index.resumable_jobs().unwrap().len(), 1);
            assert!(index.resume_job(&key).unwrap());
            assert!(index.claim_job(&key).unwrap());
            assert!(index.cancel_job(&key).unwrap());
            assert_eq!(
                index.get_job(&key).unwrap().unwrap().status,
                JobStatus::Cancelled
            );
            assert!(!index.cancel_job(&key).unwrap());
            // Re-enqueue after cancel restarts from the queue.
            let job = index
                .enqueue_job("asset-1", "transcript", &hash, "options-a")
                .unwrap();
            assert_eq!(job.status, JobStatus::Queued);
            assert!(index.claim_job(&key).unwrap());
            assert!(index.fail_job(&key, "boom").unwrap());
            assert_eq!(
                index.get_job(&key).unwrap().unwrap().status,
                JobStatus::Failed
            );
            // Different content hash or options hash is a different job.
            let other = index
                .enqueue_job("asset-1", "transcript", &hash, "options-b")
                .unwrap();
            assert_ne!(other.job_key, key);
            let other_hash = index
                .enqueue_job("asset-1", "transcript", "other-hash", "options-a")
                .unwrap();
            assert_ne!(other_hash.job_key, key);
        }
        // Completing a job is idempotent across re-enqueue and reopen.
        {
            let index = Index::open(&path).unwrap();
            let job = index
                .enqueue_job("asset-1", "transcript", &hash, "options-a")
                .unwrap();
            assert_eq!(job.status, JobStatus::Queued);
            assert!(index.claim_job(&key).unwrap());
            assert!(index.complete_job(&key, "ok").unwrap());
            let again = index
                .enqueue_job("asset-1", "transcript", &hash, "options-a")
                .unwrap();
            assert_eq!(again.status, JobStatus::Done);
            assert_eq!(again.progress, 100);
        }
        let index = Index::open(&path).unwrap();
        assert_eq!(
            index.get_job(&key).unwrap().unwrap().status,
            JobStatus::Done
        );
        assert_eq!(index.list_jobs(Some("asset-1")).unwrap().len(), 3);
        assert!(index.list_jobs(Some("missing")).unwrap().is_empty());
    }

    #[test]
    fn ten_minute_transcript_keeps_word_timings_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        let text = (0..1200)
            .map(|index| format!("word{index}"))
            .collect::<Vec<_>>()
            .join(" ");
        let duration = secs(600);
        let transcript = transcript_from_text(&text, Tick::ZERO, duration);
        {
            let index = Index::open(&path).unwrap();
            index
                .put_typed("long", &AnalysisData::Transcript(transcript.clone()))
                .unwrap();
            let hits = index.search_transcripts("word1199", 5).unwrap();
            assert_eq!(hits.len(), 1);
        }
        let index = Index::open(&path).unwrap();
        let Some(AnalysisData::Transcript(loaded)) = index.get_typed("long", "transcript").unwrap()
        else {
            panic!("transcript missing after reopen");
        };
        assert_eq!(loaded.words.len(), 1200);
        assert_eq!(loaded.words[0].start_ticks, 0);
        assert_eq!(loaded.words[1199].end_ticks, duration.get());
        assert!(loaded
            .words
            .windows(2)
            .all(|pair| pair[0].end_ticks == pair[1].start_ticks));
        assert_eq!(loaded, transcript);
    }
}
