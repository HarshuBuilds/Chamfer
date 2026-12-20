//! M6-07 interchange round trips: EDL, FCPXML, FCP7 XML.

use chamfer_cli::interchange::{
    export_edl, export_fcpxml, export_fcpxml_xml, parse_edl, parse_fcpxml, parse_fcpxml_xml,
    tolerance_frames,
};
use chamfer_model::{Asset, AssetId, AssetKind, Clip, ClipId, Project, Resolution, TrackId};
use chamfer_time::{FrameRate, Tick};

fn secs(value: i64) -> Tick {
    Tick::from_seconds(value).unwrap()
}

fn fixture_project() -> Project {
    let mut project = Project::new_with_rate(
        "Interchange Fixture",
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
    let sequence = project.sequence_mut().unwrap();
    sequence.track_mut(&TrackId::new("V1")).unwrap().clips = vec![opening, middle];
    sequence.track_mut(&TrackId::new("A1")).unwrap().clips = vec![music];
    project.validate().unwrap();
    project
}

fn assert_video_track(parsed: &chamfer_cli::interchange::ParsedTimeline, format: &str) {
    assert_eq!(parsed.name, "Interchange Fixture", "{format} name");
    assert_eq!(parsed.frame_rate.num, 30, "{format} fps");
    assert_eq!(parsed.frame_rate.den, 1, "{format} fps den");
    let tracks: Vec<_> = parsed
        .tracks
        .iter()
        .filter(|track| !track.clips.is_empty())
        .collect();
    assert_eq!(tracks.len(), 2, "{format} track count: {:?}", parsed.tracks);
    let video = parsed
        .tracks
        .iter()
        .find(|track| track.kind == "video")
        .unwrap_or_else(|| panic!("{format} video track missing: {:?}", parsed.tracks));
    assert_eq!(video.clips.len(), 2, "{format} video clips");
    assert_eq!(video.clips[0].name, "Opening");
    assert!(tolerance_frames(video.clips[0].start_frame, 0, 1));
    assert!(tolerance_frames(video.clips[0].duration_frames, 120, 1));
    assert_eq!(video.clips[1].name, "Middle");
    assert!(tolerance_frames(video.clips[1].start_frame, 180, 1));
    assert!(tolerance_frames(video.clips[1].duration_frames, 120, 1));
    let audio = parsed
        .tracks
        .iter()
        .find(|track| track.kind == "audio")
        .unwrap_or_else(|| panic!("{format} audio track missing: {:?}", parsed.tracks));
    assert_eq!(audio.clips.len(), 1);
    assert_eq!(audio.clips[0].name, "Music");
    assert!(tolerance_frames(audio.clips[0].duration_frames, 300, 1));
}

#[test]
fn edl_export_parse_round_trip() {
    let project = fixture_project();
    let edl = export_edl(&project).unwrap();
    assert!(edl.starts_with("TITLE: Interchange Fixture\n"));
    assert!(edl.contains("FCM: NON-DROP FRAME"));
    assert!(edl.contains("001  AX"));
    let parsed = parse_edl(&edl).unwrap();
    assert_video_track(&parsed, "EDL");
    let video = parsed
        .tracks
        .iter()
        .find(|track| track.kind == "video")
        .unwrap();
    assert_eq!(video.clips[0].asset_path.as_deref(), Some("media/one.mp4"));
    // Timecode is 30 fps non-drop: 4 s = 00:00:04:00.
    assert!(edl.contains("00:00:04:00"));
    assert!(chamfer_cli::interchange::tolerance_frames(120, 120, 0));
}

#[test]
fn fcpxml_export_parse_round_trip() {
    let project = fixture_project();
    let xml = export_fcpxml(&project).unwrap();
    assert!(xml.contains("<fcpxml version=\"1.9\">"));
    assert!(xml.contains("frameDuration=\"1/30s\""));
    assert!(xml.contains("<asset-clip"));
    let parsed = parse_fcpxml(&xml).unwrap();
    assert_video_track(&parsed, "FCPXML");
}

#[test]
fn fcpxml_xml_export_parse_round_trip() {
    let project = fixture_project();
    let xml = export_fcpxml_xml(&project).unwrap();
    assert!(xml.contains("<xmeml version=\"4\">"));
    assert!(xml.contains("<clipitem id=\"clipitem-1\">"));
    assert!(xml.contains("<pathurl>media/one.mp4</pathurl>"));
    let parsed = parse_fcpxml_xml(&xml).unwrap();
    assert_video_track(&parsed, "FCP7 XML");
    let video = parsed
        .tracks
        .iter()
        .find(|track| track.kind == "video")
        .unwrap();
    assert_eq!(video.clips[0].asset_path.as_deref(), Some("media/one.mp4"));
}

#[test]
fn invalid_documents_are_rejected() {
    assert!(parse_edl("TITLE: Empty\n").is_err());
    assert!(parse_fcpxml("<fcpxml version=\"1.9\"></fcpxml>").is_err());
    assert!(parse_fcpxml_xml("<xmeml version=\"4\"></xmeml>").is_err());
}
