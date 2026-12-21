//! All UI panels: top bar, status/conflict banner, media bin, preview with
//! transport, inspector, captions editor, activity feed, history, render queue,
//! start screen, and dialogs.

use crate::activity::format_tick;
use crate::editing::{
    self, asset_exists, default_effect_params, parse_effect_param_specs, seconds, secs,
    INSPECTOR_EFFECT_KINDS,
};
use crate::state::{parse_new_project_fields, BottomTab, ChamferApp};
use crate::theme::{self, Icon};
use chamfer_model::{CaptionId, EffectId, KeyframeId};
use egui::{RichText, Ui};
use serde_json::json;
use std::path::Path;

/// Top bar: project, undo/redo, save, export, agents.
pub fn top_bar(app: &mut ChamferApp, ui: &mut Ui) {
    let response = egui::Panel::top("chamfer_top_bar")
        .exact_size(theme::TOP_BAR_HEIGHT)
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .inner_margin(egui::Margin::symmetric(12, 6)),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new("CHAMFER")
                        .strong()
                        .size(15.0)
                        .color(theme::ACCENT),
                );
                if app.is_open() {
                    let name = app.doc.project.name.clone();
                    ui.label(RichText::new(name).strong().color(theme::TEXT));
                    ui.label(
                        RichText::new(format!("rev {}", app.doc.revision))
                            .small()
                            .color(theme::MUTED),
                    );
                    let sequence_name = app.doc.project.sequence().map_or_else(
                        || "—".to_owned(),
                        |sequence| {
                            format!(
                                "{} · {}x{} @ {:.2}",
                                sequence.name,
                                sequence.resolution.width,
                                sequence.resolution.height,
                                sequence.frame_rate.as_f64()
                            )
                        },
                    );
                    ui.label(RichText::new(sequence_name).small().color(theme::MUTED));
                    ui.separator();
                    if theme::icon_button(ui, Icon::Undo, "Undo (Ctrl+Z)", false).clicked() {
                        app.undo();
                    }
                    if theme::icon_button(ui, Icon::Redo, "Redo (Ctrl+Shift+Z)", false).clicked() {
                        app.redo();
                    }
                    if theme::icon_button(ui, Icon::Save, "Save (Ctrl+S)", false).clicked() {
                        app.save();
                    }
                    if theme::icon_button(ui, Icon::Export, "Export (Ctrl+E)", false).clicked() {
                        app.lifecycle.show_export = true;
                    }
                    ui.separator();
                    // Live agent handles.
                    let presence = app.activity.presence.clone();
                    let human = app
                        .backend
                        .as_ref()
                        .map(|backend| backend.human.name.clone())
                        .unwrap_or_else(|| "human".to_owned());
                    let mut follow_request: Option<Option<String>> = None;
                    let mut revoke: Option<String> = None;
                    for entry in presence.values() {
                        if entry.actor == human {
                            continue;
                        }
                        let following = app.follow_agent.as_deref() == Some(entry.actor.as_str());
                        let color = if following {
                            theme::ACCENT
                        } else {
                            theme::ACCENT_2
                        };
                        let chip = format!("● {} ({})", entry.actor, entry.mode.as_str());
                        if ui
                            .add(egui::Button::new(RichText::new(chip).small().color(color)))
                            .on_hover_text("Follow this agent")
                            .clicked()
                        {
                            follow_request = Some(if following {
                                None
                            } else {
                                Some(entry.actor.clone())
                            });
                        }
                        if ui
                            .small_button("revoke")
                            .on_hover_text("Revoke this agent token")
                            .clicked()
                        {
                            revoke = Some(entry.actor.clone());
                        }
                    }
                    if let Some(request) = follow_request {
                        app.set_follow_agent(request);
                    }
                    if let Some(name) = revoke {
                        app.revoke_agent(&name);
                    }
                    if app
                        .activity
                        .presence
                        .values()
                        .all(|entry| entry.actor == human)
                    {
                        ui.label(RichText::new("● no agents").small().color(theme::MUTED));
                    }
                } else {
                    ui.label(RichText::new("No project open").small().color(theme::MUTED));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("?").on_hover_text("Shortcuts").clicked() {
                        app.show_help = !app.show_help;
                    }
                    if ui
                        .small_button("Palette")
                        .on_hover_text("Command palette (Ctrl+K)")
                        .clicked()
                    {
                        app.open_palette();
                    }
                    if ui.small_button("New").clicked() {
                        app.lifecycle.show_new = true;
                    }
                    if ui.small_button("Open").clicked() {
                        app.lifecycle.show_open = true;
                    }
                    if ui
                        .small_button("Quick")
                        .on_hover_text("One command from a rushes folder to a finished short")
                        .clicked()
                    {
                        app.lifecycle.show_quick = true;
                    }
                    if app.is_open() {
                        if let Ok(backend) = app.backend.clone().ok_or(()) {
                            let port = backend
                                .app_state
                                .as_ref()
                                .map(|_| "embedded server · 127.0.0.1")
                                .unwrap_or("local only");
                            ui.label(RichText::new(port).small().color(theme::MUTED));
                        }
                    }
                });
            });
        });
    app.panel_rects.insert("top_bar", response.response.rect);
}

/// Status strip and visible conflict handling.
pub fn status_banner(app: &mut ChamferApp, ui: &mut Ui) {
    let response = egui::Panel::top("chamfer_status_bar")
        .exact_size(if app.conflict.is_some() || app.last_error.is_some() {
            46.0
        } else {
            24.0
        })
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .inner_margin(egui::Margin::symmetric(12, 3)),
        )
        .show(ui, |ui| {
            if let Some(conflict) = app.conflict.clone() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("CONFLICT")
                            .strong()
                            .small()
                            .color(theme::DANGER),
                    );
                    ui.label(
                        RichText::new(format!(
                            "stale edit '{}' (provided r{}, latest r{}). Reload and retry.",
                            conflict.intent,
                            conflict
                                .provided
                                .map_or_else(|| "?".to_owned(), |value| value.to_string()),
                            conflict
                                .expected
                                .map_or_else(|| "?".to_owned(), |value| value.to_string()),
                        ))
                        .small()
                        .color(theme::TEXT),
                    );
                    if ui.small_button("Reload latest").clicked() {
                        app.reload_latest();
                    }
                    if ui.small_button("Dismiss").clicked() {
                        app.conflict = None;
                    }
                });
            } else if let Some(error) = app.last_error.clone() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("ERROR").strong().small().color(theme::DANGER));
                    ui.label(RichText::new(error).small().color(theme::TEXT));
                    if ui.small_button("Dismiss").clicked() {
                        app.last_error = None;
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    let text = app.status.clone().unwrap_or_else(|| {
                        if app.is_open() {
                            "Ready · every edit goes through the op bus".to_owned()
                        } else {
                            "Start a new project or open a recent one".to_owned()
                        }
                    });
                    ui.label(RichText::new(text).small().color(theme::MUTED));
                });
            }
        });
    app.panel_rects.insert("status_bar", response.response.rect);
}

/// Bottom tabs: Activity / Captions / History / Render queue.
pub fn bottom_tabs(app: &mut ChamferApp, ui: &mut Ui) {
    let frame = egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::same(8));
    let response = egui::Panel::bottom("chamfer_bottom_tabs")
        .resizable(true)
        .default_size(196.0)
        .min_size(120.0)
        .max_size(360.0)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (BottomTab::Activity, "Activity"),
                    (BottomTab::Captions, "Captions"),
                    (BottomTab::History, "History"),
                    (BottomTab::RenderQueue, "Render queue"),
                ] {
                    let selected = app.current_tab == tab;
                    let text = if tab == BottomTab::RenderQueue && app.active_jobs() > 0 {
                        format!("{label} ({})", app.active_jobs())
                    } else {
                        label.to_owned()
                    };
                    if ui.selectable_label(selected, text).clicked() {
                        app.current_tab = tab;
                        if tab == BottomTab::RenderQueue {
                            app.refresh_jobs();
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(conflict) = &app.conflict {
                        ui.label(
                            RichText::new(format!("conflict: {}", conflict.message))
                                .small()
                                .color(theme::DANGER),
                        );
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match app.current_tab {
                    BottomTab::Activity => activity_tab(app, ui),
                    BottomTab::Captions => captions_tab(app, ui),
                    BottomTab::History => history_tab(app, ui),
                    BottomTab::RenderQueue => render_queue_tab(app, ui),
                });
        });
    app.panel_rects
        .insert("bottom_tabs", response.response.rect);
}

