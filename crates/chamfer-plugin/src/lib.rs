//! Plugin/effect SDK and template/skill sharing groundwork (M6-08).
//!
//! Plugins are declarative JSON manifests (`plugin.json`) that register effect
//! kinds and their parameter schemas. The sample plugin registers the `tint`
//! effect, whose processor lives in `chamfer-compositor` so preview and export
//! share the same deterministic implementation.
//!
//! Skill/template packages (`skill.json`) let users share a named prompt and
//! recipe list as a plain folder that can be zipped or committed.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Current plugin manifest schema version.
pub const PLUGIN_SCHEMA_VERSION: u32 = 1;
/// Current skill package schema version.
pub const SKILL_SCHEMA_VERSION: u32 = 1;

/// Processors shipped with the SDK.
pub const SUPPORTED_PROCESSORS: &[&str] = &["tint"];

/// Errors from plugin or skill loading.
#[derive(Debug, Error)]
pub enum PluginError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("invalid plugin: {0}")]
    Invalid(String),
}

/// One declared parameter of a plugin effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginParam {
    pub name: String,
    #[serde(rename = "type", default = "default_param_type")]
    pub kind: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

fn default_param_type() -> String {
    "number".to_owned()
}

/// One effect registered by a plugin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginEffect {
    pub kind: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Built-in processor that implements this effect (see [`SUPPORTED_PROCESSORS`]).
    pub processor: String,
    #[serde(default)]
    pub params: Vec<PluginParam>,
}

/// A plugin manifest (`plugin.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    #[serde(default = "default_plugin_schema")]
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub effects: Vec<PluginEffect>,
}

fn default_plugin_schema() -> u32 {
    PLUGIN_SCHEMA_VERSION
}

