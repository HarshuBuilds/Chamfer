//! Timeline widget: ruler, tracks, clips, waveforms, thumbnails, zoom/pan/fit,
//! and direct manipulation that emits typed ops.

use crate::activity::format_tick;
use crate::editing::{seconds, TrimEdge};
use crate::state::{ChamferApp, DragMode, TimelineDrag};
use crate::theme::{self, Icon};
use chamfer_model::{Clip, ClipId, Sequence, Track, TrackId, TrackKind};
use chamfer_ops::OverlapPolicy;
use chamfer_time::Tick;
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

const HEADER_WIDTH: f32 = 104.0;
const RULER_HEIGHT: f32 = 24.0;
const VIDEO_TRACK_HEIGHT: f32 = 60.0;
const AUDIO_TRACK_HEIGHT: f32 = 50.0;
const CAPTION_TRACK_HEIGHT: f32 = 38.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderButton {
    Enable,
    Mute,
    Solo,
}

fn track_height(kind: TrackKind) -> f32 {
    match kind {
        TrackKind::Video => VIDEO_TRACK_HEIGHT,
        TrackKind::Audio => AUDIO_TRACK_HEIGHT,
        TrackKind::Caption => CAPTION_TRACK_HEIGHT,
    }
}

fn track_color(kind: TrackKind) -> Color32 {
    match kind {
        TrackKind::Video => theme::CLIP_VIDEO,
        TrackKind::Audio => theme::CLIP_AUDIO,
        TrackKind::Caption => theme::CLIP_CAPTION,
    }
}

fn kind_label(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "V",
        TrackKind::Audio => "A",
        TrackKind::Caption => "C",
    }
}

/// Timeline panel (toolbar + canvas).
pub fn timeline_panel(app: &mut ChamferApp, ui: &mut Ui) {
    let response = egui::Panel::bottom("chamfer_timeline")
        .resizable(true)
        .default_size(264.0)
        .min_size(170.0)
        .max_size(460.0)
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .inner_margin(egui::Margin::same(8)),
        )
        .show(ui, |ui| {
            timeline_ui(app, ui);
        });
    let rect = response.response.rect;
    if let Some(backend) = &app.backend {
        let mut rects = app.panel_rects.clone();
        rects.insert("timeline", rect);
        app.panel_rects = rects;
        let _ = backend;
    } else {
        app.panel_rects.insert("timeline", rect);
    }
}

