//! Discovery of external `ffmpeg` / `ffprobe` binaries (ADR-002).

use crate::error::MediaError;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Environment override for the `ffmpeg` executable.
pub const FFMPEG_ENV: &str = "CHAMFER_FFMPEG";
/// Environment override for the `ffprobe` executable.
pub const FFPROBE_ENV: &str = "CHAMFER_FFPROBE";
/// Environment override for the directory holding both executables.
pub const FFMPEG_DIR_ENV: &str = "CHAMFER_FFMPEG_DIR";

/// Paths to the FFmpeg sidecar executables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidecar {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Sidecar {
    /// Locate `ffmpeg` and `ffprobe`.
    ///
    /// Lookup order: explicit environment overrides, then `PATH`.
    pub fn discover() -> Result<Self, MediaError> {
        let ffmpeg = discover_binary("ffmpeg", FFMPEG_ENV)?;
        let ffprobe = discover_binary("ffprobe", FFPROBE_ENV)?;
        Ok(Self { ffmpeg, ffprobe })
    }

    /// Return true when both binaries can be found.
    #[must_use]
    pub fn is_available() -> bool {
        Self::discover().is_ok()
    }

    /// First line of `ffmpeg -version`.
    pub fn ffmpeg_version(&self) -> Result<String, MediaError> {
        let output = run_capture(&self.ffmpeg, &["-version"])?;
        Ok(output.lines().next().unwrap_or("ffmpeg").trim().to_owned())
    }
}

fn discover_binary(name: &str, env_var: &str) -> Result<PathBuf, MediaError> {
    if let Some(value) = std::env::var_os(env_var) {
        let candidate = PathBuf::from(&value);
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(MediaError::SidecarNotFound(format!(
            "{env_var} points to '{}', which is not a file",
            candidate.display()
        )));
    }
    if let Some(dir) = std::env::var_os(FFMPEG_DIR_ENV) {
        if let Some(found) = find_in_dir(Path::new(&dir), name) {
            return Ok(found);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if let Some(found) = find_in_dir(&dir, name) {
                return Ok(found);
            }
        }
    }
    Err(MediaError::SidecarNotFound(format!(
        "could not find '{name}' on PATH; install FFmpeg or set {env_var}"
    )))
}

fn find_in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if cfg!(windows) {
        for extension in ["exe", "cmd", "bat"] {
            let candidate = dir.join(format!("{name}.{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(crate) fn run_capture(program: &Path, args: &[&str]) -> Result<String, MediaError> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|source| MediaError::Spawn {
            program: program.display().to_string(),
            source,
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(MediaError::ToolFailed {
            program: program.display().to_string(),
            message: stderr.trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
