//! Interchange exports beyond OTIO (M6-07): CMX3600 EDL, FCPXML, and FCP7 XML
//! (xmeml). Each exporter has a matching parser so round trips can be checked
//! within frame tolerance. Time is converted at the boundary and kept exact in
//! the Chamfer model.

use chamfer_model::{Clip, Project, Track, TrackKind};
use chamfer_time::{FrameRate, Tick};
use std::collections::BTreeMap;

/// Errors from interchange export/parse.
#[derive(Debug, thiserror::Error)]
pub enum InterchangeError {
    #[error("invalid interchange document: {0}")]
    Invalid(String),
    #[error(transparent)]
    Time(#[from] chamfer_time::TimeError),
}

/// One parsed clip (frame units at the document frame rate).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedClipInfo {
    pub name: String,
    pub start_frame: i64,
    pub duration_frames: i64,
    pub source_start_frame: i64,
    pub asset_path: Option<String>,
}

/// One parsed track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedTrack {
    pub name: String,
    pub kind: String,
    pub clips: Vec<ParsedClipInfo>,
}

/// Parsed document shared by EDL, FCPXML, and FCP7 XML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedTimeline {
    pub name: String,
    pub frame_rate: FrameRate,
    pub tracks: Vec<ParsedTrack>,
}

/// Frame rate as `num/den` when supported, for document headers.
fn rate_label(rate: FrameRate) -> String {
    format!("{}/{}", rate.num, rate.den)
}

fn parse_rate(label: &str) -> Result<FrameRate, InterchangeError> {
    let mut parts = label.trim().split('/');
    let num = parts
        .next()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .ok_or_else(|| InterchangeError::Invalid(format!("bad frame rate '{label}'")))?;
    let den = parts
        .next()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(1);
    FrameRate::new(num, den).map_err(InterchangeError::Time)
}

fn frame_start(rate: FrameRate, tick: Tick) -> i64 {
    rate.ticks_to_frame_rounded(tick)
}

fn clip_duration_frames(rate: FrameRate, clip: &Clip) -> i64 {
    (frame_start(rate, clip.end()) - frame_start(rate, clip.start)).max(1)
}

fn sorted_clips(track: &Track) -> Vec<&Clip> {
    let mut clips: Vec<&Clip> = track.clips.iter().collect();
    clips.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
    clips
}

fn asset_path(project: &Project, clip: &Clip) -> Option<String> {
    clip.asset_id
        .as_ref()
        .and_then(|id| project.asset(id))
        .map(|asset| asset.path.clone())
}

fn kind_label(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "video",
        TrackKind::Audio => "audio",
        TrackKind::Caption => "caption",
    }
}

// Kept for external documents that label tracks by kind without Chamfer metadata.
#[allow(dead_code)]
fn parse_kind(kind: &str) -> TrackKind {
    match kind.trim().to_ascii_lowercase().as_str() {
        "audio" | "a" => TrackKind::Audio,
        "caption" | "subtitle" | "subtitles" => TrackKind::Caption,
        _ => TrackKind::Video,
    }
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// ----------------------------------------------------------------------- EDL

fn timecode(frames: i64, nominal_fps: i64) -> String {
    let fps = nominal_fps.max(1);
    let frames = frames.max(0);
    let ff = frames % fps;
    let total_seconds = frames / fps;
    let ss = total_seconds % 60;
    let mm = (total_seconds / 60) % 60;
    let hh = total_seconds / 3600;
    format!("{hh:02}:{mm:02}:{ss:02}:{ff:02}")
}

fn timecode_frames(code: &str, nominal_fps: i64) -> Result<i64, InterchangeError> {
    let fps = nominal_fps.max(1);
    let parts: Vec<&str> = code.trim().split([':', ';']).collect();
    if parts.len() != 4 {
        return Err(InterchangeError::Invalid(format!("bad timecode '{code}'")));
    }
    let mut values = [0i64; 4];
    for (index, part) in parts.iter().enumerate() {
        values[index] = part
            .trim()
            .parse::<i64>()
            .map_err(|_| InterchangeError::Invalid(format!("bad timecode '{code}'")))?;
    }
    Ok(((values[0] * 60 + values[1]) * 60 + values[2]) * fps + values[3])
}

/// Export the sequence as a CMX3600 EDL (one video/audio channel per track).
pub fn export_edl(project: &Project) -> Result<String, InterchangeError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| InterchangeError::Invalid("project has no sequence".into()))?;
    let rate = sequence.frame_rate;
    let nominal = rate.as_f64().round().max(1.0) as i64;
    let mut out = String::new();
    out.push_str(&format!("TITLE: {}\n", project.name));
    out.push_str("FCM: NON-DROP FRAME\n");
    out.push_str(&format!("* CHAMFER FPS: {}\n", rate_label(rate)));
    let mut event = 1usize;
    for track in &sequence.tracks {
        out.push_str(&format!(
            "* CHAMFER TRACK: {}|{}\n",
            track.name,
            kind_label(track.kind)
        ));
        let channel = if track.kind == TrackKind::Audio {
            "A"
        } else {
            "V"
        };
        for clip in sorted_clips(track) {
            let start = frame_start(rate, clip.start);
            let duration = clip_duration_frames(rate, clip);
            let source = frame_start(rate, clip.source_start);
            out.push_str(&format!(
                "{event:03}  AX       {channel:<6} C        {} {} {} {}\n",
                timecode(start, nominal),
                timecode(start + duration, nominal),
                timecode(source, nominal),
                timecode(source + duration, nominal),
            ));
            out.push_str(&format!("* FROM CLIP NAME: {}\n", clip.name));
            if let Some(path) = asset_path(project, clip) {
                out.push_str(&format!("* SOURCE FILE: {path}\n"));
            }
            event += 1;
        }
    }
    Ok(out)
}

