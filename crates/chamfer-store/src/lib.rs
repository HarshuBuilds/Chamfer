//! Crash-safe `.chamfer` project bundle storage (ADR-006).
//!
//! Bundle layout:
//!
//! ```text
//! Name.chamfer/
//!   project.json            # snapshot { schema_version, revision, project }
//!   history/
//!     oplog.json            # committed log entries with forward/backward batches
//!     journal.json          # intent record for the in-flight commit
//!   autosave/
//!     project.json          # latest autosaved snapshot
//!   cache/ proxies/ thumbs/ waveforms/ logs/
//! ```
//!
//! Commit protocol: journal intent → snapshot → op log → autosave → remove
//! journal. Every file is written to a temporary file, fsynced, and atomically
//! renamed. On open, a leftover journal entry (or an op log ahead of the
//! snapshot) is replayed, so a kill at any point during save loses zero
//! committed batches.

pub mod branches;

pub use branches::{diff_projects, Branch, BranchBatch, BranchStore, BranchSummary, ProjectDiff};

use chamfer_model::{ModelError, Project};
use chamfer_ops::{ActionKind, Engine, HistoryEntry, OpBatch, OpError, Receipt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Current bundle format schema version.
pub const BUNDLE_SCHEMA_VERSION: u32 = 1;
/// Standard bundle directory extension.
pub const BUNDLE_EXTENSION: &str = "chamfer";

/// Errors from bundle storage.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Engine(#[from] OpError),
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error("bundle already exists at '{0}'")]
    BundleExists(String),
    #[error("invalid bundle at '{0}': {1}")]
    InvalidBundle(String, String),
    #[error("unsupported bundle schema version {found} (latest supported is {supported})")]
    UnsupportedSchemaVersion { found: u32, supported: u32 },
    #[error("bundle migration failed: {0}")]
    Migration(String),
    #[error("corrupt bundle: {0}")]
    Corrupt(String),
}

/// Snapshot stored in `project.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredProject {
    pub schema_version: u32,
    pub revision: u64,
    pub project: Project,
}

/// One committed record in the op log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub revision: u64,
    pub action: ActionKind,
    pub forward: OpBatch,
    pub backward: OpBatch,
    pub receipt: Receipt,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct OpLog {
    schema_version: u32,
    #[serde(default)]
    entries: Vec<LogEntry>,
}

/// What `Bundle::open_with_report` had to recover or clean during open.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenReport {
    /// The stored snapshot was migrated to the current bundle schema.
    pub migrated: bool,
    /// A leftover commit journal was replayed.
    pub journal_replayed: bool,
    /// Number of op-log entries applied on top of the stored snapshot.
    pub log_entries_replayed: usize,
    /// The bundle files were rewritten to a consistent state.
    pub repaired: bool,
    /// Stale atomic-write temp files removed from the bundle.
    pub cleaned_temp_files: usize,
}

/// An open, crash-safe project bundle with an authoritative engine.
pub struct Bundle {
    path: PathBuf,
    engine: Engine,
    entries: Vec<LogEntry>,
}

