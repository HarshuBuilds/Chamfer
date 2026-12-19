//! M3 core UI tests: shell, theme/DPI, preview, timeline, editing, inspector,
//! captions, collaboration, media/export, lifecycle, and state isolation.

use chamfer_agent::permissions::{ActorConfig, PermissionMode};
use chamfer_agent::{call_tool, ProjectSession};
use chamfer_model::{
    Asset, AssetId, AssetKind, Clip, ClipId, EffectId, KeyframeId, Project, Resolution, TrackId,
};
use chamfer_ops::{Op, OverlapPolicy};
use chamfer_time::{FrameRate, Tick, TICKS_PER_SECOND};
use chamfer_ui::activity::ActivityEntry;
use chamfer_ui::backend::human_actor;
use chamfer_ui::desktop::{embedded_state, http_post_json, open_in_app, HeadlessUi, RunningServer};
use chamfer_ui::editing::{
    default_effect_params, delete_ops, move_ops, snap_targets, snap_tick, split_ops, trim_ops,
    TrimEdge,
};
use chamfer_ui::state::ChamferApp;
use chamfer_ui::theme;
use egui::{Event, Key, Modifiers};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

static TEST_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial_test() -> std::sync::MutexGuard<'static, ()> {
    TEST_GUARD.lock().unwrap_or_else(|err| err.into_inner())
}

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn ms_secs(value_ms: f64) -> Tick {
    Tick((value_ms / 1000.0 * TICKS_PER_SECOND as f64).round() as i64)
}

fn open_test_app(bundle: &Path, width: u32, height: u32) -> ChamferApp {
    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = bundle
        .parent()
        .map(|parent| parent.join("config"))
        .unwrap_or_else(|| PathBuf::from("config"));
    app.lifecycle.recent.clear();
    app.open_project(bundle, "UI Test", width, height, FrameRate::FPS_30, None)
        .expect("open project");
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

fn video_asset(id: &str, duration: Tick) -> Asset {
    let mut asset = Asset::new(AssetId::new(id), id, format!("{id}.mp4"));
    asset.kind = AssetKind::Video;
    asset.duration = duration;
    asset.width = Some(320);
    asset.height = Some(180);
    asset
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

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn generate_small_video(path: &Path, width: u32, height: u32, seconds: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={width}x{height}:rate=30:duration={seconds}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "32",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(path)
        .status()
        .expect("ffmpeg must run");
    assert!(status.success(), "ffmpeg failed to generate source");
}

fn clip_start(app: &ChamferApp, clip_id: &str) -> Option<Tick> {
    app.doc
        .project
        .find_clip(&ClipId::new(clip_id))
        .map(|(_, clip)| clip.start)
}

fn clip_duration(app: &ChamferApp, clip_id: &str) -> Option<Tick> {
    app.doc
        .project
        .find_clip(&ClipId::new(clip_id))
        .map(|(_, clip)| clip.duration)
}

fn clip_ids(app: &ChamferApp) -> Vec<String> {
    app.doc
        .project
        .sequence()
        .map(|sequence| {
            sequence
                .tracks
                .iter()
                .flat_map(|track| track.clips.iter())
                .map(|clip| clip.id.to_string())
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// M3-01 shell
// ---------------------------------------------------------------------------

#[test]
fn shell_opens_project_and_shows_four_panel_layout() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Shell.chamfer");
    let mut app = open_test_app(&bundle, 1280, 720);
    assert!(app.is_open());
    assert_eq!(app.doc.project.sequences.len(), 1);
    assert_eq!(app.doc.project.sequence().unwrap().tracks.len(), 3);

    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    let output = ui.frame(&mut app, Vec::new());
    assert!(!output.shapes.is_empty(), "UI must paint shapes");
    let rects = &app.panel_rects;
    for panel in [
        "top_bar",
        "status_bar",
        "media_bin",
        "preview",
        "inspector",
        "timeline",
        "bottom_tabs",
    ] {
        let rect = rects
            .get(panel)
            .unwrap_or_else(|| panic!("panel '{panel}' missing from layout: {rects:?}"));
        assert!(
            rect.width() > 20.0 && rect.height() > 20.0,
            "panel '{panel}' has no area: {rect:?}"
        );
    }
    // Preview sits between media bin and inspector, above timeline.
    let media = rects["media_bin"];
    let preview = rects["preview"];
    let inspector = rects["inspector"];
    let timeline = rects["timeline"];
    let top = rects["top_bar"];
    let tabs = rects["bottom_tabs"];
    assert!(media.right() <= preview.left() + 1.0);
    assert!(preview.right() <= inspector.left() + 1.0);
    assert!(top.bottom() <= preview.top() + 1.0);
    assert!(preview.bottom() <= timeline.top() + 1.0);
    assert!(timeline.bottom() <= tabs.top() + 1.0);

    // Second frame keeps the same layout (stable panels).
    let count = rects.len();
    ui.idle(&mut app, 2);
    assert_eq!(app.panel_rects.len(), count);
}

// ---------------------------------------------------------------------------
// M3-02 theme, fonts, icons, DPI
// ---------------------------------------------------------------------------

#[test]
fn custom_theme_bundled_fonts_icons_and_dpi_scales() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Theme.chamfer");
    let mut app = open_test_app(&bundle, 1280, 720);

    for scale in [1.0_f32, 1.5_f32] {
        let mut ui = HeadlessUi::new(1280.0, 800.0, scale);
        ui.idle(&mut app, 2);
        let style = ui.ctx.style_of(egui::Theme::Dark);
        assert_eq!(style.visuals.panel_fill, theme::PANEL);
        assert_eq!(style.visuals.window_fill, theme::PANEL);
        assert_eq!(style.visuals.override_text_color, Some(theme::TEXT));
        assert_eq!(style.spacing.item_spacing.x, theme::SPACING);
        let fonts = theme::font_definitions();
        assert!(fonts.font_data.contains_key("roboto-regular"));
        assert!(fonts.font_data.contains_key("roboto-bold"));
        let proportional = &fonts.families[&egui::FontFamily::Proportional];
        assert_eq!(
            proportional.first().map(String::as_str),
            Some("roboto-regular")
        );
        let screen = app.last_screen_rect.expect("screen rect recorded");
        for (name, rect) in &app.panel_rects {
            assert!(
                rect.left() >= screen.left() - 1.0
                    && rect.right() <= screen.right() + 1.0
                    && rect.top() >= screen.top() - 1.0
                    && rect.bottom() <= screen.bottom() + 1.0,
                "panel {name} {rect:?} escapes screen {screen:?} at DPI {scale}"
            );
        }
    }

    // Icons are painted from vector primitives (no icon font dependency).
    let ctx = egui::Context::default();
    theme::install_theme(&ctx);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 100.0),
            )),
            ..Default::default()
        },
        |ui| {
            ui.horizontal(|ui| {
                for icon in [
                    theme::Icon::Play,
                    theme::Icon::Pause,
                    theme::Icon::Undo,
                    theme::Icon::Redo,
                    theme::Icon::Export,
                    theme::Icon::Scissors,
                    theme::Icon::Trash,
                    theme::Icon::Loop,
                    theme::Icon::SafeArea,
                    theme::Icon::Compare,
                ] {
                    let _ = theme::icon_button(ui, icon, "test", false);
                }
            });
        },
    );
    output.textures_delta.clear();
    assert!(output.shapes.len() > 10, "icons must emit shapes");
}

