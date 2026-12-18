use chamfer_model::{
    Caption, CaptionId, Clip, ClipId, Effect, EffectId, Keyframe, KeyframeId, Project, TrackId,
};
use chamfer_ops::{Engine, Op, OpBatch, OverlapPolicy};
use chamfer_time::{Tick, TimeRange};
use proptest::prelude::*;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn track(row: &[u8; 5]) -> TrackId {
    if row[1].is_multiple_of(4) {
        TrackId::new("A1")
    } else {
        TrackId::new("V1")
    }
}

fn policy(row: &[u8; 5]) -> OverlapPolicy {
    match row[4] % 5 {
        0 => OverlapPolicy::Reject,
        1 => OverlapPolicy::Override,
        2 => OverlapPolicy::Push,
        3 => OverlapPolicy::SplitAndInsert,
        _ => OverlapPolicy::Fit,
    }
}

fn target_clip(row: &[u8; 5]) -> ClipId {
    ClipId::new(format!("clip-{}", row[2] % 12))
}

fn decode_op(step: usize, row: &[u8; 5]) -> Op {
    if step < 3 {
        return Op::AddClip {
            track_id: TrackId::new("V1"),
            clip: Clip::new(
                ClipId::new(format!("clip-{step}")),
                format!("seed {step}"),
                secs(i64::from(row[2] % 20)),
                secs(i64::from(row[3] % 5 + 1)),
            ),
            overlap: policy(row),
        };
    }
    match row[0] % 15 {
        0..=3 => Op::AddClip {
            track_id: track(row),
            clip: Clip::new(
                ClipId::new(format!("clip-{step}")),
                format!("clip {step}"),
                secs(i64::from(row[2] % 20)),
                secs(i64::from(row[3] % 5 + 1)),
            ),
            overlap: policy(row),
        },
        4 => Op::RemoveClip {
            track_id: track(row),
            clip_id: target_clip(row),
        },
        5 => Op::SplitClip {
            track_id: track(row),
            clip_id: target_clip(row),
            at: secs(i64::from(row[3] % 20)),
            right_clip_id: ClipId::new(format!("right-{step}")),
        },
        6 => Op::TrimClip {
            track_id: track(row),
            clip_id: target_clip(row),
            start: secs(i64::from(row[2] % 20)),
            duration: secs(i64::from(row[3] % 5 + 1)),
            source_start: secs(i64::from(row[4] % 10)),
        },
        7 => Op::MoveClip {
            clip_id: target_clip(row),
            target_track_id: track(row),
            start: secs(i64::from(row[3] % 20)),
            overlap: policy(row),
        },
        8 => Op::AddEffect {
            track_id: track(row),
            clip_id: target_clip(row),
            effect: Effect::new(EffectId::new(format!("fx-{}", row[2] % 3)), "brightness"),
        },
        9 => Op::RemoveEffect {
            track_id: track(row),
            clip_id: target_clip(row),
            effect_id: EffectId::new(format!("fx-{}", row[2] % 3)),
        },
        10 => Op::AddKeyframe {
            track_id: track(row),
            clip_id: target_clip(row),
            keyframe: Keyframe::new(
                KeyframeId::new(format!("kf-{}", row[2] % 3)),
                "opacity",
                secs(i64::from(row[3] % 5)),
                0.5,
            ),
        },
        11 => Op::RemoveKeyframe {
            track_id: track(row),
            clip_id: target_clip(row),
            keyframe_id: KeyframeId::new(format!("kf-{}", row[2] % 3)),
        },
        12 => Op::AddCaption {
            caption: Caption::new(
                CaptionId::new(format!("cap-{}", row[2] % 4)),
                "caption",
                TimeRange::from_start_duration(
                    secs(i64::from(row[3] % 20)),
                    secs(i64::from(row[4] % 5 + 1)),
                )
                .unwrap(),
            )
            .unwrap(),
        },
        13 => Op::RemoveCaption {
            caption_id: CaptionId::new(format!("cap-{}", row[2] % 4)),
        },
        _ => Op::SetTrackEnabled {
            track_id: track(row),
            enabled: row[3].is_multiple_of(2),
        },
    }
}

fn assert_track_invariants(engine: &Engine) {
    engine.project().validate().unwrap();
    for sequence in &engine.project().sequences {
        for track in &sequence.tracks {
            assert!(
                track.is_sorted_and_disjoint(),
                "track '{}' lost its sorted disjoint invariant",
                track.id
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 1000,
        max_shrink_iters: 0,
        ..ProptestConfig::default()
    })]

    #[test]
    fn random_op_sequences_preserve_invariants_and_undo_restores_state(
        rows in prop::collection::vec(any::<[u8; 5]>(), 1..35)
    ) {
        let mut engine = Engine::new(Project::new("Property")).unwrap();
        let initial = engine.project().clone();
        let mut committed = 0usize;

        for (step, row) in rows.iter().enumerate() {
            let op = decode_op(step, row);
            let batch = OpBatch::new(engine.revision(), vec![op]);
            if engine.apply(batch).is_ok() {
                committed += 1;
            }
            // Both successful and rejected batches must leave a valid document.
            assert_track_invariants(&engine);
        }

        let final_project = engine.project().clone();

        let mut undone = 0usize;
        while engine.can_undo() {
            engine.undo().unwrap();
            undone += 1;
            assert_track_invariants(&engine);
        }
        prop_assert_eq!(undone, committed);
        prop_assert_eq!(engine.project(), &initial);
        prop_assert!(!engine.can_redo() || committed > 0);

        let mut redone = 0usize;
        while engine.can_redo() {
            engine.redo().unwrap();
            redone += 1;
            assert_track_invariants(&engine);
        }
        prop_assert_eq!(redone, committed);
        prop_assert_eq!(engine.project(), &final_project);
    }
}

#[test]
fn deterministic_thousand_op_sequences_cover_all_policies_and_undo() {
    // Additional deterministic sweep with a simple LCG; complements proptest's
    // 1,000 generated cases and guarantees real successful operations.
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut total_committed = 0usize;
    for _case in 0..1000 {
        let mut engine = Engine::new(Project::new("Sweep")).unwrap();
        let initial = engine.project().clone();
        let mut count = 0usize;
        for step in 0..20 {
            let mut row = [0u8; 5];
            for byte in &mut row {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                *byte = (state >> 33) as u8;
            }
            let op = decode_op(step, &row);
            let batch = OpBatch::new(engine.revision(), vec![op]);
            if engine.apply(batch).is_ok() {
                count += 1;
            }
            assert_track_invariants(&engine);
        }
        total_committed += count;
        let final_project = engine.project().clone();
        while engine.can_undo() {
            engine.undo().unwrap();
            assert_track_invariants(&engine);
        }
        assert_eq!(engine.project(), &initial);
        while engine.can_redo() {
            engine.redo().unwrap();
            assert_track_invariants(&engine);
        }
        assert_eq!(engine.project(), &final_project);
    }
    assert!(total_committed > 0, "sweep must exercise real applications");
}
