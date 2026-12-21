//! M6-19: desktop command palette, persistent shortcut map, and Copy as
//! CLI / MCP.
//!
//! The palette is a client-side command surface over the same tool bus used by
//! the UI: every entry either wraps a concrete UI action (whose ops and
//! arguments match exactly what the UI submits) or exposes one of the 54 agent
//! tools with its descriptor. Entries are disabled with a concrete reason when
//! no project is open, the human actor's permission mode/scope forbids the
//! tool, or an action precondition is unmet. Any executed entry with a tool
//! equivalent carries ready-to-copy CLI and JSON-RPC MCP invocations.

use crate::editing::TrimEdge;
use crate::state::ChamferApp;
use chamfer_agent::mcp::{tool_descriptors, TOOL_NAMES};
use chamfer_agent::permissions::{
    authorize_mode, authorize_scopes, tool_class, ActorConfig, ToolClass,
};
use egui::{Key, Modifiers};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Version written into `shortcuts.json`.
pub const SHORTCUTS_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Key chords and the persistent shortcut map
// ---------------------------------------------------------------------------

/// One keyboard chord: a key plus exact modifier state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChord {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyChord {
    /// Parse chords like `Ctrl+Shift+Z`, `S`, `Space`, or `Shift+Left`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("empty shortcut chord".to_owned());
        }
        let mut parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
        let key_token = parts.pop().unwrap_or_default();
        if key_token.is_empty() {
            return Err(format!("missing key in shortcut chord '{trimmed}'"));
        }
        let key = Key::from_name(key_token)
            .ok_or_else(|| format!("unknown key '{key_token}' in shortcut chord"))?;
        let mut chord = Self {
            key,
            ctrl: false,
            shift: false,
            alt: false,
        };
        for modifier in parts {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => chord.ctrl = true,
                "shift" => chord.shift = true,
                "alt" | "option" => chord.alt = true,
                "" => return Err(format!("empty modifier in shortcut chord '{trimmed}'")),
                other => return Err(format!("unknown modifier '{other}' in shortcut chord")),
            }
        }
        Ok(chord)
    }

    /// Canonical display text (`Ctrl+Shift+Z`, `Left`, `S`).
    #[must_use]
    pub fn display(&self) -> String {
        let mut out = Vec::new();
        if self.ctrl {
            out.push("Ctrl".to_owned());
        }
        if self.shift {
            out.push("Shift".to_owned());
        }
        if self.alt {
            out.push("Alt".to_owned());
        }
        out.push(self.key.name().to_owned());
        out.join("+")
    }

    /// True when `key` plus `modifiers` is exactly this chord.
    #[must_use]
    pub fn matches(&self, key: Key, modifiers: Modifiers) -> bool {
        let ctrl = modifiers.ctrl || modifiers.command;
        self.key == key
            && self.ctrl == ctrl
            && self.shift == modifiers.shift
            && self.alt == modifiers.alt
    }
}

/// One rebindable action in the shortcut map.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutAction {
    pub id: &'static str,
    pub label: &'static str,
    pub default_chord: &'static str,
    /// Legacy `shortcuts_executed` entry preserved for tests/diagnostics.
    pub legacy: &'static str,
}

