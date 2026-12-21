//! Version reporting and FFmpeg setup check / downloader (M5-05).

use crate::CliError;
use chamfer_media::{
    ffprobe_version, hardware_candidates, local_install_dir, probe_encoder, resolve_video_encoder,
    EncoderChoice, Sidecar, DEFAULT_FFMPEG_URL,
};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Args)]
pub struct SetupArgs {
    #[command(subcommand)]
    pub command: SetupCommand,
}

#[derive(Debug, Subcommand)]
pub enum SetupCommand {
    /// Check that FFmpeg/ffprobe and an H.264 encoder are available.
    Check(SetupCheckArgs),
    /// Download (or copy) FFmpeg/ffprobe into the Chamfer local install folder.
    Ffmpeg(SetupFfmpegArgs),
    /// Write or print an MCP client config that launches chamferd over stdio.
    Mcp(crate::onboarding::SetupMcpArgs),
    /// Detect a local CLI coding agent or editor and print/merge the Chamfer MCP entry.
    Agent(crate::agent_setup::SetupAgentArgs),
    /// Find, install, or download a whisper.cpp model for transcript analysis.
    Whisper(crate::onboarding::SetupWhisperArgs),
}

#[derive(Debug, Args)]
pub struct SetupCheckArgs {
    /// Exit non-zero when FFmpeg is missing.
    #[arg(long)]
    pub require: bool,
}

#[derive(Debug, Args)]
pub struct SetupFfmpegArgs {
    /// Directory to install `ffmpeg` and `ffprobe` into (default: user-local Chamfer folder).
    #[arg(long)]
    pub install_dir: Option<PathBuf>,
    /// Download URL for a zip/tarball containing ffmpeg and ffprobe.
    #[arg(long)]
    pub url: Option<String>,
    /// Existing archive (.zip/.tar.gz) containing ffmpeg and ffprobe.
    #[arg(long)]
    pub archive: Option<PathBuf>,
    /// Existing folder tree containing ffmpeg and ffprobe.
    #[arg(long)]
    pub from_dir: Option<PathBuf>,
    /// Copy the ffmpeg/ffprobe currently found on PATH or local install.
    #[arg(long)]
    pub use_system: bool,
    /// Expected SHA-256 hex digest of the downloaded archive.
    #[arg(long)]
    pub sha256: Option<String>,
    /// Reinstall even when ffmpeg and ffprobe already exist in the install folder.
    #[arg(long)]
    pub force: bool,
}

/// Static build and runtime version information.
#[must_use]
pub fn version_info() -> Value {
    let sidecar = Sidecar::discover().ok();
    let ffmpeg_version = sidecar.as_ref().and_then(|s| s.ffmpeg_version().ok());
    json!({
        "name": "chamfer",
        "version": env!("CARGO_PKG_VERSION"),
        "commit": env!("CHAMFER_BUILD_COMMIT"),
        "model_schema_version": chamfer_model::MODEL_SCHEMA_VERSION,
        "target": format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "license": "MIT OR Apache-2.0",
        "ffmpeg_found": sidecar.is_some(),
        "ffmpeg_version": ffmpeg_version
    })
}

pub fn cmd_version(json_output: bool) -> Result<String, CliError> {
    let info = version_info();
    if json_output {
        return crate::json_text(&info);
    }
    let mut text = format!(
        "chamfer {}\ncommit: {}\nmodel schema: {}\ntarget: {}\nprofile: {}\nlicense: {}\n",
        info["version"].as_str().unwrap_or("unknown"),
        info["commit"].as_str().unwrap_or("unknown"),
        info["model_schema_version"],
        info["target"].as_str().unwrap_or("unknown"),
        info["profile"].as_str().unwrap_or("unknown"),
        info["license"].as_str().unwrap_or("unknown"),
    );
    match info["ffmpeg_version"].as_str() {
        Some(version) => text.push_str(&format!("ffmpeg: {version}\n")),
        None => text.push_str("ffmpeg: not found (run `chamfer setup ffmpeg`)\n"),
    }
    Ok(text)
}