fn activity_tab(app: &mut ChamferApp, ui: &mut Ui) {
    // Pending proposals (approval queue).
    let proposals = app.activity.pending_proposals().to_vec();
    if !proposals.is_empty() {
        ui.label(
            RichText::new("Pending proposals")
                .strong()
                .color(theme::ACCENT),
        );
        for proposal in proposals {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} wants to run {} — {} (base r{})",
                        proposal.actor, proposal.tool, proposal.summary, proposal.base_revision
                    ))
                    .small()
                    .color(theme::TEXT),
                );
                if ui.small_button("Approve").clicked() {
                    app.approve_proposal(&proposal.id);
                }
                if ui.small_button("Reject").clicked() {
                    app.reject_proposal(&proposal.id);
                }
            });
        }
        ui.separator();
    }

    let human = app
        .backend
        .as_ref()
        .map(|backend| backend.human.name.clone())
        .unwrap_or_else(|| "human".to_owned());
    let entries = app.activity.entries.clone();
    let presence = app.activity.presence.clone();
    let agent_names: Vec<String> = presence
        .values()
        .filter(|entry| entry.actor != human)
        .map(|entry| entry.actor.clone())
        .collect();
    let mut undo_last_agent: Option<String> = None;
    let mut undo_revision: Option<u64> = None;
    let mut follow_request: Option<Option<String>> = None;

    ui.horizontal_wrapped(|ui| {
        for name in &agent_names {
            let following = app.follow_agent.as_deref() == Some(name.as_str());
            if ui
                .small_button(if following {
                    format!("Following {name} (stop)")
                } else {
                    format!("Follow {name}")
                })
                .clicked()
            {
                follow_request = Some(if following { None } else { Some(name.clone()) });
            }
            if ui
                .small_button(format!("Undo {name}'s last batch"))
                .clicked()
            {
                undo_last_agent = Some(name.clone());
            }
        }
        if ui.button("Undo latest").clicked() {
            // Handled below through direct call order.
            undo_last_agent = Some(String::new());
        }
    });

    if entries.is_empty() {
        ui.label(
            RichText::new("No activity yet. Human and agent edits appear here live.")
                .small()
                .color(theme::MUTED),
        );
    }
    for entry in entries {
        ui.horizontal_wrapped(|ui| {
            let actor_color = if entry.actor == human {
                theme::ACCENT
            } else if entry.actor == "system" {
                theme::MUTED
            } else {
                theme::ACCENT_2
            };
            ui.label(
                RichText::new(&entry.actor)
                    .strong()
                    .small()
                    .color(actor_color),
            );
            ui.label(RichText::new(&entry.action).small().color(theme::MUTED));
            if let Some(revision) = entry.revision {
                ui.label(
                    RichText::new(format!("r{revision}"))
                        .small()
                        .color(theme::MUTED),
                );
            }
            if let Some(intent) = &entry.intent {
                if !intent.trim().is_empty() {
                    ui.label(
                        RichText::new(format!("“{intent}”"))
                            .small()
                            .color(theme::TEXT),
                    );
                }
            }
            ui.label(RichText::new(&entry.summary).small().color(theme::TEXT));
            if entry.verified == Some(true) {
                ui.label(RichText::new("✓ verified").small().color(theme::ACCENT_2));
            }
            if entry.action == "apply" {
                if let Some(revision) = entry.revision {
                    if ui
                        .small_button("undo batch")
                        .on_hover_text("Undo this batch")
                        .clicked()
                    {
                        undo_revision = Some(revision);
                    }
                }
            }
        });
    }

    if let Some(request) = follow_request {
        app.set_follow_agent(request);
    }
    if let Some(name) = undo_last_agent {
        if name.is_empty() {
            app.undo();
        } else {
            app.undo_agent_last(&name);
        }
    }
    if let Some(revision) = undo_revision {
        app.undo_batch(revision);
    }
}

fn captions_tab(app: &mut ChamferApp, ui: &mut Ui) {
    if !app.is_open() {
        ui.label(
            RichText::new("Open a project to edit captions.")
                .small()
                .color(theme::MUTED),
        );
        return;
    }
    let captions = app.doc.project.captions.clone();
    let fps = app
        .doc
        .project
        .sequence()
        .map_or(30.0, |sequence| sequence.frame_rate.as_f64());
    let mut select: Option<CaptionId> = None;
    ui.horizontal_wrapped(|ui| {
        if captions.is_empty() {
            ui.label(
                RichText::new("No captions yet.")
                    .small()
                    .color(theme::MUTED),
            );
        }
        for caption in &captions {
            let selected = app.captions_ui.selected.as_ref() == Some(&caption.id);
            let label = format!(
                "{}  [{}–{}]",
                truncate(&caption.text, 28),
                format_tick(caption.range.start, fps),
                format_tick(caption.range.end, fps)
            );
            if ui.selectable_label(selected, label).clicked() {
                select = Some(caption.id.clone());
            }
        }
    });
    if let Some(id) = select {
        if let Some(caption) = captions.iter().find(|caption| caption.id == id) {
            app.captions_ui.selected = Some(id.clone());
            app.captions_ui.dirty_id = Some(id);
            app.captions_ui.text = caption.text.clone();
            app.captions_ui.preset = caption
                .style
                .get("preset")
                .and_then(|value| value.as_str())
                .unwrap_or("clean")
                .to_owned();
            app.captions_ui.start_seconds = seconds(caption.range.start);
            app.captions_ui.end_seconds = seconds(caption.range.end);
        }
    }

    let has_selection = app.captions_ui.selected.is_some();
    let mut apply = false;
    let mut delete = false;
    let mut add = false;
    ui.separator();
    if has_selection {
        ui.horizontal_wrapped(|ui| {
            ui.label("Text");
            ui.add(egui::TextEdit::singleline(&mut app.captions_ui.text).desired_width(280.0));
            ui.label("Preset");
            egui::ComboBox::from_id_salt("caption_preset")
                .selected_text(app.captions_ui.preset.clone())
                .show_ui(ui, |ui| {
                    for preset in ["clean", "bold", "outline", "shadow", "karaoke"] {
                        ui.selectable_value(&mut app.captions_ui.preset, preset.to_owned(), preset);
                    }
                });
            ui.label("Start s");
            ui.add(
                egui::DragValue::new(&mut app.captions_ui.start_seconds)
                    .speed(0.05)
                    .range(0.0..=3600.0),
            );
            ui.label("End s");
            ui.add(
                egui::DragValue::new(&mut app.captions_ui.end_seconds)
                    .speed(0.05)
                    .range(0.0..=3600.0),
            );
            if ui.button("Apply caption").clicked() {
                apply = true;
            }
            if ui.button("Delete caption").clicked() {
                delete = true;
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("New caption");
        ui.add(
            egui::TextEdit::singleline(&mut app.captions_ui.new_caption_text)
                .hint_text("Caption text at playhead (2 s)")
                .desired_width(280.0),
        );
        if ui.button("Add caption").clicked() {
            add = true;
        }
    });

    if apply {
        if let Some(id) = app.captions_ui.selected.clone() {
            let text = app.captions_ui.text.clone();
            let preset = app.captions_ui.preset.clone();
            let start = secs(app.captions_ui.start_seconds);
            let end = secs(app.captions_ui.end_seconds);
            app.update_caption(&id, &text, start, end, &[("preset", json!(preset))]);
        }
    }
    if delete {
        if let Some(id) = app.captions_ui.selected.take() {
            app.remove_caption(&id);
            app.captions_ui.dirty_id = None;
        }
    }
    if add {
        let text = app.captions_ui.new_caption_text.trim().to_owned();
        if !text.is_empty() {
            let start = app.playhead;
            let end = start.saturating_add(secs(2.0));
            if app.add_caption(&text, start, end) {
                app.captions_ui.new_caption_text.clear();
            }
        }
    }
}

fn history_tab(app: &mut ChamferApp, ui: &mut Ui) {
    let Some(backend) = app.backend.clone() else {
        ui.label(
            RichText::new("Open a project to see history.")
                .small()
                .color(theme::MUTED),
        );
        return;
    };
    let history = match backend.history(50) {
        Ok(value) => value,
        Err(err) => {
            ui.label(RichText::new(err.message).small().color(theme::DANGER));
            return;
        }
    };
    let batches = history
        .get("data")
        .and_then(|data| data.get("batches"))
        .and_then(|batches| batches.as_array())
        .cloned()
        .unwrap_or_default();
    let mut undo_revision: Option<u64> = None;
    let mut redo = false;
    ui.horizontal(|ui| {
        let can_undo = history
            .pointer("/data/can_undo")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let can_redo = app.doc.redo_depth > 0;
        if ui
            .add_enabled(can_undo, egui::Button::new("Undo"))
            .clicked()
        {
            undo_revision = Some(0);
        }
        if ui
            .add_enabled(can_redo, egui::Button::new("Redo"))
            .clicked()
        {
            redo = true;
        }
        ui.label(
            RichText::new(format!(
                "undo depth {} · redo depth {}",
                app.doc.undo_depth, app.doc.redo_depth
            ))
            .small()
            .color(theme::MUTED),
        );
    });
    for batch in batches {
        let revision = batch.get("revision").and_then(|value| value.as_u64());
        let actor = batch
            .get("actor")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let action = batch
            .get("action")
            .and_then(|value| value.as_str())
            .unwrap_or("apply");
        let intent = batch
            .get("intent")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let summary = batch
            .get("summary")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            if let Some(revision) = revision {
                ui.label(
                    RichText::new(format!("r{revision}"))
                        .small()
                        .color(theme::MUTED),
                );
            }
            ui.label(RichText::new(actor).strong().small().color(theme::TEXT));
            ui.label(RichText::new(action).small().color(theme::MUTED));
            if !intent.is_empty() {
                ui.label(
                    RichText::new(format!("“{intent}”"))
                        .small()
                        .color(theme::TEXT),
                );
            }
            if !summary.is_empty() {
                ui.label(RichText::new(summary).small().color(theme::MUTED));
            }
            if action == "apply" && revision.is_some() && ui.small_button("undo batch").clicked() {
                undo_revision = revision;
            }
        });
    }
    if redo {
        app.redo();
    }
    if let Some(revision) = undo_revision {
        if revision == 0 {
            app.undo();
        } else {
            app.undo_batch(revision);
        }
    }
}

