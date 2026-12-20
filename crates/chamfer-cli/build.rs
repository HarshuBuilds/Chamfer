use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=CHAMFER_GIT_COMMIT");
    if let Ok(output) = Command::new("git")
        .args(["rev-parse", "--git-path", "HEAD"])
        .output()
    {
        if output.status.success() {
            let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !raw.is_empty() {
                let head = PathBuf::from(&raw);
                let absolute = if head.is_absolute() {
                    head
                } else {
                    std::env::current_dir()
                        .map(|dir| dir.join(&head))
                        .unwrap_or(head)
                };
                println!("cargo:rerun-if-changed={}", absolute.display());
            }
        }
    }
    let commit = std::env::var("CHAMFER_GIT_COMMIT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "--short=12", "HEAD"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=CHAMFER_BUILD_COMMIT={commit}");
}
