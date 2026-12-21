//! Opt-in reference metadata fetch (P-07).
//!
//! `chamfer reference fetch <bundle> <url> --yes` runs one explicit external
//! `yt-dlp --dump-single-json` call (no download, no playlist), with a hard
//! timeout and a bounded output read, then stores the metadata through the
//! normal `add_reference` op. Nothing runs in the background, and no media is
//! copied into the bundle.

use crate::parity::{emit_output, open_session, ActorArgs};
use crate::CliError;
use chamfer_agent::call_tool;
use chamfer_model::{ReferenceId, ReferenceItem};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Maximum bytes read from `yt-dlp` stdout.
const MAX_YTDLP_OUTPUT_BYTES: u64 = 2 * 1024 * 1024;

/// `chamfer reference ...`
#[derive(Debug, Args)]
pub struct ReferenceArgs {
    #[command(subcommand)]
    pub command: ReferenceCommand,
}

/// Reference subcommands.
#[derive(Debug, Subcommand)]
pub enum ReferenceCommand {
    /// Fetch URL metadata with an optional external `yt-dlp` (network; needs --yes).
    Fetch(ReferenceFetchArgs),
}

/// Arguments for `chamfer reference fetch`.
#[derive(Debug, Args)]
pub struct ReferenceFetchArgs {
    /// Path to the `.chamfer` bundle.
    pub bundle: PathBuf,
    /// Reference URL (`http://` or `https://`).
    pub url: String,
    /// Title override (defaults to the yt-dlp title).
    #[arg(long)]
    pub title: Option<String>,
    /// Rating from 1 to 5.
    #[arg(long)]
    pub rating: Option<u8>,
    /// Tag to add; repeat for more tags.
    #[arg(long = "tag")]
    pub tags: Vec<String>,
    /// Written summary or takeaway for the reference.
    #[arg(long)]
    pub summary: Option<String>,
    /// Confirm the opt-in external network call to `yt-dlp`.
    #[arg(long)]
    pub yes: bool,
    /// Hard timeout for the `yt-dlp` call in seconds.
    #[arg(long, default_value_t = 30)]
    pub timeout_secs: u64,
    /// Path or name of the yt-dlp executable.
    #[arg(long, default_value = "yt-dlp")]
    pub yt_dlp: String,
    #[command(flatten)]
    pub actor: ActorArgs,
}

/// Execute `chamfer reference ...`.
pub fn cmd_reference(args: ReferenceArgs, json_output: bool) -> Result<String, CliError> {
    match args.command {
        ReferenceCommand::Fetch(fetch) => cmd_reference_fetch(&fetch, json_output),
    }
}

/// Extract the safe metadata fields from one `yt-dlp --dump-single-json` object.
pub(crate) fn metadata_from_ytdlp(value: &Value) -> BTreeMap<String, Value> {
    let mut metadata = BTreeMap::new();
    let texts = [
        ("title", "title"),
        ("uploader", "uploader"),
        ("channel", "channel"),
        ("webpage_url", "webpage_url"),
    ];
    for (key, source) in texts {
        if let Some(text) = value.get(source).and_then(Value::as_str) {
            let trimmed: String = text.chars().take(300).collect();
            if !trimmed.is_empty() {
                metadata.insert(key.into(), Value::String(trimmed));
            }
        }
    }
    if let Some(duration) = value.get("duration").and_then(Value::as_f64) {
        if duration.is_finite() && duration >= 0.0 {
            metadata.insert("duration_seconds".into(), json!(duration));
        }
    }
    if let Some(width) = value.get("width").and_then(Value::as_u64) {
        metadata.insert("width".into(), json!(width));
    }
    if let Some(height) = value.get("height").and_then(Value::as_u64) {
        metadata.insert("height".into(), json!(height));
    }
    if let Some(extractor) = value.get("extractor").and_then(Value::as_str) {
        metadata.insert(
            "extractor".into(),
            Value::String(extractor.chars().take(80).collect()),
        );
    }
    metadata
}

