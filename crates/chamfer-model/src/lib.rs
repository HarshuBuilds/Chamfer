//! Typed, serializable document model for Chamfer.
//!
//! The model is plain data: every entity derives serde and JSON Schema and can
//! be validated with [`Project::validate`]. Time is stored only as
//! [`chamfer_time::Tick`] and rational [`chamfer_time::FrameRate`] values.

use chamfer_time::{FrameRate, SampleRate, Tick, TimeRange};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Deref;
use thiserror::Error;

/// Current model schema version.
///
/// Version 2 adds track transitions, track effects, and track mute/solo flags.
/// Version 3 adds brand kit metadata, review notes, future-build rules,
/// per-clip regeneration locks, and the reference/taste profile. All new
/// fields have serde defaults, so version 2 documents load and migrate.
pub const MODEL_SCHEMA_VERSION: u32 = 3;

/// Free-form parameter map for effects, captions, and metadata.
pub type Params = BTreeMap<String, serde_json::Value>;

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Debug,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
            JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            #[must_use]
            pub fn is_empty(&self) -> bool {
                self.0.is_empty()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Deref for $name {
            type Target = str;

            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }
    };
}

define_id!(
    /// Stable identifier for a project.
    ProjectId
);
define_id!(
    /// Stable identifier for a media asset.
    AssetId
);
define_id!(
    /// Stable identifier for a sequence.
    SequenceId
);
define_id!(
    /// Stable identifier for a track.
    TrackId
);
define_id!(
    /// Stable identifier for a clip.
    ClipId
);
define_id!(
    /// Stable identifier for a clip effect.
    EffectId
);
define_id!(
    /// Stable identifier for a keyframe.
    KeyframeId
);
define_id!(
    /// Stable identifier for a caption.
    CaptionId
);
define_id!(
    /// Stable identifier for a track transition.
    TransitionId
);
define_id!(
    /// Stable identifier for a review note.
    ReviewNoteId
);
define_id!(
    /// Stable identifier for a future-build rule.
    FutureRuleId
);
define_id!(
    /// Stable identifier for a reference item in the taste profile.
    ReferenceId
);

/// Errors from model validation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    #[error("unsupported model schema version {found} (expected {expected})")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },
    #[error("project name must not be empty")]
    EmptyProjectName,
    #[error("duplicate sequence id '{0}'")]
    DuplicateSequenceId(SequenceId),
    #[error("duplicate asset id '{0}'")]
    DuplicateAssetId(AssetId),
    #[error("duplicate caption id '{0}'")]
    DuplicateCaptionId(CaptionId),
    #[error("duplicate transition id '{0}' on track '{1}'")]
    DuplicateTransitionId(TransitionId, TrackId),
    #[error("transition '{0}' on track '{1}' has invalid timing or kind: {2}")]
    InvalidTransition(TransitionId, TrackId, String),
    #[error("duplicate track effect id '{0}' on track '{1}'")]
    DuplicateTrackEffectId(EffectId, TrackId),
    #[error("duplicate track id '{0}' in sequence '{1}'")]
    DuplicateTrackId(TrackId, SequenceId),
    #[error("duplicate clip id '{0}' on track '{1}'")]
    DuplicateClipId(ClipId, TrackId),
    #[error("duplicate effect id '{0}' on clip '{1}'")]
    DuplicateEffectId(EffectId, ClipId),
    #[error("duplicate keyframe id '{0}' on clip '{1}'")]
    DuplicateKeyframeId(KeyframeId, ClipId),
    #[error("empty id for {0}")]
    EmptyId(&'static str),
    #[error("empty name for {0} '{1}'")]
    EmptyName(&'static str, String),
    #[error("clip '{0}' has non-positive duration {1}")]
    InvalidClipDuration(ClipId, i64),
    #[error("clip '{0}' starts at negative tick {1}")]
    NegativeClipStart(ClipId, i64),
    #[error("clip '{0}' has negative source start {1}")]
    NegativeSourceStart(ClipId, i64),
    #[error("clip '{0}' references unknown asset '{1}'")]
    UnknownAsset(ClipId, AssetId),
    #[error("clips '{first}' and '{second}' overlap on track '{track}'")]
    OverlappingClips {
        track: TrackId,
        first: ClipId,
        second: ClipId,
    },
    #[error("keyframe '{keyframe}' on clip '{clip}' has negative time {time}")]
    NegativeKeyframeTime {
        clip: ClipId,
        keyframe: KeyframeId,
        time: i64,
    },
    #[error("keyframe '{keyframe}' on clip '{clip}' is past clip duration {duration}")]
    KeyframeOutOfRange {
        clip: ClipId,
        keyframe: KeyframeId,
        duration: i64,
    },
    #[error("caption '{0}' has non-positive duration")]
    InvalidCaptionRange(CaptionId),
    #[error("asset '{0}' has negative duration")]
    NegativeAssetDuration(AssetId),
    #[error("invalid brand kit: {0}")]
    InvalidBrandKit(String),
    #[error("duplicate review note id '{0}'")]
    DuplicateReviewNoteId(ReviewNoteId),
    #[error("duplicate future rule id '{0}'")]
    DuplicateFutureRuleId(FutureRuleId),
    #[error("duplicate reference id '{0}'")]
    DuplicateReferenceId(ReferenceId),
    #[error("reference '{0}' has invalid rating {1} (expected 1 to 5)")]
    InvalidReferenceRating(ReferenceId, u8),
    #[error("empty text for {0} '{1}'")]
    EmptyText(&'static str, String),
    #[error("schema serialization failed: {0}")]
    Schema(String),
}

/// Media kind stored on an asset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Video,
    Audio,
    Image,
    #[default]
    Unknown,
}

/// A media asset referenced by clips. Paths are stored as strings so the bundle
/// stays portable; media stays on disk (local-first).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Asset {
    pub id: AssetId,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub kind: AssetKind,
    #[serde(default)]
    pub duration: Tick,
    #[serde(default)]
    pub frame_rate: Option<FrameRate>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub sample_rate: Option<SampleRate>,
    #[serde(default)]
    pub channels: Option<u16>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

impl Asset {
    #[must_use]
    pub fn new(id: AssetId, name: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            path: path.into(),
            kind: AssetKind::Unknown,
            duration: Tick::ZERO,
            frame_rate: None,
            width: None,
            height: None,
            sample_rate: None,
            channels: None,
            size_bytes: None,
        }
    }
}