// ---------------------------------------------------------------------------
// M3-03 preview, transport, J/K/L, safe areas, compare
// ---------------------------------------------------------------------------

#[test]
fn preview_transport_clock_jkl_safe_areas_and_compare() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Preview.chamfer");
    let mut app = open_test_app(&bundle, 640, 360);
    assert!(app.submit(
        "build timeline",
        vec![add_clip_op("V1", "clip-1", None, Tick::ZERO, secs(4))]
    ));

    // Transport + audio clock.
    app.toggle_play();
    assert!(app.preview.clock.playing);
    app.advance_playback(1.0);
    assert_eq!(app.playhead, secs(1));
    app.toggle_play();
    assert!(!app.preview.clock.playing);

    // J/K/L shuttle.
    app.shuttle_forward();
    assert_eq!(app.preview.clock.shuttle, 1);
    app.shuttle_forward();
    assert_eq!(app.preview.clock.shuttle, 2);
    app.shuttle_reverse();
    assert_eq!(app.preview.clock.shuttle, -1);
    app.shuttle_reverse();
    assert_eq!(app.preview.clock.shuttle, -2);
    app.shuttle_pause();
    assert_eq!(app.preview.clock.shuttle, 0);

    // Frame stepping.
    app.seek(secs(1));
    app.step_frames(1);
    let frame = FrameRate::FPS_30.frame_to_ticks(1).unwrap();
    assert_eq!(app.playhead, secs(1).saturating_add(frame));
    app.step_frames(-1);
    assert_eq!(app.playhead, secs(1));

    // Safe areas, compare, proxy/original, gizmo, loop range.
    assert!(!app.preview.show_safe_areas);
    app.toggle_safe_areas();
    assert!(app.preview.show_safe_areas);
    assert!(!app.preview.compare);
    app.toggle_compare();
    assert!(app.preview.compare);
    assert!(app.preview.use_proxy);
    app.toggle_proxy_quality();
    assert!(!app.preview.use_proxy);
    app.preview.show_gizmo = true;
    app.seek(secs(1));
    app.mark_loop();
    app.seek(secs(3));
    app.mark_loop();
    assert!(app.preview.clock.loop_enabled);
    assert_eq!(app.preview.clock.loop_range, Some((secs(1), secs(3))));
    let presets = chamfer_ui::preview::safe_area_presets();
    assert!(presets.contains(&"9:16") && presets.contains(&"action safe"));

    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.idle(&mut app, 2);

    // Real preview render through the single evaluator when ffmpeg exists.
    if ffmpeg_available() {
        let media_dir = dir.path().join("media");
        std::fs::create_dir_all(&media_dir).unwrap();
        let source = media_dir.join("small.mp4");
        generate_small_video(&source, 160, 90, "2");

        let mut app = open_test_app(&dir.path().join("PreviewRender.chamfer"), 320, 180);
        let backend = app.backend.clone().unwrap();
        backend
            .import_media(&[source.display().to_string()], "import")
            .expect("import media");
        app.refresh_from_bundle();
        let asset = app.doc.project.assets.first().cloned().expect("asset");
        assert!(app.add_asset_at_playhead(&asset.id, &TrackId::new("V1")));
        app.preview.use_proxy = true;
        app.seek(Tick::ZERO);

        let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
        ui.idle(&mut app, 2); // warmup + first frame
        assert!(app.preview.texture.is_some(), "preview texture must exist");
        assert!(app.preview.render_count >= 1);
        assert!(
            app.preview.last_error.is_none(),
            "{:?}",
            app.preview.last_error
        );

        // Scrub to another time (cold decode fills the frame cache), then
        // scrub again: cached frames absorb scrubbing and must respond < 100 ms.
        app.seek(ms_secs(500.0));
        ui.frame(&mut app, Vec::new());
        assert!(
            app.preview.render_count >= 2,
            "scrub must render a new frame"
        );
        app.seek(Tick::ZERO);
        ui.frame(&mut app, Vec::new());
        let started = Instant::now();
        app.seek(ms_secs(500.0));
        ui.frame(&mut app, Vec::new());
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert!(app.preview.render_count >= 4);
        assert!(
            app.preview.scrub_ms < 100.0 && elapsed_ms < 100.0,
            "cached scrub render took {:.1} ms (scrub_ms={:.1}, measured={:.1})",
            elapsed_ms,
            app.preview.scrub_ms,
            elapsed_ms
        );

        // Compare renders both the graded and before frame.
        app.toggle_compare();
        let before_count = app.preview.render_count;
        ui.frame(&mut app, Vec::new());
        assert!(app.preview.render_count > before_count);
        assert!(app.preview.last_error.is_none());
    }
}

