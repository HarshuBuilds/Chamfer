//! Sample external plugin: builds a manifest for the `tint` effect, writes it
//! to a plugin folder, then loads it through the SDK registry.

use chamfer_plugin::{
    PluginEffect, PluginError, PluginManifest, PluginParam, PluginRegistry, PLUGIN_SCHEMA_VERSION,
};
use serde_json::json;
use std::path::PathBuf;

fn main() -> Result<(), PluginError> {
    let dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/sample-plugin"));
    let plugin_dir = dir.join("sample-tint");
    std::fs::create_dir_all(&plugin_dir)?;
    let manifest = PluginManifest {
        schema_version: PLUGIN_SCHEMA_VERSION,
        name: "sample-tint".into(),
        version: "0.1.0".into(),
        description: Some("Sample Chamfer effect plugin that registers the tint effect.".into()),
        author: Some("Chamfer".into()),
        license: Some("MIT OR Apache-2.0".into()),
        effects: vec![PluginEffect {
            kind: "tint".into(),
            name: Some("Tint".into()),
            description: Some("Multiply RGB toward a color by amount.".into()),
            processor: "tint".into(),
            params: vec![
                PluginParam {
                    name: "color".into(),
                    kind: "string".into(),
                    description: Some("Hex RGB color, for example #ff8040.".into()),
                    default: Some(json!("#ff8040")),
                    min: None,
                    max: None,
                },
                PluginParam {
                    name: "amount".into(),
                    kind: "number".into(),
                    description: Some("Mix amount from 0 to 1.".into()),
                    default: Some(json!(1.0)),
                    min: Some(0.0),
                    max: Some(1.0),
                },
            ],
        }],
    };
    let path = plugin_dir.join("plugin.json");
    std::fs::write(&path, serde_json::to_string_pretty(&manifest)?)?;
    let mut registry = PluginRegistry::new();
    registry.load_dir(&dir)?;
    println!(
        "loaded {} plugin(s) registering effect(s): {}",
        registry.list().len(),
        registry.effect_kinds().join(", ")
    );
    Ok(())
}
