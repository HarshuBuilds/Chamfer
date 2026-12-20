use chamfer_model::{ClipId, TrackId};
use chamfer_store::Bundle;
use std::path::Path;
use std::process::Command;

fn helper() -> &'static str {
    env!("CARGO_BIN_EXE_chamfer-store-crash-helper")
}

fn run_helper(
    bundle: &Path,
    existing: bool,
    crash_at: &str,
    clip_id: &str,
    start_sec: i64,
) -> std::process::Output {
    Command::new(helper())
        .arg(bundle)
        .arg(if existing { "1" } else { "0" })
        .arg(crash_at)
        .arg(clip_id)
        .arg(start_sec.to_string())
        .output()
        .expect("crash helper should launch")
}

fn clip_ids(bundle: &Bundle) -> Vec<String> {
    bundle
        .project()
        .find_track("V1")
        .unwrap()
        .clips
        .iter()
        .map(|clip| clip.id.to_string())
        .collect()
}

#[test]
fn forced_kill_during_initial_commit_reopens_with_zero_lost_batches() {
    for crash_point in [
        "after_journal",
        "after_snapshot",
        "after_oplog",
        "after_autosave",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Crash.chamfer");
        let output = run_helper(&path, false, crash_point, "clip-1", 0);
        assert!(
            !output.status.success(),
            "helper should be killed at {crash_point}: {:?}",
            output
        );
        // The kill happened after the journal commit point, so the batch must
        // survive with zero loss.
        let recovered = Bundle::open(&path).unwrap();
        assert_eq!(recovered.revision(), 1, "crash point {crash_point}");
        assert_eq!(
            clip_ids(&recovered),
            vec!["clip-1"],
            "crash point {crash_point}"
        );
        assert!(!path.join("history/journal.json").exists());
        assert_eq!(
            recovered.project().find_track("V1").unwrap().clips[0].id,
            ClipId::new("clip-1")
        );
        // The recovered bundle stays writable.
        let mut bundle = recovered;
        let next = chamfer_ops::OpBatch::new(
            bundle.revision(),
            vec![chamfer_ops::Op::RemoveClip {
                track_id: TrackId::new("V1"),
                clip_id: ClipId::new("clip-1"),
            }],
        );
        bundle.apply(next).unwrap();
        drop(bundle);
        let reopened = Bundle::open(&path).unwrap();
        assert_eq!(reopened.revision(), 2);
        assert!(clip_ids(&reopened).is_empty());
    }
}

#[test]
fn forced_kill_during_later_commit_preserves_prior_and_inflight_batches() {
    for crash_point in [
        "after_journal",
        "after_snapshot",
        "after_oplog",
        "after_autosave",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Crash.chamfer");
        let baseline = run_helper(&path, false, "none", "clip-1", 0);
        assert!(baseline.status.success(), "{baseline:?}");

        let crashed = run_helper(&path, true, crash_point, "clip-2", 3);
        assert!(
            !crashed.status.success(),
            "helper should be killed at {crash_point}: {crashed:?}"
        );

        let mut recovered = Bundle::open(&path).unwrap();
        assert_eq!(recovered.revision(), 2, "crash point {crash_point}");
        assert_eq!(
            clip_ids(&recovered),
            vec!["clip-1", "clip-2"],
            "crash point {crash_point}"
        );
        assert!(!path.join("history/journal.json").exists());

        // Undo/redo stacks were reconstructed from the recovered op log.
        recovered.undo().unwrap();
        assert_eq!(recovered.revision(), 3);
        assert_eq!(clip_ids(&recovered), vec!["clip-1"]);
        recovered.undo().unwrap();
        assert_eq!(recovered.revision(), 4);
        assert!(clip_ids(&recovered).is_empty());
        recovered.redo().unwrap();
        recovered.redo().unwrap();
        assert_eq!(clip_ids(&recovered), vec!["clip-1", "clip-2"]);
    }
}