/// Every rebindable shortcut, in help-window order.
pub const SHORTCUT_ACTIONS: &[ShortcutAction] = &[
    ShortcutAction {
        id: "command_palette",
        label: "Command palette",
        default_chord: "Ctrl+K",
        legacy: "ctrl+k:command_palette",
    },
    ShortcutAction {
        id: "play_pause",
        label: "Play / pause",
        default_chord: "Space",
        legacy: "space:play_pause",
    },
    ShortcutAction {
        id: "shuttle_reverse",
        label: "Shuttle reverse",
        default_chord: "J",
        legacy: "j:shuttle_reverse",
    },
    ShortcutAction {
        id: "shuttle_pause",
        label: "Pause",
        default_chord: "K",
        legacy: "k:pause",
    },
    ShortcutAction {
        id: "shuttle_forward",
        label: "Shuttle forward",
        default_chord: "L",
        legacy: "l:shuttle_forward",
    },
    ShortcutAction {
        id: "step_back",
        label: "Step 1 frame back",
        default_chord: "Left",
        legacy: "left:frame_step",
    },
    ShortcutAction {
        id: "step_forward",
        label: "Step 1 frame forward",
        default_chord: "Right",
        legacy: "right:frame_step",
    },
    ShortcutAction {
        id: "step_back_10",
        label: "Step 10 frames back",
        default_chord: "Shift+Left",
        legacy: "left:frame_step",
    },
    ShortcutAction {
        id: "step_forward_10",
        label: "Step 10 frames forward",
        default_chord: "Shift+Right",
        legacy: "right:frame_step",
    },
    ShortcutAction {
        id: "mark_loop_in",
        label: "Mark loop in",
        default_chord: "I",
        legacy: "i:mark_loop",
    },
    ShortcutAction {
        id: "mark_loop_out",
        label: "Mark loop out",
        default_chord: "O",
        legacy: "o:mark_loop",
    },
    ShortcutAction {
        id: "split_at_playhead",
        label: "Split at playhead",
        default_chord: "S",
        legacy: "s:split",
    },
    ShortcutAction {
        id: "ripple_trim_in",
        label: "Ripple trim in to playhead",
        default_chord: "Q",
        legacy: "q:ripple_trim_in",
    },
    ShortcutAction {
        id: "ripple_trim_out",
        label: "Ripple trim out to playhead",
        default_chord: "W",
        legacy: "w:ripple_trim_out",
    },
    ShortcutAction {
        id: "selection_tool",
        label: "Selection tool",
        default_chord: "V",
        legacy: "v:selection",
    },
    ShortcutAction {
        id: "ripple_delete",
        label: "Ripple delete selection",
        default_chord: "Delete",
        legacy: "delete:ripple_delete",
    },
    ShortcutAction {
        id: "ripple_delete_backspace",
        label: "Ripple delete (Backspace)",
        default_chord: "Backspace",
        legacy: "delete:ripple_delete",
    },
    ShortcutAction {
        id: "undo",
        label: "Undo",
        default_chord: "Ctrl+Z",
        legacy: "ctrl+z:undo",
    },
    ShortcutAction {
        id: "redo",
        label: "Redo",
        default_chord: "Ctrl+Shift+Z",
        legacy: "ctrl+shift+z:redo",
    },
    ShortcutAction {
        id: "redo_alt",
        label: "Redo (Ctrl+Y)",
        default_chord: "Ctrl+Y",
        legacy: "ctrl+y:redo",
    },
    ShortcutAction {
        id: "save",
        label: "Save",
        default_chord: "Ctrl+S",
        legacy: "ctrl+s:save",
    },
    ShortcutAction {
        id: "export",
        label: "Export MP4",
        default_chord: "Ctrl+E",
        legacy: "ctrl+e:export",
    },
];

/// Legacy `shortcuts_executed` label for an action id.
#[must_use]
pub fn legacy_label(action: &str) -> Option<&'static str> {
    SHORTCUT_ACTIONS
        .iter()
        .find(|entry| entry.id == action)
        .map(|entry| entry.legacy)
}

/// On-disk `shortcuts.json` layout.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShortcutFile {
    pub version: u32,
    #[serde(default)]
    pub shortcuts: BTreeMap<String, String>,
}

/// Persistent shortcut bindings (`<config_dir>/shortcuts.json`).
///
/// The file stores canonical chord strings per action id. Missing or corrupt
/// files fall back to the defaults; invalid, unknown, or conflicting entries
/// are rejected so defaults are preserved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutMap {
    pub bindings: BTreeMap<String, String>,
    pub path: Option<PathBuf>,
}

impl Default for ShortcutMap {
    fn default() -> Self {
        Self::defaults()
    }
}

impl ShortcutMap {
    fn default_bindings() -> BTreeMap<String, String> {
        SHORTCUT_ACTIONS
            .iter()
            .map(|action| (action.id.to_owned(), action.default_chord.to_owned()))
            .collect()
    }