fn timeline_ui(app: &mut ChamferApp, ui: &mut Ui) {
    let Some(sequence) = app.doc.project.sequence().cloned() else {
        ui.label("No sequence");
        return;
    };

    // ---- Toolbar ------------------------------------------------------
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if theme::icon_button(ui, Icon::ZoomIn, "Zoom in", false).clicked() {
            app.timeline.px_per_second = (app.timeline.px_per_second * 1.25).clamp(2.0, 4000.0);
            app.timeline.fit_enabled = false;
        }
        if theme::icon_button(ui, Icon::ZoomOut, "Zoom out", false).clicked() {
            app.timeline.px_per_second = (app.timeline.px_per_second / 1.25).clamp(2.0, 4000.0);
            app.timeline.fit_enabled = false;
        }
        if theme::icon_button(ui, Icon::Fit, "Fit sequence", app.timeline.fit_enabled).clicked() {
            app.timeline.fit_enabled = true;
            app.timeline.scroll_seconds = 0.0;
        }
        ui.separator();
        if theme::icon_button(ui, Icon::Scissors, "Split at playhead (S)", false).clicked() {
            app.split_at_playhead();
        }
        if theme::icon_button(ui, Icon::Trash, "Ripple delete selection (Delete)", false).clicked()
            && !app.selection.is_empty()
        {
            app.delete_selected(true);
        }
        ui.separator();
        let mut snap = app.timeline.snap;
        if ui.checkbox(&mut snap, "Snap").changed() {
            app.timeline.snap = snap;
        }
        ui.separator();
        ui.label(
            egui::RichText::new(format!(
                "{} clips · {} tracks · {}",
                sequence
                    .tracks
                    .iter()
                    .map(|track| track.clips.len())
                    .sum::<usize>(),
                sequence.tracks.len(),
                format_tick(app.playhead, sequence.frame_rate.as_f64())
            ))
            .small()
            .color(theme::MUTED),
        );
    });
    ui.add_space(4.0);

    let canvas = ui.available_rect_before_wrap();
    if canvas.width() < 40.0 || canvas.height() < 20.0 {
        return;
    }
    let timeline_left = canvas.left() + HEADER_WIDTH;
    let timeline_width = (canvas.right() - timeline_left).max(10.0);
    app.timeline.viewport_width = timeline_width;
    let duration_seconds = seconds(app.doc.project.duration()).max(0.0);
    if app.timeline.fit_enabled {
        let fit_width = duration_seconds.max(5.0);
        app.timeline.px_per_second = (timeline_width / fit_width as f32).clamp(2.0, 4000.0);
        app.timeline.scroll_seconds = 0.0;
    }
    let px_per_second = app.timeline.px_per_second;
    let scroll = app.timeline.scroll_seconds;

    let tick_to_x =
        |tick: Tick| -> f32 { timeline_left + (seconds(tick) as f32 - scroll) * px_per_second };
    let x_to_tick = |x: f32| -> Tick {
        let sec =
            f64::from(scroll) + f64::from(x - timeline_left) / f64::from(px_per_second.max(1.0));
        crate::editing::secs(sec.max(0.0))
    };

    let response = ui.interact(
        canvas,
        ui.make_persistent_id("chamfer_timeline_canvas"),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, CornerRadius::same(6), theme::BG);

    // ---- Ruler --------------------------------------------------------
    let _ruler_rect = Rect::from_min_max(
        Pos2::new(timeline_left, canvas.top()),
        Pos2::new(canvas.right(), canvas.top() + RULER_HEIGHT),
    );
    painter.rect_filled(
        Rect::from_min_max(
            canvas.min,
            Pos2::new(canvas.right(), canvas.top() + RULER_HEIGHT),
        ),
        CornerRadius::same(4),
        theme::SURFACE,
    );
    let steps = [
        0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0,
    ];
    let step = steps
        .iter()
        .copied()
        .find(|step| *step * f64::from(px_per_second) >= 64.0)
        .unwrap_or(1200.0);
    let first_step = (f64::from(scroll) / step).floor() * step;
    let visible_end = f64::from(scroll) + f64::from(timeline_width) / f64::from(px_per_second);
    let mut marker = first_step.max(0.0);
    while marker <= visible_end + step {
        let x = timeline_left + (marker as f32 - scroll) * px_per_second;
        if x >= timeline_left - 0.5 && x <= canvas.right() {
            painter.line_segment(
                [
                    Pos2::new(x, canvas.top()),
                    Pos2::new(x, canvas.top() + RULER_HEIGHT),
                ],
                Stroke::new(1.0, theme::BORDER),
            );
            let label = format_tick(crate::editing::secs(marker), sequence.frame_rate.as_f64());
            painter.text(
                Pos2::new(x + 3.0, canvas.top() + 4.0),
                Align2::LEFT_TOP,
                label,
                FontId::proportional(10.0),
                theme::MUTED,
            );
        }
        marker += step;
    }

    // ---- Tracks and clips --------------------------------------------
    let mut y = canvas.top() + RULER_HEIGHT + 2.0;
    let mut clip_rects: Vec<(ClipId, TrackId, Rect)> = Vec::new();
    let mut header_actions: Vec<(TrackId, HeaderButton)> = Vec::new();
    let fids = sequence.frame_rate.as_f64();

    for track in &sequence.tracks {
        let height = track_height(track.kind);
        let track_rect = Rect::from_min_max(
            Pos2::new(canvas.left(), y),
            Pos2::new(canvas.right(), y + height),
        );
        // Lane background (alternating).
        let lane_color = if track.enabled {
            theme::PANEL
        } else {
            theme::PANEL.gamma_multiply(0.6)
        };
        painter.rect_filled(track_rect, CornerRadius::same(3), lane_color);
        painter.line_segment(
            [
                Pos2::new(canvas.left(), y + height),
                Pos2::new(canvas.right(), y + height),
            ],
            Stroke::new(1.0, theme::BORDER),
        );

        // Header column.
        let header_rect = Rect::from_min_max(
            Pos2::new(canvas.left(), y),
            Pos2::new(canvas.left() + HEADER_WIDTH, y + height),
        );
        painter.rect_filled(header_rect, CornerRadius::same(3), theme::SURFACE);
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(header_rect.left(), header_rect.top()),
                Pos2::new(header_rect.left() + 4.0, header_rect.bottom()),
            ),
            CornerRadius::same(2),
            track_color(track.kind),
        );
        painter.text(
            Pos2::new(header_rect.left() + 10.0, header_rect.top() + 6.0),
            Align2::LEFT_TOP,
            format!("{} · {}", track.name, kind_label(track.kind)),
            FontId::proportional(12.0),
            if track.enabled {
                theme::TEXT
            } else {
                theme::MUTED
            },
        );
        // Header toggle buttons: enable, mute, solo.
        let button_y = y + height - 20.0;
        let buttons = [
            (
                HeaderButton::Enable,
                header_rect.left() + 34.0,
                if track.enabled { "on" } else { "off" },
            ),
            (
                HeaderButton::Mute,
                header_rect.left() + 62.0,
                if track.muted { "M" } else { "m" },
            ),
            (
                HeaderButton::Solo,
                header_rect.left() + 84.0,
                if track.solo { "S" } else { "s" },
            ),
        ];
        for (kind, bx, label) in buttons {
            let brect = Rect::from_min_size(Pos2::new(bx, button_y), Vec2::new(22.0, 15.0));
            let active = match kind {
                HeaderButton::Enable => track.enabled,
                HeaderButton::Mute => track.muted,
                HeaderButton::Solo => track.solo,
            };
            let color = if active {
                if kind == HeaderButton::Mute {
                    theme::DANGER
                } else {
                    theme::ACCENT
                }
            } else {
                theme::MUTED
            };
            painter.rect_filled(brect, CornerRadius::same(3), theme::BG);
            painter.text(
                brect.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(10.0),
                color,
            );
            if response.clicked() {
                if let Some(pos) = response.interact_pointer_pos() {
                    if brect.contains(pos) {
                        header_actions.push((track.id.clone(), kind));
                    }
                }
            }
        }

        // Clips.
        for clip in &track.clips {
            let x0 = tick_to_x(clip.start).max(timeline_left);
            let x1 = tick_to_x(clip.end()).min(canvas.right());
            if x1 <= timeline_left || x0 >= canvas.right() {
                continue;
            }
            let clip_rect = Rect::from_min_max(
                Pos2::new(x0, y + 3.0),
                Pos2::new(x1.max(x0 + 2.0), y + height - 3.0),
            );
            clip_rects.push((clip.id.clone(), track.id.clone(), clip_rect));
            let selected = app.selection.contains(&clip.id);
            let pulsing = app.clip_is_pulsing(&clip.id);
            let base = track_color(track.kind);
            painter.rect_filled(
                clip_rect,
                CornerRadius::same(4),
                if selected {
                    base.gamma_multiply(1.15)
                } else {
                    base
                },
            );
            if pulsing {
                painter.rect_filled(
                    clip_rect,
                    CornerRadius::same(4),
                    theme::PULSE.gamma_multiply(0.18),
                );
                painter.rect_stroke(
                    clip_rect,
                    CornerRadius::same(4),
                    Stroke::new(2.5, theme::PULSE),
                    egui::StrokeKind::Inside,
                );
            } else if selected {
                painter.rect_stroke(
                    clip_rect,
                    CornerRadius::same(4),
                    Stroke::new(2.0, theme::ACCENT),
                    egui::StrokeKind::Inside,
                );
            } else {
                painter.rect_stroke(
                    clip_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, theme::BORDER),
                    egui::StrokeKind::Inside,
                );
            }

            // Thumbnail filmstrip (video) or waveform (audio).
            if clip_rect.width() > 18.0 {
                match track.kind {
                    TrackKind::Video => draw_filmstrip(&painter, clip_rect, clip),
                    TrackKind::Audio => draw_waveform(&painter, clip_rect, clip),
                    TrackKind::Caption => {}
                }
            }
            painter.text(
                Pos2::new(clip_rect.left() + 5.0, clip_rect.top() + 3.0),
                Align2::LEFT_TOP,
                truncate(
                    &clip.name,
                    ((clip_rect.width() - 10.0) / 6.5).max(2.0) as usize,
                ),
                FontId::proportional(10.5),
                Color32::WHITE,
            );
            let right_handle = Rect::from_min_max(
                Pos2::new(clip_rect.right() - 5.0, clip_rect.top()),
                clip_rect.max,
            );
            let left_handle = Rect::from_min_max(
                clip_rect.min,
                Pos2::new(clip_rect.left() + 5.0, clip_rect.bottom()),
            );
            let handle_color = if selected {
                theme::ACCENT
            } else {
                Color32::from_white_alpha(70)
            };
            painter.line_segment(
                [left_handle.center_top(), left_handle.center_bottom()],
                Stroke::new(1.5, handle_color),
            );
            painter.line_segment(
                [right_handle.center_top(), right_handle.center_bottom()],
                Stroke::new(1.5, handle_color),
            );
        }

        // Transitions as small diamonds at their cut point.
        for transition in &track.transitions {
            let x = tick_to_x(transition.at);
            if x >= timeline_left && x <= canvas.right() {
                let c = Pos2::new(x, y + height * 0.5);
                let r = 7.0;
                let points = vec![
                    Pos2::new(c.x, c.y - r),
                    Pos2::new(c.x + r, c.y),
                    Pos2::new(c.x, c.y + r),
                    Pos2::new(c.x - r, c.y),
                ];
                painter.add(egui::Shape::convex_polygon(
                    points,
                    theme::ACCENT_2,
                    Stroke::new(1.0, theme::BG),
                ));
            }
        }

        // Project captions drawn on caption tracks.
        if track.kind == TrackKind::Caption {
            for caption in &app.doc.project.captions {
                let x0 = tick_to_x(caption.range.start).max(timeline_left);
                let x1 = tick_to_x(caption.range.end).min(canvas.right());
                if x1 <= timeline_left || x0 >= canvas.right() {
                    continue;
                }
                let crect = Rect::from_min_max(
                    Pos2::new(x0, y + height - 18.0),
                    Pos2::new(x1.max(x0 + 2.0), y + height - 4.0),
                );
                painter.rect_filled(
                    crect,
                    CornerRadius::same(3),
                    theme::ACCENT.gamma_multiply(0.75),
                );
                painter.text(
                    Pos2::new(crect.left() + 4.0, crect.center().y),
                    Align2::LEFT_CENTER,
                    truncate(
                        &caption.text,
                        ((crect.width() - 8.0) / 6.0).max(2.0) as usize,
                    ),
                    FontId::proportional(9.5),
                    theme::BG,
                );
            }
        }

        y += height + 2.0;
        if y > canvas.bottom() {
            break;
        }
    }
    app.timeline.clip_rects = clip_rects.clone();

    // ---- Presence playheads + own playhead ----------------------------
    let human = app
        .backend
        .as_ref()
        .map(|backend| backend.human.name.clone())
        .unwrap_or_else(|| "human".to_owned());
    for entry in app.activity.presence.values() {
        if entry.actor == human {
            continue;
        }
        let x = tick_to_x(Tick(entry.playhead_ticks));
        if x >= timeline_left && x <= canvas.right() {
            painter.line_segment(
                [
                    Pos2::new(x, canvas.top()),
                    Pos2::new(x, y.max(canvas.top() + RULER_HEIGHT)),
                ],
                Stroke::new(1.5, theme::ACCENT_2),
            );
            painter.text(
                Pos2::new(x + 3.0, canvas.top() + RULER_HEIGHT + 2.0),
                Align2::LEFT_TOP,
                format!("{} · {}", entry.actor, entry.mode.as_str()),
                FontId::proportional(9.5),
                theme::ACCENT_2,
            );
        }
    }
    let playhead_x = tick_to_x(app.playhead);
    if playhead_x >= timeline_left && playhead_x <= canvas.right() {
        painter.line_segment(
            [
                Pos2::new(playhead_x, canvas.top()),
                Pos2::new(playhead_x, canvas.bottom()),
            ],
            Stroke::new(1.5, theme::DANGER),
        );
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(playhead_x - 5.0, canvas.top()),
                Pos2::new(playhead_x + 5.0, canvas.top()),
                Pos2::new(playhead_x, canvas.top() + 8.0),
            ],
            theme::DANGER,
            Stroke::NONE,
        ));
    }

    // ---- Direct manipulation ------------------------------------------
    let snap_threshold = crate::editing::secs(8.0 / f64::from(px_per_second.max(1.0))).get();
    if let Some(pos) = response.hover_pos() {
        app.timeline.hover_tick = Some(x_to_tick(pos.x));
    }
    let pointer = response.interact_pointer_pos();
    let in_ruler = |pos: Pos2| pos.y <= canvas.top() + RULER_HEIGHT && pos.x >= timeline_left;

    if response.drag_started_by(egui::PointerButton::Primary) {
        if let Some(pos) = pointer {
            if in_ruler(pos) {
                app.seek(x_to_tick(pos.x));
            } else if let Some((clip_id, track_id, rect)) =
                clip_rects.iter().find(|(_, _, rect)| rect.contains(pos))
            {
                let mode = if pos.x - rect.left() <= 7.0 {
                    DragMode::TrimIn
                } else if rect.right() - pos.x <= 7.0 {
                    DragMode::TrimOut
                } else {
                    DragMode::Move
                };
                let (origin_start, origin_duration) = app
                    .doc
                    .project
                    .find_clip(clip_id)
                    .map(|(_, clip)| (clip.start, clip.duration))
                    .unwrap_or((Tick::ZERO, Tick::ZERO));
                app.select_clip(clip_id.clone());
                app.select_track(track_id.clone());
                app.timeline.drag = Some(TimelineDrag {
                    clip_id: clip_id.clone(),
                    track_id: track_id.clone(),
                    mode,
                    origin_start,
                    origin_duration,
                    press_x: pos.x,
                    current_x: pos.x,
                });
            }
        }
    }
    if response.dragged_by(egui::PointerButton::Primary) {
        if let Some(pos) = pointer {
            if app.timeline.drag.is_none() && in_ruler(pos) {
                app.seek(x_to_tick(pos.x));
            } else if let Some(drag) = app.timeline.drag.as_mut() {
                drag.current_x = pos.x;
            }
        }
    }
    if response.drag_stopped_by(egui::PointerButton::Primary) {
        if let Some(drag) = app.timeline.drag.take() {
            let delta = drag.tick_delta(px_per_second);
            match drag.mode {
                DragMode::Move => {
                    let new_start = Tick((drag.origin_start.0 + delta.0).max(0));
                    app.move_clip(
                        &drag.clip_id,
                        &drag.track_id,
                        new_start,
                        OverlapPolicy::Reject,
                        snap_threshold,
                    );
                }
                DragMode::TrimIn => {
                    let new_start = Tick((drag.origin_start.0 + delta.0).max(0));
                    app.trim_clip(&drag.clip_id, TrimEdge::In, new_start, false);
                }
                DragMode::TrimOut => {
                    let new_end =
                        Tick((drag.origin_start.0 + drag.origin_duration.0 + delta.0).max(0));
                    app.trim_clip(&drag.clip_id, TrimEdge::Out, new_end, false);
                }
            }
            app.publish_human_presence();
        }
    }

    if response.clicked() {
        if let Some(pos) = pointer {
            if in_ruler(pos) {
                app.seek(x_to_tick(pos.x));
            } else if let Some((clip_id, track_id, _)) =
                clip_rects.iter().find(|(_, _, rect)| rect.contains(pos))
            {
                let already = app.selection.contains(clip_id);
                let shift = ui.input(|input| input.modifiers.shift);
                if shift && already {
                    app.selection.retain(|id| id != clip_id);
                } else {
                    app.select_clip(clip_id.clone());
                }
                app.select_track(track_id.clone());
                app.publish_human_presence();
            } else if pos.x >= timeline_left {
                app.clear_selection();
            }
        }
    }

    // Wheel: zoom (ctrl / vertical) or pan (horizontal).
    if response.hovered() {
        let (scroll_delta, modifiers) =
            ui.input(|input| (input.smooth_scroll_delta, input.modifiers));
        if scroll_delta.y.abs() > 0.01 && !modifiers.shift {
            let factor = 1.0 + scroll_delta.y * 0.0025;
            app.timeline.px_per_second = (app.timeline.px_per_second * factor).clamp(2.0, 4000.0);
            app.timeline.fit_enabled = false;
        } else if scroll_delta.x.abs() > 0.01 || modifiers.shift && scroll_delta.y.abs() > 0.01 {
            let pan_px = if scroll_delta.x.abs() > 0.01 {
                scroll_delta.x
            } else {
                scroll_delta.y
            };
            app.timeline.scroll_seconds =
                (app.timeline.scroll_seconds - pan_px / px_per_second).max(0.0);
            app.timeline.fit_enabled = false;
        }
    }

    // Header toggle actions after painting (no borrow conflicts).
    for (track_id, button) in header_actions {
        let Some(track) = app
            .doc
            .project
            .sequence()
            .and_then(|sequence| sequence.track(&track_id))
            .cloned()
        else {
            continue;
        };
        match button {
            HeaderButton::Enable => {
                app.toggle_track_enabled(&track_id);
            }
            HeaderButton::Mute => {
                app.set_track_muted(&track_id, !track.muted);
            }
            HeaderButton::Solo => {
                app.set_track_solo(&track_id, !track.solo);
            }
        }
    }

    // Scene cut markers from stored scene analysis.
    for tick in &app.timeline.scene_markers {
        let x = tick_to_x(Tick(*tick));
        if x >= timeline_left - 0.5 && x <= canvas.right() {
            painter.line_segment(
                [Pos2::new(x, canvas.top()), Pos2::new(x, canvas.bottom())],
                Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.6)),
            );
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(x - 3.0, canvas.top() + RULER_HEIGHT - 5.0),
                    Vec2::new(6.0, 5.0),
                ),
                CornerRadius::same(1),
                theme::ACCENT,
            );
        }
    }

    // Small drag preview label.
    if let Some(drag) = &app.timeline.drag {
        let delta = drag.tick_delta(px_per_second);
        let label = match drag.mode {
            DragMode::Move => format!("move {:+.2}s", seconds(delta)),
            DragMode::TrimIn => format!("trim in {:+.2}s", seconds(delta)),
            DragMode::TrimOut => format!("trim out {:+.2}s", seconds(delta)),
        };
        painter.text(
            Pos2::new(canvas.right() - 10.0, canvas.top() + 6.0),
            Align2::RIGHT_TOP,
            label,
            FontId::proportional(11.0),
            theme::ACCENT,
        );
    }
    let _ = fids;
}