/// Track kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    #[default]
    Video,
    Audio,
    Caption,
}

/// Parameter interpolation mode for keyframes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    #[default]
    Linear,
    Hold,
    Ease,
    Bezier,
}

/// A keyframe on a clip property. `time` is relative to the clip start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Keyframe {
    pub id: KeyframeId,
    pub property: String,
    pub time: Tick,
    pub value: f64,
    #[serde(default)]
    pub interpolation: Interpolation,
    #[serde(default)]
    pub bezier: Option<[f64; 4]>,
}

impl Keyframe {
    #[must_use]
    pub fn new(id: KeyframeId, property: impl Into<String>, time: Tick, value: f64) -> Self {
        Self {
            id,
            property: property.into(),
            time,
            value,
            interpolation: Interpolation::Linear,
            bezier: None,
        }
    }
}

/// A typed effect instance attached to a clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Effect {
    pub id: EffectId,
    pub kind: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub params: Params,
}

fn default_true() -> bool {
    true
}

impl Effect {
    #[must_use]
    pub fn new(id: EffectId, kind: impl Into<String>) -> Self {
        Self {
            id,
            kind: kind.into(),
            enabled: true,
            params: Params::new(),
        }
    }
}

/// A transition at an edit point on a track.
///
/// `at` is the timeline tick at the cut point. `duration` is the total length of
/// the transition, shared evenly across the two sides of the cut using clip
/// handles (source material before/after the cut).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Transition {
    pub id: TransitionId,
    /// Transition kind: `crossfade`, `dip_to_black`, `dip_to_white`, `wipe`,
    /// `slide`, or `zoom`.
    pub kind: String,
    pub at: Tick,
    pub duration: Tick,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub params: Params,
}

impl Transition {
    #[must_use]
    pub fn new(id: TransitionId, kind: impl Into<String>, at: Tick, duration: Tick) -> Self {
        Self {
            id,
            kind: kind.into(),
            at,
            duration,
            enabled: true,
            params: Params::new(),
        }
    }

    /// Timeline range covered by the transition.
    #[must_use]
    pub fn range(&self) -> TimeRange {
        let half = Tick(self.duration.0 / 2);
        TimeRange {
            start: self.at.saturating_sub(half),
            end: self.at.saturating_add(Tick(self.duration.0 - half.0)),
        }
    }
}

/// A clip placed on a track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Clip {
    pub id: ClipId,
    pub name: String,
    #[serde(default)]
    pub asset_id: Option<AssetId>,
    pub start: Tick,
    pub duration: Tick,
    #[serde(default)]
    pub source_start: Tick,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub keyframes: Vec<Keyframe>,
    /// When true, automatic/agent recipes must not regenerate this clip.
    #[serde(default)]
    pub regen_locked: bool,
}

impl Clip {
    #[must_use]
    pub fn new(id: ClipId, name: impl Into<String>, start: Tick, duration: Tick) -> Self {
        Self {
            id,
            name: name.into(),
            asset_id: None,
            start,
            duration,
            source_start: Tick::ZERO,
            effects: Vec::new(),
            keyframes: Vec::new(),
            regen_locked: false,
        }
    }

    /// Timeline range occupied by the clip.
    #[must_use]
    pub fn timeline_range(&self) -> TimeRange {
        TimeRange {
            start: self.start,
            end: self.start.saturating_add(self.duration),
        }
    }

    /// Range in the source media corresponding to this clip.
    #[must_use]
    pub fn source_range(&self) -> TimeRange {
        TimeRange {
            start: self.source_start,
            end: self.source_start.saturating_add(self.duration),
        }
    }

    /// End tick on the timeline.
    #[must_use]
    pub fn end(&self) -> Tick {
        self.start.saturating_add(self.duration)
    }
}

/// An ordered track holding non-overlapping clips.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    #[serde(default)]
    pub kind: TrackKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    #[serde(default)]
    pub effects: Vec<Effect>,
}

