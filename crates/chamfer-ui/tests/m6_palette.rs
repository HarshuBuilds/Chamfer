//! M6-19 UI: desktop command palette, persistent shortcut map, disabled
//! reasons, and Copy as CLI / MCP.

use chamfer_agent::mcp::TOOL_NAMES;
use chamfer_agent::permissions::PermissionMode;
use chamfer_model::{Asset, AssetId, AssetKind, Clip, ClipId, TrackId};
use chamfer_ops::{Op, OverlapPolicy};
use chamfer_time::{FrameRate, Tick};
use chamfer_ui::desktop::HeadlessUi;
use chamfer_ui::palette::{
    filtered_indices, KeyChord, PaletteKind, ShortcutMap, SHORTCUTS_VERSION, SHORTCUT_ACTIONS,
};
use chamfer_ui::state::ChamferApp;
use egui::{Event, Key, Modifiers, OutputCommand, PointerButton, Rect, Shape};
use serde_json::{json, Value};
use std::path::Path;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).expect("valid seconds")
}

fn key_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn key_release(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers,
    }
}

fn collect_text(shape: &Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Text(text) => {
            let rect = Rect::from_min_size(text.pos, text.galley.size());
            out.push((text.galley.text().to_owned(), rect));
        }
        Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

fn frame_texts(output: &egui::FullOutput) -> Vec<(String, Rect)> {
    let mut out = Vec::new();
    for clipped in &output.shapes {
        collect_text(&clipped.shape, &mut out);
    }
    out
}

fn find_text(output: &egui::FullOutput, needle: &str) -> Option<Rect> {
    frame_texts(output)
        .into_iter()
        .find(|(text, _)| text == needle)
        .map(|(_, rect)| rect)
}

fn has_text_containing(output: &egui::FullOutput, needle: &str) -> bool {
    frame_texts(output)
        .iter()
        .any(|(text, _)| text.contains(needle))
}

fn fresh_app(dir: &Path) -> ChamferApp {
    let config = dir.join("config");
    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = config.clone();
    app.shortcuts = ShortcutMap::load(&config);
    app.lifecycle.recent.clear();
    app
}

fn add_clip_op(track: &str, id: &str, asset_id: Option<&str>, start: Tick, duration: Tick) -> Op {
    let mut clip = Clip::new(ClipId::new(id), id, start, duration);
    clip.asset_id = asset_id.map(AssetId::new);
    Op::AddClip {
        track_id: TrackId::new(track),
        clip,
        overlap: OverlapPolicy::Reject,
    }
}

fn add_fixture(app: &mut ChamferApp) {
    let mut asset = Asset::new(AssetId::new("footage"), "footage", "footage.mp4");
    asset.kind = AssetKind::Video;
    asset.duration = secs(20);
    assert!(app.submit(
        "fixture",
        vec![
            Op::AddAsset { asset },
            add_clip_op("V1", "c1", Some("footage"), Tick::ZERO, secs(4)),
        ],
    ));
}

fn copy_commands(output: &egui::FullOutput) -> Vec<String> {
    output
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn click_text(ui: &mut HeadlessUi, app: &mut ChamferApp, rect: Rect) -> egui::FullOutput {
    let pos = rect.center();
    ui.frame(app, vec![Event::PointerMoved(pos)]);
    ui.frame(
        app,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    ui.frame(
        app,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    )
    .clone()
}

#[test]
fn palette_covers_all_tools_and_ui_actions_without_project() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = fresh_app(dir.path());
    let entries = app.palette_entries();
    let ui_count = entries
        .iter()
        .filter(|entry| entry.id.starts_with("ui:"))
        .count();
    assert_eq!(ui_count, 8, "eight UI actions in the palette");
    let tool_names: Vec<&str> = entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            PaletteKind::Tool { name, .. } => Some(name.as_str()),
            PaletteKind::Ui(_) => None,
        })
        .collect();
    assert_eq!(TOOL_NAMES.len(), 55);
    assert_eq!(tool_names, TOOL_NAMES, "palette covers every agent tool");
    assert_eq!(entries.len(), 8 + TOOL_NAMES.len());
    assert!(entries[..8].iter().all(|entry| entry.id.starts_with("ui:")));
    for entry in &entries {
        assert!(!entry.enabled(), "{} should be disabled", entry.id);
        assert_eq!(
            entry.disabled_reason.as_deref(),
            Some("Open a project first"),
            "{}",
            entry.id
        );
    }
    let split = entries
        .iter()
        .find(|entry| entry.id == "ui:split_at_playhead")
        .expect("split entry");
    assert_eq!(split.shortcut.as_deref(), Some("S"));
    assert!(split.title.contains("Split"));
    let undo = entries
        .iter()
        .find(|entry| entry.id == "ui:undo")
        .expect("undo entry");
    assert_eq!(undo.shortcut.as_deref(), Some("Ctrl+Z"));
    assert_eq!(
        entries
            .iter()
            .find(|entry| entry.id == "ui:redo")
            .and_then(|entry| entry.shortcut.as_deref()),
        Some("Ctrl+Shift+Z")
    );

    // Search ranking: exact title first (UI entry precedes the tool of the
    // same name), prefix match before description-only matches, case
    // insensitive, multi-word filters narrow, and non-matches are excluded.
    let ranked = filtered_indices(&entries, "undo");
    assert_eq!(entries[ranked[0]].id, "ui:undo");
    let split_ranked = filtered_indices(&entries, "SPLIT");
    assert_eq!(entries[split_ranked[0]].id, "ui:split_at_playhead");
    assert!(filtered_indices(&entries, "zzzz-no-such-command").is_empty());
    let narrow = filtered_indices(&entries, "project summary");
    assert!(narrow
        .iter()
        .any(|&idx| entries[idx].id == "tool:project_summary"));

    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.frame(&mut app, Vec::new());

    // Ctrl+K opens the palette even with no project open.
    ui.frame(&mut app, vec![key_event(Key::K, Modifiers::CTRL)]);
    assert!(
        app.palette.open,
        "Ctrl+K must open the palette with no project"
    );
    ui.idle(&mut app, 2);
    let output = ui.frame(&mut app, Vec::new());
    assert!(
        find_text(output, "Command palette").is_some(),
        "palette window title must render"
    );
    assert!(has_text_containing(output, "Open a project first"));
    assert!(find_text(output, "Copy CLI").is_some());
    assert!(find_text(output, "Copy MCP").is_some());

    // Running a disabled entry refuses with a concrete reason.
    assert!(!app.run_palette_entry("tool:op_apply"));
    let last = app.palette.last_run.clone().expect("last run recorded");
    assert!(!last.ok);
    assert_eq!(last.message, "Disabled: Open a project first");
    assert!(last.invocation.is_none());

    // Ctrl+K toggles the palette closed even while the search box has focus.
    ui.idle(&mut app, 1);
    ui.frame(&mut app, vec![key_release(Key::K, Modifiers::CTRL)]);
    ui.idle(&mut app, 1);
    ui.frame(&mut app, vec![key_event(Key::K, Modifiers::CTRL)]);
    assert!(!app.palette.open, "Ctrl+K must close the palette");

    // The top-bar Palette button opens it as well.
    let output = ui.frame(&mut app, Vec::new());
    let palette_rect = find_text(output, "Palette").expect("Palette button in the top bar");
    let _ = click_text(&mut ui, &mut app, palette_rect);
    assert!(app.palette.open, "Palette button must open the palette");
}