pub fn cmd_setup(args: &SetupArgs, json_output: bool) -> Result<String, CliError> {
    match &args.command {
        SetupCommand::Check(check) => cmd_setup_check(check, json_output),
        SetupCommand::Ffmpeg(ffmpeg) => cmd_setup_ffmpeg(ffmpeg, json_output),
        SetupCommand::Mcp(mcp) => crate::onboarding::cmd_setup_mcp(mcp, json_output),
        SetupCommand::Agent(agent) => crate::agent_setup::cmd_setup_agent(agent, json_output),
        SetupCommand::Whisper(whisper) => {
            crate::onboarding::cmd_setup_whisper(whisper, json_output)
        }
    }
}

#[must_use]
pub fn check_report() -> Value {
    let install_dir = local_install_dir();
    let base = json!({
        "version": version_info(),
        "install_dir": install_dir.display().to_string(),
        "download_url": DEFAULT_FFMPEG_URL,
    });
    let mut report = match Sidecar::discover() {
        Ok(sidecar) => {
            let ffmpeg_version = sidecar.ffmpeg_version().ok();
            let ffprobe_version = ffprobe_version(&sidecar.ffprobe).ok();
            let candidates: Vec<Value> = hardware_candidates()
                .iter()
                .map(|name| {
                    json!({
                        "name": name,
                        "available": probe_encoder(&sidecar.ffmpeg, name)
                    })
                })
                .collect();
            let auto_encoder = resolve_video_encoder(&sidecar.ffmpeg, EncoderChoice::Auto)
                .unwrap_or_else(|_| "libx264".to_owned());
            json!({
                "ok": true,
                "ffmpeg": {
                    "found": true,
                    "ffmpeg_path": sidecar.ffmpeg.display().to_string(),
                    "ffprobe_path": sidecar.ffprobe.display().to_string(),
                    "ffmpeg_version": ffmpeg_version,
                    "ffprobe_version": ffprobe_version,
                    "auto_encoder": auto_encoder,
                    "hardware_candidates": candidates,
                },
                "hints": []
            })
        }
        Err(err) => json!({
            "ok": false,
            "ffmpeg": {
                "found": false,
                "error": err.to_string(),
                "auto_encoder": null,
                "hardware_candidates": [],
            },
            "hints": [
                "Run `chamfer setup ffmpeg` to download FFmpeg into the user-local Chamfer folder.",
                "Or install FFmpeg yourself and ensure ffmpeg/ffprobe are on PATH or set CHAMFER_FFMPEG_DIR."
            ]
        }),
    };
    if let (Some(target), Some(base_map)) = (report.as_object_mut(), base.as_object()) {
        for (key, value) in base_map {
            target.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    report
}

fn cmd_setup_check(args: &SetupCheckArgs, json_output: bool) -> Result<String, CliError> {
    let report = check_report();
    let ok = report["ok"].as_bool().unwrap_or(false);
    if args.require && !ok {
        return Err(CliError::Usage(
            "FFmpeg is not available; run `chamfer setup ffmpeg` or install FFmpeg".into(),
        ));
    }
    if json_output {
        return crate::json_text(&report);
    }
    let install_dir = report["install_dir"].as_str().unwrap_or("unknown");
    let mut text = String::new();
    if ok {
        text.push_str("FFmpeg setup: OK\n");
        text.push_str(&format!(
            "ffmpeg: {}\n",
            report["ffmpeg"]["ffmpeg_path"]
                .as_str()
                .unwrap_or("unknown")
        ));
        text.push_str(&format!(
            "ffprobe: {}\n",
            report["ffmpeg"]["ffprobe_path"]
                .as_str()
                .unwrap_or("unknown")
        ));
        if let Some(version) = report["ffmpeg"]["ffmpeg_version"].as_str() {
            text.push_str(&format!("version: {version}\n"));
        }
        if let Some(encoder) = report["ffmpeg"]["auto_encoder"].as_str() {
            text.push_str(&format!("auto H.264 encoder: {encoder}\n"));
        }
    } else {
        text.push_str("FFmpeg setup: MISSING\n");
        if let Some(error) = report["ffmpeg"]["error"].as_str() {
            text.push_str(&format!("error: {error}\n"));
        }
    }
    text.push_str(&format!("local install dir: {install_dir}\n"));
    if let Some(hints) = report["hints"].as_array() {
        for hint in hints {
            if let Some(hint) = hint.as_str() {
                text.push_str(&format!("hint: {hint}\n"));
            }
        }
    }
    Ok(text)
}

fn cmd_setup_ffmpeg(args: &SetupFfmpegArgs, json_output: bool) -> Result<String, CliError> {
    let source_count = usize::from(args.archive.is_some())
        + usize::from(args.from_dir.is_some())
        + usize::from(args.url.is_some())
        + usize::from(args.use_system);
    if source_count > 1 {
        return Err(CliError::Usage(
            "choose only one of --archive, --from-dir, --url, or --use-system".into(),
        ));
    }
    let install_dir = args.install_dir.clone().unwrap_or_else(local_install_dir);
    let installed_ffmpeg = install_dir.join(ffmpeg_file_name());
    let installed_ffprobe = install_dir.join(ffprobe_file_name());
    let explicit_source = source_count > 0;
    if !args.force && !explicit_source && installed_ffmpeg.is_file() && installed_ffprobe.is_file()
    {
        let report = installed_report(&install_dir, true, "existing install")?;
        return setup_output(&report, json_output);
    }

    let mut temp_root: Option<PathBuf> = None;
    let (ffmpeg_source, ffprobe_source, description) = if let Some(from_dir) = &args.from_dir {
        if !from_dir.is_dir() {
            return Err(CliError::Usage(format!(
                "--from-dir '{}' is not a directory",
                from_dir.display()
            )));
        }
        let found = find_binaries(from_dir)?;
        (found.0, found.1, format!("folder {}", from_dir.display()))
    } else if args.use_system {
        let sidecar = Sidecar::discover()
            .map_err(|err| CliError::Usage(format!("cannot locate system FFmpeg: {err}")))?;
        (
            sidecar.ffmpeg.clone(),
            sidecar.ffprobe.clone(),
            "system FFmpeg".to_owned(),
        )
    } else {
        let temp = std::env::temp_dir().join(format!("chamfer-setup-{}", std::process::id()));
        if temp.exists() {
            let _ = std::fs::remove_dir_all(&temp);
        }
        std::fs::create_dir_all(&temp)?;
        let guard = TempDirGuard(temp.clone());
        let archive = if let Some(archive) = &args.archive {
            if !archive.is_file() {
                return Err(CliError::Usage(format!(
                    "--archive '{}' is not a file",
                    archive.display()
                )));
            }
            archive.clone()
        } else {
            let url = args.url.as_deref().unwrap_or(DEFAULT_FFMPEG_URL);
            let downloaded = temp.join("ffmpeg-archive.zip");
            eprintln!("Downloading FFmpeg from {url} ...");
            download_file(url, &downloaded)?;
            downloaded
        };
        if let Some(expected) = &args.sha256 {
            let actual = sha256_file(&archive)?;
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                return Err(CliError::Usage(format!(
                    "FFmpeg archive SHA-256 mismatch: expected {}, got {actual}",
                    expected.trim()
                )));
            }
        }
        let extracted = temp.join("extracted");
        extract_archive(&archive, &extracted)?;
        let found = find_binaries(&extracted)?;
        let url = args
            .url
            .clone()
            .unwrap_or_else(|| DEFAULT_FFMPEG_URL.to_owned());
        let _ = std::fs::write(
            temp.join("SOURCE.txt"),
            format!(
                "source: {url}\narchive_sha256: {}\n",
                sha256_file(&archive).unwrap_or_else(|_| "unknown".to_owned())
            ),
        );
        std::mem::forget(guard);
        temp_root = Some(temp.clone());
        (found.0, found.1, format!("archive {url}"))
    };

    std::fs::create_dir_all(&install_dir)?;
    std::fs::copy(&ffmpeg_source, &installed_ffmpeg).map_err(|err| {
        CliError::Usage(format!(
            "cannot install '{}' to '{}': {err}",
            ffmpeg_source.display(),
            installed_ffmpeg.display()
        ))
    })?;
    std::fs::copy(&ffprobe_source, &installed_ffprobe).map_err(|err| {
        CliError::Usage(format!(
            "cannot install '{}' to '{}': {err}",
            ffprobe_source.display(),
            installed_ffprobe.display()
        ))
    })?;
    let report = installed_report(&install_dir, false, &description)?;
    if let Some(temp) = temp_root {
        if let Some(source_note) = temp
            .join("SOURCE.txt")
            .is_file()
            .then_some(temp.join("SOURCE.txt"))
        {
            let _ = std::fs::copy(source_note, install_dir.join("SOURCE.txt"));
        }
        let _ = std::fs::remove_dir_all(temp);
    }
    setup_output(&report, json_output)
}

fn setup_output(report: &Value, json_output: bool) -> Result<String, CliError> {
    if json_output {
        return crate::json_text(report);
    }
    let status = if report["already_installed"].as_bool() == Some(true) {
        "already installed"
    } else {
        "installed"
    };
    let mut text = format!("FFmpeg {status}\n");
    text.push_str(&format!(
        "ffmpeg: {}\n",
        report["ffmpeg_path"].as_str().unwrap_or("unknown")
    ));
    text.push_str(&format!(
        "ffprobe: {}\n",
        report["ffprobe_path"].as_str().unwrap_or("unknown")
    ));
    if let Some(version) = report["ffmpeg_version"].as_str() {
        text.push_str(&format!("version: {version}\n"));
    }
    if let Some(source) = report["source"].as_str() {
        text.push_str(&format!("source: {source}\n"));
    }
    Ok(text)
}

fn installed_report(
    install_dir: &Path,
    already_installed: bool,
    source: &str,
) -> Result<Value, CliError> {
    let ffmpeg = install_dir.join(ffmpeg_file_name());
    let ffprobe = install_dir.join(ffprobe_file_name());
    let sidecar = Sidecar {
        ffmpeg: ffmpeg.clone(),
        ffprobe: ffprobe.clone(),
    };
    let ffmpeg_version = sidecar
        .ffmpeg_version()
        .map_err(|err| CliError::Usage(format!("installed ffmpeg failed to run: {err}")))?;
    let ffprobe_version = ffprobe_version(&ffprobe)
        .map_err(|err| CliError::Usage(format!("installed ffprobe failed to run: {err}")))?;
    Ok(json!({
        "ok": true,
        "installed": true,
        "already_installed": already_installed,
        "install_dir": install_dir.display().to_string(),
        "ffmpeg_path": ffmpeg.display().to_string(),
        "ffprobe_path": ffprobe.display().to_string(),
        "ffmpeg_version": ffmpeg_version,
        "ffprobe_version": ffprobe_version,
        "source": source,
        "version": version_info()
    }))
}

fn ffmpeg_file_name() -> &'static str {
    if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    }
}

