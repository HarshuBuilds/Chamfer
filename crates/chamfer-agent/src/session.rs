//! Project session: authoritative bundle, analysis index, jobs, audit log,
//! presence, event broadcast, and bounded artifact cache.

use crate::audit::AuditLog;
use crate::error::ToolError;
use crate::jobs::JobStore;
use crate::locks::{Lease, LockManager};
use crate::permissions::PermissionMode;
use chamfer_index::Index;
use chamfer_model::{Project, Resolution};
use chamfer_plugin::PluginRegistry;
use chamfer_store::{BranchStore, Bundle};
use chamfer_time::FrameRate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// Number of recent render/job events kept for live subscribers.
pub const EVENT_CHANNEL_CAPACITY: usize = 256;
/// Bounded in-memory artifact cache capacity.
pub const ARTIFACT_CACHE_CAPACITY: usize = 64;

/// Live presence for one connected actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresenceEntry {
    pub actor: String,
    pub mode: PermissionMode,
    pub playhead_ticks: i64,
    #[serde(default)]
    pub selection: Vec<String>,
    pub updated_ms: u64,
}

/// Metadata for a cached PNG artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtifactMeta {
    pub key: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub digest: String,
    pub cached: bool,
    #[serde(default)]
    pub time_ticks: Option<i64>,
    #[serde(default)]
    pub times_ticks: Vec<i64>,
    #[serde(default)]
    pub cells: Option<u32>,
}

/// Bounded FIFO cache of artifact metadata.
#[derive(Default)]
pub struct ArtifactCache {
    entries: HashMap<String, ArtifactMeta>,
    order: VecDeque<String>,
    capacity: usize,
}

impl ArtifactCache {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn get(&mut self, key: &str) -> Option<ArtifactMeta> {
        let mut meta = self.entries.get(key)?.clone();
        meta.cached = Path::new(&meta.path).is_file();
        if meta.cached {
            Some(meta)
        } else {
            self.entries.remove(key);
            self.order.retain(|entry| entry != key);
            None
        }
    }

    pub fn insert(&mut self, mut meta: ArtifactMeta) {
        meta.cached = true;
        let key = meta.key.clone();
        if let std::collections::hash_map::Entry::Occupied(mut entry) =
            self.entries.entry(key.clone())
        {
            entry.insert(meta);
            return;
        }
        while self.order.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, meta);
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// One open project session shared by all transports.
pub struct ProjectSession {
    pub id: String,
    pub path: PathBuf,
    pub bundle: Mutex<Bundle>,
    pub index: Mutex<Index>,
    pub jobs: Mutex<JobStore>,
    pub audit: AuditLog,
    pub events: broadcast::Sender<Value>,
    pub presence: Mutex<BTreeMap<String, PresenceEntry>>,
    pub cancel_flags: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub artifacts: Mutex<ArtifactCache>,
    pub branches: Mutex<BranchStore>,
    pub locks: Mutex<LockManager>,
    pub plugins: PluginRegistry,
    /// Per-agent undo bookkeeping: `(actor_filter, undone_source_revision)`.
    pub actor_undos: Mutex<Vec<(String, u64)>>,
}

impl ProjectSession {
    /// Open an existing `.chamfer` bundle and attach index, jobs, and audit state.
    pub fn open(path: &Path) -> Result<Arc<Self>, ToolError> {
        let path = path.to_path_buf();
        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let digest = blake3::hash(canonical.to_string_lossy().as_bytes()).to_hex();
        let id = format!("sess-{}", &digest[..16]);
        let bundle = Bundle::open(&path)
            .map_err(|err| ToolError::new("store_error", format!("cannot open bundle: {err}")))?;
        let index = Index::open(path.join("index.sqlite"))
            .map_err(|err| ToolError::internal(format!("cannot open index: {err}")))?;
        let jobs = JobStore::open(path.join("jobs.sqlite"))
            .map_err(|err| ToolError::internal(format!("cannot open job store: {err}")))?;
        let audit = AuditLog::new(path.join("logs/audit.jsonl"));
        let branches = BranchStore::open(path.join("branches"))
            .map_err(|err| ToolError::new("store_error", format!("cannot open branches: {err}")))?;
        let mut plugins = PluginRegistry::new();
        let _ = plugins.load_dir(&path.join("plugins"));
        if let Ok(cwd) = std::env::current_dir() {
            let _ = plugins.load_dir(&cwd.join("plugins"));
        }
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Ok(Arc::new(Self {
            id,
            path,
            bundle: Mutex::new(bundle),
            index: Mutex::new(index),
            jobs: Mutex::new(jobs),
            audit,
            events,
            presence: Mutex::new(BTreeMap::new()),
            cancel_flags: Mutex::new(HashMap::new()),
            artifacts: Mutex::new(ArtifactCache::new(ARTIFACT_CACHE_CAPACITY)),
            branches: Mutex::new(branches),
            locks: Mutex::new(LockManager::new()),
            plugins,
            actor_undos: Mutex::new(Vec::new()),
        }))
    }