fn render_queue_tab(app: &mut ChamferApp, ui: &mut Ui) {
    let mut start = false;
    let mut refresh = false;
    let mut cancel_job: Option<String> = None;
    let human_name = app
        .backend
        .as_ref()
        .map(|backend| backend.human.name.clone())
        .unwrap_or_default();
    let _ = human_name;
    ui.horizontal_wrapped(|ui| {
        ui.label("Output");
        ui.add(egui::TextEdit::singleline(&mut app.lifecycle.export_path).desired_width(340.0));
        ui.label("CRF");
        ui.add(
            egui::TextEdit::singleline(&mut app.lifecycle.crf)
                .desired_width(36.0)
                .char_limit(2),
        );
        if ui
            .add_enabled(app.is_open(), egui::Button::new("Start export"))
            .clicked()
        {
            start = true;
        }
        if ui.small_button("Refresh").clicked() {
            refresh = true;
        }
    });
    let jobs = app.render_ui.jobs.clone();
    if jobs.is_empty() {
        ui.label(
            RichText::new("No render jobs yet. Exports appear here with live progress.")
                .small()
                .color(theme::MUTED),
        );
    }
    for job in jobs {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&job.id).strong().small().color(theme::TEXT));
            let (status_text, color) = match job.status {
                chamfer_agent::JobStatus::Queued => ("queued", theme::MUTED),
                chamfer_agent::JobStatus::Running => ("running", theme::ACCENT),
                chamfer_agent::JobStatus::Done => ("done", theme::ACCENT_2),
                chamfer_agent::JobStatus::Failed => ("failed", theme::DANGER),
                chamfer_agent::JobStatus::Cancelled => ("cancelled", theme::MUTED),
                chamfer_agent::JobStatus::Interrupted => ("interrupted", theme::DANGER),
            };
            ui.label(RichText::new(status_text).small().color(color));
            ui.add(
                egui::ProgressBar::new(job.progress.clamp(0.0, 1.0) as f32)
                    .desired_width(140.0)
                    .text(format!("{:.0}%", job.progress * 100.0)),
            );
            ui.label(RichText::new(&job.output).small().color(theme::MUTED));
            if let Some(error) = &job.error {
                ui.label(RichText::new(error).small().color(theme::DANGER));
            }
            if matches!(
                job.status,
                chamfer_agent::JobStatus::Queued | chamfer_agent::JobStatus::Running
            ) && ui.small_button("Cancel").clicked()
            {
                cancel_job = Some(job.id.clone());
            }
        });
    }
    if start {
        app.start_export(None);
    }
    if refresh {
        app.refresh_jobs();
    }
    if let Some(job_id) = cancel_job {
        app.cancel_job(&job_id);
    }
}

/// Left panel: media bin, import dialog, missing-media relink.
pub fn media_panel(app: &mut ChamferApp, ui: &mut Ui) {
    let response = egui::Panel::left("chamfer_media_bin")
        .resizable(true)
        .default_size(250.0)
        .min_size(190.0)
        .max_size(420.0)
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .inner_margin(theme::PANEL_PADDING),
        )
        .show(ui, |ui| {
            media_bin_ui(app, ui);
        });
    app.panel_rects.insert("media_bin", response.response.rect);
}