#[test]
fn palette_runs_split_and_copies_cli_and_mcp() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = fresh_app(dir.path());
    let bundle = dir.path().join("Palette.chamfer");
    app.open_project(&bundle, "Palette Test", 640, 360, FrameRate::FPS_30, None)
        .expect("open project");
    add_fixture(&mut app);
    app.select_clip(ClipId::new("c1"));
    app.seek(secs(2));
    let before = app.doc.project.clone();
    let revision = app.doc.revision;

    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.frame(&mut app, Vec::new());
    ui.frame(&mut app, vec![key_event(Key::K, Modifiers::CTRL)]);
    assert!(app.palette.open);
    ui.frame(&mut app, Vec::new()); // focus search
    ui.frame(&mut app, vec![Event::Text("split".to_owned())]);
    assert_eq!(app.palette.query, "split");
    let output = ui.frame(&mut app, Vec::new());
    assert!(has_text_containing(output, "Split at playhead"));
    assert!(!has_text_containing(
        output,
        "Disabled: Playhead is not inside a clip"
    ));
    ui.frame(&mut app, vec![key_event(Key::Enter, Modifiers::NONE)]);
    assert_ne!(
        app.doc.revision, revision,
        "Enter on the matched split entry must apply ops"
    );
    assert_ne!(app.doc.project, before);
    let last = app.palette.last_run.clone().expect("last run");
    assert!(last.ok, "split failed: {}", last.message);
    assert_eq!(last.entry_id, "ui:split_at_playhead");
    assert_eq!(app.palette.selected, 0);
    let invocation = last.invocation.clone().expect("op_apply invocation");
    assert_eq!(invocation.tool, "op_apply");
    assert_eq!(invocation.arguments["base_revision"], json!(revision));
    assert_eq!(invocation.arguments["intent"], json!("split at playhead"));
    assert_eq!(invocation.arguments["confirm"], json!(true));
    assert!(invocation.arguments["ops"]
        .as_array()
        .is_some_and(|ops| !ops.is_empty()));

    let cli = invocation.cli.clone();
    assert!(cli.starts_with("chamfer tool call \""), "cli: {cli}");
    assert!(cli.contains("op_apply --args '"), "cli: {cli}");
    assert!(cli.contains("\"split at playhead\""), "cli: {cli}");
    assert!(
        cli.ends_with("--actor human --mode autopilot"),
        "cli: {cli}"
    );
    assert_eq!(invocation.mcp["jsonrpc"], json!("2.0"));
    assert_eq!(invocation.mcp["id"], json!(1));
    assert_eq!(invocation.mcp["method"], json!("tools/call"));
    assert_eq!(invocation.mcp["params"]["name"], json!("op_apply"));
    assert_eq!(invocation.mcp["params"]["arguments"], invocation.arguments);

    let output = ui.frame(&mut app, Vec::new());
    let cli_rect = find_text(output, "Copy CLI").expect("Copy CLI button");
    let mcp_rect = find_text(output, "Copy MCP").expect("Copy MCP button");

    let after_cli = click_text(&mut ui, &mut app, cli_rect);
    let copied_cli = copy_commands(&after_cli);
    assert_eq!(
        copied_cli,
        vec![cli.clone()],
        "Copy CLI must emit the exact CLI invocation"
    );
    assert_eq!(app.palette.copied.as_deref(), Some("CLI"));

    let after_mcp = click_text(&mut ui, &mut app, mcp_rect);
    let copied_mcp = copy_commands(&after_mcp);
    let expected_mcp = serde_json::to_string(&invocation.mcp).expect("mcp json");
    assert_eq!(
        copied_mcp,
        vec![expected_mcp.clone()],
        "Copy MCP must emit the exact JSON-RPC request"
    );
    assert_eq!(app.palette.copied.as_deref(), Some("MCP"));
    let parsed: Value = serde_json::from_str(&copied_mcp[0]).expect("valid mcp json");
    assert_eq!(parsed["params"]["name"], "op_apply");
}

