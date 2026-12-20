//! Branches and versions (M6-01): fork the project snapshot at a revision,
//! apply batches on the branch, diff against the main line, and collect ops
//! for merge or cherry-pick through the normal op bus.
//!
//! Branches live under `<bundle>/branches/<id>.json`. They hold a full project
//! snapshot plus the ordered list of batches applied on the branch, so a merge
//! or cherry-pick is just a replay of typed ops that validates against main.

use crate::StoreError;
use chamfer_model::Project;
use chamfer_ops::{apply_batch, Op, OpBatch, Receipt};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One batch applied on a branch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BranchBatch {
    pub id: String,
    pub revision: u64,
    pub ops: Vec<Op>,
    #[serde(default)]
    pub intent: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub summary: Vec<String>,
}

/// A named branch with its full project state and batch history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Branch {
    pub id: String,
    pub name: String,
    pub base_revision: u64,
    pub revision: u64,
    pub project: Project,
    #[serde(default)]
    pub batches: Vec<BranchBatch>,
    pub created_ms: u64,
    pub updated_ms: u64,
}

/// Compact branch listing entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchSummary {
    pub id: String,
    pub name: String,
    pub base_revision: u64,
    pub revision: u64,
    pub batch_count: usize,
    pub created_ms: u64,
    pub updated_ms: u64,
}

impl From<&Branch> for BranchSummary {
    fn from(branch: &Branch) -> Self {
        Self {
            id: branch.id.clone(),
            name: branch.name.clone(),
            base_revision: branch.base_revision,
            revision: branch.revision,
            batch_count: branch.batches.len(),
            created_ms: branch.created_ms,
            updated_ms: branch.updated_ms,
        }
    }
}

/// Structural diff between two projects at the timeline level.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectDiff {
    pub identical: bool,
    pub count: usize,
    pub clips_added: Vec<String>,
    pub clips_removed: Vec<String>,
    pub clips_changed: Vec<String>,
    pub captures_added: Vec<String>,
    pub captions_removed: Vec<String>,
    pub captions_changed: Vec<String>,
    pub assets_added: Vec<String>,
    pub assets_removed: Vec<String>,
    pub tracks_changed: Vec<String>,
}

impl ProjectDiff {
    /// Human-readable summary lines (one per change class).
    #[must_use]
    pub fn summary(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (label, items) in [
            ("clips added", &self.clips_added),
            ("clips removed", &self.clips_removed),
            ("clips changed", &self.clips_changed),
            ("captions added", &self.captures_added),
            ("captions removed", &self.captions_removed),
            ("captions changed", &self.captions_changed),
            ("assets added", &self.assets_added),
            ("assets removed", &self.assets_removed),
            ("tracks changed", &self.tracks_changed),
        ] {
            if !items.is_empty() {
                lines.push(format!("{label}: {}", items.join(", ")));
            }
        }
        lines
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "branch".to_owned()
    } else {
        out
    }
}