    /// Default bindings with no persistence path.
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            bindings: Self::default_bindings(),
            path: None,
        }
    }

    /// Path of `shortcuts.json` inside `config_dir`.
    #[must_use]
    pub fn path_in(config_dir: &Path) -> PathBuf {
        config_dir.join("shortcuts.json")
    }

    /// Load bindings from `config_dir/shortcuts.json`, falling back to defaults
    /// when the file is missing, corrupt, or contains invalid/conflicting rows.
    #[must_use]
    pub fn load(config_dir: &Path) -> Self {
        let path = Self::path_in(config_dir);
        let mut map = Self {
            bindings: Self::default_bindings(),
            path: Some(path.clone()),
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return map;
        };
        let Ok(file) = serde_json::from_str::<ShortcutFile>(&text) else {
            return map;
        };
        if file.version != SHORTCUTS_VERSION {
            return map;
        }
        for action in SHORTCUT_ACTIONS {
            let Some(raw) = file.shortcuts.get(action.id) else {
                continue;
            };
            let Ok(parsed) = KeyChord::parse(raw) else {
                continue;
            };
            let conflict = SHORTCUT_ACTIONS.iter().any(|other| {
                other.id != action.id
                    && map.bindings.get(other.id).is_some_and(|existing| {
                        KeyChord::parse(existing).is_ok_and(|chord| chord == parsed)
                    })
            });
            if !conflict {
                map.bindings.insert(action.id.to_owned(), parsed.display());
            }
        }
        map
    }

    /// Rebinding entry point: reject unknown actions, unparsable chords, and
    /// chords already bound to another action.
    pub fn set_binding(&mut self, action: &str, chord: &str) -> Result<(), String> {
        if !SHORTCUT_ACTIONS.iter().any(|entry| entry.id == action) {
            return Err(format!("unknown shortcut action '{action}'"));
        }
        let parsed = KeyChord::parse(chord)?;
        let canonical = parsed.display();
        for other in SHORTCUT_ACTIONS {
            if other.id == action {
                continue;
            }
            if self.bindings.get(other.id).is_some_and(|existing| {
                KeyChord::parse(existing).is_ok_and(|other_chord| other_chord == parsed)
            }) {
                return Err(format!(
                    "shortcut chord '{canonical}' is already bound to '{}'",
                    other.id
                ));
            }
        }
        self.bindings.insert(action.to_owned(), canonical);
        Ok(())
    }

    /// Restore all default bindings.
    pub fn reset_to_defaults(&mut self) {
        self.bindings = Self::default_bindings();
    }

    /// Bound chord text for an action id.
    #[must_use]
    pub fn binding(&self, action: &str) -> Option<&str> {
        self.bindings.get(action).map(String::as_str)
    }

    /// Parsed chord for an action id.
    #[must_use]
    pub fn chord(&self, action: &str) -> Option<KeyChord> {
        self.bindings
            .get(action)
            .and_then(|text| KeyChord::parse(text).ok())
    }

    /// Action id matching a pressed key and exact modifier state.
    #[must_use]
    pub fn action_for(&self, key: Key, modifiers: Modifiers) -> Option<&'static str> {
        SHORTCUT_ACTIONS.iter().find_map(|action| {
            let chord = self.chord(action.id)?;
            chord.matches(key, modifiers).then_some(action.id)
        })
    }

    /// Persist bindings atomically (temp file + rename).
    pub fn save(&self) -> Result<(), String> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| "shortcut map has no config path".to_owned())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create config dir: {err}"))?;
        }
        let file = ShortcutFile {
            version: SHORTCUTS_VERSION,
            shortcuts: self.bindings.clone(),
        };
        let text = serde_json::to_string_pretty(&file)
            .map_err(|err| format!("cannot encode shortcuts: {err}"))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)
            .map_err(|err| format!("cannot write shortcuts temp file: {err}"))?;
        std::fs::rename(&tmp, path)
            .map_err(|err| format!("cannot replace shortcuts file: {err}"))?;
        Ok(())
    }
}

/// Resolve a config dir argument for tests/helpers.
#[must_use]
pub fn shortcut_path(config_dir: &Path) -> PathBuf {
    ShortcutMap::path_in(config_dir)
}

// ---------------------------------------------------------------------------
// Palette entries, state, and invocation builders
// ---------------------------------------------------------------------------

/// UI actions exposed by the palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    Undo,
    Redo,
    SplitAtPlayhead,
    RippleTrimIn,
    RippleTrimOut,
    RippleDelete,
    Save,
    Export,
}

/// What running a palette entry does.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteKind {
    Ui(UiAction),
    Tool { name: String, arguments: Value },
}

/// One command in the palette.
#[derive(Clone, Debug)]
pub struct PaletteEntry {
    pub id: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub shortcut: Option<String>,
    pub kind: PaletteKind,
    pub disabled_reason: Option<String>,
}