#[test]
fn palette_disabled_reasons_cover_actor_and_preconditions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = fresh_app(dir.path());
    let bundle = dir.path().join("Disabled.chamfer");
    app.open_project(&bundle, "Disabled Test", 640, 360, FrameRate::FPS_30, None)
        .expect("open project");

    let reason = |app: &ChamferApp, id: &str| -> Option<String> {
        app.palette_entries()
            .into_iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.disabled_reason)
    };
    assert_eq!(reason(&app, "ui:undo").as_deref(), Some("Nothing to undo"));
    assert_eq!(reason(&app, "ui:redo").as_deref(), Some("Nothing to redo"));
    assert_eq!(
        reason(&app, "ui:split_at_playhead").as_deref(),
        Some("Playhead is not inside a clip")
    );
    assert_eq!(
        reason(&app, "ui:ripple_trim_in").as_deref(),
        Some("Select a clip first")
    );
    assert_eq!(
        reason(&app, "ui:ripple_trim_out").as_deref(),
        Some("Select a clip first")
    );
    assert_eq!(
        reason(&app, "ui:ripple_delete").as_deref(),
        Some("Select a clip first")
    );
    app.lifecycle.export_path.clear();
    assert_eq!(
        reason(&app, "ui:export").as_deref(),
        Some("Set an export path first")
    );
    assert_eq!(reason(&app, "ui:save"), None);
    for tool in [
        "capabilities",
        "project_summary",
        "timeline_get",
        "op_apply",
        "render_start",
        "undo",
    ] {
        assert_eq!(reason(&app, &format!("tool:{tool}")), None);
    }
    assert!(!app.run_palette_entry("ui:undo"));
    let disabled_undo = app.palette.last_run.clone().expect("last run");
    assert!(!disabled_undo.ok);
    assert_eq!(disabled_undo.message, "Disabled: Nothing to undo");
    assert!(disabled_undo.invocation.is_none());

    // Read-only mode disables write/render tools and the UI actions they back.
    app.backend.as_mut().expect("backend").human.mode = PermissionMode::ReadOnly;
    assert_eq!(
        reason(&app, "tool:op_apply").as_deref(),
        Some("read_only mode allows read tools only; 'op_apply' needs Write access")
    );
    assert!(reason(&app, "ui:undo")
        .unwrap_or_default()
        .contains("read_only mode allows read tools only; 'undo'"));
    assert!(reason(&app, "ui:split_at_playhead")
        .unwrap_or_default()
        .contains("read_only"));
    assert!(reason(&app, "ui:export")
        .unwrap_or_default()
        .contains("read_only mode allows read tools only; 'render_start'"));
    assert_eq!(reason(&app, "tool:project_summary"), None);
    assert_eq!(reason(&app, "tool:timeline_get"), None);
    assert_eq!(
        reason(&app, "ui:redo").as_deref(),
        Some("Nothing to redo"),
        "tool-less UI action keeps its own precondition message"
    );
    assert_eq!(reason(&app, "ui:save"), None);
    assert!(!app.run_palette_entry("tool:op_apply"));
    let readonly_run = app.palette.last_run.clone().expect("last run");
    assert!(!readonly_run.ok);
    assert!(
        readonly_run.message.starts_with("Disabled: read_only mode"),
        "message: {}",
        readonly_run.message
    );
    assert!(readonly_run.invocation.is_none());
    assert!(!app.run_palette_entry("ui:split_at_playhead"));
    assert!(app
        .palette
        .last_run
        .as_ref()
        .expect("last run")
        .message
        .contains("read_only"));

    // Revocation disables every entry, including tool-less UI actions.
    app.backend.as_mut().expect("backend").human.mode = PermissionMode::Autopilot;
    app.backend.as_mut().expect("backend").human.revoked = true;
    let entries = app.palette_entries();
    assert_eq!(entries.len(), 8 + TOOL_NAMES.len());
    for entry in &entries {
        let message = entry.disabled_reason.as_deref().unwrap_or("");
        assert!(
            message.contains("revoked by the kill switch"),
            "{}: {message:?}",
            entry.id
        );
    }
    assert!(!app.run_palette_entry("tool:capabilities"));
    assert!(app
        .palette
        .last_run
        .as_ref()
        .expect("last run")
        .message
        .contains("revoked"));
    app.backend.as_mut().expect("backend").human.revoked = false;

    // Preconditions after adding a clip.
    add_fixture(&mut app);
    app.select_clip(ClipId::new("c1"));
    app.seek(Tick::ZERO);
    assert_eq!(
        reason(&app, "ui:split_at_playhead").as_deref(),
        Some("Playhead is not inside a clip")
    );
    app.seek(secs(2));
    assert_eq!(reason(&app, "ui:split_at_playhead"), None);
    assert_eq!(reason(&app, "ui:undo"), None);
    assert_eq!(reason(&app, "ui:ripple_trim_in"), None);
    assert_eq!(reason(&app, "ui:ripple_trim_out"), None);
    assert_eq!(reason(&app, "ui:ripple_delete"), None);

    // Stale selection reports the delete/trim guards.
    app.selection = vec![ClipId::new("ghost")];
    assert_eq!(
        reason(&app, "ui:ripple_delete").as_deref(),
        Some("Nothing to delete")
    );
    assert_eq!(
        reason(&app, "ui:ripple_trim_in").as_deref(),
        Some("Nothing to trim at the playhead")
    );
    app.select_clip(ClipId::new("c1"));

    // Undo through the palette enables Redo, and Redo restores the clip.
    assert!(app.run_palette_entry("ui:undo"));
    let undo_run = app.palette.last_run.clone().expect("undo run");
    assert!(undo_run.ok);
    assert_eq!(undo_run.title, "Undo");
    assert_eq!(
        undo_run.invocation.as_ref().map(|inv| inv.tool.as_str()),
        Some("undo")
    );
    assert!(app.doc.project.find_clip(&ClipId::new("c1")).is_none());
    assert_eq!(reason(&app, "ui:redo"), None);
    assert!(app.run_palette_entry("ui:redo"));
    let redo_run = app.palette.last_run.clone().expect("redo run");
    assert!(redo_run.ok, "redo failed: {}", redo_run.message);
    assert_eq!(redo_run.title, "Redo");
    assert!(
        redo_run.invocation.is_none(),
        "Redo has no CLI/MCP tool equivalent"
    );
    assert!(app.doc.project.find_clip(&ClipId::new("c1")).is_some());
}