fn write_branch(dir: &Path, branch: &Branch) -> Result<(), StoreError> {
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", branch.id));
    let tmp = dir.join(format!(".{}.json.tmp", branch.id));
    let text = serde_json::to_string_pretty(branch)?;
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

fn clip_map(project: &Project) -> BTreeMap<String, (String, &chamfer_model::Clip)> {
    let mut map = BTreeMap::new();
    for sequence in &project.sequences {
        for track in &sequence.tracks {
            for clip in &track.clips {
                map.insert(
                    format!("{}:{}", track.id, clip.id),
                    (track.id.to_string(), clip),
                );
            }
        }
    }
    map
}

fn caption_map(project: &Project) -> BTreeMap<String, &chamfer_model::Caption> {
    project
        .captions
        .iter()
        .map(|caption| (caption.id.to_string(), caption))
        .collect()
}

fn asset_map(project: &Project) -> BTreeMap<String, &chamfer_model::Asset> {
    project
        .assets
        .iter()
        .map(|asset| (asset.id.to_string(), asset))
        .collect()
}

/// Diff two projects on clip, caption, asset, and track-flag level.
#[must_use]
pub fn diff_projects(before: &Project, after: &Project) -> ProjectDiff {
    let before_clips = clip_map(before);
    let after_clips = clip_map(after);
    let mut diff = ProjectDiff::default();
    for (key, (_, after_clip)) in &after_clips {
        match before_clips.get(key) {
            None => diff.clips_added.push(key.clone()),
            Some((_, before_clip)) if before_clip != after_clip => {
                diff.clips_changed.push(key.clone());
            }
            Some(_) => {}
        }
    }
    for key in before_clips.keys() {
        if !after_clips.contains_key(key) {
            diff.clips_removed.push(key.clone());
        }
    }
    let before_captions = caption_map(before);
    let after_captions = caption_map(after);
    for (id, caption) in &after_captions {
        match before_captions.get(id) {
            None => diff.captures_added.push((*id).clone()),
            Some(old) if old != caption => diff.captions_changed.push((*id).clone()),
            Some(_) => {}
        }
    }
    for id in before_captions.keys() {
        if !after_captions.contains_key(id) {
            diff.captions_removed.push(id.clone());
        }
    }
    let before_assets = asset_map(before);
    let after_assets = asset_map(after);
    for (id, asset) in &after_assets {
        if !before_assets.get(id).is_some_and(|old| *old == *asset) {
            diff.assets_added.push((*id).clone());
        }
    }
    for id in before_assets.keys() {
        if !after_assets.contains_key(id) {
            diff.assets_removed.push(id.clone());
        }
    }
    for after_seq in &after.sequences {
        let Some(before_seq) = before.sequence_by_id(&after_seq.id) else {
            diff.tracks_changed
                .push(format!("sequence:{}", after_seq.id));
            continue;
        };
        for after_track in &after_seq.tracks {
            let Some(before_track) = before_seq.track(&after_track.id) else {
                diff.tracks_changed
                    .push(format!("added:{}", after_track.id));
                continue;
            };
            if before_track.enabled != after_track.enabled
                || before_track.muted != after_track.muted
                || before_track.solo != after_track.solo
                || before_track.effects != after_track.effects
                || before_track.transitions != after_track.transitions
            {
                diff.tracks_changed.push(after_track.id.to_string());
            }
        }
        for before_track in &before_seq.tracks {
            if after_seq.track(&before_track.id).is_none() {
                diff.tracks_changed
                    .push(format!("removed:{}", before_track.id));
            }
        }
    }
    diff.count = diff.clips_added.len()
        + diff.clips_removed.len()
        + diff.clips_changed.len()
        + diff.captures_added.len()
        + diff.captions_removed.len()
        + diff.captions_changed.len()
        + diff.assets_added.len()
        + diff.assets_removed.len()
        + diff.tracks_changed.len();
    diff.identical = diff.count == 0;
    diff
}

/// Persistent branch store rooted in `<bundle>/branches`.
pub struct BranchStore {
    dir: PathBuf,
    branches: Vec<Branch>,
}

impl BranchStore {
    /// Open or create a branch directory and load all branch files.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, StoreError> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;
        let mut branches = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let text = fs::read_to_string(&path)?;
            match serde_json::from_str::<Branch>(&text) {
                Ok(branch) => branches.push(branch),
                Err(err) => {
                    return Err(StoreError::Corrupt(format!(
                        "branch file '{}' is invalid: {err}",
                        path.display()
                    )))
                }
            }
        }
        branches.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Self { dir, branches })
    }

    /// Directory holding branch JSON files.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// List branch summaries in id order.
    #[must_use]
    pub fn list(&self) -> Vec<BranchSummary> {
        self.branches.iter().map(BranchSummary::from).collect()
    }

    /// Find a branch by id or name.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Branch> {
        self.branches
            .iter()
            .find(|branch| branch.id == key || branch.name == key)
    }

    fn locate_mut(&mut self, key: &str) -> Option<&mut Branch> {
        self.branches
            .iter_mut()
            .find(|branch| branch.id == key || branch.name == key)
    }

    /// Fork a branch from a project snapshot at `base_revision`.
    pub fn create(
        &mut self,
        name: &str,
        base_revision: u64,
        project: &Project,
    ) -> Result<Branch, StoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::InvalidBundle(
                self.dir.display().to_string(),
                "branch name must not be empty".into(),
            ));
        }
        if self.branches.iter().any(|branch| branch.name == name) {
            return Err(StoreError::InvalidBundle(
                self.dir.display().to_string(),
                format!("branch '{name}' already exists"),
            ));
        }
        project.validate()?;
        let base_slug = slug(name);
        let mut id = base_slug.clone();
        let mut suffix = 2u32;
        while self.branches.iter().any(|branch| branch.id == id) {
            id = format!("{base_slug}-{suffix}");
            suffix += 1;
        }
        let now = now_ms();
        let branch = Branch {
            id,
            name: name.to_owned(),
            base_revision,
            revision: base_revision,
            project: project.clone(),
            batches: Vec::new(),
            created_ms: now,
            updated_ms: now,
        };
        write_branch(&self.dir, &branch)?;
        self.branches.push(branch.clone());
        self.branches.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(branch)
    }

    /// Apply a typed op batch to a branch. The branch revision advances by one.
    pub fn apply(
        &mut self,
        key: &str,
        base_revision: Option<u64>,
        ops: Vec<Op>,
        intent: Option<String>,
        actor: Option<String>,
    ) -> Result<(Receipt, Branch), StoreError> {
        let dir_name = self.dir.display().to_string();
        let branch = self.locate_mut(key).ok_or_else(|| {
            StoreError::InvalidBundle(dir_name, format!("branch '{key}' not found"))
        })?;
        if let Some(provided) = base_revision {
            if provided != branch.revision {
                return Err(StoreError::Engine(chamfer_ops::OpError::StaleRevision {
                    expected: branch.revision,
                    provided,
                }));
            }
        }
        let mut candidate = branch.project.clone();
        let receipt = apply_batch(&mut candidate, &OpBatch::new(branch.revision, ops.clone()))
            .map_err(StoreError::Engine)?;
        branch.project = candidate;
        branch.revision = receipt.revision;
        branch.updated_ms = now_ms();
        let batch_id = format!("b-{}", branch.batches.len() + 1);
        branch.batches.push(BranchBatch {
            id: batch_id,
            revision: receipt.revision,
            ops,
            intent,
            actor,
            summary: receipt.summary.clone(),
        });
        let updated = branch.clone();
        write_branch(&self.dir, &updated)?;
        Ok((receipt, updated))
    }

    /// Structural diff between the branch project and a main project.
    pub fn diff(&self, key: &str, main_project: &Project) -> Result<ProjectDiff, StoreError> {
        let branch = self.get(key).ok_or_else(|| {
            StoreError::InvalidBundle(
                self.dir.display().to_string(),
                format!("branch '{key}' not found"),
            )
        })?;
        Ok(diff_projects(main_project, &branch.project))
    }

    /// Collect ops to merge or cherry-pick from a branch.
    ///
    /// `selection` is an optional list of zero-based batch indexes; `None`
    /// selects every batch in order.
    pub fn merge_ops(
        &self,
        key: &str,
        selection: Option<&[usize]>,
    ) -> Result<(Vec<Op>, Vec<String>), StoreError> {
        let branch = self.get(key).ok_or_else(|| {
            StoreError::InvalidBundle(
                self.dir.display().to_string(),
                format!("branch '{key}' not found"),
            )
        })?;
        let indexes: Vec<usize> = match selection {
            Some(indexes) => {
                for index in indexes {
                    if *index >= branch.batches.len() {
                        return Err(StoreError::InvalidBundle(
                            self.dir.display().to_string(),
                            format!(
                                "batch index {index} is out of range (branch has {} batch(es))",
                                branch.batches.len()
                            ),
                        ));
                    }
                }
                let mut sorted = indexes.to_vec();
                sorted.sort_unstable();
                sorted.dedup();
                sorted
            }
            None => (0..branch.batches.len()).collect(),
        };
        let mut ops = Vec::new();
        let mut ids = Vec::new();
        for index in indexes {
            let batch = &branch.batches[index];
            ops.extend(batch.ops.iter().cloned());
            ids.push(batch.id.clone());
        }
        Ok((ops, ids))
    }

    /// Delete a branch and its file. Returns true when it existed.
    pub fn remove(&mut self, key: &str) -> Result<bool, StoreError> {
        let Some(index) = self
            .branches
            .iter()
            .position(|branch| branch.id == key || branch.name == key)
        else {
            return Ok(false);
        };
        let branch = self.branches.remove(index);
        let path = self.dir.join(format!("{}.json", branch.id));
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(true)
    }
}