impl PaletteEntry {
    /// True when the entry can run.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.disabled_reason.is_none()
    }
}

/// CLI and MCP invocations for a run entry.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteInvocation {
    pub tool: String,
    pub arguments: Value,
    pub cli: String,
    pub mcp: Value,
}

/// Result of running (or refusing to run) a palette entry.
#[derive(Clone, Debug)]
pub struct PaletteRun {
    pub entry_id: String,
    pub title: String,
    pub ok: bool,
    pub message: String,
    pub invocation: Option<PaletteInvocation>,
}

/// Persistent palette window state (lives in [`ChamferApp`]).
#[derive(Clone, Debug, Default)]
pub struct PaletteState {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    pub focus_requested: bool,
    pub last_run: Option<PaletteRun>,
    pub copied: Option<String>,
}

/// Build a CLI invocation string equivalent to calling `tool` with `arguments`.
#[must_use]
pub fn cli_invocation(bundle: &Path, tool: &str, arguments: &Value, actor: &ActorConfig) -> String {
    let args = serde_json::to_string(arguments).unwrap_or_else(|_| "{}".to_owned());
    let escaped = args.replace('\'', "'\\''");
    format!(
        "chamfer tool call \"{}\" {tool} --args '{}' --actor {} --mode {}",
        bundle.display(),
        escaped,
        actor.name,
        actor.mode.as_str()
    )
}

/// Build a JSON-RPC 2.0 `tools/call` request for `tool` with `arguments`.
#[must_use]
pub fn mcp_invocation(tool: &str, arguments: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": arguments
        }
    })
}

/// Tool backing a UI action, if any.
#[must_use]
pub fn ui_action_tool(action: UiAction) -> Option<&'static str> {
    match action {
        UiAction::Undo => Some("undo"),
        UiAction::Redo => None,
        UiAction::SplitAtPlayhead
        | UiAction::RippleTrimIn
        | UiAction::RippleTrimOut
        | UiAction::RippleDelete => Some("op_apply"),
        UiAction::Save => None,
        UiAction::Export => Some("render_start"),
    }
}

fn ui_action_info(
    action: UiAction,
) -> (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
) {
    match action {
        UiAction::Undo => (
            "ui:undo",
            "Undo",
            "Undo the latest applied batch",
            Some("undo"),
        ),
        UiAction::Redo => (
            "ui:redo",
            "Redo",
            "Redo the latest undone batch",
            Some("redo"),
        ),
        UiAction::SplitAtPlayhead => (
            "ui:split_at_playhead",
            "Split at playhead",
            "Split the selected clip (or clips under the playhead) at the playhead",
            Some("split_at_playhead"),
        ),
        UiAction::RippleTrimIn => (
            "ui:ripple_trim_in",
            "Ripple trim in to playhead",
            "Ripple-trim the selected clip's in edge to the playhead",
            Some("ripple_trim_in"),
        ),
        UiAction::RippleTrimOut => (
            "ui:ripple_trim_out",
            "Ripple trim out to playhead",
            "Ripple-trim the selected clip's out edge to the playhead",
            Some("ripple_trim_out"),
        ),
        UiAction::RippleDelete => (
            "ui:ripple_delete",
            "Ripple delete selection",
            "Ripple-delete the selected clips",
            Some("ripple_delete"),
        ),
        UiAction::Save => (
            "ui:save",
            "Save",
            "Write the autosave snapshot",
            Some("save"),
        ),
        UiAction::Export => (
            "ui:export",
            "Export MP4",
            "Queue an MP4 export through render_start",
            Some("export"),
        ),
    }
}

fn tool_category(tool: &str) -> &'static str {
    match tool_class(tool) {
        Some(ToolClass::Read) => "Read",
        Some(ToolClass::Preview) => "Preview",
        Some(ToolClass::Write) => "Write",
        Some(ToolClass::Render) => "Render",
        Some(ToolClass::Analysis) => "Analysis",
        Some(ToolClass::Media) => "Media",
        Some(ToolClass::Admin) => "Admin",
        None => "Tool",
    }
}

