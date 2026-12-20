//! M6-01 branches and versions: fork, apply, diff, merge, cherry-pick, discard.

use chamfer_model::{Asset, AssetId, AssetKind, Clip, ClipId, Project, Resolution, TrackId};
use chamfer_ops::{apply_batch, Op, OpBatch};
use chamfer_store::{diff_projects, BranchStore};
use chamfer_time::{FrameRate, Tick};

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn fixture_project() -> Project {
    let mut project = Project::new_with_rate(
        "Branches",
        FrameRate::FPS_30,
        Resolution {
            width: 640,
            height: 360,
        },
    );
    let mut asset = Asset::new(AssetId::new("asset-1"), "one.mp4", "media/one.mp4");
    asset.kind = AssetKind::Video;
    asset.duration = secs(10);
    project.assets.push(asset);
    let mut clip = Clip::new(ClipId::new("clip-1"), "Opening", secs(0), secs(4));
    clip.asset_id = Some(AssetId::new("asset-1"));
    project
        .sequence_mut()
        .unwrap()
        .track_mut(&TrackId::new("V1"))
        .unwrap()
        .clips = vec![clip];
    project.validate().unwrap();
    project
}

fn track_disabled(enabled: bool) -> Op {
    Op::SetTrackEnabled {
        track_id: TrackId::new("V1"),
        enabled,
    }
}

#[test]
fn branch_apply_diff_merge_and_cherry_pick_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let main = fixture_project();
    let mut store = BranchStore::open(dir.path().join("branches")).unwrap();

    let branch = store.create("alt-cut", 0, &main).unwrap();
    assert_eq!(branch.id, "alt-cut");
    assert_eq!(branch.revision, 0);
    assert!(store.create("alt-cut", 0, &main).is_err());

    let (receipt, updated) = store
        .apply(
            "alt-cut",
            Some(0),
            vec![track_disabled(false)],
            Some("hide V1".into()),
            Some("agent-a".into()),
        )
        .unwrap();
    assert_eq!(receipt.revision, 1);
    assert_eq!(updated.batches.len(), 1);
    assert_eq!(updated.batches[0].id, "b-1");
    assert_eq!(updated.batches[0].actor.as_deref(), Some("agent-a"));

    // Diff of branch vs main reports the difference; main is untouched.
    let diff = store.diff("alt-cut", &main).unwrap();
    assert!(!diff.identical);
    assert_eq!(diff.tracks_changed, vec!["V1".to_owned()]);
    assert!(diff.count >= 1);
    assert!(!diff.summary().is_empty());
    assert!(main.find_track("V1").expect("V1").enabled);

    // Stale base revision is rejected on the branch.
    assert!(store
        .apply("alt-cut", Some(0), vec![track_disabled(true)], None, None)
        .is_err());

    // Second batch on the branch.
    store
        .apply(
            "alt-cut",
            Some(1),
            vec![track_disabled(true)],
            Some("show V1 again".into()),
            Some("agent-a".into()),
        )
        .unwrap();
    assert_eq!(store.get("alt-cut").unwrap().revision, 2);

    // Re-enabling V1 returns the branch to main's state, so the diff is identical.
    let diff = store.diff("alt-cut", &main).unwrap();
    assert!(diff.identical);

    // Merge collects all batches in order; cherry-pick selects one batch.
    let (all_ops, all_ids) = store.merge_ops("alt-cut", None).unwrap();
    assert_eq!(all_ids, vec!["b-1".to_owned(), "b-2".to_owned()]);
    assert_eq!(all_ops.len(), 2);
    let (first_ops, first_ids) = store.merge_ops("alt-cut", Some(&[0])).unwrap();
    assert_eq!(first_ids, vec!["b-1".to_owned()]);
    assert_eq!(first_ops.len(), 1);
    assert!(store.merge_ops("alt-cut", Some(&[9])).is_err());

    // Replay the cherry-picked batch on a copy of main through the op bus.
    let mut merged = main.clone();
    apply_batch(&mut merged, &OpBatch::new(0, first_ops)).unwrap();
    assert!(!merged.find_track("V1").expect("V1").enabled);
    assert!(diff_projects(&main, &merged).count >= 1);

    // Persistence: reopen and see both branches, then discard one.
    let mut reopened = BranchStore::open(dir.path().join("branches")).unwrap();
    assert_eq!(reopened.list().len(), 1);
    assert_eq!(reopened.get("alt-cut").unwrap().batches.len(), 2);
    let other = reopened.create("second", 0, &main).unwrap();
    assert_eq!(other.name, "second");
    assert_eq!(reopened.list().len(), 2);
    assert!(reopened.remove("alt-cut").unwrap());
    assert!(reopened.get("alt-cut").is_none());
    assert!(!reopened.remove("alt-cut").unwrap());
    assert_eq!(reopened.list().len(), 1);
}