impl PluginManifest {
    fn validate(&self) -> Result<(), PluginError> {
        if self.schema_version != PLUGIN_SCHEMA_VERSION {
            return Err(PluginError::Invalid(format!(
                "unsupported plugin schema version {} (expected {PLUGIN_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if self.name.trim().is_empty() {
            return Err(PluginError::Invalid("plugin name must not be empty".into()));
        }
        if self.effects.is_empty() {
            return Err(PluginError::Invalid(format!(
                "plugin '{}' declares no effects",
                self.name
            )));
        }
        for effect in &self.effects {
            if effect.kind.trim().is_empty()
                || !effect
                    .kind
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
            {
                return Err(PluginError::Invalid(format!(
                    "plugin '{}' has invalid effect kind '{}'",
                    self.name, effect.kind
                )));
            }
            if !SUPPORTED_PROCESSORS.contains(&effect.processor.as_str()) {
                return Err(PluginError::Invalid(format!(
                    "plugin '{}' effect '{}' uses unsupported processor '{}' (supported: {})",
                    self.name,
                    effect.kind,
                    effect.processor,
                    SUPPORTED_PROCESSORS.join(", ")
                )));
            }
            let mut names = std::collections::BTreeSet::new();
            for param in &effect.params {
                if !names.insert(param.name.as_str()) {
                    return Err(PluginError::Invalid(format!(
                        "plugin '{}' effect '{}' repeats param '{}'",
                        self.name, effect.kind, param.name
                    )));
                }
            }
        }
        Ok(())
    }

    /// JSON schema describing the plugin's effect parameters.
    #[must_use]
    pub fn schema_json(&self) -> Value {
        json!({
            "name": self.name,
            "version": self.version,
            "effects": self.effects.iter().map(|effect| json!({
                "kind": effect.kind,
                "processor": effect.processor,
                "params": effect.params
            })).collect::<Vec<_>>()
        })
    }
}

/// Registry of loaded plugins and their effect kinds.
#[derive(Clone, Debug, Default)]
pub struct PluginRegistry {
    plugins: Vec<PluginManifest>,
}

impl PluginRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Validate and register a manifest. Duplicate plugin names replace the
    /// older manifest; duplicate effect kinds across plugins are rejected.
    pub fn register_manifest(&mut self, manifest: PluginManifest) -> Result<(), PluginError> {
        manifest.validate()?;
        for effect in &manifest.effects {
            let clash = self.plugins.iter().any(|existing| {
                existing.name != manifest.name
                    && existing.effects.iter().any(|item| item.kind == effect.kind)
            });
            if clash {
                return Err(PluginError::Invalid(format!(
                    "effect kind '{}' is already registered by another plugin",
                    effect.kind
                )));
            }
        }
        if let Some(position) = self
            .plugins
            .iter()
            .position(|existing| existing.name == manifest.name)
        {
            self.plugins[position] = manifest;
        } else {
            self.plugins.push(manifest);
        }
        Ok(())
    }

    /// Load a single `plugin.json` file and register it.
    pub fn load_manifest(&mut self, path: &Path) -> Result<PluginManifest, PluginError> {
        let text = fs::read_to_string(path)?;
        let manifest: PluginManifest = serde_json::from_str(&text)?;
        self.register_manifest(manifest.clone())?;
        Ok(manifest)
    }

    /// Load every `<dir>/*/plugin.json` (and `<dir>/plugin.json`) in name order.
    /// A missing directory is not an error.
    pub fn load_dir(&mut self, dir: &Path) -> Result<usize, PluginError> {
        if !dir.is_dir() {
            return Ok(0);
        }
        let mut manifests = Vec::new();
        let direct = dir.join("plugin.json");
        if direct.is_file() {
            manifests.push(direct);
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                let candidate = path.join("plugin.json");
                if candidate.is_file() {
                    manifests.push(candidate);
                }
            }
        }
        manifests.sort();
        let mut loaded = 0usize;
        for path in manifests {
            self.load_manifest(&path)?;
            loaded += 1;
        }
        Ok(loaded)
    }

    /// All registered manifests in name order.
    #[must_use]
    pub fn list(&self) -> &[PluginManifest] {
        &self.plugins
    }

    /// All registered effect kinds in plugin/effect order.
    #[must_use]
    pub fn effect_kinds(&self) -> Vec<String> {
        let mut kinds = Vec::new();
        for plugin in &self.plugins {
            for effect in &plugin.effects {
                if !kinds.contains(&effect.kind) {
                    kinds.push(effect.kind.clone());
                }
            }
        }
        kinds
    }

    /// Look up a registered effect by kind.
    #[must_use]
    pub fn effect(&self, kind: &str) -> Option<&PluginEffect> {
        self.plugins
            .iter()
            .flat_map(|plugin| plugin.effects.iter())
            .find(|effect| effect.kind == kind)
    }

    /// True when any plugin is loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Remove every registered plugin.
    pub fn clear(&mut self) {
        self.plugins.clear();
    }
}

/// A shareable skill/template package (`skill.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkillPackage {
    #[serde(default = "default_skill_schema")]
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub recipes: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub author: Option<String>,
}

fn default_skill_schema() -> u32 {
    SKILL_SCHEMA_VERSION
}