fn actor_disabled(actor: Option<&ActorConfig>, tool: Option<&str>) -> Option<String> {
    let Some(actor) = actor else {
        return Some("Open a project first".to_owned());
    };
    match tool {
        Some(tool) => {
            let Some(class) = tool_class(tool) else {
                return Some(format!("Unknown tool '{tool}'"));
            };
            if let Err(err) = authorize_mode(actor, tool, class) {
                return Some(err.message);
            }
            if let Err(err) = authorize_scopes(actor, class, tool) {
                return Some(err.message);
            }
            None
        }
        None => {
            if actor.revoked {
                authorize_mode(actor, "ui_action", ToolClass::Read)
                    .err()
                    .map(|err| err.message)
            } else {
                None
            }
        }
    }
}

fn trim_disabled_reason(app: &ChamferApp, edge: TrimEdge) -> Option<String> {
    if app.primary_selection().is_none() {
        return Some("Select a clip first".to_owned());
    }
    match app.ripple_trim_to_playhead_ops(edge) {
        Some((_, ops)) if !ops.is_empty() => None,
        _ => Some("Nothing to trim at the playhead".to_owned()),
    }
}

fn ui_disabled_reason(app: &ChamferApp, action: UiAction) -> Option<String> {
    let actor = app.backend.as_ref().map(|backend| &backend.human);
    if let Some(reason) = actor_disabled(actor, ui_action_tool(action)) {
        return Some(reason);
    }
    match action {
        UiAction::Undo => (app.doc.undo_depth == 0).then(|| "Nothing to undo".to_owned()),
        UiAction::Redo => (app.doc.redo_depth == 0).then(|| "Nothing to redo".to_owned()),
        UiAction::Save => None,
        UiAction::SplitAtPlayhead => app
            .split_at_playhead_ops()
            .is_empty()
            .then(|| "Playhead is not inside a clip".to_owned()),
        UiAction::RippleTrimIn => trim_disabled_reason(app, TrimEdge::In),
        UiAction::RippleTrimOut => trim_disabled_reason(app, TrimEdge::Out),
        UiAction::RippleDelete => {
            if app.selection.is_empty() {
                Some("Select a clip first".to_owned())
            } else if app.delete_selected_ops(true).is_empty() {
                Some("Nothing to delete".to_owned())
            } else {
                None
            }
        }
        UiAction::Export => match app.export_args(None) {
            Ok(_) => None,
            Err(_) => Some("Set an export path first".to_owned()),
        },
    }
}

/// All palette entries: UI actions first, then every agent tool in
/// `TOOL_NAMES` order, each with disabled-reason evaluation.
#[must_use]
pub fn build_entries(app: &ChamferApp) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    for action in [
        UiAction::Undo,
        UiAction::Redo,
        UiAction::SplitAtPlayhead,
        UiAction::RippleTrimIn,
        UiAction::RippleTrimOut,
        UiAction::RippleDelete,
        UiAction::Save,
        UiAction::Export,
    ] {
        let (id, title, description, shortcut_action) = ui_action_info(action);
        let disabled_reason = ui_disabled_reason(app, action);
        entries.push(PaletteEntry {
            id: id.to_owned(),
            title: title.to_owned(),
            category: "UI".to_owned(),
            description: description.to_owned(),
            shortcut: shortcut_action
                .and_then(|name| app.shortcuts.binding(name))
                .map(str::to_owned),
            kind: PaletteKind::Ui(action),
            disabled_reason,
        });
    }
    let mut descriptions: BTreeMap<String, String> = BTreeMap::new();
    for descriptor in tool_descriptors() {
        let Some(name) = descriptor.get("name").and_then(Value::as_str) else {
            continue;
        };
        let description = descriptor
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        descriptions.insert(name.to_owned(), description.to_owned());
    }
    let actor = app.backend.as_ref().map(|backend| &backend.human);
    for &name in TOOL_NAMES {
        let disabled_reason = actor_disabled(actor, Some(name));
        entries.push(PaletteEntry {
            id: format!("tool:{name}"),
            title: name.to_owned(),
            category: tool_category(name).to_owned(),
            description: descriptions.get(name).cloned().unwrap_or_default(),
            shortcut: None,
            kind: PaletteKind::Tool {
                name: name.to_owned(),
                arguments: json!({}),
            },
            disabled_reason,
        });
    }
    entries
}

