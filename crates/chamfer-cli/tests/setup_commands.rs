use chamfer_cli::{try_execute_args, CliError};
use chamfer_media::Sidecar;
use serde_json::Value;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;

fn run(args: &[&str]) -> Result<String, CliError> {
    let mut full = vec!["chamfer".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    try_execute_args(full)
}

fn run_json(args: &[&str]) -> Value {
    let mut full = vec!["chamfer".to_owned(), "--json".to_owned()];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    let output = try_execute_args(full).expect("command should succeed");
    serde_json::from_str(&output).expect("output should be valid JSON")
}

fn exe_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn copyable_pair_runs(dir: &Path, scratch: &Path) -> bool {
    let ffmpeg = dir.join(exe_name("ffmpeg"));
    let ffprobe = dir.join(exe_name("ffprobe"));
    if !ffmpeg.is_file() || !ffprobe.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        let _ = scratch;
        // Chocolatey shims are small launchers tied to their original location
        // and break when copied; real Gyan FFmpeg executables are much larger.
        std::fs::metadata(&ffmpeg).is_ok_and(|meta| meta.len() > 1_000_000)
            && std::fs::metadata(&ffprobe).is_ok_and(|meta| meta.len() > 1_000_000)
    }
    #[cfg(not(windows))]
    {
        let probe_dir = scratch.join("probe");
        let _ = std::fs::remove_dir_all(&probe_dir);
        if std::fs::create_dir_all(&probe_dir).is_err() {
            return false;
        }
        let ffmpeg_dst = probe_dir.join(exe_name("ffmpeg"));
        let ffprobe_dst = probe_dir.join(exe_name("ffprobe"));
        if std::fs::copy(&ffmpeg, &ffmpeg_dst).is_err()
            || std::fs::copy(&ffprobe, &ffprobe_dst).is_err()
        {
            return false;
        }
        let runs = |path: &Path| {
            Command::new(path)
                .arg("-version")
                .output()
                .is_ok_and(|output| output.status.success())
        };
        runs(&ffmpeg_dst) && runs(&ffprobe_dst)
    }
}

fn find_copyable_source_dir(sidecar: &Sidecar, scratch: &Path) -> PathBuf {
    if let (Some(ffmpeg_dir), Some(ffprobe_dir)) =
        (sidecar.ffmpeg.parent(), sidecar.ffprobe.parent())
    {
        if ffmpeg_dir == ffprobe_dir && copyable_pair_runs(ffmpeg_dir, scratch) {
            return ffmpeg_dir.to_path_buf();
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in [&sidecar.ffmpeg, &sidecar.ffprobe] {
        for ancestor in path.ancestors().skip(1).take(3) {
            let mut candidates = vec![
                ancestor.join("lib").join("ffmpeg").join("tools"),
                ancestor.join("lib").join("ffmpeg"),
            ];
            candidates.push(ancestor.to_path_buf());
            for candidate in candidates {
                if candidate.is_dir() && !roots.iter().any(|root| root == &candidate) {
                    roots.push(candidate);
                }
            }
        }
    }
    for root in roots {
        let mut stack = vec![(root, 0usize)];
        let mut seen = 0usize;
        while let Some((dir, depth)) = stack.pop() {
            if copyable_pair_runs(&dir, scratch) {
                return dir;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs = Vec::new();
            for entry in entries.filter_map(Result::ok) {
                seen += 1;
                if seen > 20_000 {
                    break;
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) && depth < 12 {
                    subdirs.push(entry.path());
                }
            }
            subdirs.sort();
            stack.extend(subdirs.into_iter().map(|dir| (dir, depth + 1)));
        }
    }
    panic!(
        "could not find a runnable ffmpeg/ffprobe pair near {}",
        sidecar.ffmpeg.display()
    );
}

#[test]
fn version_reports_build_and_runtime_info() {
    let info = run_json(&["version"]);
    assert_eq!(info["name"], "chamfer");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        info["model_schema_version"],
        chamfer_model::MODEL_SCHEMA_VERSION
    );
    assert!(info["target"]
        .as_str()
        .is_some_and(|target| !target.is_empty()));
    assert!(!info["commit"].as_str().unwrap_or_default().is_empty());
    assert_eq!(info["license"], "MIT OR Apache-2.0");
    let human = run(&["version"]).expect("version text");
    assert!(human.contains("chamfer "));
    assert!(human.contains("model schema:"));
}

#[test]
fn setup_check_reports_ffmpeg_paths_or_actionable_hints() {
    let report = run_json(&["setup", "check"]);
    assert!(report["install_dir"]
        .as_str()
        .is_some_and(|dir| !dir.is_empty()));
    assert_eq!(report["download_url"], chamfer_media::DEFAULT_FFMPEG_URL);
    if report["ok"] == true {
        assert!(report["ffmpeg"]["ffmpeg_path"].as_str().is_some());
        assert!(report["ffmpeg"]["ffprobe_path"].as_str().is_some());
        assert!(report["ffmpeg"]["auto_encoder"].as_str().is_some());
        assert!(report["ffmpeg"]["hardware_candidates"].is_array());
        assert!(run(&["setup", "check", "--require"]).is_ok());
    } else {
        assert_eq!(report["ffmpeg"]["found"], false);
        assert!(report["hints"]
            .as_array()
            .is_some_and(|hints| !hints.is_empty()));
        assert!(matches!(
            run(&["setup", "check", "--require"]),
            Err(CliError::Usage(_))
        ));
    }
}

#[test]
fn setup_ffmpeg_installs_from_folder_and_detects_existing_install() {
    let sidecar = match Sidecar::discover() {
        Ok(sidecar) => sidecar,
        Err(err) => {
            eprintln!("skipping setup install test: {err}");
            return;
        }
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let source_dir = find_copyable_source_dir(&sidecar, dir.path());
    let install_dir = dir.path().join("installed");
    let installed = run_json(&[
        "setup",
        "ffmpeg",
        "--from-dir",
        source_dir.to_str().unwrap(),
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert_eq!(installed["ok"], true);
    assert_eq!(installed["already_installed"], false);
    assert!(installed["ffmpeg_version"]
        .as_str()
        .is_some_and(|version| version.contains("ffmpeg")));
    assert!(install_dir.join(exe_name("ffmpeg")).is_file());
    assert!(install_dir.join(exe_name("ffprobe")).is_file());

    let again = run_json(&[
        "setup",
        "ffmpeg",
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert_eq!(again["ok"], true);
    assert_eq!(again["already_installed"], true);

    let missing = run(&[
        "setup",
        "ffmpeg",
        "--from-dir",
        dir.path().join("nope").to_str().unwrap(),
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert!(matches!(missing, Err(CliError::Usage(_))));

    let conflicting = run(&[
        "setup",
        "ffmpeg",
        "--from-dir",
        source_dir.to_str().unwrap(),
        "--use-system",
        "--install-dir",
        install_dir.to_str().unwrap(),
    ]);
    assert!(matches!(conflicting, Err(CliError::Usage(_))));
    assert!(Path::new(source_dir.to_str().unwrap()).is_dir());
}