// ---------------------------------------------------------------------------
// M3-04 timeline: 100 clips, navigation, zoom/pan/fit
// ---------------------------------------------------------------------------

#[test]
fn timeline_opens_100_clip_project_and_navigates_under_two_seconds() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Hundred.chamfer");
    // Build and persist a 100-clip project first.
    {
        let mut setup = open_test_app(&bundle, 1920, 1080);
        let mut ops = Vec::new();
        for index in 0..50 {
            ops.push(add_clip_op(
                "V1",
                &format!("v-{index}"),
                None,
                secs(index * 2),
                secs(2),
            ));
            ops.push(add_clip_op(
                "A1",
                &format!("a-{index}"),
                None,
                secs(index * 2),
                secs(2),
            ));
        }
        assert!(setup.submit("add 100 clips", ops));
    }
    // Measure opening that persisted project and navigating it (first frame).
    let started = Instant::now();
    let mut app = open_test_app(&bundle, 1920, 1080);
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.frame(&mut app, Vec::new());
    let elapsed = started.elapsed().as_secs_f64();
    assert_eq!(clip_ids(&app).len(), 100);
    assert!(
        elapsed < 2.0,
        "opening + navigating a 100-clip project took {elapsed:.3}s"
    );
    assert!(!app.timeline.clip_rects.is_empty());
    let fit_pps = app.timeline.px_per_second;
    assert!(app.timeline.fit_enabled);

    // Zoom in/out and pan.
    app.timeline.px_per_second *= 2.0;
    app.timeline.fit_enabled = false;
    ui.frame(&mut app, Vec::new());
    assert!(app.timeline.px_per_second > fit_pps);
    app.timeline.scroll_seconds = 10.0;
    ui.frame(&mut app, Vec::new());
    assert!(app.timeline.scroll_seconds > 0.0);
    // Fit resets to the whole sequence again.
    app.timeline.fit_enabled = true;
    ui.frame(&mut app, Vec::new());
    assert!(app.timeline.scroll_seconds.abs() < f32::EPSILON);
    assert!(app.timeline.px_per_second > 1.0);
}

// ---------------------------------------------------------------------------
// M3-05 timeline editing interactions
// ---------------------------------------------------------------------------

fn linked_fixture() -> (tempfile::TempDir, ChamferApp) {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Edit.chamfer");
    let mut app = open_test_app(&bundle, 640, 360);
    let asset = video_asset("footage", secs(20));
    app.submit(
        "fixture",
        vec![
            Op::AddAsset { asset },
            add_clip_op("V1", "c1", Some("footage"), Tick::ZERO, secs(4)),
            add_clip_op("V1", "c2", Some("footage"), secs(5), secs(3)),
            add_clip_op("A1", "a1", Some("footage"), Tick::ZERO, secs(4)),
            add_clip_op("A1", "a2", Some("footage"), secs(5), secs(3)),
        ],
    );
    (dir, app)
}