/// Parse a Chamfer-exported CMX3600 EDL into tracks and clips.
pub fn parse_edl(text: &str) -> Result<ParsedTimeline, InterchangeError> {
    let mut title = String::new();
    let mut rate = FrameRate::new(30, 1)?;
    let mut tracks: Vec<ParsedTrack> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(value) = line.strip_prefix("TITLE:") {
            title = value.trim().to_owned();
        } else if let Some(value) = line.strip_prefix("* CHAMFER FPS:") {
            rate = parse_rate(value)?;
        } else if let Some(value) = line.strip_prefix("* CHAMFER TRACK:") {
            let mut parts = value.trim().splitn(2, '|');
            let name = parts.next().unwrap_or("V1").trim().to_owned();
            let kind = parts.next().unwrap_or("video").trim().to_owned();
            if !tracks.iter().any(|track| track.name == name) {
                tracks.push(ParsedTrack {
                    name,
                    kind,
                    clips: Vec::new(),
                });
            }
        } else if let Some(value) = line.strip_prefix("* FROM CLIP NAME:") {
            // EDL comments follow their event line.
            if let Some(track) = tracks.last_mut() {
                if let Some(clip) = track.clips.last_mut() {
                    clip.name = value.trim().to_owned();
                }
            }
        } else if let Some(value) = line.strip_prefix("* SOURCE FILE:") {
            if let Some(track) = tracks.last_mut() {
                if let Some(clip) = track.clips.last_mut() {
                    clip.asset_path = Some(value.trim().to_owned());
                }
            }
        } else if line.starts_with('*') {
            continue;
        } else {
            let tokens: Vec<&str> = line.split_whitespace().collect();
            if tokens.len() < 8 {
                continue;
            }
            // <event> <reel> <channel> <edit> <record_in> <record_out> <src_in> <src_out>
            let channel = tokens[2];
            let nominal = rate.as_f64().round().max(1.0) as i64;
            let record_in = timecode_frames(tokens[4], nominal)?;
            let record_out = timecode_frames(tokens[5], nominal)?;
            let source_in = timecode_frames(tokens[6], nominal)?;
            let is_audio = channel.starts_with('A');
            let track_index = tracks
                .iter()
                .position(|track| track.kind == if is_audio { "audio" } else { "video" });
            let track = match track_index {
                Some(index) => &mut tracks[index],
                None => {
                    tracks.push(ParsedTrack {
                        name: if is_audio { "A1" } else { "V1" }.to_owned(),
                        kind: if is_audio { "audio" } else { "video" }.to_owned(),
                        clips: Vec::new(),
                    });
                    tracks.last_mut().expect("track pushed")
                }
            };
            let name = tokens
                .get(1)
                .map(|value| (*value).to_owned())
                .unwrap_or_else(|| format!("clip-{}", tokens[0]));
            track.clips.push(ParsedClipInfo {
                name,
                start_frame: record_in,
                duration_frames: (record_out - record_in).max(0),
                source_start_frame: source_in,
                asset_path: None,
            });
        }
    }
    if tracks.is_empty() {
        return Err(InterchangeError::Invalid(
            "EDL contains no tracks or events".into(),
        ));
    }
    Ok(ParsedTimeline {
        name: title,
        frame_rate: rate,
        tracks,
    })
}

