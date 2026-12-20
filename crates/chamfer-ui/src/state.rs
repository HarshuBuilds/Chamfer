//! Application state and the UI's client-side view of the engine.

use crate::activity::{clips_mentioned, format_tick, ActivityEntry, ActivityState};
use crate::backend::{DocumentSnapshot, UiBackend};
use crate::clock::PlaybackClock;
use crate::editing::{
    self, add_caption_ops, add_effect_ops, add_keyframe_ops, add_media_clip_ops, delete_ops,
    remove_caption_ops, remove_effect_ops, remove_keyframe_ops, set_effect_param_ops,
    set_effect_params_ops, split_ops, track_audio_ops, track_enabled_ops, trim_ops,
    update_caption_ops, update_keyframe_ops, TrimEdge,
};
use crate::error::UiError;
use crate::preview::{timed_render, upload_frame, PreviewRenderer, PreviewState};
use crate::theme;
use chamfer_agent::JobStatus;
use chamfer_model::{AssetId, CaptionId, ClipId, EffectId, KeyframeId, TrackId};
use chamfer_ops::{Op, OverlapPolicy};
use chamfer_time::{FrameRate, Tick};
use egui::{Context, Key, Modifiers, Rect};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Bottom tab selected in the desktop layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BottomTab {
    Activity,
    Captions,
    History,
    RenderQueue,
}

/// Visible optimistic-concurrency conflict.
#[derive(Clone, Debug)]
pub struct ConflictState {
    pub message: String,
    pub expected: Option<u64>,
    pub provided: Option<u64>,
    pub details: Value,
    pub intent: String,
}

/// Inspector interaction state.
#[derive(Clone, Debug)]
pub struct InspectorState {
    pub add_effect_kind: String,
    pub keyframe_property: String,
    pub keyframe_time_seconds: f64,
    pub keyframe_value: f64,
    /// Keyframe selected in the curve editor, if any.
    pub selected_keyframe: Option<KeyframeId>,
    /// Edit buffer for the selected keyframe's interpolation.
    pub edit_interpolation: String,
    /// Edit buffer for the selected keyframe's bezier handles `[x1, y1, x2, y2]`.
    pub edit_bezier: [f64; 4],
    pub active_tab: InspectorTab,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorTab {
    Effects,
    Audio,
    Keyframes,
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            add_effect_kind: "brightness_contrast_saturation".to_owned(),
            keyframe_property: "opacity".to_owned(),
            keyframe_time_seconds: 0.0,
            keyframe_value: 1.0,
            selected_keyframe: None,
            edit_interpolation: "linear".to_owned(),
            edit_bezier: [0.25, 0.1, 0.25, 1.0],
            active_tab: InspectorTab::Effects,
        }
    }
}

/// Media bin state.
#[derive(Clone, Debug, Default)]
pub struct MediaBinState {
    pub import_path: String,
    pub search: String,
    pub relink_paths: BTreeMap<String, String>,
    pub relink_folder: String,
}

/// Caption editor state (bottom Captions tab).
#[derive(Clone, Debug)]
pub struct CaptionEditorState {
    pub selected: Option<CaptionId>,
    pub text: String,
    pub preset: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub new_caption_text: String,
    pub dirty_id: Option<CaptionId>,
}

impl Default for CaptionEditorState {
    fn default() -> Self {
        Self {
            selected: None,
            text: String::new(),
            preset: "clean".to_owned(),
            start_seconds: 0.0,
            end_seconds: 2.0,
            new_caption_text: String::new(),
            dirty_id: None,
        }
    }
}

/// Project lifecycle state (new/open/save/autosave/recovery/recent).
#[derive(Clone, Debug)]
pub struct LifecycleState {
    pub recent: Vec<String>,
    pub config_dir: PathBuf,
    pub saved_revision: u64,
    pub autosave_count: u64,
    pub recovered: bool,
    pub recovery_note: Option<String>,
    pub new_name: String,
    pub new_path: String,
    pub new_width: String,
    pub new_height: String,
    pub new_fps: String,
    pub open_path: String,
    pub export_path: String,
    pub crf: String,
    pub show_new: bool,
    pub show_open: bool,
    pub show_export: bool,
    pub show_quick: bool,
    pub quick_rushes: String,
    pub quick_music: String,
    pub quick_brief: String,
    pub quick_output_dir: String,
    pub quick_scale: String,
}

impl Default for LifecycleState {
    fn default() -> Self {
        Self::new()
    }
}

impl LifecycleState {
    #[must_use]
    pub fn new() -> Self {
        let config_dir = config_dir();
        let recent = load_recent(&config_dir);
        Self {
            recent,
            config_dir,
            saved_revision: 0,
            autosave_count: 0,
            recovered: false,
            recovery_note: None,
            new_name: "New Project".to_owned(),
            new_path: String::new(),
            new_width: "1920".to_owned(),
            new_height: "1080".to_owned(),
            new_fps: "30".to_owned(),
            open_path: String::new(),
            export_path: String::new(),
            crf: "20".to_owned(),
            show_new: false,
            show_open: false,
            show_export: false,
            show_quick: false,
            quick_rushes: String::new(),
            quick_music: String::new(),
            quick_brief: String::new(),
            quick_output_dir: String::new(),
            quick_scale: "0.2".to_owned(),
        }
    }
}

/// Render queue state.
#[derive(Clone, Debug, Default)]
pub struct RenderQueueState {
    pub jobs: Vec<chamfer_agent::RenderJob>,
    pub export_open: bool,
}

/// UI timeline view transform and drag state.
#[derive(Clone, Debug)]
pub struct TimelineView {
    pub px_per_second: f32,
    pub scroll_seconds: f32,
    pub fit_enabled: bool,
    pub snap: bool,
    pub hover_tick: Option<Tick>,
    pub clip_rects: Vec<(ClipId, TrackId, Rect)>,
    pub viewport_width: f32,
    pub drag: Option<TimelineDrag>,
    pub selection_tool: bool,
    /// Timeline ticks of stored scene cuts for video clips.
    pub scene_markers: Vec<i64>,
}

impl Default for TimelineView {
    fn default() -> Self {
        Self::new()
    }
}

impl TimelineView {
    #[must_use]
    pub fn new() -> Self {
        Self {
            px_per_second: 60.0,
            scroll_seconds: 0.0,
            fit_enabled: true,
            snap: true,
            hover_tick: None,
            clip_rects: Vec::new(),
            viewport_width: 800.0,
            drag: None,
            selection_tool: true,
            scene_markers: Vec::new(),
        }
    }
}