#[test]
fn editing_interactions_emit_ops_and_are_undoable() {
    let _serial = serial_test();
    let (_dir, mut app) = linked_fixture();
    let c1 = ClipId::new("c1");
    let c2 = ClipId::new("c2");
    let v1 = TrackId::new("V1");

    // --- Move with linked A/V ---
    app.select_clip(c1.clone());
    let before = app.doc.project.clone();
    assert!(app.move_clip(&c1, &v1, secs(1), OverlapPolicy::Reject, 0));
    assert_eq!(clip_start(&app, "c1"), Some(secs(1)));
    assert_eq!(clip_start(&app, "a1"), Some(secs(1)));
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Trim out (and linked A/V) ---
    assert!(app.trim_clip(&c1, TrimEdge::Out, secs(3), false));
    assert_eq!(clip_duration(&app, "c1"), Some(secs(3)));
    assert_eq!(clip_duration(&app, "a1"), Some(secs(3)));
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Trim in ---
    assert!(app.trim_clip(&c1, TrimEdge::In, secs(1), false));
    assert_eq!(clip_start(&app, "c1"), Some(secs(1)));
    assert_eq!(clip_duration(&app, "c1"), Some(secs(3)));
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Split clip (with linked A/V) ---
    assert!(app.split_clip(&c1, secs(2)));
    let v1_clips = app
        .doc
        .project
        .sequence()
        .unwrap()
        .track(&v1)
        .unwrap()
        .clips
        .len();
    assert_eq!(v1_clips, 3, "split adds one clip on V1");
    let a1_clips = app
        .doc
        .project
        .sequence()
        .unwrap()
        .track(&TrackId::new("A1"))
        .unwrap()
        .clips
        .len();
    assert_eq!(a1_clips, 3, "linked audio clip splits too");
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Keyboard shortcut S splits at playhead ---
    app.select_clip(c1.clone());
    app.seek(secs(2));
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.frame(&mut app, vec![key_event(Key::S, Modifiers::NONE)]);
    assert!(app.shortcuts_executed.contains(&"s:split".to_owned()));
    assert_eq!(clip_ids(&app).len(), 6);
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Ripple delete through the Delete shortcut ---
    app.select_clip(c1.clone());
    ui.frame(&mut app, vec![key_event(Key::Delete, Modifiers::NONE)]);
    assert!(app
        .shortcuts_executed
        .contains(&"delete:ripple_delete".to_owned()));
    assert!(clip_start(&app, "c1").is_none());
    assert!(clip_start(&app, "a1").is_none(), "linked A/V removed");
    assert_eq!(
        clip_start(&app, "c2"),
        Some(secs(1)),
        "later clips ripple left"
    );
    assert_eq!(clip_start(&app, "a2"), Some(secs(1)));
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Snap to clip edges ---
    let targets = snap_targets(&app.doc.project, Tick::ZERO, std::slice::from_ref(&c2));
    let (snapped, did_snap) = snap_tick(ms_secs(4020.0), &targets, ms_secs(80.0).get());
    assert!(did_snap);
    assert_eq!(snapped, secs(4));
    app.timeline.snap = true;
    assert!(app.move_clip(
        &c2,
        &v1,
        ms_secs(4020.0),
        OverlapPolicy::Reject,
        ms_secs(80.0).get()
    ));
    assert_eq!(clip_start(&app, "c2"), Some(secs(4)));
    assert_eq!(clip_start(&app, "a2"), Some(secs(4)));
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Ripple trim to playhead (Q) ---
    app.select_clip(c1.clone());
    app.seek(secs(1));
    ui.frame(&mut app, vec![key_event(Key::Q, Modifiers::NONE)]);
    assert!(app
        .shortcuts_executed
        .contains(&"q:ripple_trim_in".to_owned()));
    assert_eq!(clip_start(&app, "c1"), Some(secs(1)));
    assert_eq!(clip_duration(&app, "c1"), Some(secs(3)));
    assert_eq!(clip_start(&app, "c2"), Some(secs(4)));
    assert!(app.undo());
    assert_eq!(app.doc.project, before);

    // --- Track controls are undoable ops ---
    assert!(app.set_track_muted(&v1, true));
    assert!(
        app.doc
            .project
            .sequence()
            .unwrap()
            .track(&v1)
            .unwrap()
            .muted
    );
    assert!(app.set_track_solo(&v1, true));
    assert!(app.toggle_track_enabled(&v1));
    assert!(
        !app.doc
            .project
            .sequence()
            .unwrap()
            .track(&v1)
            .unwrap()
            .enabled
    );
    let mut undone = 0usize;
    while app.doc.project != before {
        assert!(app.undo());
        undone += 1;
        assert!(undone <= 8, "undo did not restore track flags");
    }
    assert_eq!(app.doc.project, before);

    // Pure helpers cover delete/split/trim policies without a session.
    let delete_all = delete_ops(&app.doc.project, std::slice::from_ref(&c1), true);
    assert!(delete_all.len() >= 2);
    let mut scratch = app.doc.project.clone();
    let split = split_ops(&mut scratch, &c1, secs(2));
    assert_eq!(split.len(), 2, "video + linked audio split");
    let trim = trim_ops(&app.doc.project, &c1, TrimEdge::Out, secs(2), false);
    assert_eq!(trim.len(), 2, "video + linked audio trim");
}

// ---------------------------------------------------------------------------
// M3-06 inspector (effects, params, keyframes, audio) and captions
// ---------------------------------------------------------------------------

#[test]
fn inspector_and_captions_round_trip_through_ops() {
    let _serial = serial_test();
    let (_dir, mut app) = linked_fixture();
    let c1 = ClipId::new("c1");
    app.select_clip(c1.clone());
    let base = app.doc.project.clone();

    // Add effect, change param, add/remove keyframe.
    assert!(app.add_effect(&c1, "brightness_contrast_saturation"));
    let effect = app
        .doc
        .project
        .find_clip(&c1)
        .unwrap()
        .1
        .effects
        .first()
        .cloned()
        .unwrap();
    assert_eq!(effect.kind, "brightness_contrast_saturation");
    assert_eq!(
        default_effect_params(&effect.kind).get("saturation"),
        Some(&json!(1.0))
    );

    assert!(app.set_effect_param(&c1, &effect.id, "brightness", json!(0.5)));
    assert_eq!(
        app.doc.project.find_clip(&c1).unwrap().1.effects[0]
            .params
            .get("brightness"),
        Some(&json!(0.5))
    );
    let fx_id: EffectId = effect.id.clone();
    assert!(app.remove_effect(&c1, &fx_id));
    assert!(app.doc.project.find_clip(&c1).unwrap().1.effects.is_empty());

    // Keyframes.
    assert!(app.add_keyframe(&c1, "opacity", secs(1), 0.7));
    let keyframe = app
        .doc
        .project
        .find_clip(&c1)
        .unwrap()
        .1
        .keyframes
        .first()
        .cloned()
        .unwrap();
    assert_eq!(keyframe.property, "opacity");
    assert_eq!(keyframe.value, 0.7);
    let kf_id: KeyframeId = keyframe.id.clone();
    assert!(app.remove_keyframe(&c1, &kf_id));
    assert!(app
        .doc
        .project
        .find_clip(&c1)
        .unwrap()
        .1
        .keyframes
        .is_empty());

    // Audio effect params on the linked audio clip.
    let a1 = ClipId::new("a1");
    assert!(app.add_effect(&a1, "audio.gain"));
    let audio_fx = app
        .doc
        .project
        .find_clip(&a1)
        .unwrap()
        .1
        .effects
        .first()
        .cloned()
        .unwrap();
    assert!(app.set_effect_param(&a1, &audio_fx.id, "gain", json!(0.5)));
    assert_eq!(
        app.doc.project.find_clip(&a1).unwrap().1.effects[0]
            .params
            .get("gain"),
        Some(&json!(0.5))
    );

    // Transform params (used by the gizmo).
    assert!(app.add_effect(&c1, "transform"));
    let transform = app
        .doc
        .project
        .find_clip(&c1)
        .unwrap()
        .1
        .effects
        .first()
        .cloned()
        .unwrap();
    assert!(app.set_effect_params(
        &c1,
        &transform.id,
        &[("translate_x", json!(0.25)), ("translate_y", json!(-0.1))]
    ));
    let transform_after = app.doc.project.find_clip(&c1).unwrap().1.effects[0].clone();
    assert_eq!(
        transform_after.params.get("translate_x"),
        Some(&json!(0.25))
    );

    // Captions: add, update text/preset/range, delete.
    assert!(app.add_caption("First caption", Tick::ZERO, secs(2)));
    let caption = app.doc.project.captions.first().cloned().unwrap();
    assert_eq!(caption.text, "First caption");
    assert!(app.update_caption(
        &caption.id,
        "Edited caption",
        secs(1),
        secs(3),
        &[("preset", json!("outline"))]
    ));
    let updated = app.doc.project.captions.first().cloned().unwrap();
    assert_eq!(updated.text, "Edited caption");
    assert_eq!(updated.range.start, secs(1));
    assert_eq!(updated.range.end, secs(3));
    assert_eq!(updated.style.get("preset"), Some(&json!("outline")));
    assert!(app.remove_caption(&caption.id));
    assert!(app.doc.project.captions.is_empty());

    // Mutations round-trip: undo all the way back to baseline.
    let mut undone = 0usize;
    while app.doc.project != base {
        let rev = app.doc.revision;
        assert!(
            app.undo(),
            "undo failed at rev {rev}: error={:?} conflict={:?}",
            app.last_error,
            app.conflict
        );
        undone += 1;
        assert!(undone <= 32, "undo did not reach baseline");
    }
    assert_eq!(app.doc.project, base);

    // UI renders inspector + captions tab with a clip selected.
    app.select_clip(c1);
    app.current_tab = chamfer_ui::state::BottomTab::Captions;
    app.add_caption("Shown in panel", Tick::ZERO, secs(2));
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.idle(&mut app, 2);
    assert!(app.last_error.is_none(), "{:?}", app.last_error);
}