impl Track {
    #[must_use]
    pub fn new(id: TrackId, name: impl Into<String>, kind: TrackKind) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            enabled: true,
            muted: false,
            solo: false,
            clips: Vec::new(),
            transitions: Vec::new(),
            effects: Vec::new(),
        }
    }

    #[must_use]
    pub fn clip(&self, id: &ClipId) -> Option<&Clip> {
        self.clips.iter().find(|clip| &clip.id == id)
    }

    pub fn clip_mut(&mut self, id: &ClipId) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|clip| &clip.id == id)
    }

    #[must_use]
    pub fn is_sorted_and_disjoint(&self) -> bool {
        self.clips.windows(2).all(|pair| {
            pair[0].duration > Tick::ZERO
                && pair[1].duration > Tick::ZERO
                && pair[0].end() <= pair[1].start
        })
    }

    /// Sort clips by timeline start, then id, for deterministic storage.
    pub fn sort_clips(&mut self) {
        self.clips
            .sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
    }
}

/// Video frame size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Default for Resolution {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
        }
    }
}

/// A timeline sequence: rational frame rate, resolution, and tracks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Sequence {
    pub id: SequenceId,
    pub name: String,
    pub frame_rate: FrameRate,
    #[serde(default)]
    pub resolution: Resolution,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

impl Sequence {
    #[must_use]
    pub fn new(id: SequenceId, name: impl Into<String>, frame_rate: FrameRate) -> Self {
        Self {
            id,
            name: name.into(),
            frame_rate,
            resolution: Resolution::default(),
            tracks: Vec::new(),
        }
    }

    #[must_use]
    pub fn track(&self, id: &TrackId) -> Option<&Track> {
        self.tracks.iter().find(|track| &track.id == id)
    }

    pub fn track_mut(&mut self, id: &TrackId) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|track| &track.id == id)
    }
}

/// A caption entry with project-level timing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Caption {
    pub id: CaptionId,
    pub text: String,
    pub range: TimeRange,
    #[serde(default)]
    pub style: Params,
}

impl Caption {
    pub fn new(
        id: CaptionId,
        text: impl Into<String>,
        range: TimeRange,
    ) -> Result<Self, ModelError> {
        if range.duration() <= Tick::ZERO {
            return Err(ModelError::InvalidCaptionRange(id));
        }
        Ok(Self {
            id,
            text: text.into(),
            range,
            style: Params::new(),
        })
    }
}

/// Brand kit metadata (schema v3): user-provided colours, fonts, logo, voice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BrandKit {
    #[serde(default)]
    pub name: String,
    /// Hex colours such as `#f5a623` or `#fff`.
    #[serde(default)]
    pub palette: Vec<String>,
    #[serde(default)]
    pub display_font: Option<String>,
    #[serde(default)]
    pub body_font: Option<String>,
    /// Preferred caption style name (for example `karaoke`).
    #[serde(default)]
    pub caption_style: Option<String>,
    /// Local path to a logo image the user provides; never uploaded.
    #[serde(default)]
    pub logo_path: Option<String>,
    /// Written tone/voice notes.
    #[serde(default)]
    pub tone: Option<String>,
    /// Extra key/values for future brand fields.
    #[serde(default)]
    pub params: Params,
}

/// A reviewer or agent note attached to a time point or clip (schema v3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewNote {
    pub id: ReviewNoteId,
    #[serde(default)]
    pub author: String,
    pub text: String,
    #[serde(default)]
    pub at: Option<Tick>,
    #[serde(default)]
    pub clip_id: Option<ClipId>,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub resolution: Option<String>,
}

/// A rule that carries into future builds (schema v3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FutureRule {
    pub id: FutureRuleId,
    pub text: String,
    #[serde(default = "default_true")]
    pub active: bool,
}

/// One reference item in the taste profile v0 (schema v3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReferenceItem {
    pub id: ReferenceId,
    #[serde(default)]
    pub title: String,
    /// Local path or URL stored as text; no media is copied.
    pub source: String,
    /// `path` or `url` when known.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Rating from 1 to 5 when rated.
    #[serde(default)]
    pub rating: Option<u8>,
    #[serde(default)]
    pub summary: String,
    /// Captured metadata such as duration, resolution, or notes.
    #[serde(default)]
    pub metadata: Params,
}

/// Reference and taste profile v0 (schema v3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TasteProfile {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub references: Vec<ReferenceItem>,
}

/// Top-level project document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Project {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: ProjectId,
    pub name: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub sequences: Vec<Sequence>,
    #[serde(default)]
    pub captions: Vec<Caption>,
    #[serde(default)]
    pub brand_kit: Option<BrandKit>,
    #[serde(default)]
    pub review_notes: Vec<ReviewNote>,
    #[serde(default)]
    pub future_rules: Vec<FutureRule>,
    #[serde(default)]
    pub taste: TasteProfile,
}

fn default_schema_version() -> u32 {
    MODEL_SCHEMA_VERSION
}

