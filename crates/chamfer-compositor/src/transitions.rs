//! Transitions between clips at an edit point (M1-08).

use crate::CompositorError;
use chamfer_model::Params;

/// Supported transition kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionKind {
    Crossfade,
    DipToBlack,
    DipToWhite,
    Wipe,
    Slide,
    Zoom,
}

impl TransitionKind {
    /// Parse a transition kind string.
    pub fn parse(kind: &str) -> Result<Self, CompositorError> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "crossfade" | "dissolve" => Ok(Self::Crossfade),
            "dip_to_black" | "dip-to-black" | "dip_black" => Ok(Self::DipToBlack),
            "dip_to_white" | "dip-to-white" | "dip_white" => Ok(Self::DipToWhite),
            "wipe" => Ok(Self::Wipe),
            "slide" => Ok(Self::Slide),
            // M6-03: `push` is a slide that pushes the outgoing clip out.
            "push" => Ok(Self::Slide),
            "zoom" => Ok(Self::Zoom),
            other => Err(CompositorError::UnknownTransition(other.to_owned())),
        }
    }

    /// Canonical lowercase name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Crossfade => "crossfade",
            Self::DipToBlack => "dip_to_black",
            Self::DipToWhite => "dip_to_white",
            Self::Wipe => "wipe",
            Self::Slide => "slide",
            Self::Zoom => "zoom",
        }
    }
}

/// Entry edge of the incoming clip for wipe and slide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn parse(value: &str) -> Result<Self, CompositorError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "up" | "top" => Ok(Self::Up),
            "down" | "bottom" => Ok(Self::Down),
            other => Err(CompositorError::InvalidParams {
                kind: "transition".into(),
                message: format!("unknown direction '{other}'"),
            }),
        }
    }

    /// Encode for GPU uniforms.
    #[must_use]
    pub fn code(self) -> f32 {
        match self {
            Self::Left => 0.0,
            Self::Right => 1.0,
            Self::Up => 2.0,
            Self::Down => 3.0,
        }
    }
}

/// Resolved transition parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionSpec {
    pub kind: TransitionKind,
    pub direction: Direction,
    pub zoom_amount: f32,
}

impl TransitionSpec {
    /// Build a spec with defaults.
    #[must_use]
    pub fn new(kind: TransitionKind) -> Self {
        Self {
            kind,
            direction: Direction::Right,
            zoom_amount: 0.25,
        }
    }
}

/// Parse a model transition kind and params into a resolved spec.
pub fn parse_transition(kind: &str, params: &Params) -> Result<TransitionSpec, CompositorError> {
    let parsed = TransitionKind::parse(kind)?;
    let direction = match params.get("direction").and_then(|v| v.as_str()) {
        Some(text) => Direction::parse(text)?,
        None => Direction::Right,
    };
    let zoom_amount = match params.get("amount") {
        Some(value) => value
            .as_f64()
            .map(|v| v.clamp(0.0, 2.0) as f32)
            .ok_or_else(|| CompositorError::InvalidParams {
                kind: "transition".into(),
                message: "param 'amount' must be a number".into(),
            })?,
        None => 0.25,
    };
    Ok(TransitionSpec {
        kind: parsed,
        direction,
        zoom_amount,
    })
}

/// Encode the transition kind for GPU uniforms.
#[must_use]
pub fn kind_code(kind: TransitionKind) -> u32 {
    match kind {
        TransitionKind::Crossfade => 0,
        TransitionKind::DipToBlack => 1,
        TransitionKind::DipToWhite => 2,
        TransitionKind::Wipe => 3,
        TransitionKind::Slide => 4,
        TransitionKind::Zoom => 5,
    }
}
