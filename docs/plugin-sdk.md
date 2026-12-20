# Plugin / effect SDK and skill sharing (M6-08)

`chamfer-plugin` defines declarative JSON manifests and shareable skill
packages.

## Plugin manifest (`plugin.json`)

```json
{
  "schema_version": 1,
  "name": "sample-tint",
  "version": "0.1.0",
  "description": "Sample Chamfer effect plugin that registers the tint effect.",
  "license": "MIT OR Apache-2.0",
  "effects": [
    {
      "kind": "tint",
      "name": "Tint",
      "processor": "tint",
      "params": [
        {"name": "color", "type": "string", "default": "#ff8040"},
        {"name": "amount", "type": "number", "default": 1.0, "min": 0.0, "max": 1.0}
      ]
    }
  ]
}
```

- `schema_version` must be `1`.
- Each effect has a unique `kind` and a `processor` from `SUPPORTED_PROCESSORS`
  (currently `tint`, implemented in `chamfer-compositor` so preview and export
  render the same pixels).
- Effect kinds must be unique across plugins; registering the same plugin name
  replaces its manifest.
- `PluginRegistry::load_dir` loads `<dir>/plugin.json` and
  `<dir>/*/plugin.json` in sorted order. `ProjectSession::open` loads from
  `<bundle>/plugins` and `./plugins` on a best-effort basis.

Sample external plugin and example binary:

- `plugins/sample-tint/plugin.json` — sample data file.
- `cargo run -p chamfer-plugin --example sample_plugin -- <output-dir>` writes
  the manifest to `<output-dir>/sample-tint/plugin.json`, loads it through the
  registry, and prints the registered effect kinds.

## Agent tools

- `plugin_list` — manifests (including effect param schemas) and registered
  effect kinds. `capabilities.effects` includes plugin effects and
  `capabilities.plugins` lists them.

## Skill / template packages

`skill.json` schema (`SkillPackage`): `schema_version`, `name`, `version`,
`description`, `prompt`, `recipes` (must exist in `recipes::RECIPES`), `tags`,
optional `author`.

- `skill_export {"name", "description"?, "prompt"?, "recipes"?, "tags"?, "version"?}`
  writes `<bundle>/skills/<slug>/skill.json` (slug lowercases and hyphenates).
- `skill_list` lists packages under `<bundle>/skills`.

Library helpers: `export_skill_package`, `load_skill_package`,
`list_skill_packages`.

Tests: `cargo test -p chamfer-plugin` and
`cargo test -p chamfer-agent --test m6_tools plugin_list_loads_sample_plugin_and_skill_packages_round_trip`.