fn media_bin_ui(app: &mut ChamferApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        crate::theme::paint_icon(
            ui,
            egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::splat(16.0)),
            Icon::Media,
            theme::ACCENT,
        );
        ui.add_space(20.0);
        ui.label(
            RichText::new("Media")
                .strong()
                .size(14.0)
                .color(theme::TEXT),
        );
    });
    if !app.is_open() {
        ui.label(
            RichText::new("Open a project to manage media.")
                .small()
                .color(theme::MUTED),
        );
        return;
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut app.media.import_path)
                .hint_text("File or folder path")
                .desired_width(150.0),
        );
        if ui.button("Import").clicked() {
            let path = app.media.import_path.trim().to_owned();
            if path.is_empty() {
                app.last_error = Some("Enter a media file or folder path to import".to_owned());
            } else if let Some(backend) = app.backend.clone() {
                match backend.import_media(&[path], "import media") {
                    Ok(value) => {
                        let count = value
                            .pointer("/data/imported")
                            .and_then(|items| items.as_array())
                            .map_or(0, Vec::len);
                        app.media.import_path.clear();
                        app.refresh_from_bundle();
                        app.status = Some(format!("Imported {count} media file(s)"));
                    }
                    Err(err) => {
                        app.last_error = Some(format!("{}: {}", err.code, err.message));
                    }
                }
            }
        }
    });
    ui.add(
        egui::TextEdit::singleline(&mut app.media.search)
            .hint_text("Search media")
            .desired_width(f32::INFINITY),
    );
    let assets = app.doc.project.assets.clone();
    let bundle = app
        .backend
        .as_ref()
        .map(|backend| backend.bundle_path().to_path_buf());
    let missing_count = assets
        .iter()
        .filter(|asset| !asset_exists(asset, bundle.as_deref()))
        .count();
    let mut relink_folder_action: Option<String> = None;
    if missing_count > 0 {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{missing_count} offline"))
                    .small()
                    .strong()
                    .color(theme::DANGER),
            );
            ui.add(
                egui::TextEdit::singleline(&mut app.media.relink_folder)
                    .hint_text("Folder with moved media")
                    .desired_width(120.0),
            );
            if ui.small_button("Relink all").clicked() {
                relink_folder_action = Some(app.media.relink_folder.clone());
            }
        });
    }
    ui.separator();
    let (video_track, audio_track) = app
        .doc
        .project
        .sequence()
        .map(crate::timeline::default_tracks)
        .unwrap_or((None, None));
    let search = app.media.search.to_lowercase();
    let mut add_asset: Option<(chamfer_model::AssetId, chamfer_model::TrackId)> = None;
    let mut relink: Option<(chamfer_model::AssetId, String)> = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if assets.is_empty() {
                ui.label(
                    RichText::new("No media yet. Import a file or folder.")
                        .small()
                        .color(theme::MUTED),
                );
            }
            for asset in assets {
                if !search.is_empty() && !asset.name.to_lowercase().contains(&search) {
                    continue;
                }
                let exists = asset_exists(&asset, bundle.as_deref());
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .corner_radius(egui::CornerRadius::same(5))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&asset.name)
                                    .small()
                                    .strong()
                                    .color(theme::TEXT),
                            );
                            if !exists {
                                ui.label(
                                    RichText::new("MISSING")
                                        .small()
                                        .strong()
                                        .color(theme::DANGER),
                                );
                            }
                        });
                        ui.label(
                            RichText::new(format!(
                                "{} · {} · {}",
                                asset_kind_label(asset.kind),
                                asset.id,
                                format_tick(asset.duration, 30.0)
                            ))
                            .small()
                            .color(theme::MUTED),
                        );
                        if !exists {
                            let entry = app
                                .media
                                .relink_paths
                                .entry(asset.id.to_string())
                                .or_default();
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(entry)
                                        .hint_text("New path")
                                        .desired_width(130.0),
                                );
                                if ui.small_button("Relink").clicked() && !entry.trim().is_empty() {
                                    relink = Some((asset.id.clone(), entry.trim().to_owned()));
                                }
                            });
                        } else {
                            ui.horizontal(|ui| {
                                let target = match asset.kind {
                                    chamfer_model::AssetKind::Audio => audio_track.clone(),
                                    _ => video_track.clone(),
                                };
                                let label = match asset.kind {
                                    chamfer_model::AssetKind::Audio => "Add to A1",
                                    _ => "Add to V1",
                                };
                                if let Some(target) = target {
                                    if ui
                                        .small_button(label)
                                        .on_hover_text("Insert at the playhead")
                                        .clicked()
                                    {
                                        add_asset = Some((asset.id.clone(), target));
                                    }
                                }
                            });
                        }
                    });
            }
        });
    if let Some((asset_id, track_id)) = add_asset {
        app.add_asset_at_playhead(&asset_id, &track_id);
    }
    if let Some((asset_id, path)) = relink {
        if app.relink_asset(&asset_id, &path) {
            app.media.relink_paths.remove(asset_id.as_str());
        }
    }
    if let Some(folder) = relink_folder_action {
        if app.relink_missing_in_folder(&folder) > 0 {
            app.media.relink_folder.clear();
        }
    }
}

/// Right panel: inspector for effects, keyframes, audio.
pub fn inspector_panel(app: &mut ChamferApp, ui: &mut Ui) {
    let response = egui::Panel::right("chamfer_inspector")
        .resizable(true)
        .default_size(300.0)
        .min_size(220.0)
        .max_size(460.0)
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .inner_margin(theme::PANEL_PADDING),
        )
        .show(ui, |ui| {
            inspector_ui(app, ui);
        });
    app.panel_rects.insert("inspector", response.response.rect);
}

fn inspector_ui(app: &mut ChamferApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Inspector")
                .strong()
                .size(14.0)
                .color(theme::TEXT),
        );
    });
    if !app.is_open() {
        ui.label(
            RichText::new("Open a project to edit.")
                .small()
                .color(theme::MUTED),
        );
        return;
    }
    let Some(clip_id) = app.primary_selection() else {
        ui.label(
            RichText::new(
                "Select a clip on the timeline to inspect effects, keyframes, and audio.",
            )
            .small()
            .color(theme::MUTED),
        );
        track_controls_ui(app, ui);
        return;
    };
    let Some((track, clip)) = app
        .doc
        .project
        .find_clip(&clip_id)
        .map(|(t, c)| (t.clone(), c.clone()))
    else {
        return;
    };
    ui.label(RichText::new(&clip.name).strong().color(theme::TEXT));
    ui.label(
        RichText::new(format!(
            "{} · {} · start {} · duration {}",
            track.name,
            clip_id,
            format_tick(clip.start, 30.0),
            format_tick(clip.duration, 30.0)
        ))
        .small()
        .color(theme::MUTED),
    );
    ui.separator();
    ui.horizontal(|ui| {
        for (tab, label) in [
            (crate::state::InspectorTab::Effects, "Effects"),
            (crate::state::InspectorTab::Keyframes, "Keyframes"),
            (crate::state::InspectorTab::Audio, "Audio"),
        ] {
            if ui
                .selectable_label(app.inspector.active_tab == tab, label)
                .clicked()
            {
                app.inspector.active_tab = tab;
            }
        }
    });
    ui.separator();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| match app.inspector.active_tab {
            crate::state::InspectorTab::Effects => effects_ui(app, ui, &clip_id, &clip),
            crate::state::InspectorTab::Keyframes => keyframes_ui(app, ui, &clip_id, &clip),
            crate::state::InspectorTab::Audio => audio_ui(app, ui, &clip_id, &track, &clip),
        });
}

fn effects_ui(
    app: &mut ChamferApp,
    ui: &mut Ui,
    clip_id: &chamfer_model::ClipId,
    clip: &chamfer_model::Clip,
) {
    let mut remove: Option<EffectId> = None;
    let mut change: Option<(EffectId, String, f64)> = None;
    for effect in &clip.effects {
        egui::Frame::new()
            .fill(theme::SURFACE)
            .corner_radius(egui::CornerRadius::same(5))
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} ({})", effect.kind, effect.id))
                            .strong()
                            .small()
                            .color(theme::TEXT),
                    );
                    if ui
                        .small_button("x")
                        .on_hover_text("Remove effect")
                        .clicked()
                    {
                        remove = Some(effect.id.clone());
                    }
                });
                let specs = parse_effect_param_specs(&effect.kind);
                if specs.is_empty() {
                    ui.label(
                        RichText::new("No editable parameters")
                            .small()
                            .color(theme::MUTED),
                    );
                }
                for spec in specs {
                    let mut value = effect
                        .params
                        .get(spec.key)
                        .and_then(|value| value.as_f64())
                        .unwrap_or(spec.default);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(spec.label).small().color(theme::MUTED));
                        let response = ui.add(
                            egui::Slider::new(&mut value, spec.min..=spec.max)
                                .step_by(spec.step)
                                .fixed_decimals(2),
                        );
                        if response.changed() {
                            change = Some((effect.id.clone(), spec.key.to_owned(), value));
                        }
                    });
                }
            });
    }
    ui.separator();
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("inspector_add_effect")
            .selected_text(app.inspector.add_effect_kind.clone())
            .show_ui(ui, |ui| {
                for kind in INSPECTOR_EFFECT_KINDS {
                    ui.selectable_value(
                        &mut app.inspector.add_effect_kind,
                        (*kind).to_owned(),
                        *kind,
                    );
                }
            });
        if ui.button("Add effect").clicked() {
            let kind = app.inspector.add_effect_kind.clone();
            app.add_effect(clip_id, &kind);
        }
    });
    if let Some((effect_id, key, value)) = change {
        app.set_effect_param(clip_id, &effect_id, &key, json!(value));
    }
    if let Some(effect_id) = remove {
        app.remove_effect(clip_id, &effect_id);
    }
}

