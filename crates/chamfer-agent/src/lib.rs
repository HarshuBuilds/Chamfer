//! Chamfer agent surface: typed tools, permissions, receipts, audits, jobs,
//! MCP JSON-RPC, and skill recipes.
//!
//! Every transport (HTTP, WebSocket control, MCP stdio, MCP streamable HTTP)
//! calls the same [`tools::call_tool`] entry point, so permission checks,
//! scopes, the folder allowlist, the audit log, and the op bus are shared.

pub mod audit;
pub mod batch;
pub mod demo;
pub mod directing;
pub mod error;
pub mod jobs;
pub mod locks;
pub mod mcp;
pub mod permissions;
pub mod quick;
pub mod recipes;
pub mod relink;
pub mod session;
pub mod tools;
pub mod util;

pub use batch::{call_tool_batch, parse_batch_request, BatchCall, BatchRequest, MAX_BATCH_CALLS};
pub use error::ToolError;
pub use jobs::{JobStatus, JobStore, RenderJob};
pub use mcp::{McpServer, TOOL_NAMES};
pub use permissions::{ActorConfig, ActorRegistry, PermissionMode, ToolClass};
pub use quick::{plan_quick, run_quick, QuickOptions};
pub use session::{ArtifactMeta, PresenceEntry, ProjectSession};
pub use tools::{call_tool, ToolOutput};
