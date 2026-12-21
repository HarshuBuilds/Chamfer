//! `chamfer-ui` — egui + egui-wgpu desktop client for Chamfer (M3).
//!
//! The UI is a pure client of the engine: it reads immutable snapshots from the
//! shared session and submits every edit as typed ops through the same
//! `call_tool` command bus used by HTTP, MCP, and the CLI (ADR-005, ADR-015).

pub mod activity;
pub mod backend;
pub mod clock;
pub mod desktop;
pub mod editing;
pub mod error;
pub mod gate;
pub mod palette;
pub mod panels;
pub mod preview;
pub mod state;
pub mod theme;
pub mod timeline;

pub use backend::{DocumentSnapshot, UiBackend};
pub use desktop::{DesktopOptions, HeadlessUi, RunningServer};
pub use error::UiError;
pub use state::ChamferApp;