// ---------------------------------------------------------------------------
// M3-07 live collaboration: events, activity, pulses, presence, proposals,
// approvals, follow mode, per-agent undo, revoke
// ---------------------------------------------------------------------------

#[test]
fn live_collaboration_activity_pulses_follow_approvals_and_agent_undo() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Collab.chamfer");
    let human = human_actor();
    let agent = ActorConfig::new("agent", "agent-token", PermissionMode::Autopilot);
    let suggest = ActorConfig::new("suggester", "suggest-token", PermissionMode::Suggest);
    let state = embedded_state(human, agent.clone());
    state.actors.add(suggest.clone());
    let server = RunningServer::start(state.clone(), 0).expect("server");

    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = dir.path().join("config");
    app.lifecycle.recent.clear();
    app.open_project(
        &bundle,
        "Collab",
        1280,
        720,
        FrameRate::FPS_30,
        Some(state.clone()),
    )
    .expect("open");
    let _ = server;
    let session = app.backend.as_ref().expect("backend").session.clone();

    // Agent applies a batch through the shared bus (same path as HTTP/MCP).
    let revision = session.revision();
    call_tool(
        &session,
        &agent,
        "op_apply",
        json!({
            "base_revision": revision,
            "intent": "agent adds opening clip",
            "ops": [add_clip_op("V1", "agent-clip", None, Tick::ZERO, secs(3))]
        }),
    )
    .expect("agent apply");

    // UI pumps events: change appears live with activity entry and pulse.
    let processed = app.sync_now();
    assert!(processed > 0, "live events must arrive");
    assert!(clip_start(&app, "agent-clip").is_some());
    assert_eq!(app.doc.revision, revision + 1);
    let agent_entry = app
        .activity
        .entries
        .iter()
        .find(|entry| entry.actor == "agent" && entry.action == "apply")
        .cloned()
        .expect("agent activity entry");
    assert_eq!(agent_entry.revision, Some(revision + 1));
    assert_eq!(agent_entry.verified, Some(true));
    assert!(app.clip_is_pulsing(&ClipId::new("agent-clip")));
    assert_eq!(app.activity.actor_for_revision(revision + 1), Some("agent"));

    // Presence + follow mode.
    session.update_presence(
        "agent",
        PermissionMode::Autopilot,
        Some(secs(2).get()),
        None,
    );
    app.sync_now();
    assert!(app.activity.presence.contains_key("agent"));
    app.set_follow_agent(Some("agent".to_owned()));
    app.seek(Tick::ZERO);
    session.update_presence(
        "agent",
        PermissionMode::Autopilot,
        Some(secs(2).get()),
        None,
    );
    app.sync_now();
    assert_eq!(app.playhead, secs(2));
    app.set_follow_agent(None);

    // Per-agent undo from the UI.
    assert!(app.undo_agent_last("agent"));
    assert!(clip_start(&app, "agent-clip").is_none());
    assert!(app.doc.revision > revision + 1);
    assert!(app.redo(), "redo of the agent-batch undo restores the clip");
    assert!(clip_start(&app, "agent-clip").is_some());

    // Suggest-mode proposal appears live, human approves it.
    let before_proposal = session.revision();
    let proposal_result = call_tool(
        &session,
        &suggest,
        "op_apply",
        json!({
            "base_revision": before_proposal,
            "intent": "suggest caption clip",
            "ops": [add_clip_op("V1", "suggested-clip", None, secs(3), secs(2))]
        }),
    )
    .expect("suggest");
    assert_eq!(proposal_result.data["proposal"], json!(true));
    app.sync_now();
    assert_eq!(app.activity.pending_proposals().len(), 1);
    let proposal_id = app.activity.pending_proposals()[0].id.clone();
    assert!(app.approve_proposal(&proposal_id));
    assert!(clip_start(&app, "suggested-clip").is_some());
    assert!(app.activity.pending_proposals().is_empty());

    // A stale proposal surfaces a visible conflict and does not apply.
    let stale_base = session.revision();
    call_tool(
        &session,
        &suggest,
        "op_apply",
        json!({
            "base_revision": stale_base,
            "intent": "suggest stale clip",
            "ops": [add_clip_op("V1", "stale-clip", None, secs(20), secs(2))]
        }),
    )
    .expect("suggest stale");
    app.sync_now();
    // Human edits first, making the proposal stale.
    assert!(app.submit(
        "human edit",
        vec![add_clip_op("V1", "human-extra", None, secs(25), secs(2))]
    ));
    app.sync_now();
    let stale_id = app
        .activity
        .pending_proposals()
        .iter()
        .find(|proposal| proposal.intent.as_deref() == Some("suggest stale clip"))
        .map(|proposal| proposal.id.clone())
        .expect("stale proposal");
    assert!(!app.approve_proposal(&stale_id));
    assert!(app.conflict.is_some(), "stale proposal shows a conflict");
    assert!(clip_start(&app, "stale-clip").is_none());
    app.conflict = None;
    app.reject_proposal(&stale_id);
    assert!(app.activity.pending_proposals().is_empty());

    // Real HTTP second client: agent token can talk to the embedded server.
    let session_id = session.id.clone();
    let (status, body) = http_post_json(
        server.addr,
        &format!("/v1/projects/{session_id}/tools/timeline_get"),
        Some("agent-token"),
        &json!({}),
    )
    .expect("http");
    assert_eq!(status, 200);
    assert_eq!(body["ok"], json!(true));

    // Revoke the agent (kill switch): authentication rejects it as `killed`
    // and the embedded HTTP server refuses further agent calls.
    assert!(app.revoke_agent("agent"));
    let auth_err = state
        .actors
        .authenticate("agent-token")
        .expect_err("revoked actor must not authenticate");
    assert_eq!(auth_err.code, "killed");
    let (revoked_status, revoked_body) = http_post_json(
        server.addr,
        &format!("/v1/projects/{session_id}/tools/timeline_get"),
        Some("agent-token"),
        &json!({}),
    )
    .expect("http");
    assert_ne!(revoked_status, 200);
    assert!(
        revoked_body.to_string().contains("killed"),
        "revoked response: {revoked_body}"
    );
    let stored = state.actors.get("agent").expect("agent actor");
    assert!(stored.revoked);
    let err = call_tool(&session, &stored, "timeline_get", json!({})).unwrap_err();
    assert_eq!(err.code, "killed");

    // Activity state keeps a bounded feed.
    let mut state = chamfer_ui::activity::ActivityState::new();
    for index in 0..260 {
        state.push_entry(ActivityEntry {
            revision: Some(index),
            actor: "agent".to_owned(),
            action: "apply".to_owned(),
            intent: None,
            summary: format!("op {index}"),
            verified: Some(true),
            timestamp_ms: index,
            job_id: None,
        });
    }
    assert_eq!(
        state.entries.len(),
        chamfer_ui::activity::MAX_ACTIVITY_ENTRIES
    );
}