fn keyframes_ui(
    app: &mut ChamferApp,
    ui: &mut Ui,
    clip_id: &chamfer_model::ClipId,
    clip: &chamfer_model::Clip,
) {
    ui.label(
        RichText::new(format!("{} keyframe(s) on this clip", clip.keyframes.len()))
            .small()
            .color(theme::MUTED),
    );
    let mut remove: Option<KeyframeId> = None;
    let mut select: Option<KeyframeId> = None;
    for keyframe in &clip.keyframes {
        let selected = app.inspector.selected_keyframe.as_ref() == Some(&keyframe.id);
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(
                    selected,
                    RichText::new(format!(
                        "{} @ {:.2}s = {:.2} ({})",
                        keyframe.property,
                        seconds(keyframe.time),
                        keyframe.value,
                        format!("{:?}", keyframe.interpolation).to_lowercase()
                    ))
                    .small()
                    .color(theme::TEXT),
                )
                .clicked()
            {
                select = Some(keyframe.id.clone());
            }
            if ui.small_button("x").clicked() {
                remove = Some(keyframe.id.clone());
            }
        });
    }
    if let Some(keyframe_id) = select {
        if let Some(keyframe) = clip.keyframes.iter().find(|k| k.id == keyframe_id) {
            app.inspector.selected_keyframe = Some(keyframe_id);
            app.inspector.edit_interpolation =
                format!("{:?}", keyframe.interpolation).to_lowercase();
            app.inspector.edit_bezier = keyframe.bezier.unwrap_or([0.25, 0.1, 0.25, 1.0]);
            app.inspector.keyframe_value = keyframe.value;
            app.inspector.keyframe_time_seconds = seconds(keyframe.time);
        }
    }
    let selected_id = app
        .inspector
        .selected_keyframe
        .clone()
        .filter(|id| clip.keyframes.iter().any(|keyframe| &keyframe.id == id));
    if let Some(keyframe_id) = selected_id {
        ui.separator();
        ui.label(
            RichText::new(format!("Curve editor · {keyframe_id}"))
                .strong()
                .small()
                .color(theme::TEXT),
        );
        ui.horizontal(|ui| {
            ui.label("Interp");
            egui::ComboBox::from_id_salt("curve_interp")
                .selected_text(app.inspector.edit_interpolation.clone())
                .show_ui(ui, |ui| {
                    for option in ["linear", "hold", "ease", "bezier"] {
                        ui.selectable_value(
                            &mut app.inspector.edit_interpolation,
                            option.to_owned(),
                            option,
                        );
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("Time s");
            ui.add(
                egui::DragValue::new(&mut app.inspector.keyframe_time_seconds)
                    .speed(0.05)
                    .range(0.0..=3600.0),
            );
            ui.label("Value");
            ui.add(egui::DragValue::new(&mut app.inspector.keyframe_value).speed(0.01));
        });
        if app.inspector.edit_interpolation == "bezier" {
            ui.horizontal(|ui| {
                ui.label("Handles");
                for value in &mut app.inspector.edit_bezier {
                    ui.add(egui::DragValue::new(value).speed(0.01).range(0.0..=1.0));
                }
            });
        }
        if ui.button("Apply curve").clicked() {
            let value = app.inspector.keyframe_value;
            let time = secs(app.inspector.keyframe_time_seconds);
            let interpolation = app.inspector.edit_interpolation.clone();
            let bezier = app.inspector.edit_bezier;
            app.update_keyframe(clip_id, &keyframe_id, value, time, &interpolation, bezier);
        }
    }
    ui.separator();
    ui.label(
        RichText::new("Add keyframe")
            .strong()
            .small()
            .color(theme::TEXT),
    );
    ui.horizontal(|ui| {
        ui.label("Property");
        ui.add(
            egui::TextEdit::singleline(&mut app.inspector.keyframe_property).desired_width(110.0),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Time s");
        ui.add(
            egui::DragValue::new(&mut app.inspector.keyframe_time_seconds)
                .speed(0.05)
                .range(0.0..=3600.0),
        );
        ui.label("Value");
        ui.add(egui::DragValue::new(&mut app.inspector.keyframe_value).speed(0.01));
    });
    if ui.button("Add keyframe").clicked() {
        let property = app.inspector.keyframe_property.trim().to_owned();
        if !property.is_empty() {
            let time = secs(app.inspector.keyframe_time_seconds);
            let value = app.inspector.keyframe_value;
            app.add_keyframe(clip_id, &property, time, value);
        }
    }
    ui.separator();
    // Keyframe lanes preview: draw mini lane for every animated property.
    let mut properties: Vec<String> = clip
        .keyframes
        .iter()
        .map(|keyframe| keyframe.property.clone())
        .collect();
    properties.sort();
    properties.dedup();
    for property in properties {
        ui.label(
            RichText::new(format!("Lane · {property}"))
                .small()
                .color(theme::MUTED),
        );
        let width = ui.available_width().max(80.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 42.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, egui::CornerRadius::same(3), theme::BG);
        let duration = clip.duration.0.max(1) as f32;
        let samples = chamfer_render::curve::sample_curve(clip, &property, 64);
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for sample in &samples {
            let value = sample.value as f32;
            min = min.min(value);
            max = max.max(value);
        }
        let span = (max - min).max(1e-4);
        let points: Vec<egui::Pos2> = samples
            .iter()
            .map(|sample| {
                let x = rect.left() + (sample.time_ticks as f32 / duration) * rect.width();
                let normalized = ((sample.value as f32) - min) / span;
                let y = rect.bottom() - 4.0 - normalized * (rect.height() - 8.0);
                egui::pos2(x, y)
            })
            .collect();
        for pair in points.windows(2) {
            painter.line_segment([pair[0], pair[1]], egui::Stroke::new(1.5, theme::ACCENT));
        }
        for keyframe in clip.keyframes.iter().filter(|k| k.property == property) {
            let x = rect.left() + (keyframe.time.0 as f32 / duration) * rect.width();
            let normalized = ((keyframe.value as f32) - min) / span;
            let y = rect.bottom() - 4.0 - normalized * (rect.height() - 8.0);
            let center = egui::pos2(x, y);
            let selected = app.inspector.selected_keyframe.as_ref() == Some(&keyframe.id);
            painter.circle_filled(center, if selected { 5.0 } else { 3.5 }, theme::ACCENT);
        }
    }
    if let Some(keyframe_id) = remove {
        app.remove_keyframe(clip_id, &keyframe_id);
    }
}

fn audio_ui(
    app: &mut ChamferApp,
    ui: &mut Ui,
    clip_id: &chamfer_model::ClipId,
    track: &chamfer_model::Track,
    clip: &chamfer_model::Clip,
) {
    ui.label(
        RichText::new(format!("Track {}", track.name))
            .strong()
            .small()
            .color(theme::TEXT),
    );
    let mut enabled = track.enabled;
    let mut muted = track.muted;
    let mut solo = track.solo;
    ui.horizontal(|ui| {
        if ui.checkbox(&mut enabled, "Enabled").changed() {
            app.toggle_track_enabled(&track.id);
        }
        if ui.checkbox(&mut muted, "Mute").changed() {
            app.set_track_muted(&track.id, muted);
        }
        if ui.checkbox(&mut solo, "Solo").changed() {
            app.set_track_solo(&track.id, solo);
        }
    });
    ui.separator();
    ui.label(
        RichText::new("Clip audio")
            .strong()
            .small()
            .color(theme::TEXT),
    );
    let mut change: Option<(EffectId, String, f64)> = None;
    let mut has_gain = false;
    let mut has_fades = false;
    for effect in &clip.effects {
        if effect.kind == "audio.gain" {
            has_gain = true;
            let mut gain = effect
                .params
                .get("gain")
                .and_then(|value| value.as_f64())
                .unwrap_or(1.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Gain").small().color(theme::MUTED));
                if ui
                    .add(egui::Slider::new(&mut gain, 0.0..=4.0).fixed_decimals(2))
                    .changed()
                {
                    change = Some((effect.id.clone(), "gain".to_owned(), gain));
                }
            });
        }
        if effect.kind == "audio.fades" {
            has_fades = true;
            for (key, label) in [("fade_in", "Fade in s"), ("fade_out", "Fade out s")] {
                let mut fade = effect
                    .params
                    .get(key)
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).small().color(theme::MUTED));
                    if ui
                        .add(egui::Slider::new(&mut fade, 0.0..=5.0).fixed_decimals(2))
                        .changed()
                    {
                        change = Some((effect.id.clone(), key.to_owned(), fade));
                    }
                });
            }
        }
    }
    ui.horizontal(|ui| {
        if !has_gain && ui.button("Add gain").clicked() {
            let mut effect = chamfer_model::Effect::new(EffectId::new("audio-gain"), "audio.gain");
            effect.params = default_effect_params("audio.gain");
            let mut project = app.doc.project.clone();
            let _ = &mut project;
            let ops = vec![chamfer_ops::Op::AddEffect {
                track_id: track.id.clone(),
                clip_id: clip_id.clone(),
                effect,
            }];
            app.submit("add audio gain", ops);
        }
        if !has_fades && ui.button("Add fades").clicked() {
            let mut effect =
                chamfer_model::Effect::new(EffectId::new("audio-fades"), "audio.fades");
            effect.params = default_effect_params("audio.fades");
            let ops = vec![chamfer_ops::Op::AddEffect {
                track_id: track.id.clone(),
                clip_id: clip_id.clone(),
                effect,
            }];
            app.submit("add audio fades", ops);
        }
    });
    if let Some((effect_id, key, value)) = change {
        app.set_effect_param(clip_id, &effect_id, &key, json!(value));
    }
    ui.separator();
    ui.label(
        RichText::new(
            "Waveform and thumbnail previews reuse the clip media; export mixes audio offline.",
        )
        .small()
        .color(theme::MUTED),
    );
}