/// Active timeline drag.
#[derive(Clone, Debug)]
pub struct TimelineDrag {
    pub clip_id: ClipId,
    pub track_id: TrackId,
    pub mode: DragMode,
    pub origin_start: Tick,
    pub origin_duration: Tick,
    pub press_x: f32,
    pub current_x: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragMode {
    Move,
    TrimIn,
    TrimOut,
}

impl TimelineDrag {
    #[must_use]
    pub fn tick_delta(&self, px_per_second: f32) -> Tick {
        let delta_px = self.current_x - self.press_x;
        editing::secs(f64::from(delta_px) / f64::from(px_per_second.max(1.0)))
    }
}

/// The desktop application: a pure client of the shared engine session.
pub struct ChamferApp {
    pub backend: Option<UiBackend>,
    pub doc: DocumentSnapshot,
    pub events: Option<tokio::sync::broadcast::Receiver<Value>>,
    pub selection: Vec<ClipId>,
    pub selected_track: Option<TrackId>,
    pub playhead: Tick,
    pub preview: PreviewState,
    pub preview_renderer: PreviewRenderer,
    pub timeline: TimelineView,
    pub inspector: InspectorState,
    pub media: MediaBinState,
    pub captions_ui: CaptionEditorState,
    pub activity: ActivityState,
    pub lifecycle: LifecycleState,
    pub render_ui: RenderQueueState,
    pub pulses: BTreeMap<ClipId, u32>,
    pub follow_agent: Option<String>,
    pub conflict: Option<ConflictState>,
    pub last_error: Option<String>,
    pub status: Option<String>,
    pub panel_rects: BTreeMap<&'static str, Rect>,
    pub last_screen_rect: Option<Rect>,
    pub current_tab: BottomTab,
    pub frame_counter: u64,
    pub last_autosaved_revision: u64,
    pub show_help: bool,
    /// Keyboard shortcuts executed (tests/diagnostics).
    pub shortcuts_executed: Vec<String>,
}

impl Default for ChamferApp {
    fn default() -> Self {
        Self::new()
    }
}

impl ChamferApp {
    /// Create an empty app on the start screen.
    #[must_use]
    pub fn new() -> Self {
        Self {
            backend: None,
            doc: DocumentSnapshot::empty(),
            events: None,
            selection: Vec::new(),
            selected_track: None,
            playhead: Tick::ZERO,
            preview: PreviewState::new(),
            preview_renderer: PreviewRenderer::new(),
            timeline: TimelineView::new(),
            inspector: InspectorState::default(),
            media: MediaBinState::default(),
            captions_ui: CaptionEditorState::default(),
            activity: ActivityState::new(),
            lifecycle: LifecycleState::new(),
            render_ui: RenderQueueState::default(),
            pulses: BTreeMap::new(),
            follow_agent: None,
            conflict: None,
            last_error: None,
            status: None,
            panel_rects: BTreeMap::new(),
            last_screen_rect: None,
            current_tab: BottomTab::Activity,
            frame_counter: 0,
            last_autosaved_revision: 0,
            show_help: false,
            shortcuts_executed: Vec::new(),
        }
    }

    /// Open an existing project bundle or create it through the backend.
    #[allow(clippy::too_many_arguments)]
    pub fn open_project(
        &mut self,
        path: &Path,
        name: &str,
        width: u32,
        height: u32,
        frame_rate: FrameRate,
        app_state: Option<chamfer_server::AppState>,
    ) -> Result<(), UiError> {
        let had_journal = path.join("history/journal.json").is_file();
        let (backend, created) = UiBackend::open(
            path,
            name,
            width,
            height,
            frame_rate,
            app_state,
            crate::backend::human_actor(),
        )?;
        self.attach_backend(backend, created, had_journal);
        Ok(())
    }

    /// Attach to an already-open session backend (used by tests and the shell).
    pub fn attach_backend(&mut self, backend: UiBackend, created: bool, had_journal: bool) {
        let path = backend.bundle_path().to_path_buf();
        let bundle_parent = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("export")
            .to_owned();
        self.events = Some(backend.session.events.subscribe());
        self.backend = Some(backend);
        self.selection.clear();
        self.selected_track = None;
        self.playhead = Tick::ZERO;
        self.preview.reset();
        self.preview_renderer.reset();
        self.pulses.clear();
        self.conflict = None;
        self.last_error = None;
        self.activity = ActivityState::new();
        self.refresh_from_bundle();
        let duration = self.doc.project.duration();
        self.preview.clock = PlaybackClock::new();
        self.preview.clock.duration = duration;
        self.preview.clock.seek(Tick::ZERO);
        self.lifecycle.export_path = bundle_parent
            .join(format!("{stem}.mp4"))
            .display()
            .to_string();
        self.lifecycle.saved_revision = self.doc.revision;
        self.last_autosaved_revision = self.doc.revision;
        self.lifecycle.recovered = had_journal;
        if had_journal {
            self.lifecycle.recovery_note =
                Some("Recovered committed edits from the crash journal".to_owned());
            self.activity.push_entry(ActivityEntry {
                revision: Some(self.doc.revision),
                actor: "system".to_owned(),
                action: "recovery".to_owned(),
                intent: None,
                summary: "Recovered committed edits from the crash journal".to_owned(),
                verified: Some(true),
                timestamp_ms: crate::activity::now_ms(),
                job_id: None,
            });
        }
        self.add_recent(&path.display().to_string());
        self.lifecycle.show_new = false;
        self.lifecycle.show_open = false;
        self.lifecycle.show_quick = false;
        self.status = Some(if created {
            format!("Created {}", path.display())
        } else {
            format!("Opened {}", path.display())
        });
        self.refresh_jobs();
        self.publish_human_presence();
    }

    fn add_recent(&mut self, path: &str) {
        self.lifecycle.recent.retain(|entry| entry != path);
        self.lifecycle.recent.insert(0, path.to_owned());
        self.lifecycle.recent.truncate(10);
        save_recent(&self.lifecycle.config_dir, &self.lifecycle.recent);
    }

    /// Open a project from the recent list.
    pub fn open_recent(&mut self, index: usize) -> Result<(), UiError> {
        let Some(path) = self.lifecycle.recent.get(index).cloned() else {
            return Err(UiError::new("not_found", "recent project not found"));
        };
        let app_state = self
            .backend
            .as_ref()
            .and_then(|backend| backend.app_state.clone());
        let (name, width, height, fps) = (String::new(), 1920, 1080, FrameRate::FPS_30);
        self.open_project(Path::new(&path), &name, width, height, fps, app_state)
    }