// ---------------------------------------------------------------------------
// M3-08 media bin, import, missing-media relink, render queue
// ---------------------------------------------------------------------------

#[test]
fn media_import_relink_and_export_queue_without_cli() {
    let _serial = serial_test();
    if !ffmpeg_available() {
        eprintln!("skipping media/export test: ffmpeg/ffprobe not available");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let media_dir = dir.path().join("media");
    std::fs::create_dir_all(&media_dir).unwrap();
    let source = media_dir.join("source.mp4");
    generate_small_video(&source, 320, 180, "2");
    let bundle = dir.path().join("Media.chamfer");
    let mut app = open_test_app(&bundle, 320, 180);

    // Import through the shared media_import tool, then add to timeline.
    let backend = app.backend.clone().unwrap();
    let imported = backend
        .import_media(&[source.display().to_string()], "import footage")
        .expect("import");
    assert_eq!(imported["data"]["verified"], json!(true));
    app.refresh_from_bundle();
    assert_eq!(app.doc.project.assets.len(), 1);
    let asset = app.doc.project.assets[0].clone();
    assert!(chamfer_ui::editing::asset_exists(
        &asset,
        Some(backend.bundle_path())
    ));
    assert!(app.add_asset_at_playhead(&asset.id, &TrackId::new("V1")));
    assert_eq!(clip_ids(&app).len(), 1);

    // Missing media -> relink through ops (undoable).
    let moved = media_dir.join("relinked.mp4");
    std::fs::rename(&source, &moved).unwrap();
    assert!(!chamfer_ui::editing::asset_exists(
        &app.doc.project.assets[0],
        Some(backend.bundle_path())
    ));
    app.media
        .relink_paths
        .insert(asset.id.to_string(), moved.display().to_string());
    assert!(app.relink_asset(&asset.id, &moved.display().to_string()));
    assert_eq!(app.doc.project.assets[0].path, moved.display().to_string());
    assert!(chamfer_ui::editing::asset_exists(
        &app.doc.project.assets[0],
        Some(backend.bundle_path())
    ));
    assert!(app.undo());
    assert_eq!(app.doc.project.assets[0].path, asset.path);
    assert!(app.relink_asset(&asset.id, &moved.display().to_string()));

    // Media bin renders import + relink UI without errors.
    app.media.import_path = moved.display().to_string();
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.idle(&mut app, 2);

    // Export through the render queue (no CLI involved).
    let output = dir.path().join("export.mp4");
    assert!(app.start_export(Some(&output.display().to_string())));
    let deadline = Instant::now() + std::time::Duration::from_secs(120);
    loop {
        app.refresh_jobs();
        if let Some(job) = app.render_ui.jobs.last() {
            if job.status.is_terminal() {
                break;
            }
        }
        assert!(Instant::now() < deadline, "export job did not finish");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let job = app.render_ui.jobs.last().cloned().expect("job");
    assert_eq!(job.status, chamfer_agent::JobStatus::Done, "{job:?}");
    assert!(app.active_jobs() == 0);
    assert!(output.is_file());
    let bytes = std::fs::metadata(&output).unwrap().len();
    assert!(bytes > 1000, "export is empty: {bytes} bytes");

    // Render queue tab renders live job state.
    app.current_tab = chamfer_ui::state::BottomTab::RenderQueue;
    ui.idle(&mut app, 2);
    assert!(app.last_error.is_none(), "{:?}", app.last_error);
}

// ---------------------------------------------------------------------------
// M3-09 project lifecycle: new/open/save/autosave/recovery/recent
// ---------------------------------------------------------------------------

#[test]
fn lifecycle_new_open_save_autosave_recent_and_recovery_flag() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let bundle = dir.path().join("Life.chamfer");

    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = config.clone();
    app.lifecycle.recent.clear();
    app.open_project(&bundle, "Life", 1280, 720, FrameRate::FPS_30, None)
        .unwrap();
    assert!(app.lifecycle.recent.contains(&bundle.display().to_string()));
    assert!(app.submit(
        "add clip",
        vec![add_clip_op("V1", "life-clip", None, Tick::ZERO, secs(2))]
    ));
    assert_eq!(app.doc.revision, 1);
    assert!(app.save());
    assert_eq!(app.lifecycle.saved_revision, 1);
    assert!(app.lifecycle.autosave_count >= 1);
    assert_eq!(app.last_autosaved_revision, 1);
    // Every committed batch is durable; autosave snapshot is refreshed.
    assert!(bundle.join("autosave/project.json").is_file());
    assert!(bundle.join("project.json").is_file());

    // New app instance sees the recent list and reopens from it.
    let mut reopened = ChamferApp::new();
    reopened.lifecycle.config_dir = config.clone();
    redirected_recent(&mut reopened, &config);
    assert_eq!(reopened.lifecycle.recent.len(), 1);
    reopened.open_recent(0).expect("open recent");
    assert_eq!(reopened.doc.revision, 1);
    assert!(clip_start(&reopened, "life-clip").is_some());

    // New-project field validation.
    assert!(chamfer_ui::state::parse_new_project_fields("1920", "1080", "30").is_ok());
    assert!(chamfer_ui::state::parse_new_project_fields("0", "1080", "30").is_err());
    assert!(chamfer_ui::state::parse_new_project_fields("1920", "1080", "nope").is_err());
    let (w, h, fps) =
        chamfer_ui::state::parse_new_project_fields("1080", "1920", "30000/1001").unwrap();
    assert_eq!((w, h), (1080, 1920));
    assert_eq!(fps, FrameRate::FPS_29_97);
}

fn redirected_recent(app: &mut ChamferApp, config: &Path) {
    // Open recent list persisted at config/recent.json by the first app.
    let recent = chamfer_ui::state::load_recent(config);
    app.lifecycle.config_dir = config.to_path_buf();
    app.lifecycle.recent = recent;
}

// ---------------------------------------------------------------------------
// M3-10 state isolation and conflict handling
// ---------------------------------------------------------------------------

#[test]
fn ui_holds_no_authoritative_state_and_surfaces_stale_conflicts() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Isolation.chamfer");
    let mut app = open_test_app(&bundle, 1280, 720);
    let backend = app.backend.clone().unwrap();

    // Cached snapshot starts as an exact copy of the authoritative document.
    assert_eq!(app.doc, backend.snapshot());
    assert_eq!(app.doc.revision, 0);

    // Another client edits the bundle behind the UI's back.
    let external = ActorConfig::new("external", "external-token", PermissionMode::Autopilot);
    call_tool(
        &backend.session,
        &external,
        "op_apply",
        json!({
            "base_revision": 0,
            "ops": [add_clip_op("V1", "external-clip", None, Tick::ZERO, secs(2))]
        }),
    )
    .expect("external apply");
    assert_eq!(backend.session.revision(), 1);
    // The UI has not changed its cached document yet.
    assert_eq!(app.doc.revision, 0);
    assert!(clip_start(&app, "external-clip").is_none());

    // UI attempts an edit with its stale cached revision -> conflict.
    let stale_ok = app.submit(
        "stale human edit",
        vec![add_clip_op("V1", "stale-clip", None, secs(5), secs(2))],
    );
    assert!(!stale_ok);
    let conflict = app.conflict.clone().expect("conflict must be visible");
    assert_eq!(conflict.expected, Some(1));
    assert_eq!(conflict.provided, Some(0));
    assert_eq!(conflict.intent, "stale human edit");
    // The failed edit did not mutate the UI cache or the document.
    assert_eq!(app.doc.revision, 0);
    assert!(clip_start(&app, "stale-clip").is_none());
    assert_eq!(backend.session.revision(), 1);
    assert!(backend
        .snapshot()
        .project
        .find_clip(&ClipId::new("stale-clip"))
        .is_none());

    // Conflict banner is painted in the status bar.
    app.current_tab = chamfer_ui::state::BottomTab::History;
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.frame(&mut app, Vec::new());
    assert!(app.panel_rects.contains_key("status_bar"));
    assert!(app.panel_rects["status_bar"].height() >= 40.0);

    // Reload latest -> snapshot matches authoritative state, conflict clears.
    app.reload_latest();
    assert!(app.conflict.is_none());
    assert_eq!(app.doc.revision, 1);
    assert_eq!(app.doc, backend.snapshot());
    assert!(clip_start(&app, "external-clip").is_some());

    // Retry succeeds and the UI cache stays an immutable mirror.
    assert!(app.submit(
        "human edit",
        vec![add_clip_op("V1", "human-clip", None, secs(5), secs(2))]
    ));
    assert_eq!(app.doc.revision, 2);
    assert_eq!(app.doc, backend.snapshot());

    // Stale undo also surfaces a conflict.
    call_tool(
        &backend.session,
        &external,
        "op_apply",
        json!({
            "base_revision": 2,
            "ops": [add_clip_op("V1", "external-2", None, secs(10), secs(2))]
        }),
    )
    .expect("external apply 2");
    let err = backend.undo(Some(app.doc.revision)).unwrap_err();
    assert!(err.is_conflict());
    assert_eq!(err.expected_revision(), Some(3));
    assert_eq!(err.provided_revision(), Some(2));

    // Every job/read API used by the UI goes through the shared session.
    let summary = backend.call("project_summary", json!({})).unwrap();
    assert_eq!(summary["revision"], backend.session.revision());
}