fn track_controls_ui(app: &mut ChamferApp, ui: &mut Ui) {
    let Some(sequence) = app.doc.project.sequence().cloned() else {
        return;
    };
    ui.separator();
    ui.label(RichText::new("Tracks").strong().small().color(theme::TEXT));
    let mut toggle_enabled: Option<chamfer_model::TrackId> = None;
    let mut mute: Option<(chamfer_model::TrackId, bool)> = None;
    let mut solo: Option<(chamfer_model::TrackId, bool)> = None;
    for track in &sequence.tracks {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} ({})", track.name, track_kind_label(track.kind))).small(),
            );
            if ui.checkbox(&mut track.clone().enabled, "on").clicked() {
                toggle_enabled = Some(track.id.clone());
            }
            let mut muted = track.muted;
            if ui.checkbox(&mut muted, "mute").changed() {
                mute = Some((track.id.clone(), muted));
            }
            let mut solo_flag = track.solo;
            if ui.checkbox(&mut solo_flag, "solo").changed() {
                solo = Some((track.id.clone(), solo_flag));
            }
        });
    }
    if let Some(track_id) = toggle_enabled {
        app.toggle_track_enabled(&track_id);
    }
    if let Some((track_id, muted)) = mute {
        app.set_track_muted(&track_id, muted);
    }
    if let Some((track_id, solo_flag)) = solo {
        app.set_track_solo(&track_id, solo_flag);
    }
}

/// Center panel: preview canvas + transport controls.
pub fn preview_panel(app: &mut ChamferApp, ui: &mut Ui) {
    let Some(sequence) = app.doc.project.sequence().cloned() else {
        ui.label("No sequence");
        return;
    };
    let selected_transform = app
        .primary_selection()
        .and_then(|clip_id| {
            app.doc
                .project
                .find_clip(&clip_id)
                .map(|(t, c)| (t.clone(), c.clone()))
        })
        .and_then(|(_, clip)| {
            clip.effects
                .iter()
                .find(|effect| effect.kind == "transform")
                .map(|effect| (clip.id.clone(), effect.id.clone()))
        });
    let frame_rect = crate::preview::draw_preview_canvas(
        ui,
        &app.preview,
        &sequence,
        selected_transform.is_some(),
    );

    // Transform gizmo drag: adjust translate_x / translate_y through ops.
    if app.preview.show_gizmo {
        if let Some((clip_id, effect_id)) = &selected_transform {
            let response = ui.interact(
                frame_rect,
                ui.make_persistent_id("chamfer_preview_gizmo"),
                egui::Sense::drag(),
            );
            if response.dragged() {
                let delta = response.drag_delta();
                let height = frame_rect.height().max(1.0);
                let dx = f64::from(delta.x) / f64::from(height);
                let dy = f64::from(delta.y) / f64::from(height);
                let current = app.doc.project.find_clip(clip_id).and_then(|(_, clip)| {
                    clip.effects.iter().find(|effect| &effect.id == effect_id)
                });
                let (old_x, old_y) = current.map_or((0.0, 0.0), |effect| {
                    (
                        effect
                            .params
                            .get("translate_x")
                            .and_then(|value| value.as_f64())
                            .unwrap_or(0.0),
                        effect
                            .params
                            .get("translate_y")
                            .and_then(|value| value.as_f64())
                            .unwrap_or(0.0),
                    )
                });
                app.set_effect_params(
                    clip_id,
                    effect_id,
                    &[
                        ("translate_x", json!(old_x + dx)),
                        ("translate_y", json!(old_y + dy)),
                    ],
                );
            }
        }
    }

    // ---- Transport -----------------------------------------------------
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if theme::icon_button(ui, Icon::Start, "Jump to start", false).clicked() {
            app.seek(chamfer_time::Tick::ZERO);
        }
        if theme::icon_button(ui, Icon::StepBack, "Previous frame (←)", false).clicked() {
            app.step_frames(-1);
        }
        let playing = app.preview.clock.playing;
        let play_icon = if playing { Icon::Pause } else { Icon::Play };
        if theme::icon_button(ui, play_icon, "Play/Pause (Space)", playing).clicked() {
            app.toggle_play();
        }
        if theme::icon_button(ui, Icon::StepForward, "Next frame (→)", false).clicked() {
            app.step_frames(1);
        }
        if theme::icon_button(ui, Icon::End, "Jump to end", false).clicked() {
            let duration = app.doc.project.duration();
            app.seek(duration);
        }
        if theme::icon_button(
            ui,
            Icon::Loop,
            "Loop in/out (I/O)",
            app.preview.clock.loop_enabled,
        )
        .clicked()
        {
            app.preview.clock.loop_enabled = !app.preview.clock.loop_enabled;
            if app.preview.clock.loop_enabled && app.preview.clock.loop_range.is_none() {
                app.mark_loop();
            }
        }
        ui.separator();
        let rate = sequence.frame_rate;
        let playhead = format_tick(app.playhead, rate.as_f64());
        let duration = format_tick(app.doc.project.duration(), rate.as_f64());
        ui.label(
            RichText::new(format!("{playhead} / {duration}"))
                .monospace()
                .small()
                .color(theme::TEXT),
        );
        let shuttle = app.preview.clock.shuttle;
        if app.preview.clock.playing && shuttle != 0 {
            ui.label(
                RichText::new(format!("{shuttle:+}x"))
                    .small()
                    .color(theme::ACCENT),
            );
        }
        if let Some((start, end)) = app.preview.clock.loop_range {
            ui.label(
                RichText::new(format!(
                    "loop {}–{}",
                    format_tick(start, rate.as_f64()),
                    format_tick(end, rate.as_f64())
                ))
                .small()
                .color(theme::MUTED),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::SafeArea,
                "Safe areas",
                app.preview.show_safe_areas,
            )
            .clicked()
            {
                app.toggle_safe_areas();
            }
            if theme::icon_button(
                ui,
                Icon::Compare,
                "Before/after compare",
                app.preview.compare,
            )
            .clicked()
            {
                app.toggle_compare();
            }
            let quality_label = if app.preview.use_proxy {
                "Proxy 540p"
            } else {
                "Original"
            };
            if ui
                .selectable_label(app.preview.use_proxy, quality_label)
                .on_hover_text("Toggle preview quality")
                .clicked()
            {
                app.toggle_proxy_quality();
            }
            let gizmo_active = app.preview.show_gizmo;
            if ui.selectable_label(gizmo_active, "Gizmo").clicked() {
                app.preview.show_gizmo = !gizmo_active;
            }
        });
    });
    ui.horizontal(|ui| {
        let info = format!(
            "{}x{} @ {:.2} fps · {} preview · {:.1} ms render ({} frames)",
            sequence.resolution.width,
            sequence.resolution.height,
            sequence.frame_rate.as_f64(),
            if app.preview.use_proxy {
                "540p proxy"
            } else {
                "full resolution"
            },
            app.preview.render_ms,
            app.preview.render_count
        );
        ui.label(RichText::new(info).small().color(theme::MUTED));
        if let Some(error) = &app.preview.last_error {
            ui.label(RichText::new(error).small().color(theme::DANGER));
        }
    });
    let _ = frame_rect;
}

