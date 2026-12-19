//! Crash-test helper used by forced-kill recovery integration tests.
//!
//! Usage: `chamfer-store-crash-helper <bundle> <existing:0|1> <crash_at> <clip_id> <start_sec>`
//!
//! `crash_at` is one of `none`, `after_journal`, `after_snapshot`, `after_oplog`,
//! `after_autosave`, `repair_snapshot`, `repair_oplog`, `repair_autosave`. In
//! debug builds, matching points abort the process inside the store commit or
//! repair protocol. When `clip_id` is `recover`, the helper only opens the
//! bundle (triggering journal replay/repair) and prints the `OpenReport` JSON.

use chamfer_model::{Clip, ClipId, Project, TrackId};
use chamfer_ops::{Op, OpBatch, OverlapPolicy};
use chamfer_store::{Bundle, StoreError};
use chamfer_time::Tick;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 6 {
        eprintln!("usage: chamfer-store-crash-helper <bundle> <existing:0|1> <crash_at> <clip_id> <start_sec>");
        return ExitCode::from(2);
    }
    let path = &args[1];
    let existing = args[2] == "1";
    let crash_at = &args[3];
    let clip_id = &args[4];
    let start_sec: i64 = match args[5].parse() {
        Ok(value) => value,
        Err(_) => {
            eprintln!("invalid start_sec");
            return ExitCode::from(2);
        }
    };

    let result = match run(path, existing, crash_at, clip_id, start_sec) {
        Ok(()) => Ok(()),
        Err(err) => Err(err),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("crash helper error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    path: &str,
    existing: bool,
    crash_at: &str,
    clip_id: &str,
    start_sec: i64,
) -> Result<(), StoreError> {
    if crash_at == "none" {
        std::env::remove_var("CHAMFER_TEST_CRASH_AT");
    } else {
        std::env::set_var("CHAMFER_TEST_CRASH_AT", crash_at);
    }
    if clip_id == "recover" {
        let (_bundle, report) = Bundle::open_with_report(path)?;
        println!(
            "{}",
            serde_json::to_string(&report).map_err(|err| StoreError::Corrupt(err.to_string()))?
        );
        return Ok(());
    }
    let mut bundle = if existing {
        Bundle::open(path)?
    } else {
        Bundle::create(path, Project::new("Crash Test"))?
    };
    let secs = i64::from(i32::try_from(start_sec).unwrap_or(0));
    let clip = Clip::new(
        ClipId::new(clip_id),
        clip_id,
        Tick::from_seconds(secs).map_err(chamfer_ops::OpError::from)?,
        Tick::from_seconds(2).map_err(chamfer_ops::OpError::from)?,
    );
    let revision = bundle.revision();
    let batch = OpBatch::new(
        revision,
        vec![Op::AddClip {
            track_id: TrackId::new("V1"),
            clip,
            overlap: OverlapPolicy::Reject,
        }],
    );
    bundle.apply(batch)?;
    Ok(())
}
