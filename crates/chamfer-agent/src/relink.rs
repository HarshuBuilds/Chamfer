//! Missing-media detection and folder-based relink planning (M5-04).
//!
//! The plan is pure filesystem inspection: it never mutates the project.
//! Callers turn matched assets into `Op::RelinkAsset` batches through the one
//! command bus so relinks stay atomic, attributed, undoable, and persisted.

use chamfer_model::{AssetId, Project};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Maximum files examined while scanning a relink folder.
pub const MAX_RELINK_SCAN_FILES: usize = 20_000;
/// Maximum directory depth for recursive relink scans.
pub const MAX_RELINK_SCAN_DEPTH: usize = 16;

/// An asset whose file cannot be found on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingAssetInfo {
    pub asset_id: String,
    pub name: String,
    pub path: String,
    pub resolved_path: String,
}

/// One missing asset matched to a unique replacement file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelinkMatch {
    pub asset_id: String,
    pub name: String,
    pub old_path: String,
    pub new_path: String,
}

/// A missing asset that could not be matched unambiguously.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelinkProblem {
    pub asset_id: String,
    pub name: String,
    pub reason: String,
    pub candidates: Vec<String>,
}

/// Result of scanning a folder for relink candidates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderRelinkPlan {
    pub search_root: String,
    pub scanned_files: usize,
    pub missing: Vec<MissingAssetInfo>,
    pub resolved: Vec<RelinkMatch>,
    pub unresolved: Vec<RelinkProblem>,
}

/// Resolve an asset path relative to the bundle directory.
#[must_use]
pub fn resolve_asset_path(path: &str, bundle_dir: &Path) -> PathBuf {
    chamfer_audio::resolve_asset_path(path, Some(bundle_dir))
}

/// True when the asset resolves to an existing file.
#[must_use]
pub fn asset_online(path: &str, bundle_dir: &Path) -> bool {
    resolve_asset_path(path, bundle_dir).is_file()
}

/// All assets whose files are currently offline.
#[must_use]
pub fn missing_assets(project: &Project, bundle_dir: &Path) -> Vec<MissingAssetInfo> {
    project
        .assets
        .iter()
        .filter_map(|asset| {
            let resolved = resolve_asset_path(&asset.path, bundle_dir);
            if resolved.is_file() {
                None
            } else {
                Some(MissingAssetInfo {
                    asset_id: asset.id.to_string(),
                    name: asset.name.clone(),
                    path: asset.path.clone(),
                    resolved_path: resolved.display().to_string(),
                })
            }
        })
        .collect()
}

/// Plan a folder-based relink: match every missing asset (or only `only_ids`)
/// to a file under `search_root` with the same file name (case-insensitive,
/// with an exact-case tiebreaker for a unique match).
pub fn plan_folder_relink(
    project: &Project,
    bundle_dir: &Path,
    search_root: &Path,
    recursive: bool,
    only_ids: Option<&[String]>,
) -> Result<FolderRelinkPlan, std::io::Error> {
    if !search_root.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "relink folder '{}' does not exist or is not a directory",
                search_root.display()
            ),
        ));
    }
    let mut missing = missing_assets(project, bundle_dir);
    if let Some(only) = only_ids {
        missing.retain(|entry| only.iter().any(|id| id == &entry.asset_id));
    }
    let files = collect_files(search_root, recursive)?;
    let mut by_name: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for file in &files {
        if let Some(name) = file.file_name().and_then(|name| name.to_str()) {
            by_name
                .entry(name.to_ascii_lowercase())
                .or_default()
                .push(file.clone());
        }
    }
    let mut resolved = Vec::new();
    let mut unresolved = Vec::new();
    for asset in &missing {
        let original = Path::new(&asset.resolved_path);
        let Some(target_name) = original
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
        else {
            unresolved.push(RelinkProblem {
                asset_id: asset.asset_id.clone(),
                name: asset.name.clone(),
                reason: "original asset path has no file name".to_owned(),
                candidates: Vec::new(),
            });
            continue;
        };
        let mut candidates = by_name
            .get(&target_name.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default();
        candidates.sort();
        let exact: Vec<PathBuf> = candidates
            .iter()
            .filter(|candidate| {
                candidate
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name == target_name)
            })
            .cloned()
            .collect();
        let selected = match (candidates.len(), exact.len()) {
            (0, _) => None,
            (1, _) => candidates.first().cloned(),
            (_, 1) => exact.first().cloned(),
            _ => None,
        };
        match selected {
            Some(path) => resolved.push(RelinkMatch {
                asset_id: asset.asset_id.clone(),
                name: asset.name.clone(),
                old_path: asset.path.clone(),
                new_path: path.display().to_string(),
            }),
            None => {
                let reason = if candidates.is_empty() {
                    format!(
                        "no file named '{target_name}' found under {}",
                        search_root.display()
                    )
                } else {
                    format!(
                        "{} files named '{target_name}' found; relink this asset explicitly",
                        candidates.len()
                    )
                };
                unresolved.push(RelinkProblem {
                    asset_id: asset.asset_id.clone(),
                    name: asset.name.clone(),
                    reason,
                    candidates: candidates
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect(),
                });
            }
        }
    }
    Ok(FolderRelinkPlan {
        search_root: search_root.display().to_string(),
        scanned_files: files.len(),
        missing,
        resolved,
        unresolved,
    })
}