/// Start screen when no project is open.
pub fn start_screen(app: &mut ChamferApp, ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(60.0);
        ui.label(
            RichText::new("Chamfer")
                .size(34.0)
                .strong()
                .color(theme::ACCENT),
        );
        ui.label(
            RichText::new("A local-first video editor where humans and agents share one timeline.")
                .size(14.0)
                .color(theme::MUTED),
        );
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            if ui
                .add_sized([150.0, 36.0], egui::Button::new("New project"))
                .clicked()
            {
                app.lifecycle.show_new = true;
            }
            if ui
                .add_sized([150.0, 36.0], egui::Button::new("Open project"))
                .clicked()
            {
                app.lifecycle.show_open = true;
            }
        });
        if !app.lifecycle.recent.is_empty() {
            ui.add_space(24.0);
            ui.label(RichText::new("Recent projects").strong().color(theme::TEXT));
            let recent = app.lifecycle.recent.clone();
            let mut open_index: Option<usize> = None;
            for (index, path) in recent.iter().enumerate() {
                if ui
                    .add(egui::Button::new(
                        RichText::new(path).small().color(theme::TEXT),
                    ))
                    .clicked()
                {
                    open_index = Some(index);
                }
            }
            if let Some(index) = open_index {
                if let Err(err) = app.open_recent(index) {
                    app.last_error = Some(format!("{}: {}", err.code, err.message));
                }
            }
        }
    });
}

/// Modal-ish dialogs: new/open/export/help.
pub fn dialogs(app: &mut ChamferApp, ctx: &egui::Context) {
    let app_state = app
        .backend
        .as_ref()
        .and_then(|backend| backend.app_state.clone());

    // ---- New project ----
    if app.lifecycle.show_new {
        let mut open = app.lifecycle.show_new;
        let mut create = false;
        egui::Window::new("New project")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::Grid::new("new_project_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Name");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.new_name)
                                .desired_width(280.0),
                        );
                        ui.end_row();
                        ui.label("Bundle path");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.new_path)
                                .hint_text("C:/projects/MyProject.chamfer")
                                .desired_width(280.0),
                        );
                        ui.end_row();
                        ui.label("Width");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.new_width)
                                .desired_width(80.0),
                        );
                        ui.end_row();
                        ui.label("Height");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.new_height)
                                .desired_width(80.0),
                        );
                        ui.end_row();
                        ui.label("FPS");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.new_fps)
                                .desired_width(80.0),
                        );
                        ui.end_row();
                    });
                if ui.button("Create project").clicked() {
                    create = true;
                }
            });
        app.lifecycle.show_new = open;
        if create {
            let path = app.lifecycle.new_path.trim().to_owned();
            let name = app.lifecycle.new_name.trim().to_owned();
            if path.is_empty() {
                app.last_error = Some("Enter a bundle path for the new project".to_owned());
            } else {
                match parse_new_project_fields(
                    &app.lifecycle.new_width,
                    &app.lifecycle.new_height,
                    &app.lifecycle.new_fps,
                ) {
                    Ok((width, height, fps)) => {
                        if let Err(err) = app.open_project(
                            Path::new(&path),
                            if name.is_empty() {
                                "Chamfer Project"
                            } else {
                                &name
                            },
                            width,
                            height,
                            fps,
                            app_state.clone(),
                        ) {
                            app.last_error = Some(format!("{}: {}", err.code, err.message));
                        }
                    }
                    Err(err) => app.last_error = Some(err.message),
                }
            }
        }
    }

    // ---- Open project ----
    if app.lifecycle.show_open {
        let mut open = app.lifecycle.show_open;
        let mut open_clicked = false;
        let mut close_after_recent = false;
        egui::Window::new("Open project")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Bundle path (.chamfer)");
                ui.add(
                    egui::TextEdit::singleline(&mut app.lifecycle.open_path)
                        .hint_text("C:/projects/MyProject.chamfer")
                        .desired_width(320.0),
                );
                if ui.button("Open").clicked() {
                    open_clicked = true;
                }
                ui.separator();
                ui.label(RichText::new("Recent").small().color(theme::MUTED));
                let recent = app.lifecycle.recent.clone();
                let mut open_recent: Option<usize> = None;
                for (index, path) in recent.iter().enumerate() {
                    if ui.small_button(path).clicked() {
                        open_recent = Some(index);
                    }
                }
                if let Some(index) = open_recent {
                    if let Err(err) = app.open_recent(index) {
                        app.last_error = Some(format!("{}: {}", err.code, err.message));
                    }
                    close_after_recent = true;
                }
            });
        app.lifecycle.show_open = if close_after_recent { false } else { open };
        if open_clicked {
            let path = app.lifecycle.open_path.trim().to_owned();
            if path.is_empty() {
                app.last_error = Some("Enter a bundle path to open".to_owned());
            } else if let Err(err) = app.open_project(
                Path::new(&path),
                "",
                1920,
                1080,
                chamfer_time::FrameRate::FPS_30,
                app_state.clone(),
            ) {
                app.last_error = Some(format!("{}: {}", err.code, err.message));
            }
        }
    }

    // ---- Quick short dialog ----
    if app.lifecycle.show_quick {
        let mut open = app.lifecycle.show_quick;
        let mut run = false;
        egui::Window::new("Quick short")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Rushes folder -> captioned vertical short, variants, captions, loudness, and QC",
                    )
                    .small()
                    .color(theme::MUTED),
                );
                egui::Grid::new("quick_short_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Rushes folder");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.quick_rushes)
                                .hint_text("C:/footage/rushes")
                                .desired_width(320.0),
                        );
                        ui.end_row();
                        ui.label("Music");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.quick_music)
                                .hint_text("optional, default first audio in rushes")
                                .desired_width(320.0),
                        );
                        ui.end_row();
                        ui.label("Brief");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.quick_brief)
                                .hint_text("optional, default rushes/brief.txt")
                                .desired_width(320.0),
                        );
                        ui.end_row();
                        ui.label("Output folder");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.quick_output_dir)
                                .hint_text("optional, default <rushes>/quick-output")
                                .desired_width(320.0),
                        );
                        ui.end_row();
                        ui.label("Scale");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.lifecycle.quick_scale)
                                .desired_width(60.0),
                        );
                        ui.end_row();
                    });
                ui.label(
                    RichText::new(
                        "Runs import, analysis, the shortform recipe, captions, loudness, variants, and QC through the shared tool bus.",
                    )
                    .small()
                    .color(theme::MUTED),
                );
                if ui.button("Run quick").clicked() {
                    run = true;
                }
            });
        if run {
            app.run_quick();
        }
        app.lifecycle.show_quick = open && app.lifecycle.show_quick;
    }

    // ---- Export dialog ----
    if app.lifecycle.show_export {
        let mut open = app.lifecycle.show_export;
        let mut start = false;
        egui::Window::new("Export MP4")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Output");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.lifecycle.export_path)
                            .desired_width(320.0),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("CRF");
                    ui.add(egui::TextEdit::singleline(&mut app.lifecycle.crf).desired_width(40.0));
                    ui.label(
                        RichText::new("H.264/AAC through the embedded engine")
                            .small()
                            .color(theme::MUTED),
                    );
                });
                if ui.button("Start export").clicked() {
                    start = true;
                }
            });
        if start && app.start_export(None) {
            open = false;
        }
        app.lifecycle.show_export = open;
    }

    // ---- Shortcuts help ----
    if app.show_help {
        let mut open = app.show_help;
        egui::Window::new("Keyboard shortcuts")
            .collapsible(false)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::Grid::new("shortcuts_grid")
                    .num_columns(2)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        for action in crate::palette::SHORTCUT_ACTIONS {
                            let keys = app
                                .shortcuts
                                .binding(action.id)
                                .unwrap_or(action.default_chord);
                            ui.label(RichText::new(keys).monospace().small().color(theme::ACCENT));
                            ui.label(RichText::new(action.label).small().color(theme::TEXT));
                            ui.end_row();
                        }
                    });
            });
        app.show_help = open;
    }

    palette_window(app, ctx);
}