/// Indices of entries matching `query`, ranked title-exact/prefix/contains
/// before id and description matches, preserving original order on ties.
#[must_use]
pub fn filtered_indices(entries: &[PaletteEntry], query: &str) -> Vec<usize> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return (0..entries.len()).collect();
    }
    let tokens: Vec<&str> = q.split_whitespace().collect();
    let mut matched: Vec<(u8, usize)> = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let title = entry.title.to_ascii_lowercase();
        let id = entry.id.to_ascii_lowercase();
        let haystack = format!(
            "{title} {id} {} {}",
            entry.description.to_ascii_lowercase(),
            entry.category.to_ascii_lowercase()
        );
        if !tokens.iter().all(|token| haystack.contains(token)) {
            continue;
        }
        let rank = if title == q {
            0
        } else if title.starts_with(&q) {
            1
        } else if title.contains(&q) {
            2
        } else if id.contains(&q) {
            3
        } else {
            4
        };
        matched.push((rank, idx));
    }
    matched.sort_by_key(|&(rank, idx)| (rank, idx));
    matched.into_iter().map(|(_, idx)| idx).collect()
}

impl ChamferApp {
    /// All palette entries evaluated against the current app state.
    #[must_use]
    pub fn palette_entries(&self) -> Vec<PaletteEntry> {
        build_entries(self)
    }

    /// Open the command palette and focus its search box.
    pub fn open_palette(&mut self) {
        self.palette.open = true;
        self.palette.query.clear();
        self.palette.selected = 0;
        self.palette.focus_requested = true;
        self.palette.last_run = None;
        self.palette.copied = None;
    }

    /// Close the command palette.
    pub fn close_palette(&mut self) {
        self.palette.open = false;
        self.palette.focus_requested = false;
    }

    /// Toggle the command palette.
    pub fn toggle_palette(&mut self) {
        if self.palette.open {
            self.close_palette();
        } else {
            self.open_palette();
        }
    }

    /// Build CLI and MCP invocations for `tool` + `arguments` using the open
    /// bundle path and human actor. Returns `None` when no project is open.
    #[must_use]
    pub fn build_invocation(&self, tool: &str, arguments: Value) -> Option<PaletteInvocation> {
        let backend = self.backend.as_ref()?;
        let actor = &backend.human;
        let cli = cli_invocation(backend.bundle_path(), tool, &arguments, actor);
        let mcp = mcp_invocation(tool, &arguments);
        Some(PaletteInvocation {
            tool: tool.to_owned(),
            arguments,
            cli,
            mcp,
        })
    }

    fn result_message(&self, ok: bool, fallback: &str) -> String {
        if ok {
            self.status
                .clone()
                .unwrap_or_else(|| format!("{fallback} complete"))
        } else {
            self.last_error
                .clone()
                .unwrap_or_else(|| format!("{fallback} failed"))
        }
    }

    /// Run one palette entry by id, enforcing its disabled reason and recording
    /// the result in `palette.last_run`.
    pub fn run_palette_entry(&mut self, id: &str) -> bool {
        let entries = self.palette_entries();
        let Some(entry) = entries.into_iter().find(|entry| entry.id == id) else {
            self.palette.last_run = Some(PaletteRun {
                entry_id: id.to_owned(),
                title: id.to_owned(),
                ok: false,
                message: "Unknown command".to_owned(),
                invocation: None,
            });
            self.palette.copied = None;
            return false;
        };
        if let Some(reason) = entry.disabled_reason.clone() {
            self.palette.copied = None;
            self.palette.last_run = Some(PaletteRun {
                entry_id: entry.id,
                title: entry.title,
                ok: false,
                message: format!("Disabled: {reason}"),
                invocation: None,
            });
            return false;
        }
        self.palette.copied = None;
        let (invocation, ok, message) = match &entry.kind {
            PaletteKind::Ui(action) => self.run_ui_action(*action),
            PaletteKind::Tool { name, arguments } => {
                let invocation = self.build_invocation(name, arguments.clone());
                match self.backend.clone() {
                    Some(backend) => match backend.call(name, arguments.clone()) {
                        Ok(_) => {
                            self.refresh_from_bundle();
                            self.conflict = None;
                            self.last_error = None;
                            self.status = Some(format!("Called {name}"));
                            (invocation, true, format!("Called {name}"))
                        }
                        Err(err) => {
                            let message = err.message.clone();
                            self.handle_error(err, name);
                            (invocation, false, message)
                        }
                    },
                    None => (invocation, false, "Open a project first".to_owned()),
                }
            }
        };
        self.palette.last_run = Some(PaletteRun {
            entry_id: entry.id,
            title: entry.title,
            ok,
            message,
            invocation,
        });
        ok
    }