/// Turn matched relinks into typed ops. The ids are kept as strings so callers
/// can validate them against the project first.
#[must_use]
pub fn relink_matches_to_ops(matches: &[RelinkMatch]) -> Vec<chamfer_ops::Op> {
    matches
        .iter()
        .map(|entry| chamfer_ops::Op::RelinkAsset {
            asset_id: AssetId::new(&entry.asset_id),
            path: entry.new_path.clone(),
        })
        .collect()
}

fn collect_files(root: &Path, recursive: bool) -> Result<Vec<PathBuf>, std::io::Error> {
    let mut files = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::path);
        for entry in entries {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if recursive && depth < MAX_RELINK_SCAN_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file() {
                if files.len() >= MAX_RELINK_SCAN_FILES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!(
                            "relink scan exceeded {MAX_RELINK_SCAN_FILES} files under {}",
                            root.display()
                        ),
                    ));
                }
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_model::{Asset, AssetKind, Project, Resolution};
    use chamfer_time::FrameRate;

    fn project_with_assets() -> Project {
        let mut project = Project::new_with_rate(
            "relink",
            FrameRate::FPS_30,
            Resolution {
                width: 1920,
                height: 1080,
            },
        );
        let mut a = Asset::new(AssetId::new("a1"), "clip.mp4", "media/clip.mp4");
        a.kind = AssetKind::Video;
        let mut b = Asset::new(AssetId::new("a2"), "music.wav", "media/music.wav");
        b.kind = AssetKind::Audio;
        project.assets.push(a);
        project.assets.push(b);
        project
    }

    #[test]
    fn folder_plan_matches_unique_names_and_reports_missing_or_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("project.chamfer");
        std::fs::create_dir_all(&bundle).unwrap();
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).unwrap();
        let moved = dir.path().join("moved");
        std::fs::create_dir_all(moved.join("nested")).unwrap();
        std::fs::write(moved.join("nested/CLIP.MP4"), b"video").unwrap();
        std::fs::write(moved.join("other.txt"), b"other").unwrap();
        let project = project_with_assets();
        let plan = plan_folder_relink(&project, &bundle, &moved, true, None).unwrap();
        assert_eq!(plan.missing.len(), 2);
        assert_eq!(plan.resolved.len(), 1);
        assert_eq!(plan.resolved[0].asset_id, "a1");
        assert!(plan.resolved[0].new_path.ends_with("CLIP.MP4"));
        assert_eq!(plan.unresolved.len(), 1);
        assert_eq!(plan.unresolved[0].asset_id, "a2");

        // Adding a matching file resolves the audio asset too.
        std::fs::write(moved.join("music.wav"), b"audio").unwrap();
        let plan = plan_folder_relink(&project, &bundle, &moved, true, None).unwrap();
        assert_eq!(plan.resolved.len(), 2);
        assert_eq!(plan.unresolved.len(), 0);

        // Two files with the same name in different folders are ambiguous.
        std::fs::create_dir_all(moved.join("second")).unwrap();
        std::fs::write(moved.join("second/music.wav"), b"audio2").unwrap();
        let plan = plan_folder_relink(&project, &bundle, &moved, true, None).unwrap();
        assert_eq!(plan.resolved.len(), 1);
        assert_eq!(plan.unresolved.len(), 1);
        assert_eq!(plan.unresolved[0].asset_id, "a2");
        assert_eq!(plan.unresolved[0].candidates.len(), 2);

        // Non-recursive scans only see top-level files (other.txt, music.wav).
        let plan = plan_folder_relink(&project, &bundle, &moved, false, None).unwrap();
        assert_eq!(plan.scanned_files, 2);
    }

    #[test]
    fn missing_assets_resolve_relative_paths_against_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("project.chamfer");
        std::fs::create_dir_all(&bundle).unwrap();
        let project = project_with_assets();
        let missing = missing_assets(&project, &bundle);
        assert_eq!(missing.len(), 2);
        assert!(
            missing[0].resolved_path.ends_with("media/clip.mp4")
                || missing[0].resolved_path.ends_with("media\\clip.mp4")
        );
        std::fs::create_dir_all(bundle.join("media")).unwrap();
        std::fs::write(bundle.join("media/clip.mp4"), b"video").unwrap();
        assert!(asset_online("media/clip.mp4", &bundle));
        assert!(!asset_online("media/music.wav", &bundle));
    }
}
