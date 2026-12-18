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
fn helper_successful_commit_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ok.chamfer");
    let output = run_helper(&path, false, "none", "clip-1", 0);
    assert!(output.status.success(), "{output:?}");
    let reopened = Bundle::open(&path).unwrap();
    assert_eq!(reopened.revision(), 1);
    assert_eq!(clip_ids(&reopened), vec!["clip-1"]);
}