#[test]
fn shortcut_map_persists_rebinds_and_rides_through_ui() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("config");
    let mut map = ShortcutMap::load(&config);
    assert_eq!(SHORTCUT_ACTIONS.len(), 22);
    assert_eq!(map.binding("split_at_playhead"), Some("S"));
    assert_eq!(map.binding("command_palette"), Some("Ctrl+K"));
    assert_eq!(map.binding("undo"), Some("Ctrl+Z"));
    assert_eq!(
        map.chord("redo"),
        KeyChord::parse("Ctrl+Shift+Z").ok(),
        "default redo chord"
    );
    let mut defaults: Vec<KeyChord> = SHORTCUT_ACTIONS
        .iter()
        .filter_map(|action| {
            assert!(
                map.binding(action.id).is_some(),
                "missing default for {}",
                action.id
            );
            map.chord(action.id)
        })
        .collect();
    assert_eq!(defaults.len(), SHORTCUT_ACTIONS.len());
    let before_dedup = defaults.len();
    defaults.sort_by_key(KeyChord::display);
    defaults.dedup_by_key(|chord| chord.display());
    assert_eq!(
        defaults.len(),
        before_dedup,
        "default shortcut chords must be unique"
    );
    assert_eq!(
        defaults.len(),
        SHORTCUT_ACTIONS.len(),
        "every default chord must parse"
    );

    // Rebind, then reject unknown actions, bad chords, and duplicate chords.
    map.set_binding("split_at_playhead", "Ctrl+P")
        .expect("rebind split");
    assert_eq!(map.binding("split_at_playhead"), Some("Ctrl+P"));
    assert!(map
        .set_binding("no_such_action", "Ctrl+P")
        .expect_err("unknown action")
        .contains("unknown shortcut action"));
    assert!(map
        .set_binding("split_at_playhead", "Ctrl+NotAKey")
        .is_err());
    assert!(map.set_binding("split_at_playhead", "Meta+P").is_err());
    assert!(map.set_binding("split_at_playhead", "").is_err());
    assert!(map
        .set_binding("mark_loop_in", "Ctrl+Z")
        .expect_err("duplicate chord")
        .contains("already bound"));
    assert_eq!(map.binding("split_at_playhead"), Some("Ctrl+P"));
    assert_eq!(map.binding("mark_loop_in"), Some("I"));

    // Persist atomically and reload.
    map.save().expect("save shortcuts");
    assert!(!config.join("shortcuts.json.tmp").exists());
    let text = std::fs::read_to_string(config.join("shortcuts.json")).expect("read file");
    let file: Value = serde_json::from_str(&text).expect("shortcuts json");
    assert_eq!(file["version"], json!(SHORTCUTS_VERSION));
    assert_eq!(file["shortcuts"]["split_at_playhead"], json!("Ctrl+P"));
    let reloaded = ShortcutMap::load(&config);
    assert_eq!(reloaded.bindings, map.bindings);

    // Missing, corrupt, and wrong-version files fall back to defaults.
    let missing = ShortcutMap::load(&dir.path().join("missing"));
    assert_eq!(missing.bindings, ShortcutMap::defaults().bindings);
    let corrupt_dir = dir.path().join("corrupt");
    std::fs::create_dir_all(&corrupt_dir).expect("mkdir corrupt");
    std::fs::write(corrupt_dir.join("shortcuts.json"), "{not json").expect("write corrupt");
    assert_eq!(
        ShortcutMap::load(&corrupt_dir).bindings,
        ShortcutMap::defaults().bindings
    );
    std::fs::write(
        corrupt_dir.join("shortcuts.json"),
        r#"{"version":99,"shortcuts":{"split_at_playhead":"Ctrl+P"}}"#,
    )
    .expect("write version");
    assert_eq!(
        ShortcutMap::load(&corrupt_dir).bindings,
        ShortcutMap::defaults().bindings
    );

    // Invalid or conflicting rows in a valid file are ignored individually.
    let partial_dir = dir.path().join("partial");
    std::fs::create_dir_all(&partial_dir).expect("mkdir partial");
    std::fs::write(
        partial_dir.join("shortcuts.json"),
        serde_json::to_string_pretty(&json!({
            "version": SHORTCUTS_VERSION,
            "shortcuts": {
                "split_at_playhead": "Ctrl+Z",
                "undo": "Ctrl+Z",
                "mark_loop_in": "Ctrl+Q",
                "mark_loop_out": "Ctrl+Q",
                "save": "Ctrl+BogusKey",
                "unknown_action": "Ctrl+U"
            }
        }))
        .expect("encode partial"),
    )
    .expect("write partial");
    let partial = ShortcutMap::load(&partial_dir);
    assert_eq!(
        partial.binding("split_at_playhead"),
        Some("S"),
        "conflict with undo default rejected"
    );
    assert_eq!(partial.binding("undo"), Some("Ctrl+Z"));
    assert_eq!(partial.binding("mark_loop_in"), Some("Ctrl+Q"));
    assert_eq!(
        partial.binding("mark_loop_out"),
        Some("O"),
        "second row using the same chord rejected"
    );
    assert_eq!(partial.binding("save"), Some("Ctrl+S"));

    // App with a persisted custom map: Ctrl+P splits and records the legacy
    // label; plain S no longer splits.
    let custom_dir = dir.path().join("custom");
    let mut custom = ShortcutMap::load(&custom_dir);
    custom
        .set_binding("split_at_playhead", "Ctrl+P")
        .expect("rebind");
    custom.save().expect("save custom map");
    let mut app = fresh_app(dir.path());
    app.shortcuts = ShortcutMap::load(&custom_dir);
    let bundle = dir.path().join("Rebind.chamfer");
    app.open_project(&bundle, "Rebind Test", 640, 360, FrameRate::FPS_30, None)
        .expect("open project");
    add_fixture(&mut app);
    app.select_clip(ClipId::new("c1"));
    app.seek(secs(2));
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.frame(&mut app, Vec::new());
    let before = app.doc.project.clone();
    ui.frame(&mut app, vec![key_event(Key::S, Modifiers::NONE)]);
    assert_eq!(
        app.doc.project, before,
        "plain S must not split after rebinding"
    );
    assert!(!app.shortcuts_executed.contains(&"s:split".to_owned()));
    ui.frame(&mut app, vec![key_event(Key::P, Modifiers::CTRL)]);
    assert!(app.shortcuts_executed.contains(&"s:split".to_owned()));
    assert_ne!(app.doc.project, before);

    // Help window lists the rebound chord.
    app.show_help = true;
    ui.idle(&mut app, 2);
    let output = ui.frame(&mut app, Vec::new());
    assert!(
        find_text(output, "Ctrl+P").is_some(),
        "shortcuts help should show the rebound chord"
    );
    assert!(has_text_containing(output, "Split at playhead"));
}