fn ffprobe_file_name() -> &'static str {
    if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    }
}

fn find_binaries(root: &Path) -> Result<(PathBuf, PathBuf), CliError> {
    let mut ffmpeg: Option<PathBuf> = None;
    let mut ffprobe: Option<PathBuf> = None;
    let wanted_ffmpeg = ffmpeg_file_name();
    let wanted_ffprobe = ffprobe_file_name();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .map_err(|err| CliError::Usage(format!("cannot read '{}': {err}", dir.display())))?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(std::fs::DirEntry::path);
        for entry in entries {
            seen += 1;
            if seen > 20_000 {
                return Err(CliError::Usage(format!(
                    "search for ffmpeg/ffprobe exceeded 20,000 entries under {}",
                    root.display()
                )));
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if depth < 12 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            // Follow file symlinks (for example WinGet Links shims).
            if !file_type.is_file() && !path.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.eq_ignore_ascii_case(wanted_ffmpeg) {
                ffmpeg.get_or_insert(path);
            } else if name.eq_ignore_ascii_case(wanted_ffprobe) {
                ffprobe.get_or_insert(path);
            }
            if ffmpeg.is_some() && ffprobe.is_some() {
                return Ok((ffmpeg.unwrap_or_default(), ffprobe.unwrap_or_default()));
            }
        }
    }
    match (ffmpeg, ffprobe) {
        (Some(ffmpeg), Some(ffprobe)) => Ok((ffmpeg, ffprobe)),
        (None, _) => Err(CliError::Usage(format!(
            "could not find '{wanted_ffmpeg}' under {}",
            root.display()
        ))),
        (_, None) => Err(CliError::Usage(format!(
            "could not find '{wanted_ffprobe}' under {}",
            root.display()
        ))),
    }
}