fn read_bounded(mut reader: impl Read, limit: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            return Ok((buffer, false));
        }
        if buffer.len() as u64 + read as u64 > limit {
            return Ok((buffer, true));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn trim_text(text: &str) -> String {
    text.chars().take(400).collect()
}

fn run_ytdlp(
    executable: &str,
    url: &str,
    timeout_secs: u64,
) -> Result<BTreeMap<String, Value>, CliError> {
    if timeout_secs == 0 || timeout_secs > 600 {
        return Err(CliError::Usage(
            "--timeout-secs must be between 1 and 600".into(),
        ));
    }
    let mut child = Command::new(executable)
        .args([
            "--dump-single-json",
            "--no-playlist",
            "--skip-download",
            "--no-warnings",
            "--socket-timeout",
            "15",
        ])
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            CliError::Usage(format!(
                "cannot start '{executable}' ({err}); yt-dlp is an optional external tool, install it yourself and retry"
            ))
        })?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CliError::Usage(format!(
                    "yt-dlp did not finish within {timeout_secs}s and was stopped"
                )));
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (out_bytes, out_truncated) = match stdout {
        Some(pipe) => read_bounded(pipe, MAX_YTDLP_OUTPUT_BYTES)?,
        None => (Vec::new(), false),
    };
    let (err_bytes, _) = match stderr {
        Some(pipe) => read_bounded(pipe, 64 * 1024)?,
        None => (Vec::new(), false),
    };
    if !status.success() {
        let message = trim_text(&String::from_utf8_lossy(&err_bytes));
        return Err(CliError::Usage(format!(
            "yt-dlp failed ({}): {message}",
            status
                .code()
                .map_or_else(|| "no exit code".to_owned(), |code| code.to_string())
        )));
    }
    if out_truncated {
        return Err(CliError::Usage(format!(
            "yt-dlp output exceeded {MAX_YTDLP_OUTPUT_BYTES} bytes; not reading more"
        )));
    }
    let value: Value = serde_json::from_slice(&out_bytes).map_err(|err| {
        CliError::Usage(format!("yt-dlp did not return valid JSON metadata: {err}"))
    })?;
    if !value.is_object() {
        return Err(CliError::Usage(
            "yt-dlp metadata was not a JSON object; nothing stored".into(),
        ));
    }
    Ok(metadata_from_ytdlp(&value))
}

fn cmd_reference_fetch(args: &ReferenceFetchArgs, json_output: bool) -> Result<String, CliError> {
    let url = args.url.trim();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(CliError::Usage(
            "--url must start with http:// or https://".into(),
        ));
    }
    if let Some(rating) = args.rating {
        if !(1..=5).contains(&rating) {
            return Err(CliError::Usage("--rating must be between 1 and 5".into()));
        }
    }
    if !args.yes {
        return Err(CliError::Usage(
            "reference fetch runs an external yt-dlp network command; re-run with --yes to confirm (no background network is ever used)".into(),
        ));
    }
    let actor = args.actor.resolve()?;
    let metadata = run_ytdlp(&args.yt_dlp, url, args.timeout_secs)?;
    let title = args
        .title
        .clone()
        .or_else(|| {
            metadata
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Reference".to_owned());
    let session = open_session(&args.bundle)?;
    let inspect = call_tool(&session, &actor, "project_inspect", json!({}))?;
    let mut next = inspect.data["taste"]["references"]
        .as_array()
        .map_or(1, |items| items.len() + 1);
    let existing: Vec<String> = inspect.data["taste"]["references"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let id = loop {
        let candidate = format!("ref-{next}");
        if !existing.iter().any(|found| found == &candidate) {
            break candidate;
        }
        next += 1;
    };
    let reference = ReferenceItem {
        id: ReferenceId::new(id),
        title: title.chars().take(300).collect(),
        source: url.to_owned(),
        kind: Some("url".into()),
        tags: args.tags.clone(),
        rating: args.rating,
        summary: args.summary.clone().unwrap_or_default(),
        metadata,
    };
    let base_revision = session.revision();
    let output = call_tool(
        &session,
        &actor,
        "op_apply",
        json!({
            "base_revision": base_revision,
            "ops": [{"type": "add_reference", "reference": reference}],
            "intent": format!("reference fetch (yt-dlp, opt-in): {url}")
        }),
    )?;
    emit_output(&output, json_output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_extraction_keeps_bounded_fields_only() {
        let long_title = "x".repeat(500);
        let raw = json!({
            "title": long_title,
            "uploader": "Creator",
            "duration": 42.5,
            "width": 1080,
            "height": 1920,
            "extractor": "example",
            "formats": [{"url": "https://media.example.test/never-stored.mp4"}]
        });
        let metadata = metadata_from_ytdlp(&raw);
        assert_eq!(
            metadata.get("title").and_then(Value::as_str).map(str::len),
            Some(300)
        );
        assert_eq!(metadata["uploader"], "Creator");
        assert_eq!(metadata["duration_seconds"], 42.5);
        assert_eq!(metadata["width"], 1080);
        assert_eq!(metadata["height"], 1920);
        assert_eq!(metadata["extractor"], "example");
        assert!(!metadata.contains_key("formats"));
        assert!(!format!("{metadata:?}").contains("never-stored"));
    }
}