    /// Re-read the authoritative snapshot from the bundle.
    pub fn refresh_from_bundle(&mut self) {
        let Some(backend) = &self.backend else {
            return;
        };
        self.doc = backend.snapshot();
        self.preview.clock.duration = self.doc.project.duration();
        if self.preview.clock.position > self.doc.project.duration() {
            self.preview.clock.seek(self.doc.project.duration());
        }
        self.playhead = self.preview.clock.position;
        self.prune_selection();
        let mut markers = Vec::new();
        if let Some(sequence) = self.doc.project.sequence() {
            if let Some(backend) = self.backend.clone() {
                let index = backend
                    .session
                    .index
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                for track in sequence
                    .tracks
                    .iter()
                    .filter(|track| track.kind == chamfer_model::TrackKind::Video)
                {
                    for clip in &track.clips {
                        let Some(asset_id) = &clip.asset_id else {
                            continue;
                        };
                        if let Ok(Some(chamfer_index::AnalysisData::Scenes(scenes))) =
                            index.get_typed(asset_id.as_str(), "scenes")
                        {
                            let source_start = clip.source_start.get();
                            let source_end = source_start + clip.duration.get();
                            for cut in scenes.cuts {
                                if cut.at_ticks >= source_start && cut.at_ticks < source_end {
                                    markers.push(clip.start.get() + (cut.at_ticks - source_start));
                                }
                            }
                        }
                    }
                }
            }
        }
        markers.sort_unstable();
        markers.dedup();
        self.timeline.scene_markers = markers;
    }

    fn prune_selection(&mut self) {
        let project = &self.doc.project;
        self.selection
            .retain(|clip_id| project.find_clip(clip_id).is_some());
    }

    /// True when a project is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.backend.is_some()
    }

    /// Selection as slice.
    #[must_use]
    pub fn selection(&self) -> &[ClipId] {
        &self.selection
    }

    /// Single selected clip id (first), if any.
    #[must_use]
    pub fn primary_selection(&self) -> Option<ClipId> {
        self.selection.first().cloned()
    }

    /// Select one clip.
    pub fn select_clip(&mut self, clip_id: ClipId) {
        self.selection = vec![clip_id];
    }

    /// Select a track.
    pub fn select_track(&mut self, track_id: TrackId) {
        self.selected_track = Some(track_id);
    }

    /// Clear the current selection.
    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    /// Submit a typed op batch through the shared command bus.
    pub fn submit(&mut self, intent: &str, ops: Vec<Op>) -> bool {
        let Some(backend) = self.backend.clone() else {
            self.last_error = Some("no project is open".to_owned());
            return false;
        };
        if ops.is_empty() {
            return false;
        }
        let base_revision = self.doc.revision;
        match backend.apply_ops(base_revision, intent, ops) {
            Ok(_value) => {
                self.refresh_from_bundle();
                self.conflict = None;
                self.last_error = None;
                self.status = Some(format!("{intent} — revision {}", self.doc.revision));
                self.autosave_if_needed();
                true
            }
            Err(err) => {
                self.handle_error(err, intent);
                false
            }
        }
    }

    fn handle_error(&mut self, err: UiError, intent: &str) {
        if err.is_conflict() {
            self.conflict = Some(ConflictState {
                message: err.message.clone(),
                expected: err.expected_revision(),
                provided: err.provided_revision(),
                details: err.details.clone(),
                intent: intent.to_owned(),
            });
            self.status = Some("Conflict: reload the latest revision and retry".to_owned());
        } else {
            self.last_error = Some(err.message.clone());
            self.status = Some(format!("Error: {} ({})", err.message, err.code));
        }
    }

    /// Discard the conflict banner and reload the latest snapshot.
    pub fn reload_latest(&mut self) {
        self.refresh_from_bundle();
        self.conflict = None;
        self.last_error = None;
        self.status = Some(format!("Reloaded revision {}", self.doc.revision));
    }