fn draw_filmstrip(painter: &egui::Painter, rect: Rect, clip: &Clip) {
    let cell = 26.0f32.min(rect.height() - 16.0);
    if cell < 6.0 {
        return;
    }
    let seed = hash_str(clip.id.as_str());
    let mut x = rect.left() + 4.0;
    let top = rect.top() + 16.0;
    let mut index = 0u32;
    while x + cell - 3.0 < rect.right() - 4.0 {
        let tone = ((seed.wrapping_add(index.wrapping_mul(2_654_435_761)) >> 8) & 0xFF) as u8;
        let color = Color32::from_rgb(30 + tone / 3, 44 + tone / 4, 66 + tone / 3);
        let thumb = Rect::from_min_size(Pos2::new(x, top), Vec2::new(cell - 3.0, cell));
        painter.rect_filled(thumb, CornerRadius::same(2), color);
        painter.rect_stroke(
            thumb,
            CornerRadius::same(2),
            Stroke::new(1.0, Color32::from_white_alpha(30)),
            egui::StrokeKind::Inside,
        );
        x += cell;
        index += 1;
    }
}

fn draw_waveform(painter: &egui::Painter, rect: Rect, clip: &Clip) {
    let mid_y = rect.center().y + 5.0;
    let max_amp = ((rect.height() - 18.0) * 0.5).max(2.0);
    let seed = hash_str(clip.id.as_str());
    let stride = 3.0;
    let mut x = rect.left() + 4.0;
    let mut index = 0u32;
    let color = Color32::from_rgb(190, 240, 226);
    while x < rect.right() - 4.0 {
        let noise = (seed
            .wrapping_add(index.wrapping_mul(1_103_515_245))
            .wrapping_mul(12_345)
            >> 9)
            & 0xFF;
        let amp = (noise as f32 / 255.0) * max_amp * 0.9 + 1.0;
        painter.line_segment(
            [Pos2::new(x, mid_y - amp), Pos2::new(x, mid_y + amp)],
            Stroke::new(1.2, color.gamma_multiply(0.8)),
        );
        x += stride;
        index += 1;
    }
}

fn hash_str(text: &str) -> u32 {
    let mut hash = 2_166_136_261u32;
    for byte in text.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Number of sequence tracks drawn (helper for tests).
#[must_use]
pub fn track_count(sequence: &Sequence) -> usize {
    sequence.tracks.len()
}

/// First video track and first audio track ids (convenience for UI actions).
#[must_use]
pub fn default_tracks(sequence: &Sequence) -> (Option<TrackId>, Option<TrackId>) {
    let video = sequence
        .tracks
        .iter()
        .find(|track| track.kind == TrackKind::Video)
        .map(|track| track.id.clone());
    let audio = sequence
        .tracks
        .iter()
        .find(|track| track.kind == TrackKind::Audio)
        .map(|track| track.id.clone());
    (video, audio)
}

/// Small helper to test hit rect math.
#[must_use]
pub fn track_for_clip<'a>(sequence: &'a Sequence, clip_id: &ClipId) -> Option<&'a Track> {
    sequence
        .tracks
        .iter()
        .find(|track| track.clips.iter().any(|clip| &clip.id == clip_id))
}
