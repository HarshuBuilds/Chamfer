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

/// Default download URL for the Windows setup downloader (Gyan essentials zip).
pub const DEFAULT_FFMPEG_URL: &str =
    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

/// Paths to the FFmpeg sidecar executables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidecar {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// User-local directory where `chamfer setup ffmpeg` installs the sidecars.
#[must_use]
pub fn local_install_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("Chamfer").join("ffmpeg");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Local")
                .join("Chamfer")
                .join("ffmpeg");
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("chamfer")
                .join("ffmpeg");
        }
    }
    std::env::temp_dir().join("chamfer").join("ffmpeg")
}

/// Built-in search directories for local/portable FFmpeg installs, in order.
#[must_use]
pub fn local_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let local = local_install_dir();
    dirs.push(local.join("bin"));
    dirs.push(local);
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("ffmpeg").join("bin"));
            dirs.push(parent.join("ffmpeg"));
        }
    }
    dirs
}

impl Sidecar {
    /// Locate `ffmpeg` and `ffprobe`.
    ///
    /// Lookup order: explicit environment overrides, `CHAMFER_FFMPEG_DIR`,
    /// local/portable install directories, then `PATH`.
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
    for dir in local_search_dirs() {
        if let Some(found) = find_in_dir(&dir, name) {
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
        "could not find '{name}' on PATH or in the Chamfer local install directory ({}); install FFmpeg, run `chamfer setup ffmpeg`, or set {env_var}",
        local_install_dir().display()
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

/// First line of `ffprobe -version`.
pub fn ffprobe_version(ffprobe: &Path) -> Result<String, MediaError> {
    let output = run_capture(ffprobe, &["-version"])?;
    Ok(output.lines().next().unwrap_or("ffprobe").trim().to_owned())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_dir_prefers_windows_executable_and_ignores_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(find_in_dir(dir.path(), "ffmpeg").is_none());
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        std::fs::write(dir.path().join(name), b"fake").unwrap();
        assert_eq!(
            find_in_dir(dir.path(), "ffmpeg"),
            Some(dir.path().join(name))
        );
    }

    #[test]
    fn local_search_dirs_include_install_and_portable_layouts() {
        let dirs = local_search_dirs();
        assert!(!dirs.is_empty());
        let install = local_install_dir();
        assert!(dirs.iter().any(|dir| dir == &install));
        assert!(dirs.iter().any(|dir| dir == &install.join("bin")));
    }
}