impl Bundle {
    /// Create a new bundle on disk. Fails if a bundle already exists there.
    pub fn create(path: impl AsRef<Path>, project: Project) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if path.exists() {
            if path.join("project.json").exists() {
                return Err(StoreError::BundleExists(path.display().to_string()));
            }
            if path.is_file() {
                return Err(StoreError::InvalidBundle(
                    path.display().to_string(),
                    "bundle path is a file".into(),
                ));
            }
            if fs::read_dir(&path)?.next().is_some() {
                return Err(StoreError::BundleExists(path.display().to_string()));
            }
        }
        let engine = Engine::new(project)?;
        fs::create_dir_all(&path)?;
        for directory in [
            "history",
            "autosave",
            "cache",
            "proxies",
            "thumbs",
            "waveforms",
            "logs",
        ] {
            fs::create_dir_all(path.join(directory))?;
        }
        let snapshot = StoredProject {
            schema_version: BUNDLE_SCHEMA_VERSION,
            revision: engine.revision(),
            project: engine.project().clone(),
        };
        atomic_write_json(&path.join("project.json"), &snapshot)?;
        let oplog = OpLog {
            schema_version: BUNDLE_SCHEMA_VERSION,
            entries: Vec::new(),
        };
        atomic_write_json(&path.join("history/oplog.json"), &oplog)?;
        let bundle = Self {
            path,
            engine,
            entries: Vec::new(),
        };
        bundle.autosave()?;
        Ok(bundle)
    }

    /// Open a bundle, migrating its schema and replaying any crash journal.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with_report(path).map(|(bundle, _)| bundle)
    }

    /// Open a bundle and return a [`OpenReport`] describing any recovery,
    /// repair, migration, or stale-temp cleanup that happened.
    pub fn open_with_report(path: impl AsRef<Path>) -> Result<(Self, OpenReport), StoreError> {
        let path = path.as_ref().to_path_buf();
        if !path.is_dir() {
            return Err(StoreError::InvalidBundle(
                path.display().to_string(),
                "bundle directory does not exist".into(),
            ));
        }
        let cleaned_temp_files = cleanup_stale_temp_files(&path)?;

        let (stored, migrated) = load_snapshot_with_fallback(&path)?;

        let oplog_path = path.join("history/oplog.json");
        let oplog: OpLog = if oplog_path.exists() {
            read_json(&oplog_path)?
        } else {
            OpLog {
                schema_version: BUNDLE_SCHEMA_VERSION,
                entries: Vec::new(),
            }
        };
        if oplog.schema_version > BUNDLE_SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchemaVersion {
                found: oplog.schema_version,
                supported: BUNDLE_SCHEMA_VERSION,
            });
        }
        let oplog_len = oplog.entries.len();
        let mut entries = oplog.entries;

        let journal_path = path.join("history/journal.json");
        let had_journal = journal_path.exists();
        if had_journal {
            let pending: LogEntry = read_json(&journal_path)?;
            if let Some(existing) = entries
                .iter()
                .find(|entry| entry.revision == pending.revision)
            {
                // The op log already contains the pending revision; make sure
                // the journal agrees and then let repair remove the journal.
                if existing != &pending {
                    return Err(StoreError::Corrupt(format!(
                        "journal revision {} conflicts with op log",
                        pending.revision
                    )));
                }
            } else {
                entries.push(pending);
            }
        }

        entries.sort_by_key(|entry| entry.revision);
        for (index, entry) in entries.iter().enumerate() {
            let expected = u64::try_from(index + 1)
                .map_err(|_| StoreError::Corrupt("revision counter overflow".into()))?;
            if entry.revision != expected {
                return Err(StoreError::Corrupt(format!(
                    "op log revision gap: expected {expected}, found {}",
                    entry.revision
                )));
            }
        }

        let last_revision = entries.last().map_or(0, |entry| entry.revision);
        if stored.revision > last_revision {
            return Err(StoreError::Corrupt(format!(
                "snapshot revision {} is ahead of op log revision {last_revision}",
                stored.revision
            )));
        }

        // Rebuild undo/redo stacks deterministically from the full log.
        let mut undo_stack: Vec<HistoryEntry> = Vec::new();
        let mut redo_stack: Vec<HistoryEntry> = Vec::new();
        for entry in &entries {
            let history_entry = HistoryEntry {
                forward: entry.forward.clone(),
                backward: entry.backward.clone(),
                receipt: entry.receipt.clone(),
            };
            match entry.action {
                ActionKind::Apply => {
                    undo_stack.push(history_entry);
                    redo_stack.clear();
                }
                ActionKind::Undo => {
                    if undo_stack.pop().is_none() {
                        return Err(StoreError::Corrupt(format!(
                            "undo entry at revision {} has no matching apply",
                            entry.revision
                        )));
                    }
                    redo_stack.push(history_entry);
                }
                ActionKind::Redo => {
                    if redo_stack.pop().is_none() {
                        return Err(StoreError::Corrupt(format!(
                            "redo entry at revision {} has no matching undo",
                            entry.revision
                        )));
                    }
                    undo_stack.push(history_entry);
                }
            }
        }

        // Replay log entries that are newer than the snapshot.
        let stored_revision = stored.revision;
        let mut project = stored.project;
        let mut running_revision = stored.revision;
        let log_ahead = entries.len() > oplog_len;
        let mut log_entries_replayed = 0usize;
        for entry in entries
            .iter()
            .filter(|entry| entry.revision > stored.revision)
        {
            let ops = match entry.action {
                ActionKind::Apply | ActionKind::Redo => entry.forward.ops.clone(),
                ActionKind::Undo => entry.backward.ops.clone(),
            };
            let batch = OpBatch::new(running_revision, ops);
            chamfer_ops::apply_batch(&mut project, &batch)?;
            running_revision = entry.revision;
            log_entries_replayed += 1;
        }

        let needs_repair = migrated
            || had_journal
            || log_ahead
            || stored_revision != last_revision
            || running_revision != last_revision;
        let engine = Engine::from_parts(project, running_revision, undo_stack, redo_stack)?;
        let bundle = Self {
            path: path.clone(),
            engine,
            entries,
        };
        if needs_repair {
            bundle.write_repair()?;
        }
        let report = OpenReport {
            migrated,
            journal_replayed: had_journal,
            log_entries_replayed,
            repaired: needs_repair,
            cleaned_temp_files,
        };
        Ok((bundle, report))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    #[must_use]
    pub fn project(&self) -> &Project {
        self.engine.project()
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.engine.revision()
    }

    #[must_use]
    pub fn entries(&self) -> &[LogEntry] {
        &self.entries
    }

    /// Apply a batch through the engine and commit it crash-safely.
    pub fn apply(&mut self, batch: OpBatch) -> Result<Receipt, StoreError> {
        let mut next = self.engine.clone();
        let receipt = next.apply(batch)?;
        let entry = {
            let history = next.undo_stack().last().ok_or_else(|| {
                StoreError::Corrupt("engine applied a batch without a history entry".into())
            })?;
            LogEntry {
                revision: receipt.revision,
                action: ActionKind::Apply,
                forward: history.forward.clone(),
                backward: history.backward.clone(),
                receipt: receipt.clone(),
            }
        };
        self.persist_commit(&next, &entry)?;
        self.engine = next;
        self.entries.push(entry);
        Ok(receipt)
    }

    /// Undo the latest batch and commit the undo crash-safely.
    pub fn undo(&mut self) -> Result<Receipt, StoreError> {
        let mut next = self.engine.clone();
        let history = next
            .undo_stack()
            .last()
            .cloned()
            .ok_or(OpError::NothingToUndo)?;
        let receipt = next.undo()?;
        let entry = LogEntry {
            revision: receipt.revision,
            action: ActionKind::Undo,
            forward: history.forward,
            backward: history.backward,
            receipt: receipt.clone(),
        };
        self.persist_commit(&next, &entry)?;
        self.engine = next;
        self.entries.push(entry);
        Ok(receipt)
    }

    /// Redo the latest undone batch and commit it crash-safely.
    pub fn redo(&mut self) -> Result<Receipt, StoreError> {
        let mut next = self.engine.clone();
        let history = next
            .redo_stack()
            .last()
            .cloned()
            .ok_or(OpError::NothingToRedo)?;
        let receipt = next.redo()?;
        let entry = LogEntry {
            revision: receipt.revision,
            action: ActionKind::Redo,
            forward: history.forward,
            backward: history.backward,
            receipt: receipt.clone(),
        };
        self.persist_commit(&next, &entry)?;
        self.engine = next;
        self.entries.push(entry);
        Ok(receipt)
    }

    /// Write the current snapshot to `autosave/project.json` atomically.
    pub fn autosave(&self) -> Result<(), StoreError> {
        self.write_autosave(&self.engine)
    }

    fn write_autosave(&self, engine: &Engine) -> Result<(), StoreError> {
        let snapshot = StoredProject {
            schema_version: BUNDLE_SCHEMA_VERSION,
            revision: engine.revision(),
            project: engine.project().clone(),
        };
        atomic_write_json(&self.path.join("autosave/project.json"), &snapshot)?;
        Ok(())
    }

    fn persist_commit(&self, engine: &Engine, entry: &LogEntry) -> Result<(), StoreError> {
        // 1. Journal intent (the durable commit point starts here).
        let journal_path = self.path.join("history/journal.json");
        atomic_write_json(&journal_path, entry)?;
        crash_point("after_journal");

        // 2. Snapshot of the new authoritative document.
        let snapshot = StoredProject {
            schema_version: BUNDLE_SCHEMA_VERSION,
            revision: engine.revision(),
            project: engine.project().clone(),
        };
        atomic_write_json(&self.path.join("project.json"), &snapshot)?;
        crash_point("after_snapshot");

        // 3. Full op log including the new entry.
        let mut entries = self.entries.clone();
        entries.push(entry.clone());
        let oplog = OpLog {
            schema_version: BUNDLE_SCHEMA_VERSION,
            entries,
        };
        atomic_write_json(&self.path.join("history/oplog.json"), &oplog)?;
        crash_point("after_oplog");

        // 4. Refresh autosave before clearing the journal.
        self.write_autosave(engine)?;
        crash_point("after_autosave");

        // 5. Clear the journal; the commit is fully materialized.
        match fs::remove_file(&journal_path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        Ok(())
    }

    fn write_repair(&self) -> Result<(), StoreError> {
        let snapshot = StoredProject {
            schema_version: BUNDLE_SCHEMA_VERSION,
            revision: self.engine.revision(),
            project: self.engine.project().clone(),
        };
        atomic_write_json(&self.path.join("project.json"), &snapshot)?;
        crash_point("repair_snapshot");
        let oplog = OpLog {
            schema_version: BUNDLE_SCHEMA_VERSION,
            entries: self.entries.clone(),
        };
        atomic_write_json(&self.path.join("history/oplog.json"), &oplog)?;
        crash_point("repair_oplog");
        self.write_autosave(&self.engine)?;
        crash_point("repair_autosave");
        let journal_path = self.path.join("history/journal.json");
        match fs::remove_file(&journal_path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        Ok(())
    }
}

/// Remove stale atomic-write temp files (`.name.<pid>.tmp`) left behind by a
/// process killed mid-write.
fn cleanup_stale_temp_files(bundle_path: &Path) -> Result<usize, StoreError> {
    let mut removed = 0usize;
    for directory in [
        bundle_path.to_path_buf(),
        bundle_path.join("history"),
        bundle_path.join("autosave"),
    ] {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') && name.ends_with(".tmp") && entry.path().is_file() {
                match fs::remove_file(entry.path()) {
                    Ok(()) => removed += 1,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err.into()),
                }
            }
        }
    }
    Ok(removed)
}