// -------------------------------------------------------------------- FCPXML

fn xml_time(frames: i64, rate: FrameRate) -> String {
    let frames = frames.max(0);
    if frames == 0 {
        "0s".to_owned()
    } else {
        format!("{}/{}s", frames * i64::from(rate.den), rate.num)
    }
}

fn parse_xml_time(value: &str, rate: FrameRate) -> Result<i64, InterchangeError> {
    let trimmed = value.trim().trim_end_matches('s');
    if trimmed.is_empty() {
        return Ok(0);
    }
    let seconds: f64 = if let Some((num, den)) = trimmed.split_once('/') {
        let num: f64 = num
            .trim()
            .parse()
            .map_err(|_| InterchangeError::Invalid(format!("bad time '{value}'")))?;
        let den: f64 = den
            .trim()
            .parse()
            .map_err(|_| InterchangeError::Invalid(format!("bad time '{value}'")))?;
        if den.abs() < f64::EPSILON {
            return Err(InterchangeError::Invalid(format!("bad time '{value}'")));
        }
        num / den
    } else {
        trimmed
            .parse()
            .map_err(|_| InterchangeError::Invalid(format!("bad time '{value}'")))?
    };
    Ok((seconds * rate.as_f64()).round() as i64)
}

/// Export the sequence as FCPXML 1.9. Chamfer metadata is carried in
/// `chamferTrack` / `chamferKind` attributes so the parser can rebuild tracks.
pub fn export_fcpxml(project: &Project) -> Result<String, InterchangeError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| InterchangeError::Invalid("project has no sequence".into()))?;
    let rate = sequence.frame_rate;
    let frame_duration = format!("{}/{}s", rate.den, rate.num);
    let format_name = format!(
        "FFVideoFormat{}p{}",
        sequence.resolution.height,
        rate.as_f64().round() as u32
    );
    let duration_frames = frame_start(rate, chamfer_audio::sequence_duration(sequence));
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<!DOCTYPE fcpxml>\n");
    out.push_str("<fcpxml version=\"1.9\">\n  <resources>\n");
    out.push_str(&format!(
        "    <format id=\"r1\" name=\"{format_name}\" frameDuration=\"{frame_duration}\" width=\"{}\" height=\"{}\"/>\n",
        sequence.resolution.width, sequence.resolution.height
    ));
    let mut assets: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (index, asset) in project.assets.iter().enumerate() {
        let id = format!("r{}", index + 2);
        assets.insert(asset.id.to_string(), (id, asset.path.clone()));
    }
    for (id, path) in assets.values() {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        out.push_str(&format!(
            "    <asset id=\"{id}\" name=\"{}\" src=\"{}\"/>\n",
            xml_escape(&name),
            xml_escape(path)
        ));
    }
    out.push_str("  </resources>\n  <library>\n    <event name=\"Chamfer\">\n");
    out.push_str(&format!(
        "      <project name=\"{}\">\n        <sequence format=\"r1\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\">\n          <spine>\n",
        xml_escape(&project.name),
        xml_time(duration_frames, rate)
    ));
    for track in &sequence.tracks {
        for clip in sorted_clips(track) {
            let start = frame_start(rate, clip.start);
            let duration = clip_duration_frames(rate, clip);
            let source = frame_start(rate, clip.source_start);
            let reference = clip
                .asset_id
                .as_ref()
                .and_then(|id| assets.get(id.as_str()))
                .map_or_else(|| "r1".to_owned(), |(id, _)| id.clone());
            out.push_str(&format!(
                "            <asset-clip ref=\"{reference}\" name=\"{}\" offset=\"{}\" start=\"{}\" duration=\"{}\" tcFormat=\"NDF\" chamferTrack=\"{}\" chamferKind=\"{}\"/>\n",
                xml_escape(&clip.name),
                xml_time(start, rate),
                xml_time(source, rate),
                xml_time(duration, rate),
                xml_escape(track.name.as_str()),
                xml_escape(kind_label(track.kind)),
            ));
        }
    }
    out.push_str("          </spine>\n        </sequence>\n      </project>\n    </event>\n  </library>\n</fcpxml>\n");
    Ok(out)
}