pub(crate) fn download_file(url: &str, destination: &Path) -> Result<(), CliError> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(windows)]
    {
        let curl = Command::new("curl.exe")
            .args([
                "-L",
                "--fail",
                "--retry",
                "3",
                "--silent",
                "--show-error",
                "-o",
            ])
            .arg(destination)
            .arg(url)
            .status();
        if curl.is_ok_and(|status| status.success()) && destination.is_file() {
            return Ok(());
        }
        let script = format!(
            "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; Invoke-WebRequest -Uri '{}' -OutFile '{}'",
            escape_single_quotes(url),
            escape_single_quotes(&destination.display().to_string())
        );
        let status = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .status();
        if status.is_ok_and(|status| status.success()) && destination.is_file() {
            return Ok(());
        }
    }
    #[cfg(not(windows))]
    {
        let status = Command::new("curl")
            .args(["-L", "--fail", "--retry", "3", "-o"])
            .arg(destination)
            .arg(url)
            .status();
        if status.is_ok_and(|status| status.success()) && destination.is_file() {
            return Ok(());
        }
    }
    Err(CliError::Usage(format!(
        "failed to download FFmpeg from {url}"
    )))
}

fn extract_archive(archive: &Path, destination: &Path) -> Result<(), CliError> {
    std::fs::create_dir_all(destination)?;
    let tar = Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(destination)
        .status();
    if tar.is_ok_and(|status| status.success()) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let script = format!(
            "$ErrorActionPreference='Stop'; Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            escape_single_quotes(&archive.display().to_string()),
            escape_single_quotes(&destination.display().to_string())
        );
        let status = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .status();
        if status.is_ok_and(|status| status.success()) {
            return Ok(());
        }
    }
    Err(CliError::Usage(format!(
        "cannot extract FFmpeg archive '{}'",
        archive.display()
    )))
}