fn load_snapshot_with_fallback(path: &Path) -> Result<(StoredProject, bool), StoreError> {
    let primary_path = path.join("project.json");
    let primary = read_migrated_snapshot(&primary_path);
    match primary {
        Ok(result) => Ok(result),
        Err(primary_err) => {
            let autosave_path = path.join("autosave/project.json");
            match read_migrated_snapshot(&autosave_path) {
                Ok((stored, _)) => Ok((stored, true)),
                Err(_) => Err(primary_err),
            }
        }
    }
}

fn read_migrated_snapshot(path: &Path) -> Result<(StoredProject, bool), StoreError> {
    let value: Value = read_json(path)?;
    let original_version = value
        .get("schema_version")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let migrated = original_version < u64::from(BUNDLE_SCHEMA_VERSION);
    let stored = migrate_stored_project(value)?;
    stored.project.validate()?;
    Ok((stored, migrated))
}

/// Migrate a stored-project JSON value to the current bundle schema version.
///
/// Version 0 was a bare `Project` JSON object without the wrapper or model
/// `schema_version`/`assets`/`captions` defaults.
pub fn migrate_stored_project(value: Value) -> Result<StoredProject, StoreError> {
    let version = value
        .get("schema_version")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if version > u64::from(BUNDLE_SCHEMA_VERSION) {
        return Err(StoreError::UnsupportedSchemaVersion {
            found: u32::try_from(version).unwrap_or(u32::MAX),
            supported: BUNDLE_SCHEMA_VERSION,
        });
    }
    if version == 0 {
        let mut project_value = value;
        let object = project_value.as_object_mut().ok_or_else(|| {
            StoreError::Migration("legacy project.json must be a JSON object".into())
        })?;
        object.insert(
            "schema_version".into(),
            Value::from(chamfer_model::MODEL_SCHEMA_VERSION),
        );
        object
            .entry("assets")
            .or_insert_with(|| Value::Array(Vec::new()));
        object
            .entry("captions")
            .or_insert_with(|| Value::Array(Vec::new()));
        object
            .entry("sequences")
            .or_insert_with(|| Value::Array(Vec::new()));
        let project: Project = serde_json::from_value(project_value)
            .map_err(|err| StoreError::Migration(err.to_string()))?;
        let stored = StoredProject {
            schema_version: BUNDLE_SCHEMA_VERSION,
            revision: 0,
            project,
        };
        return migrate_stored_project(serde_json::to_value(stored)?);
    }
    let mut stored: StoredProject = serde_json::from_value(value)?;
    if stored.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(StoreError::Migration(format!(
            "no migration path from bundle schema {} to {}",
            stored.schema_version, BUNDLE_SCHEMA_VERSION
        )));
    }
    // Newer model schemas only add serde-defaulted fields (v2: track
    // transitions/effects/mute/solo; v3: brand kit, review notes, future
    // rules, taste profile, clip regeneration lock), so the wrapped JSON
    // needs only its version bumped.
    if stored.project.schema_version < chamfer_model::MODEL_SCHEMA_VERSION {
        if let Ok(mut project_value) = serde_json::to_value(&stored.project) {
            if let Some(object) = project_value.as_object_mut() {
                object.insert(
                    "schema_version".into(),
                    Value::from(chamfer_model::MODEL_SCHEMA_VERSION),
                );
            }
            stored.project = serde_json::from_value(project_value)
                .map_err(|err| StoreError::Migration(err.to_string()))?;
        }
    }
    Ok(stored)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, StoreError> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(StoreError::from)
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let parent = path.parent().ok_or_else(|| {
        StoreError::InvalidBundle(path.display().to_string(), "path has no parent".into())
    })?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            StoreError::InvalidBundle(path.display().to_string(), "invalid file name".into())
        })?;
    let temp_path = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    {
        let mut file = File::create(&temp_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    if let Err(err) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(err.into());
    }
    Ok(())
}