fn xml_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(
        rest[..end]
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

fn parse_fcpxml_like(text: &str, fcpxml: bool) -> Result<ParsedTimeline, InterchangeError> {
    let mut rate = FrameRate::new(30, 1)?;
    let mut project_name = String::new();
    let mut tracks: Vec<ParsedTrack> = Vec::new();
    let mut current_track: Option<String> = None;
    let mut current_kind = "video".to_owned();
    // Chamfer's exporter emits one element per line.
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("<format") {
            if let Some(value) = xml_attr(line, "frameDuration") {
                rate = parse_xml_time_fraction(&value)?;
            }
        } else if line.starts_with("<project") {
            if let Some(name) = xml_attr(line, "name") {
                project_name = name;
            }
        } else if line.starts_with("<sequence") {
            if let Some(name) = xml_attr(line, "name") {
                if project_name.is_empty() {
                    project_name = name;
                }
            }
        } else if line.starts_with("<asset-clip") || line.starts_with("<clipitem") {
            let name = xml_attr(line, "name").unwrap_or_else(|| "clip".to_owned());
            let (start, duration, source, path) = if fcpxml {
                (
                    xml_attr(line, "offset")
                        .map(|value| parse_xml_time(&value, rate))
                        .transpose()?
                        .unwrap_or(0),
                    xml_attr(line, "duration")
                        .map(|value| parse_xml_time(&value, rate))
                        .transpose()?
                        .unwrap_or(1),
                    xml_attr(line, "start")
                        .map(|value| parse_xml_time(&value, rate))
                        .transpose()?
                        .unwrap_or(0),
                    xml_attr(line, "src"),
                )
            } else {
                (
                    xml_attr(line, "start")
                        .and_then(|value| value.parse::<i64>().ok())
                        .unwrap_or(0),
                    xml_attr(line, "end")
                        .zip(xml_attr(line, "start").and_then(|value| value.parse::<i64>().ok()))
                        .map(|(end, start)| (end.parse::<i64>().unwrap_or(start) - start).max(1))
                        .unwrap_or_else(|| {
                            xml_attr(line, "duration")
                                .and_then(|value| value.parse::<i64>().ok())
                                .unwrap_or(1)
                        }),
                    xml_attr(line, "in")
                        .and_then(|value| value.parse::<i64>().ok())
                        .unwrap_or(0),
                    None,
                )
            };
            let track_name = xml_attr(line, "chamferTrack").unwrap_or_else(|| {
                if let Some(existing) = &current_track {
                    existing.clone()
                } else {
                    current_track = Some("V1".to_owned());
                    "V1".to_owned()
                }
            });
            let kind = xml_attr(line, "chamferKind").unwrap_or_else(|| current_kind.clone());
            let track =
                if let Some(track) = tracks.iter_mut().find(|track| track.name == track_name) {
                    track
                } else {
                    tracks.push(ParsedTrack {
                        name: track_name,
                        kind,
                        clips: Vec::new(),
                    });
                    tracks.last_mut().expect("track pushed")
                };
            track.clips.push(ParsedClipInfo {
                name,
                start_frame: start,
                duration_frames: duration,
                source_start_frame: source,
                asset_path: path,
            });
        } else if !fcpxml && line.starts_with("<track>") {
            current_track = None;
            current_kind = "video".to_owned();
        } else if !fcpxml && line.starts_with("<audio>") {
            current_kind = "audio".to_owned();
            current_track = Some("A1".to_owned());
        } else if !fcpxml && line.starts_with("<video>") {
            current_kind = "video".to_owned();
            current_track = Some("V1".to_owned());
        }
    }
    if tracks.is_empty() {
        return Err(InterchangeError::Invalid(
            "document contains no clips".into(),
        ));
    }
    Ok(ParsedTimeline {
        name: project_name,
        frame_rate: rate,
        tracks,
    })
}

/// Parse the `frameDuration` fraction (`1/30s`) back into a frame rate.
fn parse_xml_time_fraction(value: &str) -> Result<FrameRate, InterchangeError> {
    let trimmed = value.trim().trim_end_matches('s');
    let (num, den) = trimmed
        .split_once('/')
        .ok_or_else(|| InterchangeError::Invalid(format!("bad frameDuration '{value}'")))?;
    let num: u32 = num
        .trim()
        .parse()
        .map_err(|_| InterchangeError::Invalid(format!("bad frameDuration '{value}'")))?;
    let den: u32 = den
        .trim()
        .parse()
        .map_err(|_| InterchangeError::Invalid(format!("bad frameDuration '{value}'")))?;
    if num == 0 {
        return Err(InterchangeError::Invalid(format!(
            "bad frameDuration '{value}'"
        )));
    }
    FrameRate::new(den, num).map_err(InterchangeError::Time)
}

