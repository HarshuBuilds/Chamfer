//! Durable render jobs stored in SQLite so daemon restarts keep job state.

use crate::audit::now_ms;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;
use thiserror::Error;

/// Lifecycle state of a durable job.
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
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Interrupted,
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}

/// Errors from the job store.
#[derive(Debug, Error)]
pub enum JobError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// One durable render job record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderJob {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    pub progress: f64,
    pub output: String,
    pub error: Option<String>,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub request: Value,
    pub result: Option<Value>,
    pub cancel_requested: bool,
}

/// SQLite durable job store.
pub struct JobStore {
    conn: Mutex<Connection>,
}

impl JobStore {
    /// Open or create the jobs database. In-flight jobs from a previous
    /// process are marked `interrupted` while their request/result stay intact.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, JobError> {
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
             CREATE TABLE IF NOT EXISTS render_jobs (
                 id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 status TEXT NOT NULL,
                 progress REAL NOT NULL,
                 output TEXT NOT NULL,
                 error TEXT,
                 created_ms INTEGER NOT NULL,
                 updated_ms INTEGER NOT NULL,
                 request TEXT NOT NULL,
                 result TEXT,
                 cancel_requested INTEGER NOT NULL DEFAULT 0
             );",
        )?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.mark_interrupted()?;
        Ok(store)
    }

    fn mark_interrupted(&self) -> Result<(), JobError> {
        let conn = self.conn.lock().unwrap_or_else(|err| err.into_inner());
        conn.execute(
            "UPDATE render_jobs
             SET status = 'interrupted', error = ?1, updated_ms = ?2
             WHERE status IN ('queued', 'running')",
            params!["daemon restarted before job completed", now_ms() as i64],
        )?;
        Ok(())
    }

    /// Allocate the next stable job id (`job-1`, `job-2`, ...).
    pub fn next_id(&self) -> Result<String, JobError> {
        let conn = self.conn.lock().unwrap_or_else(|err| err.into_inner());
        let mut stmt = conn.prepare("SELECT id FROM render_jobs")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut max = 0u64;
        for id in rows {
            let id = id?;
            if let Some(suffix) = id.strip_prefix("job-") {
                if let Ok(number) = suffix.parse::<u64>() {
                    max = max.max(number);
                }
            }
        }
        Ok(format!("job-{}", max + 1))
    }

    /// Insert a new job record.
    pub fn create(&self, job: &RenderJob) -> Result<(), JobError> {
        let conn = self.conn.lock().unwrap_or_else(|err| err.into_inner());
        conn.execute(
            "INSERT INTO render_jobs
             (id, kind, status, progress, output, error, created_ms, updated_ms, request, result, cancel_requested)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                job.id,
                job.kind,
                job.status.as_str(),
                job.progress,
                job.output,
                job.error,
                job.created_ms as i64,
                job.updated_ms as i64,
                serde_json::to_string(&job.request)?,
                job.result
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                i64::from(job.cancel_requested),
            ],
        )?;
        Ok(())
    }

    /// Update an existing job record.
    pub fn update(&self, job: &RenderJob) -> Result<(), JobError> {
        let conn = self.conn.lock().unwrap_or_else(|err| err.into_inner());
        conn.execute(
            "UPDATE render_jobs SET
                status = ?2, progress = ?3, output = ?4, error = ?5,
                updated_ms = ?6, request = ?7, result = ?8, cancel_requested = ?9
             WHERE id = ?1",
            params![
                job.id,
                job.status.as_str(),
                job.progress,
                job.output,
                job.error,
                job.updated_ms as i64,
                serde_json::to_string(&job.request)?,
                job.result.as_ref().map(serde_json::to_string).transpose()?,
                i64::from(job.cancel_requested),
            ],
        )?;
        Ok(())
    }

    /// Fetch one job by id.
    pub fn get(&self, id: &str) -> Result<Option<RenderJob>, JobError> {
        let conn = self.conn.lock().unwrap_or_else(|err| err.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, kind, status, progress, output, error, created_ms, updated_ms, request, result, cancel_requested
             FROM render_jobs WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row_to_job(row)?))
        } else {
            Ok(None)
        }
    }

    /// List jobs ordered by creation time and id.
    pub fn list(&self) -> Result<Vec<RenderJob>, JobError> {
        let conn = self.conn.lock().unwrap_or_else(|err| err.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, kind, status, progress, output, error, created_ms, updated_ms, request, result, cancel_requested
             FROM render_jobs ORDER BY created_ms, id",
        )?;
        let rows = stmt.query_map([], row_to_job)?;
        let mut jobs = Vec::new();
        for job in rows {
            jobs.push(job?);
        }
        Ok(jobs)
    }

    /// Mark a job for cancellation.
    pub fn request_cancel(&self, id: &str) -> Result<Option<RenderJob>, JobError> {
        let Some(mut job) = self.get(id)? else {
            return Ok(None);
        };
        job.cancel_requested = true;
        job.updated_ms = now_ms();
        if job.status == JobStatus::Queued {
            job.status = JobStatus::Cancelled;
            job.error = Some("cancelled before start".into());
        }
        self.update(&job)?;
        Ok(Some(job))
    }
}

fn row_to_job(row: &rusqlite::Row<'_>) -> Result<RenderJob, rusqlite::Error> {
    let status: String = row.get(2)?;
    let request: String = row.get(8)?;
    let result: Option<String> = row.get(9)?;
    Ok(RenderJob {
        id: row.get(0)?,
        kind: row.get(1)?,
        status: JobStatus::parse(&status),
        progress: row.get(3)?,
        output: row.get(4)?,
        error: row.get(5)?,
        created_ms: row.get::<_, i64>(6)? as u64,
        updated_ms: row.get::<_, i64>(7)? as u64,
        request: serde_json::from_str(&request).unwrap_or(Value::Null),
        result: result
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .unwrap_or(None),
        cancel_requested: row.get::<_, i64>(10)? != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jobs_persist_and_running_jobs_become_interrupted_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs.sqlite");
        let id = {
            let store = JobStore::open(&path).unwrap();
            let id = store.next_id().unwrap();
            assert_eq!(id, "job-1");
            let job = RenderJob {
                id: id.clone(),
                kind: "export".into(),
                status: JobStatus::Running,
                progress: 0.5,
                output: "out.mp4".into(),
                error: None,
                created_ms: 1,
                updated_ms: 1,
                request: json!({"crf": 20}),
                result: None,
                cancel_requested: false,
            };
            store.create(&job).unwrap();
            id
        };
        let store = JobStore::open(&path).unwrap();
        let job = store.get(&id).unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Interrupted);
        assert!(job.error.is_some());
        assert_eq!(job.request["crf"], 20);
        assert_eq!(store.next_id().unwrap(), "job-2");
        let cancelled = store.request_cancel(&id).unwrap().unwrap();
        assert!(cancelled.cancel_requested);
        assert_eq!(store.list().unwrap().len(), 1);
    }
}