impl Project {
    /// Create a fresh project with one 1080p30 sequence and V1/A1/C1 tracks.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self::new_with_rate(name, FrameRate::FPS_30, Resolution::default())
    }

    /// Create a fresh project with a custom frame rate and resolution.
    #[must_use]
    pub fn new_with_rate(
        name: impl Into<String>,
        frame_rate: FrameRate,
        resolution: Resolution,
    ) -> Self {
        let mut sequence = Sequence::new(SequenceId::new("seq-1"), "Main", frame_rate);
        sequence.resolution = resolution;
        sequence.tracks = vec![
            Track::new(TrackId::new("V1"), "V1", TrackKind::Video),
            Track::new(TrackId::new("A1"), "A1", TrackKind::Audio),
            Track::new(TrackId::new("C1"), "C1", TrackKind::Caption),
        ];
        Self {
            schema_version: MODEL_SCHEMA_VERSION,
            id: ProjectId::new("project-1"),
            name: name.into(),
            assets: Vec::new(),
            sequences: vec![sequence],
            captions: Vec::new(),
            brand_kit: None,
            review_notes: Vec::new(),
            future_rules: Vec::new(),
            taste: TasteProfile::default(),
        }
    }

    /// Create an empty project shell without sequences.
    #[must_use]
    pub fn empty(name: impl Into<String>) -> Self {
        Self {
            schema_version: MODEL_SCHEMA_VERSION,
            id: ProjectId::new("project-1"),
            name: name.into(),
            assets: Vec::new(),
            sequences: Vec::new(),
            captions: Vec::new(),
            brand_kit: None,
            review_notes: Vec::new(),
            future_rules: Vec::new(),
            taste: TasteProfile::default(),
        }
    }

    #[must_use]
    pub fn sequence(&self) -> Option<&Sequence> {
        self.sequences.first()
    }

    pub fn sequence_mut(&mut self) -> Option<&mut Sequence> {
        self.sequences.first_mut()
    }

    #[must_use]
    pub fn sequence_by_id(&self, id: &SequenceId) -> Option<&Sequence> {
        self.sequences.iter().find(|sequence| &sequence.id == id)
    }

    pub fn sequence_by_id_mut(&mut self, id: &SequenceId) -> Option<&mut Sequence> {
        self.sequences
            .iter_mut()
            .find(|sequence| &sequence.id == id)
    }

    #[must_use]
    pub fn asset(&self, id: &AssetId) -> Option<&Asset> {
        self.assets.iter().find(|asset| &asset.id == id)
    }

    #[must_use]
    pub fn find_asset(&self, key: &str) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|asset| asset.id.as_str() == key || asset.name == key || asset.path == key)
    }

    /// Locate a clip and its owning track in the first sequence.
    #[must_use]
    pub fn find_clip(&self, clip_id: &ClipId) -> Option<(&Track, &Clip)> {
        let sequence = self.sequence()?;
        for track in &sequence.tracks {
            if let Some(clip) = track.clip(clip_id) {
                return Some((track, clip));
            }
        }
        None
    }

    /// Locate a clip mutably in the first sequence.
    pub fn find_clip_mut(&mut self, clip_id: &ClipId) -> Option<&mut Clip> {
        let sequence = self.sequence_mut()?;
        for track in &mut sequence.tracks {
            if let Some(clip) = track.clip_mut(clip_id) {
                return Some(clip);
            }
        }
        None
    }

    /// Locate a track by id or name in the first sequence.
    pub fn find_track_mut(&mut self, key: &str) -> Option<&mut Track> {
        self.sequence_mut()?
            .tracks
            .iter_mut()
            .find(|track| track.id.as_str() == key || track.name == key)
    }

    /// Locate a track by id or name in the first sequence.
    #[must_use]
    pub fn find_track(&self, key: &str) -> Option<&Track> {
        self.sequence()?
            .tracks
            .iter()
            .find(|track| track.id.as_str() == key || track.name == key)
    }

    /// Total timeline duration of the first sequence (end of its last clip).
    #[must_use]
    pub fn duration(&self) -> Tick {
        let mut end = Tick::ZERO;
        if let Some(sequence) = self.sequence() {
            for track in &sequence.tracks {
                for clip in &track.clips {
                    end = end.max(clip.end());
                }
            }
        }
        end
    }

    /// True for `#rgb` or `#rrggbb` hex colours.
    #[must_use]
    pub fn is_hex_colour(value: &str) -> bool {
        let hex = value.trim();
        let Some(digits) = hex.strip_prefix('#') else {
            return false;
        };
        matches!(digits.len(), 3 | 6) && digits.chars().all(|c| c.is_ascii_hexdigit())
    }

    /// Validate all structural invariants of the document.
    pub fn validate(&self) -> Result<(), ModelError> {
        if self.schema_version != MODEL_SCHEMA_VERSION {
            return Err(ModelError::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: MODEL_SCHEMA_VERSION,
            });
        }
        if self.name.trim().is_empty() {
            return Err(ModelError::EmptyProjectName);
        }
        if self.id.is_empty() {
            return Err(ModelError::EmptyId("project"));
        }

        if let Some(kit) = &self.brand_kit {
            for colour in &kit.palette {
                if !Self::is_hex_colour(colour) {
                    return Err(ModelError::InvalidBrandKit(format!(
                        "palette entry '{colour}' is not a hex colour"
                    )));
                }
            }
            for (label, value) in [
                ("display_font", kit.display_font.as_ref()),
                ("body_font", kit.body_font.as_ref()),
                ("caption_style", kit.caption_style.as_ref()),
                ("logo_path", kit.logo_path.as_ref()),
                ("tone", kit.tone.as_ref()),
            ] {
                if value.is_some_and(|text| text.trim().is_empty()) {
                    return Err(ModelError::InvalidBrandKit(format!(
                        "{label} must not be empty when set"
                    )));
                }
            }
        }

        let mut note_ids = BTreeSet::new();
        for note in &self.review_notes {
            if note.id.is_empty() {
                return Err(ModelError::EmptyId("review note"));
            }
            if note.text.trim().is_empty() {
                return Err(ModelError::EmptyText("review note", note.id.to_string()));
            }
            if !note_ids.insert(note.id.clone()) {
                return Err(ModelError::DuplicateReviewNoteId(note.id.clone()));
            }
        }

        let mut rule_ids = BTreeSet::new();
        for rule in &self.future_rules {
            if rule.id.is_empty() {
                return Err(ModelError::EmptyId("future rule"));
            }
            if rule.text.trim().is_empty() {
                return Err(ModelError::EmptyText("future rule", rule.id.to_string()));
            }
            if !rule_ids.insert(rule.id.clone()) {
                return Err(ModelError::DuplicateFutureRuleId(rule.id.clone()));
            }
        }

        let mut reference_ids = BTreeSet::new();
        for reference in &self.taste.references {
            if reference.id.is_empty() {
                return Err(ModelError::EmptyId("reference"));
            }
            if reference.source.trim().is_empty() {
                return Err(ModelError::EmptyText(
                    "reference source",
                    reference.id.to_string(),
                ));
            }
            if let Some(rating) = reference.rating {
                if !(1..=5).contains(&rating) {
                    return Err(ModelError::InvalidReferenceRating(
                        reference.id.clone(),
                        rating,
                    ));
                }
            }
            if !reference_ids.insert(reference.id.clone()) {
                return Err(ModelError::DuplicateReferenceId(reference.id.clone()));
            }
        }

        let mut asset_ids = BTreeSet::new();
        for asset in &self.assets {
            if asset.id.is_empty() {
                return Err(ModelError::EmptyId("asset"));
            }
            if asset.name.trim().is_empty() {
                return Err(ModelError::EmptyName("asset", asset.id.to_string()));
            }
            if asset.duration < Tick::ZERO {
                return Err(ModelError::NegativeAssetDuration(asset.id.clone()));
            }
            if !asset_ids.insert(asset.id.clone()) {
                return Err(ModelError::DuplicateAssetId(asset.id.clone()));
            }
        }

        let mut caption_ids = BTreeSet::new();
        for caption in &self.captions {
            if caption.id.is_empty() {
                return Err(ModelError::EmptyId("caption"));
            }
            if caption.range.duration() <= Tick::ZERO {
                return Err(ModelError::InvalidCaptionRange(caption.id.clone()));
            }
            if !caption_ids.insert(caption.id.clone()) {
                return Err(ModelError::DuplicateCaptionId(caption.id.clone()));
            }
        }

        let mut sequence_ids = BTreeSet::new();
        for sequence in &self.sequences {
            if sequence.id.is_empty() {
                return Err(ModelError::EmptyId("sequence"));
            }
            if sequence.name.trim().is_empty() {
                return Err(ModelError::EmptyName("sequence", sequence.id.to_string()));
            }
            if !sequence_ids.insert(sequence.id.clone()) {
                return Err(ModelError::DuplicateSequenceId(sequence.id.clone()));
            }
            let mut track_ids = BTreeSet::new();
            let mut clip_ids = BTreeSet::new();
            for track in &sequence.tracks {
                if track.id.is_empty() {
                    return Err(ModelError::EmptyId("track"));
                }
                if track.name.trim().is_empty() {
                    return Err(ModelError::EmptyName("track", track.id.to_string()));
                }
                if !track_ids.insert(track.id.clone()) {
                    return Err(ModelError::DuplicateTrackId(
                        track.id.clone(),
                        sequence.id.clone(),
                    ));
                }
                let mut transition_ids = BTreeSet::new();
                for transition in &track.transitions {
                    if transition.id.is_empty() {
                        return Err(ModelError::EmptyId("transition"));
                    }
                    if !transition_ids.insert(transition.id.clone()) {
                        return Err(ModelError::DuplicateTransitionId(
                            transition.id.clone(),
                            track.id.clone(),
                        ));
                    }
                    if transition.duration <= Tick::ZERO {
                        return Err(ModelError::InvalidTransition(
                            transition.id.clone(),
                            track.id.clone(),
                            "duration must be positive".into(),
                        ));
                    }
                    if transition.at < Tick::ZERO {
                        return Err(ModelError::InvalidTransition(
                            transition.id.clone(),
                            track.id.clone(),
                            "time must not be negative".into(),
                        ));
                    }
                    if transition.kind.trim().is_empty() {
                        return Err(ModelError::InvalidTransition(
                            transition.id.clone(),
                            track.id.clone(),
                            "kind must not be empty".into(),
                        ));
                    }
                }
                let mut track_effect_ids = BTreeSet::new();
                for effect in &track.effects {
                    if effect.id.is_empty() {
                        return Err(ModelError::EmptyId("effect"));
                    }
                    if !track_effect_ids.insert(effect.id.clone()) {
                        return Err(ModelError::DuplicateTrackEffectId(
                            effect.id.clone(),
                            track.id.clone(),
                        ));
                    }
                }
                for clip in &track.clips {
                    validate_clip(clip, &asset_ids, &track.id, &mut clip_ids)?;
                }
                let mut sorted: Vec<&Clip> = track.clips.iter().collect();
                sorted.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
                for pair in sorted.windows(2) {
                    if pair[0].end() > pair[1].start {
                        return Err(ModelError::OverlappingClips {
                            track: track.id.clone(),
                            first: pair[0].id.clone(),
                            second: pair[1].id.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

fn validate_clip(
    clip: &Clip,
    asset_ids: &BTreeSet<AssetId>,
    track_id: &TrackId,
    clip_ids: &mut BTreeSet<ClipId>,
) -> Result<(), ModelError> {
    if clip.id.is_empty() {
        return Err(ModelError::EmptyId("clip"));
    }
    if clip.name.trim().is_empty() {
        return Err(ModelError::EmptyName("clip", clip.id.to_string()));
    }
    if clip.duration <= Tick::ZERO {
        return Err(ModelError::InvalidClipDuration(
            clip.id.clone(),
            clip.duration.0,
        ));
    }
    if clip.start < Tick::ZERO {
        return Err(ModelError::NegativeClipStart(clip.id.clone(), clip.start.0));
    }
    if clip.source_start < Tick::ZERO {
        return Err(ModelError::NegativeSourceStart(
            clip.id.clone(),
            clip.source_start.0,
        ));
    }
    if let Some(asset_id) = &clip.asset_id {
        if !asset_ids.contains(asset_id) {
            return Err(ModelError::UnknownAsset(clip.id.clone(), asset_id.clone()));
        }
    }
    if !clip_ids.insert(clip.id.clone()) {
        return Err(ModelError::DuplicateClipId(
            clip.id.clone(),
            track_id.clone(),
        ));
    }
    let mut effect_ids = BTreeSet::new();
    for effect in &clip.effects {
        if effect.id.is_empty() {
            return Err(ModelError::EmptyId("effect"));
        }
        if !effect_ids.insert(effect.id.clone()) {
            return Err(ModelError::DuplicateEffectId(
                effect.id.clone(),
                clip.id.clone(),
            ));
        }
    }
    let mut keyframe_ids = BTreeSet::new();
    for keyframe in &clip.keyframes {
        if keyframe.id.is_empty() {
            return Err(ModelError::EmptyId("keyframe"));
        }
        if !keyframe_ids.insert(keyframe.id.clone()) {
            return Err(ModelError::DuplicateKeyframeId(
                keyframe.id.clone(),
                clip.id.clone(),
            ));
        }
        if keyframe.time < Tick::ZERO {
            return Err(ModelError::NegativeKeyframeTime {
                clip: clip.id.clone(),
                keyframe: keyframe.id.clone(),
                time: keyframe.time.0,
            });
        }
        if keyframe.time > clip.duration {
            return Err(ModelError::KeyframeOutOfRange {
                clip: clip.id.clone(),
                keyframe: keyframe.id.clone(),
                duration: clip.duration.0,
            });
        }
    }
    Ok(())
}

/// JSON Schema for [`Project`] and all nested entities.
pub fn project_schema() -> Result<serde_json::Value, ModelError> {
    let schema = schemars::schema_for!(Project);
    serde_json::to_value(schema).map_err(|err| ModelError::Schema(err.to_string()))
}

/// JSON Schema for a single entity type.
pub fn entity_schema<T: JsonSchema>() -> Result<serde_json::Value, ModelError> {
    let schema = schemars::schema_for!(T);
    serde_json::to_value(schema).map_err(|err| ModelError::Schema(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_time::TICKS_PER_SECOND;

    fn tick(seconds: i64) -> Tick {
        Tick::from_seconds(seconds).unwrap()
    }

    fn sample_project() -> Project {
        let mut project = Project::new("Demo");
        project.assets.push(Asset {
            id: AssetId::new("asset-1"),
            name: "one.mp4".into(),
            path: "media/one.mp4".into(),
            kind: AssetKind::Video,
            duration: tick(10),
            frame_rate: Some(FrameRate::FPS_30),
            width: Some(1920),
            height: Some(1080),
            sample_rate: Some(SampleRate::HZ_48_000),
            channels: Some(2),
            size_bytes: Some(1024),
        });
        let mut clip = Clip::new(ClipId::new("clip-1"), "Clip One", tick(1), tick(4));
        clip.asset_id = Some(AssetId::new("asset-1"));
        clip.source_start = tick(2);
        let mut effect = Effect::new(EffectId::new("effect-1"), "brightness");
        effect.params.insert("value".into(), serde_json::json!(0.5));
        clip.effects.push(effect);
        let mut keyframe = Keyframe::new(KeyframeId::new("key-1"), "opacity", tick(0), 0.0);
        keyframe.interpolation = Interpolation::Bezier;
        keyframe.bezier = Some([0.25, 0.1, 0.25, 1.0]);
        clip.keyframes.push(keyframe);
        project
            .sequence_mut()
            .unwrap()
            .track_mut(&TrackId::new("V1"))
            .unwrap()
            .clips
            .push(clip);
        let caption = Caption::new(
            CaptionId::new("cap-1"),
            "Hello world",
            TimeRange::new(tick(1), tick(3)).unwrap(),
        )
        .unwrap();
        project.captions.push(caption);
        project
    }

    #[test]
    fn project_round_trip_serde_json() {
        let project = sample_project();
        project.validate().unwrap();
        let json = serde_json::to_string_pretty(&project).unwrap();
        let decoded: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, project);
    }

    #[test]
    fn each_entity_round_trips() {
        let project = sample_project();
        let sequence = project.sequence().unwrap().clone();
        let track = sequence.track(&TrackId::new("V1")).unwrap().clone();
        let clip = track.clips[0].clone();
        let effect = clip.effects[0].clone();
        let keyframe = clip.keyframes[0].clone();
        let caption = project.captions[0].clone();
        let asset = project.assets[0].clone();

        fn round_trip<T>(value: &T)
        where
            T: Serialize + for<'de> Deserialize<'de> + PartialEq + fmt::Debug,
        {
            let json = serde_json::to_string(value).unwrap();
            let back: T = serde_json::from_str(&json).unwrap();
            assert_eq!(&back, value);
        }

        round_trip(&project);
        round_trip(&sequence);
        round_trip(&track);
        round_trip(&clip);
        round_trip(&effect);
        round_trip(&keyframe);
        round_trip(&caption);
        round_trip(&asset);
        round_trip(&TimeRange::new(tick(1), tick(2)).unwrap());
        round_trip(&FrameRate::FPS_23_976);
    }

    #[test]
    fn json_schema_contains_all_entities() {
        let schema = project_schema().unwrap();
        let text = schema.to_string();
        for name in [
            "Project", "Sequence", "Track", "Clip", "Effect", "Keyframe", "Caption", "Asset",
        ] {
            assert!(text.contains(name), "schema missing {name}: {text}");
        }
        let clip_schema = entity_schema::<Clip>().unwrap();
        assert!(clip_schema.to_string().contains("duration"));
    }

    #[test]
    fn rejects_duplicate_ids_and_bad_clips() {
        let mut project = sample_project();
        let mut duplicate = project.clone();
        let sequence = duplicate.sequence_mut().unwrap();
        let track = sequence.track_mut(&TrackId::new("V1")).unwrap();
        let mut other = Clip::new(ClipId::new("clip-2"), "Other", tick(8), tick(1));
        other.asset_id = Some(AssetId::new("asset-1"));
        track.clips.push(other);
        let mut dup_id = track.clips[0].clone();
        dup_id.start = tick(6);
        dup_id.duration = tick(1);
        track.clips.push(dup_id);
        assert!(matches!(
            duplicate.validate(),
            Err(ModelError::DuplicateClipId(_, _))
        ));

        project
            .sequence_mut()
            .unwrap()
            .track_mut(&TrackId::new("V1"))
            .unwrap()
            .clips[0]
            .duration = Tick::ZERO;
        assert!(matches!(
            project.validate(),
            Err(ModelError::InvalidClipDuration(_, _))
        ));
    }

    #[test]
    fn rejects_overlapping_clips() {
        let mut project = sample_project();
        let track = project
            .sequence_mut()
            .unwrap()
            .track_mut(&TrackId::new("V1"))
            .unwrap();
        track.clips.push(Clip::new(
            ClipId::new("clip-2"),
            "Overlap",
            tick(4),
            tick(2),
        ));
        assert!(matches!(
            project.validate(),
            Err(ModelError::OverlappingClips { .. })
        ));
        // Touching endpoints are allowed.
        let mut project = sample_project();
        let track = project
            .sequence_mut()
            .unwrap()
            .track_mut(&TrackId::new("V1"))
            .unwrap();
        track.clips[0].start = tick(0);
        track.clips[0].duration = tick(4);
        track.clips.push(Clip::new(
            ClipId::new("clip-2"),
            "Adjacent",
            tick(4),
            tick(2),
        ));
        project.validate().unwrap();
    }

    #[test]
    fn rejects_unknown_asset_and_bad_caption() {
        let mut project = sample_project();
        let clip = &mut project
            .sequence_mut()
            .unwrap()
            .track_mut(&TrackId::new("V1"))
            .unwrap()
            .clips[0];
        clip.asset_id = Some(AssetId::new("missing"));
        assert!(matches!(
            project.validate(),
            Err(ModelError::UnknownAsset(_, _))
        ));

        let mut project = sample_project();
        project.captions.push(Caption {
            id: CaptionId::new("cap-2"),
            text: "bad".into(),
            range: TimeRange::zero(tick(1)),
            style: Params::new(),
        });
        assert!(matches!(
            project.validate(),
            Err(ModelError::InvalidCaptionRange(_))
        ));
        assert!(Caption::new(CaptionId::new("cap-3"), "bad", TimeRange::zero(Tick::ZERO)).is_err());
    }

    #[test]
    fn rejects_keyframe_out_of_range_and_effect_duplicates() {
        let mut project = sample_project();
        let clip = &mut project
            .sequence_mut()
            .unwrap()
            .track_mut(&TrackId::new("V1"))
            .unwrap()
            .clips[0];
        clip.keyframes[0].time = tick(9);
        assert!(matches!(
            project.validate(),
            Err(ModelError::KeyframeOutOfRange { .. })
        ));

        let mut project = sample_project();
        let clip = &mut project
            .sequence_mut()
            .unwrap()
            .track_mut(&TrackId::new("V1"))
            .unwrap()
            .clips[0];
        let dup = clip.effects[0].clone();
        clip.effects.push(dup);
        assert!(matches!(
            project.validate(),
            Err(ModelError::DuplicateEffectId(_, _))
        ));
    }

    #[test]
    fn default_project_layout_and_helpers() {
        let project = Project::new("Layout");
        assert_eq!(project.schema_version, MODEL_SCHEMA_VERSION);
        assert_eq!(project.sequences.len(), 1);
        let sequence = project.sequence().unwrap();
        assert_eq!(sequence.frame_rate, FrameRate::FPS_30);
        assert_eq!(
            sequence.resolution,
            Resolution {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(sequence.tracks.len(), 3);
        assert_eq!(sequence.tracks[0].kind, TrackKind::Video);
        assert_eq!(sequence.tracks[1].kind, TrackKind::Audio);
        assert_eq!(sequence.tracks[2].kind, TrackKind::Caption);
        assert_eq!(project.duration(), Tick::ZERO);
        project.validate().unwrap();
        assert_eq!(TICKS_PER_SECOND, 254_016_000_000);
    }

    #[test]
    fn schema_v3_fields_default_and_round_trip() {
        let mut project = sample_project();
        assert_eq!(MODEL_SCHEMA_VERSION, 3);
        assert!(project.brand_kit.is_none());
        assert!(project.review_notes.is_empty());
        assert!(project.future_rules.is_empty());
        assert_eq!(project.taste, TasteProfile::default());
        let clip = &project.sequence().unwrap().tracks[0].clips[0];
        assert!(!clip.regen_locked);

        project.brand_kit = Some(BrandKit {
            name: "Studio".into(),
            palette: vec!["#f5a623".into(), "#fff".into()],
            display_font: Some("Inter Bold".into()),
            body_font: Some("Inter".into()),
            caption_style: Some("karaoke".into()),
            logo_path: Some("brand/logo.png".into()),
            tone: Some("Direct, warm, no hype.".into()),
            params: Params::new(),
        });
        project.review_notes.push(ReviewNote {
            id: ReviewNoteId::new("note-1"),
            author: "Alex".into(),
            text: "Tighten the intro".into(),
            at: Some(tick(1)),
            clip_id: Some(ClipId::new("clip-1")),
            resolved: false,
            resolution: None,
        });
        project.future_rules.push(FutureRule {
            id: FutureRuleId::new("rule-1"),
            text: "Keep captions under four words".into(),
            active: true,
        });
        project.taste.references.push(ReferenceItem {
            id: ReferenceId::new("ref-1"),
            title: "Reference edit".into(),
            source: "https://example.test/video".into(),
            kind: Some("url".into()),
            tags: vec!["pacing".into()],
            rating: Some(4),
            summary: "Fast cold open".into(),
            metadata: Params::new(),
        });
        project.taste.summary = "Fast cuts, clean captions.".into();
        project
            .find_clip_mut(&ClipId::new("clip-1"))
            .unwrap()
            .regen_locked = true;
        project.validate().unwrap();
        let json = serde_json::to_string(&project).unwrap();
        let decoded: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, project);
        assert!(
            decoded
                .find_clip(&ClipId::new("clip-1"))
                .unwrap()
                .1
                .regen_locked
        );
    }

    #[test]
    fn schema_v2_document_defaults_new_fields() {
        let mut value = serde_json::to_value(sample_project()).unwrap();
        value["schema_version"] = serde_json::json!(2);
        value.as_object_mut().unwrap().remove("brand_kit");
        value.as_object_mut().unwrap().remove("review_notes");
        value.as_object_mut().unwrap().remove("future_rules");
        value.as_object_mut().unwrap().remove("taste");
        for track in value["sequences"][0]["tracks"].as_array_mut().unwrap() {
            for clip in track["clips"].as_array_mut().unwrap() {
                clip.as_object_mut().unwrap().remove("regen_locked");
            }
        }
        let decoded: Project = serde_json::from_value(value).unwrap();
        assert!(decoded.brand_kit.is_none());
        assert!(decoded.review_notes.is_empty());
        assert!(decoded.future_rules.is_empty());
        assert_eq!(decoded.taste, TasteProfile::default());
        assert!(!decoded.sequence().unwrap().tracks[0].clips[0].regen_locked);
    }

    #[test]
    fn schema_v3_validation_rejects_bad_metadata() {
        let mut project = sample_project();
        let kit = BrandKit {
            palette: vec!["orange".into()],
            ..BrandKit::default()
        };
        project.brand_kit = Some(kit);
        assert!(matches!(
            project.validate(),
            Err(ModelError::InvalidBrandKit(_))
        ));
        let kit = BrandKit {
            display_font: Some("  ".into()),
            ..BrandKit::default()
        };
        project.brand_kit = Some(kit);
        assert!(matches!(
            project.validate(),
            Err(ModelError::InvalidBrandKit(_))
        ));

        let mut project = sample_project();
        project.review_notes.push(ReviewNote {
            id: ReviewNoteId::new("note-1"),
            author: "Alex".into(),
            text: "   ".into(),
            at: None,
            clip_id: None,
            resolved: false,
            resolution: None,
        });
        assert!(matches!(
            project.validate(),
            Err(ModelError::EmptyText("review note", _))
        ));
        project.review_notes[0].text = "Do this".into();
        project.validate().unwrap();
        let duplicate = project.review_notes[0].clone();
        project.review_notes.push(duplicate);
        assert!(matches!(
            project.validate(),
            Err(ModelError::DuplicateReviewNoteId(_))
        ));

        let mut project = sample_project();
        project.future_rules.push(FutureRule {
            id: FutureRuleId::new("rule-1"),
            text: "Keep it short".into(),
            active: true,
        });
        let duplicate = project.future_rules[0].clone();
        project.future_rules.push(duplicate);
        assert!(matches!(
            project.validate(),
            Err(ModelError::DuplicateFutureRuleId(_))
        ));

        let mut project = sample_project();
        project.taste.references.push(ReferenceItem {
            id: ReferenceId::new("ref-1"),
            title: "Bad rating".into(),
            source: "clip.mp4".into(),
            kind: Some("path".into()),
            tags: Vec::new(),
            rating: Some(6),
            summary: String::new(),
            metadata: Params::new(),
        });
        assert!(matches!(
            project.validate(),
            Err(ModelError::InvalidReferenceRating(_, 6))
        ));
        project.taste.references[0].rating = Some(5);
        project.validate().unwrap();
    }
}