// ---------------------------------------------------------------------------
// Extra: pure op helpers and project session independence
// ---------------------------------------------------------------------------

#[test]
fn move_and_trim_helpers_clamp_and_preserve_track_invariants() {
    let _serial = serial_test();
    let (_dir, app) = linked_fixture();
    let c1 = ClipId::new("c1");
    let v1 = TrackId::new("V1");
    // Moving before zero clamps to zero.
    let (start, ops) = move_ops(
        &app.doc.project,
        &c1,
        &v1,
        secs(-3),
        OverlapPolicy::Reject,
        false,
        0,
        Tick::ZERO,
    );
    assert_eq!(start, Tick::ZERO);
    assert_eq!(ops.len(), 2);
    // Trimming in cannot pass the end - min frame, nor before source start.
    let ops = trim_ops(&app.doc.project, &c1, TrimEdge::In, secs(-10), false);
    assert_eq!(ops.len(), 2);
    // Split outside the clip range returns no ops.
    let mut project = app.doc.project.clone();
    assert!(split_ops(&mut project, &c1, secs(-1)).is_empty());
    assert!(split_ops(&mut project, &c1, secs(4)).is_empty());
    assert!(!Project::new("x").sequences.is_empty());
    let _ = Resolution {
        width: 640,
        height: 360,
    };
}