impl SkillPackage {
    /// Validate required fields before sharing/loading.
    pub fn validate(&self) -> Result<(), PluginError> {
        if self.schema_version != SKILL_SCHEMA_VERSION {
            return Err(PluginError::Invalid(format!(
                "unsupported skill schema version {} (expected {SKILL_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if self.name.trim().is_empty() {
            return Err(PluginError::Invalid("skill name must not be empty".into()));
        }
        Ok(())
    }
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
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        "skill".to_owned()
    } else {
        out
    }
}

/// Write a skill package to `<dir>/<slug>/skill.json` and return its path.
pub fn export_skill_package(dir: &Path, package: &SkillPackage) -> Result<PathBuf, PluginError> {
    package.validate()?;
    let folder = dir.join(slug(&package.name));
    fs::create_dir_all(&folder)?;
    let path = folder.join("skill.json");
    let text = serde_json::to_string_pretty(package)?;
    fs::write(&path, text)?;
    Ok(path)
}

/// Load a skill package from a `skill.json` file or a directory containing it.
pub fn load_skill_package(path: &Path) -> Result<SkillPackage, PluginError> {
    let file = if path.is_dir() {
        path.join("skill.json")
    } else {
        path.to_path_buf()
    };
    let text = fs::read_to_string(file)?;
    let package: SkillPackage = serde_json::from_str(&text)?;
    package.validate()?;
    Ok(package)
}

/// List all skill packages under `<dir>/*/skill.json` in name order.
pub fn list_skill_packages(dir: &Path) -> Result<Vec<SkillPackage>, PluginError> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut packages = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let candidate = entry.path().join("skill.json");
        if candidate.is_file() {
            packages.push(load_skill_package(&candidate)?);
        }
    }
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(packages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> PluginManifest {
        PluginManifest {
            schema_version: PLUGIN_SCHEMA_VERSION,
            name: "sample-tint".into(),
            version: "0.1.0".into(),
            description: Some("Sample tint plugin".into()),
            author: Some("Chamfer".into()),
            license: Some("MIT OR Apache-2.0".into()),
            effects: vec![PluginEffect {
                kind: "tint".into(),
                name: Some("Tint".into()),
                description: Some("Multiply RGB toward a color".into()),
                processor: "tint".into(),
                params: vec![PluginParam {
                    name: "color".into(),
                    kind: "string".into(),
                    description: Some("Hex color".into()),
                    default: Some(json!("#ff8040")),
                    min: None,
                    max: None,
                }],
            }],
        }
    }

    #[test]
    fn sample_plugin_loads_and_registers_an_effect() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("sample-tint");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join("plugin.json"),
            serde_json::to_string_pretty(&sample_manifest()).unwrap(),
        )
        .unwrap();
        let mut registry = PluginRegistry::new();
        assert_eq!(registry.load_dir(dir.path()).unwrap(), 1);
        assert_eq!(registry.effect_kinds(), vec!["tint".to_owned()]);
        let effect = registry.effect("tint").expect("tint registered");
        assert_eq!(effect.processor, "tint");
        assert_eq!(registry.list()[0].name, "sample-tint");
        assert!(registry.load_dir(&dir.path().join("missing")).unwrap() == 0);
    }

    #[test]
    fn invalid_manifests_and_duplicate_effect_kinds_are_rejected() {
        let mut registry = PluginRegistry::new();
        registry.register_manifest(sample_manifest()).unwrap();
        let mut other = sample_manifest();
        other.name = "other".into();
        assert!(registry.register_manifest(other).is_err());
        let mut bad_processor = sample_manifest();
        bad_processor.name = "bad".into();
        bad_processor.effects[0].kind = "other_effect".into();
        bad_processor.effects[0].processor = "unknown".into();
        assert!(registry.register_manifest(bad_processor).is_err());
        let mut wrong_schema = sample_manifest();
        wrong_schema.name = "v99".into();
        wrong_schema.schema_version = 99;
        assert!(registry.register_manifest(wrong_schema).is_err());
        assert_eq!(registry.list().len(), 1);
    }

    #[test]
    fn skill_packages_export_list_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let package = SkillPackage {
            schema_version: SKILL_SCHEMA_VERSION,
            name: "My Shortform Skill".into(),
            version: "0.1.0".into(),
            description: "Vertical cuts with captions".into(),
            prompt: "Cut the rushes into a 60 second vertical short.".into(),
            recipes: vec!["rough-cut".into(), "caption".into()],
            tags: vec!["shortform".into()],
            author: Some("Chamfer".into()),
        };
        let path = export_skill_package(dir.path(), &package).unwrap();
        assert!(path.ends_with("my-shortform-skill/skill.json"));
        let loaded = load_skill_package(path.parent().unwrap()).unwrap();
        assert_eq!(loaded, package);
        let listed = list_skill_packages(dir.path()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "My Shortform Skill");
    }
}
