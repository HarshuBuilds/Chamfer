//! LUT library management (M6-04): named `.cube` LUTs stored under
//! `<bundle>/luts/` and resolved by the evaluator via `lut3d` `lut_name`.

use crate::error::RenderError;
use chamfer_compositor::effects::parse_cube;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Directory under the bundle that holds managed LUTs.
pub const LUT_DIR: &str = "luts";

/// Metadata for one registered LUT.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LutEntry {
    pub name: String,
    pub path: String,
    pub size: u32,
    pub bytes: u64,
}

fn sanitize_name(name: &str) -> Result<String, RenderError> {
    let trimmed = name.trim().trim_end_matches(".cube");
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(RenderError::InvalidRequest(format!(
            "invalid LUT name '{name}': use letters, digits, '-', '_', or '.'"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Resolve the LUT directory inside a bundle.
#[must_use]
pub fn lut_dir(bundle_dir: &Path) -> PathBuf {
    bundle_dir.join(LUT_DIR)
}

/// List registered LUTs in name order.
pub fn list_luts(bundle_dir: &Path) -> Result<Vec<LutEntry>, RenderError> {
    let dir = lut_dir(bundle_dir);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("cube") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let bytes = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        let content = fs::read_to_string(&path)?;
        let size = match parse_cube(&content) {
            Ok(chamfer_compositor::ResolvedEffect::Lut3D { size, .. }) => size,
            _ => 0,
        };
        entries.push(LutEntry {
            name: name.to_owned(),
            path: path.display().to_string(),
            size,
            bytes,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// Register (or replace) a managed LUT from `.cube` text.
pub fn register_lut(
    bundle_dir: &Path,
    name: &str,
    cube_text: &str,
) -> Result<LutEntry, RenderError> {
    let name = sanitize_name(name)?;
    // Validate before writing so a broken LUT is never stored.
    let parsed = parse_cube(cube_text)
        .map_err(|err| RenderError::InvalidRequest(format!("invalid .cube LUT: {err}")))?;
    let size = match parsed {
        chamfer_compositor::ResolvedEffect::Lut3D { size, .. } => size,
        _ => 0,
    };
    let dir = lut_dir(bundle_dir);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{name}.cube"));
    let tmp = dir.join(format!(".{name}.cube.tmp"));
    fs::write(&tmp, cube_text)?;
    fs::rename(&tmp, &path)?;
    Ok(LutEntry {
        name,
        path: path.display().to_string(),
        size,
        bytes: cube_text.len() as u64,
    })
}

/// Delete a managed LUT. Returns true when the file existed.
pub fn delete_lut(bundle_dir: &Path, name: &str) -> Result<bool, RenderError> {
    let name = sanitize_name(name)?;
    let path = lut_dir(bundle_dir).join(format!("{name}.cube"));
    if path.is_file() {
        fs::remove_file(path)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Path of a managed LUT by name, if it exists.
#[must_use]
pub fn lut_path(bundle_dir: &Path, name: &str) -> Option<PathBuf> {
    let name = sanitize_name(name).ok()?;
    let path = lut_dir(bundle_dir).join(format!("{name}.cube"));
    path.is_file().then_some(path)
}
