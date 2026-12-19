//! Structured errors for the desktop UI client.

use chamfer_agent::ToolError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// Machine-readable UI client error with the originating tool details.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: Value,
}

impl UiError {
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: Value::Null,
        }
    }

    #[must_use]
    pub fn with_details(
        code: impl Into<String>,
        message: impl Into<String>,
        details: Value,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    /// True when the error is an optimistic-concurrency conflict.
    #[must_use]
    pub fn is_conflict(&self) -> bool {
        self.code == "stale_revision"
    }

    /// Expected revision reported by a stale-revision conflict.
    #[must_use]
    pub fn expected_revision(&self) -> Option<u64> {
        self.details
            .get("expected_revision")
            .or_else(|| self.details.get("expected"))
            .and_then(Value::as_u64)
    }

    /// Provided revision reported by a stale-revision conflict.
    #[must_use]
    pub fn provided_revision(&self) -> Option<u64> {
        self.details
            .get("provided_base_revision")
            .or_else(|| self.details.get("provided"))
            .and_then(Value::as_u64)
    }
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for UiError {}

impl From<ToolError> for UiError {
    fn from(err: ToolError) -> Self {
        Self {
            code: err.code,
            message: err.message,
            details: err.details,
        }
    }
}

impl From<chamfer_store::StoreError> for UiError {
    fn from(err: chamfer_store::StoreError) -> Self {
        Self::new("store_error", err.to_string())
    }
}
