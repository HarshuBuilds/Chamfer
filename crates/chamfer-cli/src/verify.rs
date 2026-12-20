//! `chamfer verify` (M6-15, ADR-021): check an exported file against its
//! `export_manifest.json` and the current project bundle without re-rendering.

use crate::{json_text, CliError};
use chamfer_render::manifest::{default_manifest_path, verify_export, VerifyReport};
use chamfer_store::Bundle;
use clap::Args;
use std::path::PathBuf;

/// `chamfer verify`
#[derive(Debug, Args)]
pub struct VerifyArgs {
    /// Project bundle the export was produced from.
    pub bundle: PathBuf,
    /// Exported file to verify (manifest defaults to `export_manifest.json` beside it).
    #[arg(long)]
    pub export: Option<PathBuf>,
    /// Explicit manifest path (default: `export_manifest.json` beside `--export`).
    #[arg(long)]
    pub manifest: Option<PathBuf>,
}

fn human_report(report: &VerifyReport) -> String {
    let status = if report.ok { "OK" } else { "FAILED" };
    let mut text = format!(
        "Export verify: {status} ({} failure(s), {} warning(s))\n",
        report.failures.len(),
        report.warnings.len()
    );
    text.push_str(&format!("  manifest: {}\n", report.manifest_path));
    text.push_str(&format!("  export: {}\n", report.export_path));
    text.push_str(&format!(
        "  revision: exported {}, current {}\n",
        report.exported_revision, report.current_revision
    ));
    for check in &report.checks {
        text.push_str(&format!(
            "  [{}] {}: {}\n",
            check.status.to_ascii_uppercase(),
            check.name,
            check.detail
        ));
    }
    text
}

/// Execute `chamfer verify`. Exits 1 (via [`CliError::Exit`]) when the output,
/// timeline, or assets do not match the manifest, while still printing the
/// report on stdout.
pub fn cmd_verify(args: VerifyArgs, json_output: bool) -> Result<String, CliError> {
    let bundle = Bundle::open(&args.bundle)?;
    let project = bundle.project().clone();
    let sequence = project.sequence().ok_or(CliError::NoSequence)?.clone();
    let manifest_path = match (&args.manifest, &args.export) {
        (Some(path), _) => path.clone(),
        (None, Some(export)) => default_manifest_path(export),
        (None, None) => {
            return Err(CliError::Usage(
                "verify needs --export <file> or --manifest <export_manifest.json>".into(),
            ))
        }
    };
    let report = verify_export(
        &manifest_path,
        &project,
        &sequence,
        bundle.revision(),
        args.export.as_deref(),
    )?;
    let output = if json_output {
        json_text(&serde_json::to_value(&report)?)?
    } else {
        human_report(&report)
    };
    if report.ok {
        Ok(output)
    } else {
        Err(CliError::Exit { code: 1, output })
    }
}