    /// Open an existing bundle or create it when the path does not exist.
    pub fn open_or_create(
        path: &Path,
        name: &str,
        width: u32,
        height: u32,
        frame_rate: FrameRate,
    ) -> Result<Arc<Self>, ToolError> {
        if path.join("project.json").is_file() {
            return Self::open(path);
        }
        let project = Project::new_with_rate(name, frame_rate, Resolution { width, height });
        Bundle::create(path, project)
            .map_err(|err| ToolError::new("store_error", format!("cannot create bundle: {err}")))?;
        Self::open(path)
    }

    /// Broadcast a live event to WebSocket subscribers.
    pub fn publish(&self, event: Value) {
        let _ = self.events.send(event);
    }

    /// Current revision from the authoritative bundle.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.bundle
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .revision()
    }

    /// Update or create a presence entry and broadcast it.
    pub fn update_presence(
        &self,
        actor: &str,
        mode: PermissionMode,
        playhead_ticks: Option<i64>,
        selection: Option<Vec<String>>,
    ) -> PresenceEntry {
        let mut guard = self.presence.lock().unwrap_or_else(|err| err.into_inner());
        let entry = guard
            .entry(actor.to_owned())
            .or_insert_with(|| PresenceEntry {
                actor: actor.to_owned(),
                mode,
                playhead_ticks: 0,
                selection: Vec::new(),
                updated_ms: crate::audit::now_ms(),
            });
        if let Some(playhead) = playhead_ticks {
            entry.playhead_ticks = playhead;
        }
        if let Some(selection) = selection {
            entry.selection = selection;
        }
        entry.mode = mode;
        entry.updated_ms = crate::audit::now_ms();
        let entry = entry.clone();
        drop(guard);
        self.publish(json!({"type": "presence", "presence": entry}));
        entry
    }

    /// Snapshot of all connected actors' presence.
    #[must_use]
    pub fn presence_snapshot(&self) -> Vec<PresenceEntry> {
        self.presence
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Bounded artifact lookup.
    pub fn get_artifact(&self, key: &str) -> Option<ArtifactMeta> {
        self.artifacts
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(key)
    }

    /// Store artifact metadata in the bounded cache.
    pub fn store_artifact(&self, meta: ArtifactMeta) {
        self.artifacts
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(meta);
    }

    /// Check leases before a mutating tool call.
    pub fn check_locks(&self, actor: &str, resources: &[String]) -> Result<(), ToolError> {
        self.locks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .check(actor, resources)
    }

    /// Acquire leases and publish a live lock event.
    pub fn acquire_locks(
        &self,
        actor: &str,
        resources: &[String],
        ttl_ms: Option<u64>,
        note: Option<String>,
    ) -> Result<Vec<Lease>, ToolError> {
        let acquired = self
            .locks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .acquire(actor, resources, ttl_ms, note)?;
        self.publish(
            json!({"type": "locks", "action": "acquire", "actor": actor, "leases": acquired}),
        );
        Ok(acquired)
    }

    /// Release leases owned by `actor` and publish an event.
    pub fn release_locks(&self, actor: &str, resources: Option<&[String]>) -> Vec<Lease> {
        let released = self
            .locks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .release(actor, resources);
        if !released.is_empty() {
            self.publish(
                json!({"type": "locks", "action": "release", "actor": actor, "leases": released}),
            );
        }
        released
    }

    /// Release every lease owned by `actor` (used when a client disconnects).
    pub fn release_locks_for(&self, actor: &str) -> Vec<Lease> {
        let released = self
            .locks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .release_owner(actor);
        if !released.is_empty() {
            self.publish(json!({"type": "locks", "action": "released_on_disconnect", "actor": actor, "leases": released}));
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_cache_is_bounded_and_detects_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        std::fs::write(&path, b"png").unwrap();
        let mut cache = ArtifactCache::new(2);
        for key in ["a", "b", "c"] {
            cache.insert(ArtifactMeta {
                key: key.into(),
                path: path.display().to_string(),
                width: 1,
                height: 1,
                bytes: 3,
                digest: "d".into(),
                cached: true,
                time_ticks: None,
                times_ticks: Vec::new(),
                cells: None,
            });
        }
        assert_eq!(cache.len(), 2);
        assert!(cache.get("a").is_none());
        assert!(cache.get("c").is_some());
        std::fs::remove_file(&path).unwrap();
        assert!(cache.get("c").is_none());
    }
}
