use chamfer_cli::otio::{export_otio, parse_otio, validate_otio};
use chamfer_model::{Asset, AssetId, AssetKind, Clip, ClipId, Project, Resolution, TrackId};
use chamfer_time::{FrameRate, Tick, TICKS_PER_SECOND};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn fixture_project() -> Project {
    let mut project = Project::new_with_rate(
        "Otio Fixture",
        FrameRate::FPS_30,
        Resolution {
            width: 1920,
            height: 1080,
        },
    );
    for (id, name, path) in [
        ("asset-1", "One", "media/one.mp4"),
        ("asset-2", "Two", "media/two.mp4"),
    ] {
        let mut asset = Asset::new(AssetId::new(id), name, path);
        asset.kind = AssetKind::Video;
        asset.duration = secs(20);
        project.assets.push(asset);
    }
    let mut opening = Clip::new(ClipId::new("clip-1"), "Opening", secs(0), secs(4));
    opening.asset_id = Some(AssetId::new("asset-1"));
    let mut middle = Clip::new(ClipId::new("clip-2"), "Middle", secs(6), secs(4));
    middle.asset_id = Some(AssetId::new("asset-2"));
    let mut music = Clip::new(ClipId::new("clip-a"), "Music", secs(0), secs(10));
    music.asset_id = Some(AssetId::new("asset-1"));
    project
        .sequence_mut()
        .unwrap()
        .track_mut(&TrackId::new("V1"))
        .unwrap()
        .clips = vec![opening, middle];
    project
        .sequence_mut()
        .unwrap()
        .track_mut(&TrackId::new("A1"))
        .unwrap()
        .clips = vec![music];
    project.validate().unwrap();
    project
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/otio/three_clips.otio")
}

#[test]
fn exported_otio_matches_committed_fixture() {
    let project = fixture_project();
    let sequence = project.sequence().unwrap();
    let exported = export_otio(&project, sequence).unwrap();
    validate_otio(&exported).unwrap();

    let fixture_text = fs::read_to_string(fixture_path()).expect("fixture file exists");
    let fixture: Value = serde_json::from_str(&fixture_text).expect("fixture is JSON");
    assert_eq!(exported, fixture, "exporter output drifted from fixture");
}

#[test]
fn fixture_round_trip_matches_tracks_clips_and_ranges() {
    let project = fixture_project();
    let sequence = project.sequence().unwrap();
    let exported = export_otio(&project, sequence).unwrap();
    let parsed = parse_otio(&exported).unwrap();
    assert_eq!(parsed.name, "Otio Fixture");
    let track_names: Vec<&str> = parsed
        .tracks
        .iter()
        .map(|track| track.name.as_str())
        .collect();
    assert_eq!(track_names, vec!["V1", "A1", "C1"]);
    let track_kinds: Vec<&str> = parsed
        .tracks
        .iter()
        .map(|track| track.kind.as_str())
        .collect();
    assert_eq!(track_kinds, vec!["Video", "Audio", "Video"]);

    let video = &parsed.tracks[0];
    assert_eq!(video.gap_count, 1, "2s gap between clips at 30fps");
    assert_eq!(video.clips.len(), 2);
    assert_eq!(video.clips[0].name, "Opening");
    assert_eq!(video.clips[0].clip_id.as_deref(), Some("clip-1"));
    assert_eq!(video.clips[0].start_frame, 0);
    assert_eq!(video.clips[0].duration_frames, 120);
    assert_eq!(video.clips[0].source_start_frame, 0);
    assert_eq!(video.clips[0].media_url.as_deref(), Some("media/one.mp4"));

    assert_eq!(video.clips[1].name, "Middle");
    assert_eq!(video.clips[1].clip_id.as_deref(), Some("clip-2"));
    assert_eq!(video.clips[1].start_frame, 180, "6s at 30fps");
    assert_eq!(video.clips[1].duration_frames, 120);
    assert_eq!(video.clips[1].source_start_frame, 0);
    assert_eq!(video.clips[1].media_url.as_deref(), Some("media/two.mp4"));

    let audio = &parsed.tracks[1];
    assert_eq!(audio.gap_count, 0);
    assert_eq!(audio.clips.len(), 1);
    assert_eq!(audio.clips[0].name, "Music");
    assert_eq!(audio.clips[0].start_frame, 0);
    assert_eq!(audio.clips[0].duration_frames, 300);
    assert_eq!(audio.clips[0].media_url.as_deref(), Some("media/one.mp4"));

    let caption_track = &parsed.tracks[2];
    assert!(caption_track.clips.is_empty());
    assert_eq!(caption_track.gap_count, 0);

    // Every clip range in the parsed OTIO matches the project's ticks at 30fps.
    let v1 = sequence.track(&TrackId::new("V1")).unwrap();
    for (clip, parsed_clip) in v1.clips.iter().zip(&video.clips) {
        assert_eq!(
            parsed_clip.duration_frames,
            clip.duration.get() / (TICKS_PER_SECOND / 30)
        );
        assert_eq!(
            parsed_clip.start_frame,
            clip.start.get() / (TICKS_PER_SECOND / 30)
        );
    }
}

#[test]
fn ntsc_rate_is_preserved_in_otio_metadata_and_rational_time() {
    let mut project = Project::new_with_rate("Ntsc", FrameRate::FPS_29_97, Resolution::default());
    let mut clip = Clip::new(ClipId::new("clip-1"), "One", Tick::ZERO, secs(1));
    clip.asset_id = None;
    project
        .sequence_mut()
        .unwrap()
        .track_mut(&TrackId::new("V1"))
        .unwrap()
        .clips
        .push(clip);
    let sequence = project.sequence().unwrap();
    let exported = export_otio(&project, sequence).unwrap();
    assert_eq!(exported["metadata"]["chamfer"]["frame_rate_num"], 30000);
    assert_eq!(exported["metadata"]["chamfer"]["frame_rate_den"], 1001);
    let clip_value = &exported["tracks"]["children"][0]["children"][0];
    let rate = clip_value["source_range"]["start_time"]["rate"]
        .as_f64()
        .unwrap();
    assert!((rate - 29.970_029_970_029_97).abs() < 1e-9);
    assert_eq!(
        clip_value["media_reference"]["OTIO_SCHEMA"],
        "MissingReference.1"
    );
    let parsed = parse_otio(&exported).unwrap();
    assert_eq!(parsed.tracks[0].clips.len(), 1);
    assert_eq!(parsed.tracks[0].clips[0].media_url, None);
}

#[test]
fn malformed_otio_is_rejected() {
    for bad in [
        serde_json::json!({}),
        serde_json::json!({"OTIO_SCHEMA": "Timeline.1", "name": "x"}),
        serde_json::json!({
            "OTIO_SCHEMA": "Timeline.1",
            "name": "x",
            "tracks": {"OTIO_SCHEMA": "Stack.1", "children": [{"OTIO_SCHEMA": "Track.1", "name": "t", "kind": "Bogus", "children": []}]}
        }),
        serde_json::json!({
            "OTIO_SCHEMA": "Timeline.1",
            "name": "x",
            "tracks": {"OTIO_SCHEMA": "Stack.1", "children": [{"OTIO_SCHEMA": "Track.1", "name": "t", "kind": "Video", "children": [{"OTIO_SCHEMA": "Unknown.1"}]}]}
        }),
    ] {
        assert!(parse_otio(&bad).is_err(), "expected rejection for {bad}");
    }
}