#[test]
fn ui_script_smoke_entry_point_runs_headlessly() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Script.chamfer");
    let args = vec![
        "--project".to_owned(),
        bundle.display().to_string(),
        "--name".to_owned(),
        "Script".to_owned(),
        "--width".to_owned(),
        "1280".to_owned(),
        "--height".to_owned(),
        "720".to_owned(),
        "--add-clip".to_owned(),
        "clip-a@0".to_owned(),
        "--frames".to_owned(),
        "2".to_owned(),
        "--config-dir".to_owned(),
        dir.path().join("config").display().to_string(),
    ];
    let summary = chamfer_ui::desktop::run_ui_script(&args).expect("ui-script");
    assert_eq!(summary["ok"], json!(true));
    assert_eq!(summary["revision"], json!(1));
    assert_eq!(summary["clip_count"], json!(1));
    let panels = summary["panels"].as_array().unwrap();
    assert!(panels.iter().any(|panel| panel == "preview"));
}

#[test]
fn bundle_path_helper_opens_project_for_tests() {
    let _serial = serial_test();
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Helper.chamfer");
    let app = open_in_app(&bundle, "Helper", 640, 360, FrameRate::FPS_30).unwrap();
    assert_eq!(app.doc.project.name, "Helper");
    let _ = Arc::new(ProjectSession::open(&bundle).unwrap());
}

#[test]
fn relink_ui_rejects_missing_paths_and_relinks_folder_in_one_batch() {
    let _serial = serial_test();
    if !ffmpeg_available() {
        eprintln!("skipping relink UI test: ffmpeg/ffprobe not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    let first = media.join("first.mp4");
    let second = media.join("second.mp4");
    generate_small_video(&first, 320, 180, "1");
    generate_small_video(&second, 320, 180, "1");
    let bundle = dir.path().join("Relink.chamfer");
    let mut app = open_test_app(&bundle, 320, 180);
    let backend = app.backend.clone().unwrap();
    backend
        .import_media(
            &[first.display().to_string(), second.display().to_string()],
            "import for relink",
        )
        .expect("import");
    app.refresh_from_bundle();
    assert_eq!(app.doc.project.assets.len(), 2);
    let assets = app.doc.project.assets.clone();
    assert!(app.add_asset_at_playhead(&assets[0].id, &TrackId::new("V1")));
    assert_eq!(clip_ids(&app).len(), 1);

    // Move all media offline: detection, panel rendering, and validation.
    let moved = dir.path().join("moved");
    std::fs::rename(&media, &moved).unwrap();
    assert!(!chamfer_ui::editing::asset_exists(
        &app.doc.project.assets[0],
        Some(backend.bundle_path())
    ));
    let edit_revision = app.doc.revision;
    assert!(!app.relink_asset(&assets[0].id, ""));
    assert!(!app.relink_asset(
        &assets[0].id,
        &moved.join("missing.mp4").display().to_string()
    ));
    assert_eq!(app.doc.revision, edit_revision);
    assert_eq!(app.doc.project.assets[0].path, assets[0].path);
    assert!(app
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("not an existing file"));
    app.media.relink_folder = moved.display().to_string();
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    ui.idle(&mut app, 2);
    assert!(app.panel_rects.contains_key("media_bin"));

    // Folder relink is one atomic, undoable batch for both assets.
    let relinked = app.relink_missing_in_folder(&moved.display().to_string());
    assert_eq!(relinked, 2);
    for asset in &app.doc.project.assets {
        assert!(chamfer_ui::editing::asset_exists(
            asset,
            Some(backend.bundle_path())
        ));
    }
    assert_eq!(clip_ids(&app).len(), 1);
    assert!(app.undo());
    assert_eq!(app.doc.project.assets[0].path, assets[0].path);
    assert_eq!(app.doc.project.assets[1].path, assets[1].path);
    assert_eq!(
        app.relink_missing_in_folder(&moved.display().to_string()),
        2
    );

    // Relink remains persisted after reopening the bundle.
    let reopened = open_test_app(&bundle, 320, 180);
    assert_eq!(reopened.doc.project.assets.len(), 2);
    assert!(reopened
        .doc
        .project
        .assets
        .iter()
        .all(|asset| chamfer_ui::editing::asset_exists(asset, Some(&bundle))));
    assert_eq!(clip_ids(&reopened).len(), 1);
}