    fn run_ui_action(&mut self, action: UiAction) -> (Option<PaletteInvocation>, bool, String) {
        let revision = self.doc.revision;
        match action {
            UiAction::Undo => {
                let invocation = self.build_invocation("undo", json!({"base_revision": revision}));
                let ok = self.undo();
                (invocation, ok, self.result_message(ok, "Undo"))
            }
            UiAction::Redo => {
                let ok = self.redo();
                (None, ok, self.result_message(ok, "Redo"))
            }
            UiAction::Save => {
                let ok = self.save();
                (None, ok, self.result_message(ok, "Save"))
            }
            UiAction::SplitAtPlayhead => {
                let ops = self.split_at_playhead_ops();
                let args = json!({
                    "base_revision": revision,
                    "intent": "split at playhead",
                    "ops": ops,
                    "confirm": true
                });
                let invocation = self.build_invocation("op_apply", args);
                let ok = self.submit("split at playhead", ops);
                (invocation, ok, self.result_message(ok, "Split at playhead"))
            }
            UiAction::RippleDelete => {
                let ops = self.delete_selected_ops(true);
                let args = json!({
                    "base_revision": revision,
                    "intent": "delete clips",
                    "ops": ops,
                    "confirm": true
                });
                let invocation = self.build_invocation("op_apply", args);
                let ok = self.submit("delete clips", ops);
                (invocation, ok, self.result_message(ok, "Ripple delete"))
            }
            UiAction::RippleTrimIn | UiAction::RippleTrimOut => {
                let edge = if action == UiAction::RippleTrimIn {
                    TrimEdge::In
                } else {
                    TrimEdge::Out
                };
                let Some((clip_id, ops)) = self.ripple_trim_to_playhead_ops(edge) else {
                    return (None, false, "Select a clip first".to_owned());
                };
                let intent = format!("trim {clip_id}");
                let args = json!({
                    "base_revision": revision,
                    "intent": intent,
                    "ops": ops,
                    "confirm": true
                });
                let invocation = self.build_invocation("op_apply", args);
                let ok = self.submit(&intent, ops);
                (invocation, ok, self.result_message(ok, "Ripple trim"))
            }
            UiAction::Export => {
                let invocation = self
                    .export_args(None)
                    .ok()
                    .and_then(|args| self.build_invocation("render_start", args));
                let ok = self.start_export(None);
                (invocation, ok, self.result_message(ok, "Export"))
            }
        }
    }
}

/// Apply a shortcut action and return its legacy `shortcuts_executed` label.
///
/// Actions that are no-ops in the current state (Delete with an empty
/// selection) return `None`.
pub fn apply_shortcut_action(app: &mut ChamferApp, action: &str) -> Option<String> {
    match action {
        "play_pause" => app.toggle_play(),
        "shuttle_reverse" => app.shuttle_reverse(),
        "shuttle_pause" => app.shuttle_pause(),
        "shuttle_forward" => app.shuttle_forward(),
        "step_back" => app.step_frames(-1),
        "step_forward" => app.step_frames(1),
        "step_back_10" => app.step_frames(-10),
        "step_forward_10" => app.step_frames(10),
        "mark_loop_in" | "mark_loop_out" => app.mark_loop(),
        "split_at_playhead" => {
            app.split_at_playhead();
        }
        "ripple_trim_in" => {
            app.ripple_trim_to_playhead(TrimEdge::In);
        }
        "ripple_trim_out" => {
            app.ripple_trim_to_playhead(TrimEdge::Out);
        }
        "selection_tool" => {
            app.timeline.selection_tool = true;
        }
        "ripple_delete" | "ripple_delete_backspace" => {
            if app.selection.is_empty() {
                return None;
            }
            app.delete_selected(true);
        }
        "undo" => {
            app.undo();
        }
        "redo" | "redo_alt" => {
            app.redo();
        }
        "save" => {
            app.save();
        }
        "export" => {
            app.lifecycle.show_export = true;
        }
        _ => return None,
    }
    legacy_label(action).map(str::to_owned)
}
