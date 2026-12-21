//! Sequential, non-atomic tool batches (M6-17, ADR-023).
//!
//! Every call in a batch runs through [`call_tool`], so permissions, scopes,
//! lock preflight, receipts, and one audit row per attempted call are
//! identical to single-tool calls. A batch is not an `OpBatch`: successful
//! calls commit their own revisions immediately and are never rolled back when
//! a later call fails or stop-on-error skips the remaining calls.

use crate::error::ToolError;
use crate::permissions::ActorConfig;
use crate::session::ProjectSession;
use crate::tools::call_tool;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

/// Maximum number of calls accepted in one batch request.
pub const MAX_BATCH_CALLS: usize = 100;

/// One tool invocation inside a batch request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BatchCall {
    pub tool: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Validated batch request.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchRequest {
    pub calls: Vec<BatchCall>,
    pub stop_on_error: bool,
}

/// Validate a batch request body before any call executes.
///
/// The body must be an object with a non-empty `calls` array (at most
/// [`MAX_BATCH_CALLS`]). Each entry needs a non-empty `tool` string and may
/// carry an `arguments` object (default `{}`). `stop_on_error` defaults to
/// `true`.
pub fn parse_batch_request(value: &Value) -> Result<BatchRequest, ToolError> {
    let Some(object) = value.as_object() else {
        return Err(ToolError::invalid("batch request must be a JSON object"));
    };
    let Some(calls) = object.get("calls").and_then(Value::as_array) else {
        return Err(ToolError::invalid(
            "batch request requires a 'calls' array",
        ));
    };
    if calls.is_empty() {
        return Err(ToolError::invalid(
            "batch 'calls' must contain at least one call",
        ));
    }
    if calls.len() > MAX_BATCH_CALLS {
        return Err(ToolError::with_details(
            "invalid_request",
            format!(
                "batch has {} calls; maximum is {MAX_BATCH_CALLS}",
                calls.len()
            ),
            json!({"count": calls.len(), "max": MAX_BATCH_CALLS}),
        ));
    }
    let stop_on_error = match object.get("stop_on_error") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(ToolError::invalid(
                "batch 'stop_on_error' must be a boolean",
            ));
        }
    };
    let mut parsed = Vec::with_capacity(calls.len());
    for (index, call) in calls.iter().enumerate() {
        let Some(entry) = call.as_object() else {
            return Err(ToolError::with_details(
                "invalid_request",
                format!("batch call {index} must be a JSON object"),
                json!({"index": index}),
            ));
        };
        let tool = match entry.get("tool") {
            Some(Value::String(name)) => name.trim(),
            _ => "",
        };
        if tool.is_empty() {
            return Err(ToolError::with_details(
                "invalid_request",
                format!("batch call {index} requires a non-empty 'tool' string"),
                json!({"index": index}),
            ));
        }
        let arguments = match entry.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(Value::Object(map)) => Value::Object(map.clone()),
            Some(_) => {
                return Err(ToolError::with_details(
                    "invalid_request",
                    format!("batch call {index} 'arguments' must be a JSON object"),
                    json!({"index": index}),
                ));
            }
        };
        parsed.push(BatchCall {
            tool: tool.to_owned(),
            arguments,
        });
    }
    Ok(BatchRequest {
        calls: parsed,
        stop_on_error,
    })
}

/// Execute a validated batch sequentially through [`call_tool`].
///
/// Returns the batch envelope documented in ADR-023. Successful calls remain
/// committed when a later call fails.
#[must_use]
pub fn call_tool_batch(
    session: &Arc<ProjectSession>,
    actor: &ActorConfig,
    request: &BatchRequest,
) -> Value {
    let total = request.calls.len();
    let mut results = Vec::with_capacity(total);
    let mut executed = 0usize;
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let mut stopped = false;
    for (index, call) in request.calls.iter().enumerate() {
        if stopped {
            skipped += 1;
            results.push(json!({
                "index": index,
                "tool": call.tool,
                "ok": false,
                "skipped": true,
                "reason": "stopped_after_error",
                "revision": session.revision(),
            }));
            continue;
        }
        executed += 1;
        match call_tool(session, actor, &call.tool, call.arguments.clone()) {
            Ok(output) => {
                succeeded += 1;
                results.push(json!({
                    "index": index,
                    "tool": output.tool,
                    "ok": true,
                    "revision": output.revision,
                    "data": output.data,
                }));
            }
            Err(err) => {
                failed += 1;
                results.push(json!({
                    "index": index,
                    "tool": call.tool,
                    "ok": false,
                    "revision": session.revision(),
                    "error": err.to_json(),
                }));
                if request.stop_on_error {
                    stopped = true;
                }
            }
        }
    }
    json!({
        "ok": failed == 0 && skipped == 0,
        "tool": "batch",
        "count": total,
        "executed": executed,
        "succeeded": succeeded,
        "failed": failed,
        "skipped": skipped,
        "stop_on_error": request.stop_on_error,
        "revision": session.revision(),
        "results": results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_defaults_and_explicit_options() {
        let request = parse_batch_request(&json!({
            "calls": [
                {"tool": "project_summary"},
                {"tool": "timeline_get", "arguments": {"detail": "full"}}
            ]
        }))
        .expect("valid request");
        assert!(request.stop_on_error);
        assert_eq!(request.calls.len(), 2);
        assert_eq!(request.calls[0].arguments, json!({}));
        assert_eq!(
            request.calls[1].arguments,
            json!({"detail": "full"})
        );

        let continued = parse_batch_request(&json!({
            "stop_on_error": false,
            "calls": [{"tool": "capabilities", "arguments": null}]
        }))
        .expect("valid request");
        assert!(!continued.stop_on_error);
        assert_eq!(continued.calls[0].arguments, json!({}));
    }

    #[test]
    fn parse_rejects_malformed_requests() {
        for value in [
            json!(null),
            json!([]),
            json!({}),
            json!({"calls": []}),
            json!({"calls": "project_summary"}),
            json!({"calls": [42]}),
            json!({"calls": [{}]}),
            json!({"calls": [{"tool": "  "}]}),
            json!({"calls": [{"tool": "capabilities", "arguments": []}]}),
            json!({"calls": [{"tool": "capabilities"}], "stop_on_error": "yes"}),
        ] {
            let err = parse_batch_request(&value).expect_err("malformed batch rejected");
            assert_eq!(err.code, "invalid_request", "value {value}");
        }
        let oversized = json!({
            "calls": (0..=MAX_BATCH_CALLS)
                .map(|_| json!({"tool": "capabilities"}))
                .collect::<Vec<_>>()
        });
        let err = parse_batch_request(&oversized).expect_err("oversized batch rejected");
        assert_eq!(err.code, "invalid_request");
        assert_eq!(err.details["max"], MAX_BATCH_CALLS);
    }
}
