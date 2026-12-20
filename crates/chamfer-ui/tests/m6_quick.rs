//! M6-14 UI: the always-visible Quick button opens the Quick dialog, empty
//! input is rejected with a clear error, and the workflow runs end to end from
//! the app state, opens the new vertical project, and reports completion.

use chamfer_ui::desktop::HeadlessUi;
use chamfer_ui::state::{BottomTab, ChamferApp};
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape};
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn generate_fixture(rushes: &Path) {
    std::fs::create_dir_all(rushes).expect("mkdir rushes");
    let take = rushes.join("take-01.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=10:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1:sample_rate=48000",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
            take.to_str().expect("utf-8 path"),
        ])
        .status()
        .expect("ffmpeg video");
    assert!(status.success(), "ffmpeg failed to generate take-01.mp4");
}

#[test]
fn quick_button_opens_dialog_and_rejects_empty_rushes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = dir.path().join("config");
    app.lifecycle.recent.clear();

    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    let output = ui.frame(&mut app, Vec::new());
    let quick_rect =
        find_text(output, "Quick").expect("Quick button must be visible on the start screen");
    let pos: Pos2 = quick_rect.center();

    ui.frame(&mut app, vec![Event::PointerMoved(pos)]);
    ui.frame(
        &mut app,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    ui.frame(
        &mut app,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(
        app.lifecycle.show_quick,
        "clicking Quick should open the dialog"
    );

    let output = ui.frame(&mut app, Vec::new());
    assert!(
        find_text(output, "Quick short").is_some(),
        "Quick dialog title should render"
    );
    assert!(find_text(output, "Rushes folder").is_some());
    assert!(find_text(output, "Run quick").is_some());

    // Empty rushes is rejected with a clear error and keeps the dialog open.
    assert!(!app.run_quick());
    assert!(app.lifecycle.show_quick);
    let message = app.last_error.clone().unwrap_or_default();
    assert!(
        message.to_ascii_lowercase().contains("rushes"),
        "unexpected error: {message}"
    );

    // The Quick button is also visible when a project is open.
    let bundle = dir.path().join("UiQuick.chamfer");
    app.open_project(
        &bundle,
        "UI Test",
        1280,
        720,
        chamfer_time::FrameRate::FPS_30,
        None,
    )
    .expect("open project");
    app.lifecycle.show_quick = false;
    let output = ui.frame(&mut app, Vec::new());
    assert!(
        find_text(output, "Quick").is_some(),
        "Quick button must remain visible with a project open"
    );
}

#[test]
fn quick_workflow_from_ui_state_renders_and_opens_project() {
    if !ffmpeg_available() {
        eprintln!("skipping UI quick workflow: ffmpeg/ffprobe not found");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let rushes = dir.path().join("rushes");
    generate_fixture(&rushes);
    let mut app = ChamferApp::new();
    app.lifecycle.config_dir = dir.path().join("config");
    app.lifecycle.recent.clear();
    app.lifecycle.quick_rushes = rushes.display().to_string();
    app.lifecycle.quick_brief = "Hello quick world this is one command editing.".to_owned();
    app.lifecycle.quick_scale = "0.1".to_owned();
    app.lifecycle.show_quick = true;

    assert!(
        app.run_quick(),
        "quick workflow failed: {:?}",
        app.last_error
    );
    assert!(!app.lifecycle.show_quick, "dialog closes after success");
    assert!(app.is_open(), "quick should open the new project bundle");
    assert!(app.last_error.is_none(), "last_error: {:?}", app.last_error);
    assert_eq!(app.current_tab, BottomTab::RenderQueue);
    assert_eq!(app.doc.project.name, "Quick Short");
    assert!(
        app.status
            .as_deref()
            .unwrap_or_default()
            .contains("Quick short complete"),
        "status: {:?}",
        app.status
    );
    let clip_count: usize = app
        .doc
        .project
        .sequence()
        .map(|sequence| sequence.tracks.iter().map(|track| track.clips.len()).sum())
        .unwrap_or(0);
    assert!(clip_count > 0, "quick project should contain clips");
    assert!(
        !app.doc.project.captions.is_empty(),
        "quick project should contain caption cues"
    );

    let output_dir = rushes.join("quick-output");
    for name in [
        "quick-short-vertical.mp4",
        "quick-short-vertical-16x9.mp4",
        "quick-short-vertical-1x1.mp4",
        "quick-short-vertical-4x5.mp4",
        "quick-short-vertical.srt",
        "quick-short-vertical.vtt",
    ] {
        let path: PathBuf = output_dir.join(name);
        let meta = std::fs::metadata(&path).unwrap_or_else(|err| {
            panic!("missing quick output {}: {err}", path.display());
        });
        assert!(meta.len() > 0, "empty quick output: {}", path.display());
    }
    assert!(output_dir.join("quick_report.json").is_file());
    assert!(output_dir.join("qc_report.json").is_file());
    assert!(output_dir.join("quick-short.chamfer").is_dir());

    // The UI shows the completed project without errors.
    let mut ui = HeadlessUi::new(1440.0, 900.0, 1.0);
    let output = ui.frame(&mut app, Vec::new());
    assert!(!output.shapes.is_empty());
    assert!(
        app.panel_rects.contains_key("preview"),
        "preview panel should render after quick"
    );
    assert!(
        has_text_containing(output, "Quick short complete")
            || app
                .status
                .as_deref()
                .unwrap_or_default()
                .contains("Quick short complete"),
        "completion status should be reported"
    );
}