/// Test-only crash injection: when `CHAMFER_TEST_CRASH_AT` names this point in
/// a debug build, abort the process immediately to simulate a forced kill.
fn crash_point(name: &str) {
    #[cfg(debug_assertions)]
    {
        if let Ok(target) = std::env::var("CHAMFER_TEST_CRASH_AT") {
            if target == name {
                // Terminate abruptly without unwinding or flushing destructors,
                // exactly like an external kill during the save protocol.
                std::process::exit(137);
            }
        }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = name;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_model::{Clip, ClipId, TrackId};
    use chamfer_ops::Op;
    use chamfer_time::{Tick, TimeRange};

    fn secs(value: i64) -> Tick {
        Tick::from_seconds(value).unwrap()
    }

    fn add_clip_op(id: &str, start: i64, duration: i64) -> Op {
        Op::AddClip {
            track_id: TrackId::new("V1"),
            clip: Clip::new(ClipId::new(id), id, secs(start), secs(duration)),
            overlap: chamfer_ops::OverlapPolicy::Reject,
        }
    }

    #[test]
    fn create_apply_reopen_undo_redo_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Demo.chamfer");
        let mut bundle = Bundle::create(&path, Project::new("Demo")).unwrap();
        assert_eq!(bundle.revision(), 0);
        assert!(path.join("project.json").is_file());
        assert!(path.join("history/oplog.json").is_file());
        assert!(path.join("autosave/project.json").is_file());
        for sub in ["cache", "proxies", "thumbs", "waveforms", "logs"] {
            assert!(path.join(sub).is_dir());
        }

        let receipt = bundle
            .apply(OpBatch::new(
                0,
                vec![add_clip_op("clip-1", 0, 5), add_clip_op("clip-2", 5, 5)],
            ))
            .unwrap();
        assert_eq!(receipt.revision, 1);
        let after1 = bundle.project().clone();
        bundle.undo().unwrap();
        assert_eq!(bundle.revision(), 2);
        assert!(bundle.project().find_track("V1").unwrap().clips.is_empty());

        drop(bundle);
        let mut reopened = Bundle::open(&path).unwrap();
        assert_eq!(reopened.revision(), 2);
        assert!(reopened
            .project()
            .find_track("V1")
            .unwrap()
            .clips
            .is_empty());
        assert!(reopened.engine().can_redo());
        let receipt = reopened.redo().unwrap();
        assert_eq!(receipt.revision, 3);
        assert_eq!(reopened.project(), &after1);
        assert_eq!(reopened.entries().len(), 3);
        assert!(!path.join("history/journal.json").exists());

        // Undo and redo survive another reopen.
        drop(reopened);
        let reopened = Bundle::open(&path).unwrap();
        assert_eq!(reopened.revision(), 3);
        assert_eq!(reopened.project(), &after1);
        assert!(reopened.engine().can_undo());
        assert_eq!(
            reopened
                .entries()
                .iter()
                .map(|e| e.action)
                .collect::<Vec<_>>(),
            vec![ActionKind::Apply, ActionKind::Undo, ActionKind::Redo]
        );
    }

    #[test]
    fn create_rejects_existing_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Demo.chamfer");
        let _bundle = Bundle::create(&path, Project::new("Demo")).unwrap();
        let err = Bundle::create(&path, Project::new("Demo")).err().unwrap();
        assert!(matches!(err, StoreError::BundleExists(_)));
    }

    #[test]
    fn migrates_version_zero_bundle_and_rewrites_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Legacy.chamfer");
        fs::create_dir_all(path.join("history")).unwrap();
        fs::write(
            path.join("project.json"),
            r#"{"id":"project-1","name":"Legacy","sequences":[]}"#,
        )
        .unwrap();
        let bundle = Bundle::open(&path).unwrap();
        assert_eq!(bundle.revision(), 0);
        assert_eq!(bundle.project().name, "Legacy");
        assert_eq!(
            bundle.project().schema_version,
            chamfer_model::MODEL_SCHEMA_VERSION
        );
        assert!(bundle.project().assets.is_empty());
        assert!(bundle.project().captions.is_empty());
        let rewritten: Value =
            serde_json::from_str(&fs::read_to_string(path.join("project.json")).unwrap()).unwrap();
        assert_eq!(rewritten["schema_version"], 1);
        assert_eq!(rewritten["project"]["name"], "Legacy");
    }

    #[test]
    fn migrates_model_v2_document_to_v3_defaults() {
        let value = serde_json::json!({
            "schema_version": 1,
            "revision": 3,
            "project": {
                "schema_version": 2,
                "id": "project-1",
                "name": "V2 Doc",
                "assets": [],
                "sequences": [],
                "captions": []
            }
        });
        let stored = migrate_stored_project(value).expect("migration should succeed");
        assert_eq!(
            stored.project.schema_version,
            chamfer_model::MODEL_SCHEMA_VERSION
        );
        assert_eq!(stored.project.name, "V2 Doc");
        assert!(stored.project.brand_kit.is_none());
        assert!(stored.project.review_notes.is_empty());
        assert!(stored.project.future_rules.is_empty());
        assert_eq!(stored.project.taste, chamfer_model::TasteProfile::default());
        stored
            .project
            .validate()
            .expect("migrated project validates");
    }

    #[test]
    fn rejects_future_schema_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Future.chamfer");
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("project.json"),
            r#"{"schema_version":99,"revision":0,"project":{}}"#,
        )
        .unwrap();
        let err = Bundle::open(&path).err().unwrap();
        assert!(matches!(
            err,
            StoreError::UnsupportedSchemaVersion { found: 99, .. }
        ));
        let future_value = serde_json::json!({"schema_version": 7});
        assert!(matches!(
            migrate_stored_project(future_value),
            Err(StoreError::UnsupportedSchemaVersion { found: 7, .. })
        ));
    }

    #[test]
    fn autosave_recovers_when_primary_snapshot_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Auto.chamfer");
        let mut bundle = Bundle::create(&path, Project::new("Auto")).unwrap();
        bundle
            .apply(OpBatch::new(0, vec![add_clip_op("clip-1", 0, 5)]))
            .unwrap();
        bundle.autosave().unwrap();
        let expected_project = bundle.project().clone();
        let expected_revision = bundle.revision();
        drop(bundle);

        fs::remove_file(path.join("project.json")).unwrap();
        let recovered = Bundle::open(&path).unwrap();
        assert_eq!(recovered.revision(), expected_revision);
        assert_eq!(recovered.project(), &expected_project);
        // Repair rewrote the primary snapshot.
        assert!(path.join("project.json").is_file());
    }

    #[test]
    fn journal_entry_replayed_when_snapshot_lags() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Journal.chamfer");
        let mut bundle = Bundle::create(&path, Project::new("Journal")).unwrap();
        bundle
            .apply(OpBatch::new(0, vec![add_clip_op("clip-1", 0, 5)]))
            .unwrap();
        let snapshot_before = fs::read(path.join("project.json")).unwrap();
        let oplog_before = fs::read(path.join("history/oplog.json")).unwrap();
        let entry = bundle.entries().last().unwrap().clone();
        drop(bundle);

        // Simulate a kill after journal write: snapshot/oplog are old, journal has rev 1.
        fs::write(path.join("project.json"), &snapshot_before).unwrap();
        let mut stale_snapshot: StoredProject = serde_json::from_slice(&snapshot_before).unwrap();
        stale_snapshot.revision = 0;
        stale_snapshot.project = Project::new("Journal");
        fs::write(
            path.join("project.json"),
            serde_json::to_vec_pretty(&stale_snapshot).unwrap(),
        )
        .unwrap();
        let mut stale_log: OpLog = serde_json::from_slice(&oplog_before).unwrap();
        stale_log.entries.clear();
        fs::write(
            path.join("history/oplog.json"),
            serde_json::to_vec_pretty(&stale_log).unwrap(),
        )
        .unwrap();
        fs::write(
            path.join("history/journal.json"),
            serde_json::to_vec_pretty(&entry).unwrap(),
        )
        .unwrap();

        let recovered = Bundle::open(&path).unwrap();
        assert_eq!(recovered.revision(), 1);
        assert_eq!(recovered.project().find_track("V1").unwrap().clips.len(), 1);
        assert_eq!(
            recovered.project().find_track("V1").unwrap().clips[0].id,
            ClipId::new("clip-1")
        );
        assert!(!path.join("history/journal.json").exists());
        let repaired: StoredProject =
            serde_json::from_slice(&fs::read(path.join("project.json")).unwrap()).unwrap();
        assert_eq!(repaired.revision, 1);
    }

    #[test]
    fn journal_conflict_and_gaps_are_reported_as_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Corrupt.chamfer");
        let mut bundle = Bundle::create(&path, Project::new("Corrupt")).unwrap();
        bundle
            .apply(OpBatch::new(0, vec![add_clip_op("clip-1", 0, 5)]))
            .unwrap();
        let entry = bundle.entries().last().unwrap().clone();
        drop(bundle);
        let mut conflicting = entry;
        conflicting.receipt.revision = 99;
        fs::write(
            path.join("history/journal.json"),
            serde_json::to_vec_pretty(&conflicting).unwrap(),
        )
        .unwrap();
        let err = Bundle::open(&path).err().unwrap();
        assert!(matches!(err, StoreError::Corrupt(_)));
    }

    #[test]
    fn captions_and_tracks_round_trip_in_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Cap.chamfer");
        let mut bundle = Bundle::create(&path, Project::new("Cap")).unwrap();
        let caption = chamfer_model::Caption::new(
            chamfer_model::CaptionId::new("cap-1"),
            "hello",
            TimeRange::new(secs(0), secs(2)).unwrap(),
        )
        .unwrap();
        bundle
            .apply(OpBatch::new(
                0,
                vec![
                    Op::AddCaption { caption },
                    Op::SetTrackEnabled {
                        track_id: TrackId::new("A1"),
                        enabled: false,
                    },
                ],
            ))
            .unwrap();
        drop(bundle);
        let reopened = Bundle::open(&path).unwrap();
        assert_eq!(reopened.project().captions.len(), 1);
        assert!(!reopened.project().find_track("A1").unwrap().enabled);
    }
}