/// Parse a Chamfer-exported FCPXML document.
pub fn parse_fcpxml(text: &str) -> Result<ParsedTimeline, InterchangeError> {
    parse_fcpxml_like(text, true)
}

// ----------------------------------------------------------------- FCP7 XML

/// Export the sequence as FCP7 XML (`xmeml` version 4).
pub fn export_fcpxml_xml(project: &Project) -> Result<String, InterchangeError> {
    let sequence = project
        .sequence()
        .ok_or_else(|| InterchangeError::Invalid("project has no sequence".into()))?;
    let rate = sequence.frame_rate;
    let nominal = rate.as_f64().round().max(1.0) as i64;
    let ntsc = if (rate.num == 30000 && rate.den == 1001) || (rate.num == 24000 && rate.den == 1001)
    {
        "TRUE"
    } else {
        "FALSE"
    };
    let total_frames = frame_start(rate, chamfer_audio::sequence_duration(sequence));
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<!DOCTYPE xmeml>\n");
    out.push_str("<xmeml version=\"4\">\n");
    out.push_str(&format!(
        "  <sequence id=\"sequence-1\">\n    <name>{}</name>\n    <duration>{total_frames}</duration>\n    <rate><timebase>{nominal}</timebase><ntsc>{ntsc}</ntsc></rate>\n    <media>\n",
        xml_escape(&project.name)
    ));
    let mut file_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut clip_counter = 1usize;
    let mut emit_container = |out: &mut String, tag: &str, kind: &str| {
        out.push_str(&format!("      <{tag}>\n"));
        for track in &sequence.tracks {
            let matches = match kind {
                "video" => track.kind != TrackKind::Audio,
                _ => track.kind == TrackKind::Audio,
            };
            if !matches {
                continue;
            }
            out.push_str(&format!(
                "        <track chamferTrack=\"{}\" chamferKind=\"{}\">\n",
                xml_escape(track.name.as_str()),
                kind_label(track.kind)
            ));
            for clip in sorted_clips(track) {
                let start = frame_start(rate, clip.start);
                let duration = clip_duration_frames(rate, clip);
                let source = frame_start(rate, clip.source_start);
                let path = asset_path(project, clip);
                let file_id = match &path {
                    Some(path) => {
                        let next = file_ids.len() + 1;
                        let id = file_ids
                            .entry(path.clone())
                            .or_insert_with(|| format!("file-{next}"))
                            .clone();
                        Some(id)
                    }
                    None => None,
                };
                out.push_str(&format!(
                    "          <clipitem id=\"clipitem-{clip_counter}\">\n            <name>{}</name>\n            <duration>{total_frames}</duration>\n            <rate><timebase>{nominal}</timebase><ntsc>{ntsc}</ntsc></rate>\n            <start>{start}</start>\n            <end>{}</end>\n            <in>{source}</in>\n            <out>{}</out>\n",
                    xml_escape(&clip.name),
                    start + duration,
                    source + duration,
                ));
                if let (Some(path), Some(file_id)) = (&path, &file_id) {
                    out.push_str(&format!(
                        "            <file id=\"{file_id}\"><name>{}</name><pathurl>{}</pathurl><rate><timebase>{nominal}</timebase><ntsc>{ntsc}</ntsc></rate></file>\n",
                        xml_escape(
                            path.rsplit(['/', '\\']).next().unwrap_or(path)
                        ),
                        xml_escape(path),
                    ));
                }
                out.push_str("          </clipitem>\n");
                clip_counter += 1;
            }
            out.push_str("        </track>\n");
        }
        out.push_str(&format!("      </{tag}>\n"));
    };
    emit_container(&mut out, "video", "video");
    emit_container(&mut out, "audio", "audio");
    out.push_str("    </media>\n  </sequence>\n</xmeml>\n");
    Ok(out)
}