    /// Undo the latest batch.
    pub fn undo(&mut self) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        match backend.undo(Some(self.doc.revision)) {
            Ok(_) => {
                self.refresh_from_bundle();
                self.conflict = None;
                self.status = Some(format!("Undo — revision {}", self.doc.revision));
                self.autosave_if_needed();
                true
            }
            Err(err) => {
                self.handle_error(err, "undo");
                false
            }
        }
    }

    /// Redo the latest undone batch.
    pub fn redo(&mut self) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        match backend.redo() {
            Ok(_) => {
                self.refresh_from_bundle();
                self.conflict = None;
                self.status = Some(format!("Redo — revision {}", self.doc.revision));
                self.autosave_if_needed();
                true
            }
            Err(err) => {
                self.handle_error(err, "redo");
                false
            }
        }
    }

    /// Undo one history batch by revision (used for per-agent undo).
    pub fn undo_batch(&mut self, revision: u64) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        match backend.undo_revision(revision) {
            Ok(_) => {
                self.refresh_from_bundle();
                self.conflict = None;
                self.status = Some(format!(
                    "Undid batch r{revision} — revision {}",
                    self.doc.revision
                ));
                self.autosave_if_needed();
                true
            }
            Err(err) => {
                self.handle_error(err, &format!("undo batch r{revision}"));
                false
            }
        }
    }

    /// Undo the latest applied batch by an agent actor.
    pub fn undo_agent_last(&mut self, actor: &str) -> bool {
        let Some(revision) = self.activity.latest_apply_revision_by(actor) else {
            self.last_error = Some(format!("no applied batch from agent '{actor}'"));
            return false;
        };
        self.undo_batch(revision)
    }

    // ---- Timeline interaction API (shared by widget and tests) ----------

    /// Move a clip (and linked A/V clips) to a new start/track.
    pub fn move_clip(
        &mut self,
        clip_id: &ClipId,
        target_track_id: &TrackId,
        requested_start: Tick,
        overlap: OverlapPolicy,
        snap_threshold_ticks: i64,
    ) -> bool {
        let (start, ops) = editing::move_ops(
            &self.doc.project,
            clip_id,
            target_track_id,
            requested_start,
            overlap,
            self.timeline.snap,
            snap_threshold_ticks,
            self.playhead,
        );
        let _ = start;
        self.submit(&format!("move {clip_id}"), ops)
    }

    /// Trim a clip edge (with linked A/V clips when applicable).
    pub fn trim_clip(
        &mut self,
        clip_id: &ClipId,
        edge: TrimEdge,
        time: Tick,
        ripple: bool,
    ) -> bool {
        let ops = trim_ops(&self.doc.project, clip_id, edge, time, ripple);
        self.submit(&format!("trim {clip_id}"), ops)
    }

    /// Split one clip at an exact tick.
    pub fn split_clip(&mut self, clip_id: &ClipId, at: Tick) -> bool {
        let mut project = self.doc.project.clone();
        let ops = split_ops(&mut project, clip_id, at);
        self.submit(&format!("split {clip_id}"), ops)
    }

    /// Split the selected clips (or all clips under the playhead) at the playhead.
    pub fn split_at_playhead(&mut self) -> bool {
        let at = self.playhead;
        let mut targets: Vec<ClipId> = self
            .selection
            .iter()
            .filter(|clip_id| {
                self.doc
                    .project
                    .find_clip(clip_id)
                    .is_some_and(|(_, clip)| clip.start < at && at < clip.end())
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            if let Some(sequence) = self.doc.project.sequence() {
                for track in &sequence.tracks {
                    for clip in &track.clips {
                        if clip.start < at && at < clip.end() {
                            targets.push(clip.id.clone());
                        }
                    }
                }
            }
        }
        // Avoid splitting linked partners twice: expand each target to linked
        // inside split_ops, so keep only clips not already covered.
        let mut ops = Vec::new();
        let mut project = self.doc.project.clone();
        let mut handled: Vec<ClipId> = Vec::new();
        for clip_id in targets {
            if handled.contains(&clip_id) {
                continue;
            }
            let linked: Vec<ClipId> = editing::linked_clips(&project, &clip_id)
                .into_iter()
                .map(|(_, id)| id)
                .collect();
            let batch = split_ops(&mut project, &clip_id, at);
            handled.push(clip_id);
            handled.extend(linked);
            ops.extend(batch);
        }
        self.submit("split at playhead", ops)
    }

    /// Delete selected clips: ripple (default) or lift.
    pub fn delete_selected(&mut self, ripple: bool) -> bool {
        let selection = self.selection.clone();
        let ops = delete_ops(&self.doc.project, &selection, ripple);
        self.submit("delete clips", ops)
    }

    /// Ripple-trim the selected clip edge to the playhead (Q = in, W = out).
    pub fn ripple_trim_to_playhead(&mut self, edge: TrimEdge) -> bool {
        let Some(clip_id) = self.primary_selection() else {
            return false;
        };
        self.trim_clip(&clip_id, edge, self.playhead, true)
    }

    /// Place a media asset on a track at the playhead.
    pub fn add_asset_at_playhead(&mut self, asset_id: &AssetId, track_id: &TrackId) -> bool {
        let ops = add_media_clip_ops(
            &self.doc.project,
            track_id,
            asset_id,
            self.playhead,
            OverlapPolicy::Reject,
        );
        self.submit(&format!("add {asset_id}"), ops)
    }

    /// Relink a missing asset file. The target must be an existing file; the
    /// project document is never mutated when validation fails.
    pub fn relink_asset(&mut self, asset_id: &AssetId, new_path: &str) -> bool {
        let new_path = new_path.trim();
        if new_path.is_empty() {
            self.last_error = Some("Relink path cannot be empty".to_owned());
            return false;
        }
        if let Some(backend) = &self.backend {
            let resolved = chamfer_audio::resolve_asset_path(new_path, Some(backend.bundle_path()));
            if !resolved.is_file() {
                self.last_error = Some(format!("Relink path '{new_path}' is not an existing file"));
                return false;
            }
        }
        let ops = editing::relink_ops(&self.doc.project, asset_id, new_path);
        if ops.is_empty() {
            return false;
        }
        self.submit(&format!("relink {asset_id}"), ops)
    }

    /// Relink every offline asset found by file name under `folder` in one
    /// atomic, undoable batch. Returns the number of assets relinked.
    pub fn relink_missing_in_folder(&mut self, folder: &str) -> usize {
        let folder = folder.trim();
        if folder.is_empty() {
            self.last_error = Some("Enter a folder containing the moved media".to_owned());
            return 0;
        }
        let Some(backend) = &self.backend else {
            self.last_error = Some("Open a project before relinking media".to_owned());
            return 0;
        };
        let bundle = backend.bundle_path().to_path_buf();
        let search_root = chamfer_agent::permissions::resolve_path(Path::new(folder), &bundle);
        let plan = match chamfer_agent::relink::plan_folder_relink(
            &self.doc.project,
            &bundle,
            &search_root,
            true,
            None,
        ) {
            Ok(plan) => plan,
            Err(err) => {
                self.last_error = Some(err.to_string());
                return 0;
            }
        };
        if plan.resolved.is_empty() {
            self.last_error = Some(format!(
                "No matching media files found under '{}' ({} offline asset(s))",
                search_root.display(),
                plan.unresolved.len()
            ));
            return 0;
        }
        let ops = chamfer_agent::relink::relink_matches_to_ops(&plan.resolved);
        let count = ops.len();
        if !self.submit(&format!("relink {count} missing media"), ops) {
            return 0;
        }
        if plan.unresolved.is_empty() {
            self.status = Some(format!("Relinked {count} media file(s)"));
        } else {
            self.status = Some(format!(
                "Relinked {count} media file(s); {} still offline",
                plan.unresolved.len()
            ));
        }
        count
    }

    /// Toggle a track enabled flag.
    pub fn toggle_track_enabled(&mut self, track_id: &TrackId) -> bool {
        let Some(sequence) = self.doc.project.sequence() else {
            return false;
        };
        let Some(track) = sequence.track(track_id) else {
            return false;
        };
        let ops = track_enabled_ops(&self.doc.project, track_id, !track.enabled);
        self.submit("toggle track", ops)
    }

    /// Set track mute.
    pub fn set_track_muted(&mut self, track_id: &TrackId, muted: bool) -> bool {
        let ops = track_audio_ops(&self.doc.project, track_id, Some(muted), None);
        self.submit("mute track", ops)
    }

    /// Set track solo.
    pub fn set_track_solo(&mut self, track_id: &TrackId, solo: bool) -> bool {
        let ops = track_audio_ops(&self.doc.project, track_id, None, Some(solo));
        self.submit("solo track", ops)
    }

    // ---- Inspector / caption editing -------------------------------------

    pub fn add_effect(&mut self, clip_id: &ClipId, kind: &str) -> bool {
        let ops = add_effect_ops(&self.doc.project, clip_id, kind);
        self.submit(&format!("add effect {kind}"), ops)
    }

    pub fn remove_effect(&mut self, clip_id: &ClipId, effect_id: &EffectId) -> bool {
        let ops = remove_effect_ops(&self.doc.project, clip_id, effect_id);
        self.submit("remove effect", ops)
    }

    pub fn set_effect_param(
        &mut self,
        clip_id: &ClipId,
        effect_id: &EffectId,
        key: &str,
        value: Value,
    ) -> bool {
        let ops = set_effect_param_ops(&self.doc.project, clip_id, effect_id, key, value);
        self.submit("set effect param", ops)
    }

    pub fn set_effect_params(
        &mut self,
        clip_id: &ClipId,
        effect_id: &EffectId,
        updates: &[(&str, Value)],
    ) -> bool {
        let ops = set_effect_params_ops(&self.doc.project, clip_id, effect_id, updates);
        self.submit("set effect params", ops)
    }

    pub fn add_keyframe(
        &mut self,
        clip_id: &ClipId,
        property: &str,
        local_time: Tick,
        value: f64,
    ) -> bool {
        let ops = add_keyframe_ops(&self.doc.project, clip_id, property, local_time, value);
        self.submit("add keyframe", ops)
    }

    pub fn remove_keyframe(&mut self, clip_id: &ClipId, keyframe_id: &KeyframeId) -> bool {
        let ops = remove_keyframe_ops(&self.doc.project, clip_id, keyframe_id);
        self.submit("remove keyframe", ops)
    }

    /// Update a keyframe from the curve editor (value, time, interpolation,
    /// bezier handles).
    pub fn update_keyframe(
        &mut self,
        clip_id: &ClipId,
        keyframe_id: &KeyframeId,
        value: f64,
        local_time: Tick,
        interpolation: &str,
        bezier: [f64; 4],
    ) -> bool {
        let ops = update_keyframe_ops(
            &self.doc.project,
            clip_id,
            keyframe_id,
            value,
            local_time,
            interpolation,
            Some(bezier),
        );
        self.submit("edit keyframe curve", ops)
    }

    pub fn add_caption(&mut self, text: &str, start: Tick, end: Tick) -> bool {
        let ops = add_caption_ops(&self.doc.project, text, start, end);
        self.submit("add caption", ops)
    }

    pub fn update_caption(
        &mut self,
        caption_id: &CaptionId,
        text: &str,
        start: Tick,
        end: Tick,
        style_updates: &[(&str, Value)],
    ) -> bool {
        let ops = update_caption_ops(
            &self.doc.project,
            caption_id,
            text,
            start,
            end,
            style_updates,
        );
        self.submit("update caption", ops)
    }

    pub fn remove_caption(&mut self, caption_id: &CaptionId) -> bool {
        let ops = remove_caption_ops(&self.doc.project, caption_id);
        self.submit("remove caption", ops)
    }

    // ---- Live collaboration ---------------------------------------------

    /// Drain live events from the shared session and apply them to UI state.
    pub fn pump_events(&mut self) -> usize {
        let mut events: Vec<Value> = Vec::new();
        let mut closed = false;
        if let Some(receiver) = self.events.as_mut() {
            loop {
                match receiver.try_recv() {
                    Ok(event) => events.push(event),
                    Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                        closed = true;
                        break;
                    }
                }
            }
        }
        if closed {
            self.events = None;
        }
        let mut processed = 0usize;
        let mut changed_revisions: Vec<u64> = Vec::new();
        let mut job_changed = false;
        let human = self
            .backend
            .as_ref()
            .map(|backend| backend.human.name.clone())
            .unwrap_or_else(|| "human".to_owned());
        let follow = self.follow_agent.clone();
        let mut pulse_summaries: Vec<String> = Vec::new();

        for event in &events {
            processed += 1;
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            let actor = event
                .get("actor")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if kind == "ops" && actor != human {
                let summary = event
                    .get("summary")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .unwrap_or_default();
                pulse_summaries.push(summary);
            }
            if let Some(revision) = self.activity.handle_event(event, &human, follow.as_deref()) {
                changed_revisions.push(revision);
            }
            if kind == "job" {
                job_changed = true;
            }
            if kind == "presence" {
                if let Some(target) = follow.as_deref() {
                    let presence_actor = event
                        .pointer("/presence/actor")
                        .and_then(Value::as_str)
                        .or(Some(actor.as_str()));
                    if presence_actor == Some(target) {
                        if let Some(entry) = self.activity.presence.get(target) {
                            self.seek(Tick(entry.playhead_ticks));
                        }
                    }
                }
            }
            if kind == "ops" && follow.as_deref() == Some(actor.as_str()) {
                if let Some(entry) = self.activity.presence.get(&actor) {
                    self.seek(Tick(entry.playhead_ticks));
                }
            }
        }
        let latest = self
            .backend
            .as_ref()
            .map_or(self.doc.revision, |backend| backend.session.revision());
        if latest != self.doc.revision || !changed_revisions.is_empty() {
            self.refresh_from_bundle();
        }
        if !pulse_summaries.is_empty() {
            // Pulse clip ids mentioned by agent ops, including clips that the
            // same batch just created (so resolve ids against the new snapshot).
            let clip_ids: Vec<String> = self
                .doc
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
                .unwrap_or_default();
            for summary in &pulse_summaries {
                for clip_id in clips_mentioned(summary, &clip_ids) {
                    self.pulses.insert(ClipId::new(clip_id), 30);
                }
            }
        }
        if job_changed {
            self.refresh_jobs();
        }
        processed
    }

    /// Follow an agent's playhead and edits (`None` stops following).
    pub fn set_follow_agent(&mut self, agent: Option<String>) {
        self.follow_agent = agent;
    }

    /// Approve a suggested proposal by applying its ops through the bus.
    pub fn approve_proposal(&mut self, proposal_id: &str) -> bool {
        let Some(proposal) = self
            .activity
            .proposals
            .iter()
            .find(|proposal| proposal.id == proposal_id)
            .cloned()
        else {
            self.last_error = Some(format!("proposal '{proposal_id}' not found"));
            return false;
        };
        if proposal.base_revision != self.doc.revision {
            let expected = self.doc.revision;
            let provided = proposal.base_revision;
            self.conflict = Some(ConflictState {
                message: format!("stale base_revision: provided {provided}, expected {expected}"),
                expected: Some(expected),
                provided: Some(provided),
                details: serde_json::json!({
                    "expected": expected,
                    "provided": provided,
                    "proposal_id": proposal.id
                }),
                intent: format!("approve {}", proposal.id),
            });
            return false;
        }
        let mut revision = self.doc.revision;
        let mut all_ok = true;
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        for batch in &proposal.batches {
            match backend.apply_ops(
                revision,
                &proposal
                    .intent
                    .clone()
                    .unwrap_or_else(|| format!("approve {}", proposal.id)),
                batch.clone(),
            ) {
                Ok(value) => {
                    revision = value
                        .get("revision")
                        .and_then(Value::as_u64)
                        .unwrap_or(revision + 1);
                }
                Err(err) => {
                    self.handle_error(err, &format!("approve {}", proposal.id));
                    all_ok = false;
                    break;
                }
            }
        }
        if all_ok {
            self.activity.remove_proposal(proposal_id);
            self.refresh_from_bundle();
            self.status = Some(format!(
                "Approved {} — revision {}",
                proposal.id, self.doc.revision
            ));
            self.autosave_if_needed();
        }
        all_ok
    }

    /// Reject a suggested proposal without changing the document.
    pub fn reject_proposal(&mut self, proposal_id: &str) {
        self.activity.remove_proposal(proposal_id);
        self.status = Some(format!("Rejected {proposal_id}"));
    }

    /// Revoke an agent (admin kill switch) through the embedded server.
    pub fn revoke_agent(&mut self, name: &str) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        match backend.revoke_actor(name) {
            Ok(true) => {
                self.status = Some(format!("Revoked agent '{name}'"));
                true
            }
            Ok(false) => {
                self.last_error = Some(format!("agent '{name}' not found"));
                false
            }
            Err(err) => {
                self.last_error = Some(err.message);
                false
            }
        }
    }

    /// Publish the human playhead/selection for other clients.
    pub fn publish_human_presence(&self) {
        let Some(backend) = &self.backend else {
            return;
        };
        let selection: Vec<String> = self.selection.iter().map(ToString::to_string).collect();
        let _ = backend.session.update_presence(
            &backend.human.name,
            backend.human.mode,
            Some(self.playhead.get()),
            Some(selection),
        );
    }

    /// True when `clip_id` is pulsing from an agent edit.
    #[must_use]
    pub fn clip_is_pulsing(&self, clip_id: &ClipId) -> bool {
        self.pulses.get(clip_id).is_some_and(|frames| *frames > 0)
    }

    /// Run a live agent action and pump events (helper for tests/demos).
    pub fn sync_now(&mut self) -> usize {
        let processed = self.pump_events();
        self.refresh_from_bundle();
        processed
    }

    // ---- Playback / transport -------------------------------------------

    /// Seek the playhead and audio clock.
    pub fn seek(&mut self, tick: Tick) {
        let duration = self.doc.project.duration();
        let clamped = if tick < Tick::ZERO {
            Tick::ZERO
        } else if duration > Tick::ZERO && tick > duration {
            duration
        } else {
            tick
        };
        self.preview.clock.duration = duration;
        self.preview.clock.seek(clamped);
        self.playhead = self.preview.clock.position;
        self.publish_human_presence();
    }

    /// Play/pause toggle.
    pub fn toggle_play(&mut self) {
        self.preview.clock.duration = self.doc.project.duration();
        self.preview.clock.toggle();
    }

    /// J key.
    pub fn shuttle_reverse(&mut self) {
        self.preview.clock.duration = self.doc.project.duration();
        self.preview.clock.shuttle_reverse();
    }

    /// L key.
    pub fn shuttle_forward(&mut self) {
        self.preview.clock.duration = self.doc.project.duration();
        self.preview.clock.shuttle_forward();
    }

    /// K key.
    pub fn shuttle_pause(&mut self) {
        self.preview.clock.shuttle_pause();
    }

    /// Advance playback by a wall-clock delta (UI boundary only).
    pub fn advance_playback(&mut self, delta_seconds: f64) {
        let tick = self.preview.clock.advance(delta_seconds);
        if tick != self.playhead {
            self.playhead = tick;
            self.publish_human_presence();
        }
    }

    /// Step by whole frames.
    pub fn step_frames(&mut self, frames: i64) {
        let rate = self
            .doc
            .project
            .sequence()
            .map_or(FrameRate::FPS_30, |sequence| sequence.frame_rate);
        let frame_ticks = crate::preview::frame_ticks(rate);
        self.preview.clock.duration = self.doc.project.duration();
        self.preview.clock.step_frames(frames, frame_ticks);
        self.playhead = self.preview.clock.position;
        self.publish_human_presence();
    }

    /// Mark in/out loop range from the current playhead.
    pub fn mark_loop(&mut self) {
        let duration = self.doc.project.duration();
        if let Some((start, _end)) = self.preview.clock.loop_range {
            let end = self.playhead;
            if end > start {
                self.preview.clock.set_loop_range(start, end.min(duration));
            } else if start > self.playhead {
                self.preview.clock.set_loop_range(self.playhead, start);
            } else {
                self.preview.clock.loop_range = Some((start, start));
                self.preview.clock.loop_enabled = false;
            }
        } else {
            self.preview.clock.loop_range = Some((self.playhead, self.playhead));
            self.preview.clock.loop_enabled = false;
        }
    }

    /// Toggle safe-area guides.
    pub fn toggle_safe_areas(&mut self) {
        self.preview.show_safe_areas = !self.preview.show_safe_areas;
    }

    /// Toggle before/after compare.
    pub fn toggle_compare(&mut self) {
        self.preview.compare = !self.preview.compare;
    }

    /// Toggle proxy/original preview quality.
    pub fn toggle_proxy_quality(&mut self) {
        self.preview.use_proxy = !self.preview.use_proxy;
        self.preview.rendered_key = None;
    }

    // ---- Render queue / export -------------------------------------------

    /// Refresh the durable job list from the session job store.
    pub fn refresh_jobs(&mut self) {
        if let Some(backend) = &self.backend {
            self.render_ui.jobs = backend.jobs();
        }
    }

    /// Start an export job through `render_start`.
    pub fn start_export(&mut self, output: Option<&str>) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        let output = output
            .map(str::to_owned)
            .unwrap_or_else(|| self.lifecycle.export_path.clone());
        if output.trim().is_empty() {
            self.last_error = Some("export output path is empty".to_owned());
            return false;
        }
        let range = self
            .preview
            .clock
            .loop_range
            .filter(|(start, end)| end > start)
            .map(|(start, end)| (start.get(), end.get()));
        let (start, end) = match range {
            Some((start, end)) => (Some(start), Some(end)),
            None => (None, None),
        };
        let mut args = serde_json::json!({"output": output});
        if let (Some(start), Some(end)) = (start, end) {
            args["start_ticks"] = serde_json::json!(start);
            args["end_ticks"] = serde_json::json!(end);
        }
        if let Ok(crf) = self.lifecycle.crf.trim().parse::<u64>() {
            args["crf"] = serde_json::json!(crf);
        }
        let _ = &backend;
        match backend.call("render_start", args) {
            Ok(value) => {
                self.last_error = None;
                self.lifecycle.export_path = output;
                self.status = Some(format!(
                    "Export queued: {}",
                    value.get("job_id").and_then(Value::as_str).unwrap_or("job")
                ));
                self.refresh_jobs();
                self.current_tab = BottomTab::RenderQueue;
                true
            }
            Err(err) => {
                self.handle_error(err, "render_start");
                false
            }
        }
    }

    /// Run the one-command quick workflow from the Quick dialog fields and open
    /// the resulting vertical project bundle (M6-14).
    pub fn run_quick(&mut self) -> bool {
        let rushes = self.lifecycle.quick_rushes.trim().to_owned();
        if rushes.is_empty() {
            self.last_error = Some("Enter a rushes folder for Quick".to_owned());
            self.status = Some("Quick failed: rushes folder is empty".to_owned());
            return false;
        }
        let mut options = chamfer_agent::QuickOptions::new(&rushes);
        let music = self.lifecycle.quick_music.trim();
        if !music.is_empty() {
            options.music = Some(PathBuf::from(music));
        }
        let brief = self.lifecycle.quick_brief.trim();
        if !brief.is_empty() {
            options.brief = Some(brief.to_owned());
        }
        let output_dir = self.lifecycle.quick_output_dir.trim();
        if !output_dir.is_empty() {
            options.output_dir = Some(PathBuf::from(output_dir));
        }
        if let Ok(scale) = self.lifecycle.quick_scale.trim().parse::<f64>() {
            options.scale = scale;
        }
        let actor = self
            .backend
            .as_ref()
            .map(|backend| backend.human.clone())
            .unwrap_or_else(crate::backend::human_actor);
        let report = match chamfer_agent::run_quick(&options, &actor) {
            Ok(report) => report,
            Err(err) => {
                self.last_error = Some(format!("{}: {}", err.code, err.message));
                self.status = Some(format!("Quick failed: {}", err.message));
                return false;
            }
        };
        let bundle = report["project"]["bundle"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let vertical = report["outputs"]["vertical"]["path"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let variants = report["outputs"]["variants"].as_array().map_or(0, Vec::len);
        let app_state = self
            .backend
            .as_ref()
            .and_then(|backend| backend.app_state.clone());
        if let Err(err) = self.open_project(
            Path::new(&bundle),
            "",
            1920,
            1080,
            FrameRate::FPS_30,
            app_state,
        ) {
            self.last_error = Some(format!("{}: {}", err.code, err.message));
            self.status = Some(format!("Quick opened bundle failed: {}", err.message));
            return false;
        }
        self.last_error = None;
        self.lifecycle.show_quick = false;
        self.status = Some(format!(
            "Quick short complete: {} (+{variants} variant(s))",
            vertical
        ));
        self.current_tab = BottomTab::RenderQueue;
        true
    }

    /// Cancel a render job.
    pub fn cancel_job(&mut self, job_id: &str) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        match backend.job_cancel(job_id) {
            Ok(_) => {
                self.refresh_jobs();
                true
            }
            Err(err) => {
                self.handle_error(err, "job_cancel");
                false
            }
        }
    }

    /// Jobs currently running/queued.
    #[must_use]
    pub fn active_jobs(&self) -> usize {
        self.render_ui
            .jobs
            .iter()
            .filter(|job| matches!(job.status, JobStatus::Queued | JobStatus::Running))
            .count()
    }

    // ---- Project lifecycle -----------------------------------------------

    /// Save the autosave snapshot (every committed batch is already durable).
    pub fn save(&mut self) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        match backend.save() {
            Ok(()) => {
                self.lifecycle.saved_revision = self.doc.revision;
                self.lifecycle.autosave_count += 1;
                self.status = Some(format!("Saved revision {}", self.doc.revision));
                true
            }
            Err(err) => {
                self.last_error = Some(err.message);
                false
            }
        }
    }

    /// Write the autosave snapshot when the revision changed.
    pub fn autosave_if_needed(&mut self) {
        if self.backend.is_none() {
            return;
        }
        if self.last_autosaved_revision != self.doc.revision {
            let Some(backend) = self.backend.clone() else {
                return;
            };
            if backend.save().is_ok() {
                self.last_autosaved_revision = self.doc.revision;
                self.lifecycle.autosave_count += 1;
            }
        }
    }

    /// Parse and run a global keyboard shortcut if pressed this frame.
    pub fn handle_shortcuts(&mut self, ctx: &Context) {
        if self.backend.is_none() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let (keys, modifiers) = ctx.input(|input| {
            let mut pressed = Vec::new();
            for key in [
                Key::Space,
                Key::J,
                Key::K,
                Key::L,
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::S,
                Key::Q,
                Key::W,
                Key::V,
                Key::Delete,
                Key::Backspace,
                Key::Z,
                Key::Y,
                Key::I,
                Key::O,
            ] {
                if input.key_pressed(key) {
                    pressed.push(key);
                }
            }
            (pressed, input.modifiers)
        });
        for key in keys {
            let name = self.apply_shortcut(key, modifiers);
            if let Some(name) = name {
                self.shortcuts_executed.push(name);
            }
        }
    }

    fn apply_shortcut(&mut self, key: Key, modifiers: Modifiers) -> Option<String> {
        match key {
            Key::Space => {
                self.toggle_play();
                Some("space:play_pause".to_owned())
            }
            Key::J => {
                self.shuttle_reverse();
                Some("j:shuttle_reverse".to_owned())
            }
            Key::K => {
                self.shuttle_pause();
                Some("k:pause".to_owned())
            }
            Key::L => {
                self.shuttle_forward();
                Some("l:shuttle_forward".to_owned())
            }
            Key::ArrowLeft => {
                self.step_frames(if modifiers.shift { -10 } else { -1 });
                Some("left:frame_step".to_owned())
            }
            Key::ArrowRight => {
                self.step_frames(if modifiers.shift { 10 } else { 1 });
                Some("right:frame_step".to_owned())
            }
            Key::S => {
                self.split_at_playhead();
                Some("s:split".to_owned())
            }
            Key::Q => {
                self.ripple_trim_to_playhead(TrimEdge::In);
                Some("q:ripple_trim_in".to_owned())
            }
            Key::W => {
                self.ripple_trim_to_playhead(TrimEdge::Out);
                Some("w:ripple_trim_out".to_owned())
            }
            Key::V => {
                self.timeline.selection_tool = true;
                Some("v:selection".to_owned())
            }
            Key::Delete | Key::Backspace => {
                if !self.selection.is_empty() {
                    self.delete_selected(true);
                    Some("delete:ripple_delete".to_owned())
                } else {
                    None
                }
            }
            Key::Z => {
                if modifiers.command || modifiers.ctrl {
                    if modifiers.shift {
                        self.redo();
                        Some("ctrl+shift+z:redo".to_owned())
                    } else {
                        self.undo();
                        Some("ctrl+z:undo".to_owned())
                    }
                } else {
                    None
                }
            }
            Key::Y => {
                if modifiers.command || modifiers.ctrl {
                    self.redo();
                    Some("ctrl+y:redo".to_owned())
                } else {
                    None
                }
            }
            Key::I | Key::O => {
                self.mark_loop();
                Some(format!("{key:?}:mark_loop").to_ascii_lowercase())
            }
            _ => None,
        }
    }

    /// Handle Ctrl+S / Ctrl+E from the UI frame.
    pub fn handle_file_shortcuts(&mut self, ctx: &Context) {
        if self.backend.is_none() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let (save, export) = ctx.input(|input| {
            (
                (input.modifiers.command || input.modifiers.ctrl) && input.key_pressed(Key::S),
                (input.modifiers.command || input.modifiers.ctrl) && input.key_pressed(Key::E),
            )
        });
        if save {
            self.save();
            self.shortcuts_executed.push("ctrl+s:save".to_owned());
        }
        if export {
            self.lifecycle.show_export = true;
            self.shortcuts_executed.push("ctrl+e:export".to_owned());
        }
    }

    /// Render the preview frame if the snapshot/time/quality changed.
    pub(crate) fn ensure_preview_frame(&mut self, ctx: &Context) {
        let Some(sequence) = self.doc.project.sequence().cloned() else {
            return;
        };
        let duration = self.doc.project.duration();
        let time = if duration > Tick::ZERO {
            self.playhead.min(duration)
        } else {
            self.playhead
        };
        let key = (
            self.doc.revision,
            time,
            self.preview.use_proxy,
            self.preview.compare,
        );
        if self.preview.rendered_key == Some(key) {
            return;
        }
        let base_dir = self
            .backend
            .as_ref()
            .map(|backend| backend.bundle_path().to_path_buf());
        let project = self.doc.project.clone();
        let proxy = self.preview.use_proxy;
        let compare = self.preview.compare;
        let started = Instant::now();
        let outcome = self.preview_renderer.render(
            &project,
            &sequence,
            time,
            proxy,
            compare,
            base_dir.as_deref(),
        );
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        match outcome {
            Ok((frame, before)) => {
                let texture = upload_frame(ctx, &frame, before.as_ref());
                self.preview.texture = Some(texture);
                self.preview.frame_size = (frame.width, frame.height);
                self.preview.render_ms = elapsed_ms;
                self.preview.scrub_ms = elapsed_ms;
                self.preview.render_count += 1;
                self.preview.rendered_key = Some(key);
                self.preview.last_error = None;
            }
            Err(err) => {
                self.preview.last_error = Some(err);
                self.preview.texture = None;
                self.preview.rendered_key = Some(key);
            }
        }
    }

    /// Run one UI frame. This is the single entry point used by both eframe
    /// and the headless test harness.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.frame_counter += 1;
        self.pump_events();
        let dt = ctx.input(|input| f64::from(input.stable_dt.min(0.1)));
        self.advance_playback(dt);
        for frames in self.pulses.values_mut() {
            *frames = frames.saturating_sub(1);
        }
        self.handle_shortcuts(&ctx);
        self.handle_file_shortcuts(&ctx);

        let screen = ui.max_rect();
        self.last_screen_rect = Some(screen);
        self.panel_rects.clear();

        crate::panels::top_bar(self, ui);
        crate::panels::status_banner(self, ui);
        crate::panels::bottom_tabs(self, ui);
        crate::timeline::timeline_panel(self, ui);
        crate::panels::media_panel(self, ui);
        crate::panels::inspector_panel(self, ui);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(theme::PANEL_PADDING),
            )
            .show(ui, |ui| {
                self.panel_rects.insert("preview", ui.max_rect());
                if self.is_open() {
                    self.ensure_preview_frame(ui.ctx());
                    crate::panels::preview_panel(self, ui);
                } else {
                    crate::panels::start_screen(self, ui);
                }
            });
        crate::panels::dialogs(self, &ctx);
        self.autosave_if_needed();
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}