/// Command palette window: search, keyboard navigation, per-entry disabled
/// reasons, last result, and Copy CLI / Copy MCP.
pub fn palette_window(app: &mut ChamferApp, ctx: &egui::Context) {
    use crate::palette::{filtered_indices, PaletteKind};

    if !app.palette.open {
        return;
    }

    // Scan navigation keys before drawing so the search field cannot swallow
    // Enter or Escape first.
    let events = ctx.input(|input| input.events.clone());
    let mut delta: i64 = 0;
    let mut activate = false;
    let mut close = false;
    for event in &events {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        {
            if modifiers.ctrl || modifiers.command || modifiers.alt || modifiers.shift {
                continue;
            }
            match key {
                egui::Key::ArrowDown => delta += 1,
                egui::Key::ArrowUp => delta -= 1,
                egui::Key::Enter => activate = true,
                egui::Key::Escape => close = true,
                _ => {}
            }
        }
    }

    let entries = app.palette_entries();
    let filtered = filtered_indices(&entries, &app.palette.query);
    if filtered.is_empty() {
        app.palette.selected = 0;
    } else {
        let len = filtered.len() as i64;
        if delta != 0 {
            let current = app.palette.selected.min(filtered.len() - 1) as i64;
            app.palette.selected = (current + delta).rem_euclid(len) as usize;
        }
        if app.palette.selected >= filtered.len() {
            app.palette.selected = filtered.len() - 1;
        }
    }

    let mut run_id: Option<String> = None;
    let mut copy_text: Option<String> = None;
    let mut copy_label: Option<&'static str> = None;
    let mut open = app.palette.open;
    egui::Window::new("Command palette")
        .collapsible(false)
        .resizable(false)
        .default_width(560.0)
        .open(&mut open)
        .show(ctx, |ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut app.palette.query)
                    .id_salt("palette_search")
                    .hint_text("Search commands and tools...")
                    .desired_width(520.0),
            );
            if app.palette.focus_requested {
                search.request_focus();
                app.palette.focus_requested = false;
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(400.0)
                .show(ui, |ui| {
                    if filtered.is_empty() {
                        ui.label(
                            RichText::new("No matching commands.")
                                .small()
                                .color(theme::MUTED),
                        );
                    }
                    for (row, &idx) in filtered.iter().enumerate() {
                        let entry = &entries[idx];
                        let selected = row == app.palette.selected;
                        ui.horizontal(|ui| {
                            let title = if selected {
                                RichText::new(&entry.title).strong().color(theme::ACCENT)
                            } else {
                                RichText::new(&entry.title)
                            };
                            if ui
                                .add_enabled(entry.enabled(), egui::Button::new(title))
                                .on_hover_text(&entry.description)
                                .clicked()
                            {
                                run_id = Some(entry.id.clone());
                            }
                            if let Some(shortcut) = &entry.shortcut {
                                ui.label(
                                    RichText::new(shortcut)
                                        .monospace()
                                        .small()
                                        .color(theme::MUTED),
                                );
                            }
                            ui.label(
                                RichText::new(format!("[{}]", entry.category))
                                    .small()
                                    .color(theme::MUTED),
                            );
                            if let PaletteKind::Tool { .. } = entry.kind {
                                ui.label(RichText::new("tool call").small().color(theme::MUTED));
                            }
                        });
                        if let Some(reason) = &entry.disabled_reason {
                            ui.label(
                                RichText::new(format!("    Disabled: {reason}"))
                                    .small()
                                    .color(theme::DANGER),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!("    {}", entry.description))
                                    .small()
                                    .color(theme::MUTED),
                            );
                        }
                    }
                });
            ui.separator();
            if let Some(run) = &app.palette.last_run {
                let color = if run.ok { theme::ACCENT } else { theme::DANGER };
                ui.label(
                    RichText::new(format!("{}: {}", run.title, run.message))
                        .small()
                        .color(color),
                );
            } else {
                ui.label(
                    RichText::new("Run a command, then copy the equivalent CLI or MCP call.")
                        .small()
                        .color(theme::MUTED),
                );
            }
            let invocation = app
                .palette
                .last_run
                .as_ref()
                .and_then(|run| run.invocation.as_ref());
            ui.horizontal(|ui| {
                let can_copy = invocation.is_some();
                if ui
                    .add_enabled(can_copy, egui::Button::new("Copy CLI"))
                    .clicked()
                {
                    if let Some(inv) = invocation {
                        copy_text = Some(inv.cli.clone());
                        copy_label = Some("CLI");
                    }
                }
                if ui
                    .add_enabled(can_copy, egui::Button::new("Copy MCP"))
                    .clicked()
                {
                    if let Some(inv) = invocation {
                        copy_text = serde_json::to_string(&inv.mcp).ok();
                        copy_label = Some("MCP");
                    }
                }
                if let Some(copied) = &app.palette.copied {
                    ui.label(
                        RichText::new(format!("Copied as {copied}"))
                            .small()
                            .color(theme::ACCENT),
                    );
                } else if app.palette.last_run.is_some() && !can_copy {
                    ui.label(
                        RichText::new("No CLI/MCP tool equivalent")
                            .small()
                            .color(theme::MUTED),
                    );
                }
            });
        });

    if open {
        if let Some(text) = copy_text {
            ctx.copy_text(text);
            app.palette.copied = copy_label.map(str::to_owned);
            ctx.request_repaint();
        } else if let Some(id) = run_id {
            app.run_palette_entry(&id);
        } else if activate && !filtered.is_empty() {
            if let Some(&idx) = filtered.get(app.palette.selected) {
                let id = entries[idx].id.clone();
                app.run_palette_entry(&id);
            }
        }
    }
    if close || !open {
        app.close_palette();
    }
}

fn asset_kind_label(kind: chamfer_model::AssetKind) -> &'static str {
    match kind {
        chamfer_model::AssetKind::Video => "video",
        chamfer_model::AssetKind::Audio => "audio",
        chamfer_model::AssetKind::Image => "image",
        chamfer_model::AssetKind::Unknown => "unknown",
    }
}

fn track_kind_label(kind: chamfer_model::TrackKind) -> &'static str {
    match kind {
        chamfer_model::TrackKind::Video => "video",
        chamfer_model::TrackKind::Audio => "audio",
        chamfer_model::TrackKind::Caption => "caption",
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Unused import guard for editing helpers used only in tests.
#[allow(dead_code)]
fn _editing_refs() {
    let _ = editing::snap_tick;
    let _ = secs(0.0);
}