#[test]
fn stress_forced_kills_at_every_commit_point_lose_zero_committed_edits() {
    let points = [
        "after_journal",
        "after_snapshot",
        "after_oplog",
        "after_autosave",
    ];
    for round in 0..8i64 {
        let crash_point = points[round as usize % points.len()];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Stress.chamfer");
        let rounds = 6i64;
        let mut expected = Vec::new();
        for index in 0..rounds {
            let clip_id = format!("clip-{index}");
            let existing = index > 0;
            let crash = if index == 0 || index == rounds - 1 {
                points[(round as usize + index as usize) % points.len()]
            } else {
                crash_point
            };
            let output = run_helper(&path, existing, crash, &clip_id, index * 3);
            assert!(
                !output.status.success(),
                "helper must be killed at {crash} (round {round}): {output:?}"
            );
            expected.push(clip_id);
            let (recovered, report) = Bundle::open_with_report(&path).unwrap();
            assert_eq!(
                recovered.revision(),
                u64::try_from(index + 1).unwrap_or_default(),
                "lost committed batch at round {round}, index {index}, crash {crash}"
            );
            assert_eq!(clip_ids(&recovered), expected);
            assert!(report.journal_replayed || report.repaired);
            assert!(!path.join("history/journal.json").exists());
            // No atomic-write temp files may survive a reopen.
            for dir in [path.clone(), path.join("history"), path.join("autosave")] {
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        assert!(
                            !(name.starts_with('.') && name.ends_with(".tmp")),
                            "stale temp left behind: {name}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn stale_atomic_write_temp_files_are_cleaned_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Temps.chamfer");
    let _bundle = Bundle::create(&path, chamfer_model::Project::new("Temps")).unwrap();
    let stale = [
        path.join(".project.json.4242.tmp"),
        path.join("history/.oplog.json.4242.tmp"),
        path.join("autosave/.project.json.4242.tmp"),
    ];
    for file in &stale {
        std::fs::write(file, b"partial").unwrap();
    }
    let (reopened, report) = Bundle::open_with_report(&path).unwrap();
    assert_eq!(report.cleaned_temp_files, 3);
    assert_eq!(reopened.revision(), 0);
    for file in &stale {
        assert!(!file.exists(), "stale temp not cleaned: {}", file.display());
    }
    // A clean open reports nothing recovered.
    let (_clean, clean_report) = Bundle::open_with_report(&path).unwrap();
    assert_eq!(clean_report, chamfer_store::OpenReport::default());
}

#[test]
fn forced_kill_during_recovery_repair_preserves_dataset() {
    for repair_point in ["repair_snapshot", "repair_oplog", "repair_autosave"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Repair.chamfer");
        let crash = run_helper(&path, false, "after_journal", "clip-1", 0);
        assert!(!crash.status.success(), "{crash:?}");

        // Simulate recovery itself being killed mid-repair.
        let repair = run_helper(&path, true, repair_point, "recover", 0);
        assert!(
            !repair.status.success(),
            "recovery helper must be killed at {repair_point}: {repair:?}"
        );

        // Final reopen must still recover the committed batch cleanly.
        let (recovered, report) = Bundle::open_with_report(&path).unwrap();
        assert_eq!(recovered.revision(), 1, "repair point {repair_point}");
        assert_eq!(clip_ids(&recovered), vec!["clip-1"]);
        assert!(
            report.repaired || report.journal_replayed || report.cleaned_temp_files > 0,
            "recovery report should record repair at {repair_point}: {report:?}"
        );
        assert!(!path.join("history/journal.json").exists());
    }
}

#[test]
fn helper_successful_commit_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ok.chamfer");
    let output = run_helper(&path, false, "none", "clip-1", 0);
    assert!(output.status.success(), "{output:?}");
    let reopened = Bundle::open(&path).unwrap();
    assert_eq!(reopened.revision(), 1);
    assert_eq!(clip_ids(&reopened), vec!["clip-1"]);
}