/// Resolve the configuration directory for recent projects.
#[must_use]
pub fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CHAMFER_CONFIG_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("Chamfer");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".chamfer");
        }
    }
    std::env::temp_dir().join("chamfer-config")
}

/// Load recent project paths from `recent.json`.
#[must_use]
pub fn load_recent(config_dir: &Path) -> Vec<String> {
    let path = config_dir.join("recent.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(&text).unwrap_or_default()
}

/// Persist recent project paths to `recent.json` (best effort).
pub fn save_recent(config_dir: &Path, recent: &[String]) {
    let _ = std::fs::create_dir_all(config_dir);
    if let Ok(json) = serde_json::to_string_pretty(recent) {
        let tmp = config_dir.join("recent.json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, config_dir.join("recent.json"));
        }
    }
}

/// Create a project from the new-project dialog fields.
pub fn parse_new_project_fields(
    width: &str,
    height: &str,
    fps: &str,
) -> Result<(u32, u32, FrameRate), UiError> {
    let width: u32 = width
        .trim()
        .parse()
        .map_err(|_| UiError::new("invalid_request", "width must be a positive integer"))?;
    let height: u32 = height
        .trim()
        .parse()
        .map_err(|_| UiError::new("invalid_request", "height must be a positive integer"))?;
    if width == 0 || height == 0 {
        return Err(UiError::new(
            "invalid_request",
            "width and height must be positive",
        ));
    }
    let fps: FrameRate = fps
        .trim()
        .parse()
        .map_err(|_| UiError::new("invalid_request", "fps must be a number or fraction"))?;
    Ok((width, height, fps))
}

/// Convenience: profile a closure and return milliseconds.
#[must_use]
pub fn profile_ms<T, F: FnOnce() -> T>(work: F) -> (T, f64) {
    timed_render(work)
}

/// Format the current playhead as timecode for the top bar/preview.
#[must_use]
pub fn playhead_label(tick: Tick, rate: FrameRate) -> String {
    format_tick(tick, rate.as_f64())
}

/// The Proposal type re-exported for panels/tests.
pub use crate::activity::Proposal as UiProposal;
pub type PendingProposal = crate::activity::Proposal;