/// Parse a Chamfer-exported FCP7 XML (`xmeml`) document.
pub fn parse_fcpxml_xml(text: &str) -> Result<ParsedTimeline, InterchangeError> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut rate = FrameRate::new(30, 1)?;
    let mut name = String::new();
    let mut tracks: Vec<ParsedTrack> = Vec::new();
    let mut current_kind = "video".to_owned();
    let mut current_track: Option<String> = None;
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index];
        if let Some(value) = xml_tag_value(line, "name") {
            if name.is_empty() && line.starts_with("<name>") {
                name = value;
            }
        } else if line == "<video>" {
            current_kind = "video".to_owned();
            current_track = None;
        } else if line == "<audio>" {
            current_kind = "audio".to_owned();
            current_track = None;
        } else if line.starts_with("<track") {
            let track_name = xml_attr(line, "chamferTrack").unwrap_or_else(|| {
                if current_kind == "audio" {
                    format!(
                        "A{}",
                        tracks.iter().filter(|t| t.kind == "audio").count() + 1
                    )
                } else {
                    format!(
                        "V{}",
                        tracks.iter().filter(|t| t.kind != "audio").count() + 1
                    )
                }
            });
            let kind = xml_attr(line, "chamferKind").unwrap_or_else(|| current_kind.clone());
            if !tracks.iter().any(|track| track.name == track_name) {
                tracks.push(ParsedTrack {
                    name: track_name.clone(),
                    kind,
                    clips: Vec::new(),
                });
            }
            current_track = Some(track_name);
        } else if line.starts_with("<rate>") && tracks.iter().all(|track| track.clips.is_empty()) {
            if let Some(timebase) =
                xml_tag_value(line, "timebase").and_then(|value| value.parse::<u32>().ok())
            {
                let ntsc = xml_tag_value(line, "ntsc").as_deref() == Some("TRUE");
                rate = if ntsc {
                    FrameRate::new(timebase.saturating_mul(1000), 1001)?
                } else {
                    FrameRate::new(timebase, 1)?
                };
            }
        } else if line.starts_with("<clipitem") {
            let mut clip_name = String::new();
            let mut start = 0i64;
            let mut end = 0i64;
            let mut source_in = 0i64;
            let mut pathurl: Option<String> = None;
            let mut cursor = index + 1;
            while cursor < lines.len() {
                let inner = lines[cursor];
                if inner.starts_with("</clipitem>") {
                    break;
                }
                if inner.starts_with("<name>") && clip_name.is_empty() {
                    clip_name = xml_tag_value(inner, "name").unwrap_or_default();
                } else if let Some(value) = xml_tag_value(inner, "start") {
                    start = value.parse().unwrap_or(0);
                } else if let Some(value) = xml_tag_value(inner, "end") {
                    end = value.parse().unwrap_or(0);
                } else if let Some(value) = xml_tag_value(inner, "in") {
                    source_in = value.parse().unwrap_or(0);
                } else if inner.starts_with("<file") {
                    pathurl = xml_attr(inner, "src").or(pathurl);
                }
                if let Some(value) = xml_tag_value(inner, "pathurl") {
                    pathurl = Some(value);
                }
                cursor += 1;
            }
            let track_name = current_track.clone().unwrap_or_else(|| {
                let fallback = if current_kind == "audio" {
                    "A1".to_owned()
                } else {
                    "V1".to_owned()
                };
                current_track = Some(fallback.clone());
                fallback
            });
            let track =
                if let Some(track) = tracks.iter_mut().find(|track| track.name == track_name) {
                    track
                } else {
                    tracks.push(ParsedTrack {
                        name: track_name,
                        kind: current_kind.clone(),
                        clips: Vec::new(),
                    });
                    tracks.last_mut().expect("track pushed")
                };
            track.clips.push(ParsedClipInfo {
                name: clip_name,
                start_frame: start,
                duration_frames: (end - start).max(1),
                source_start_frame: source_in,
                asset_path: pathurl,
            });
            index = cursor;
        }
        index += 1;
    }
    if tracks.is_empty() {
        return Err(InterchangeError::Invalid(
            "xmeml document contains no tracks".into(),
        ));
    }
    Ok(ParsedTimeline {
        name,
        frame_rate: rate,
        tracks,
    })
}

fn xml_tag_value(line: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = line.find(&open)? + open.len();
    let end = line[start..].find(&close)? + start;
    Some(
        line[start..end]
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

/// Convert a parsed timeline back to frame-count comparisons used by tests.
#[must_use]
pub fn tolerance_frames(a: i64, b: i64, tolerance: i64) -> bool {
    (a - b).abs() <= tolerance.abs()
}