fn sha256_file(path: &Path) -> Result<String, CliError> {
    #[cfg(windows)]
    {
        let script = format!(
            "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash",
            escape_single_quotes(&path.display().to_string())
        );
        if let Ok(output) = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
        {
            if output.status.success() {
                let hash = String::from_utf8_lossy(&output.stdout)
                    .trim()
                    .to_ascii_lowercase();
                if !hash.is_empty() {
                    return Ok(hash);
                }
            }
        }
        if let Ok(output) = Command::new("certutil")
            .args(["-hashfile"])
            .arg(path)
            .arg("SHA256")
            .output()
        {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(line) = text.lines().nth(1) {
                    let hash: String = line
                        .chars()
                        .filter(|ch| ch.is_ascii_hexdigit())
                        .collect::<String>()
                        .to_ascii_lowercase();
                    if !hash.is_empty() {
                        return Ok(hash);
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(output) = Command::new("sha256sum").arg(path).output() {
            if output.status.success() {
                if let Some(hash) = String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .next()
                {
                    return Ok(hash.to_ascii_lowercase());
                }
            }
        }
    }
    Err(CliError::Usage(format!(
        "cannot compute SHA-256 for '{}'",
        path.display()
    )))
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
fn escape_single_quotes(value: &str) -> String {
    value.replace('\'', "''")
}
