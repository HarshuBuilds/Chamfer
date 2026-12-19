//! ffprobe JSON parsing and v1 media validation.

use crate::error::MediaError;
use crate::sidecar::run_capture;
use chamfer_time::{FrameRate, Tick, TICKS_PER_SECOND};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::str::FromStr;

/// Parsed media metadata in exact model units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaProbe {
    pub path: String,
    pub container: String,
    pub format_long_name: String,
    pub duration: Tick,
    pub bit_rate: Option<u64>,
    pub size_bytes: Option<u64>,
    pub video: Option<VideoStreamInfo>,
    pub audio: Option<AudioStreamInfo>,
}

/// First video stream metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoStreamInfo {
    pub index: u32,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub frame_rate: Option<FrameRate>,
    pub avg_frame_rate: Option<FrameRate>,
    pub rotation_degrees: i32,
    pub pixel_format: Option<String>,
    pub duration: Tick,
    pub frame_count: Option<u64>,
    /// True when `r_frame_rate` and `avg_frame_rate` differ (variable frame rate).
    pub is_vfr: bool,
}

impl VideoStreamInfo {
    /// Display dimensions after normalizing rotation metadata.
    #[must_use]
    pub fn display_dimensions(&self) -> (u32, u32) {
        match self.rotation_degrees.rem_euclid(360) {
            90 | 270 => (self.height, self.width),
            _ => (self.width, self.height),
        }
    }
}

/// First audio stream metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub index: u32,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration: Tick,
    pub bit_rate: Option<u64>,
}

/// Parse decimal seconds (for example `"12.345678"`) into exact ticks using
/// integer arithmetic only.
pub fn parse_seconds_to_ticks(input: &str) -> Result<Tick, MediaError> {
    let text = input.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("n/a") {
        return Err(MediaError::InvalidProbe(format!(
            "missing decimal seconds value '{input}'"
        )));
    }
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let mut parts = digits.splitn(2, '.');
    let whole_text = parts.next().unwrap_or("0");
    let frac_text = parts.next().unwrap_or("");
    if whole_text.is_empty() && frac_text.is_empty() {
        return Err(MediaError::InvalidProbe(format!(
            "invalid decimal seconds '{input}'"
        )));
    }
    let whole = if whole_text.is_empty() {
        0i128
    } else {
        whole_text
            .parse::<i128>()
            .map_err(|_| MediaError::InvalidProbe(format!("invalid decimal seconds '{input}'")))?
    };
    let mut frac: i128 = 0;
    let mut scale: i128 = 1;
    for (index, ch) in frac_text.chars().enumerate() {
        if index >= 9 {
            break;
        }
        let digit = ch.to_digit(10).ok_or_else(|| {
            MediaError::InvalidProbe(format!("invalid decimal seconds '{input}'"))
        })?;
        frac = frac * 10 + i128::from(digit);
        scale *= 10;
    }
    let tps = i128::from(TICKS_PER_SECOND);
    let total = whole
        .checked_mul(tps)
        .and_then(|value| value.checked_add(frac * tps / scale))
        .ok_or_else(|| MediaError::InvalidProbe(format!("seconds overflow '{input}'")))?;
    let signed = if negative { -total } else { total };
    let ticks = i64::try_from(signed)
        .map_err(|_| MediaError::InvalidProbe(format!("seconds out of range '{input}'")))?;
    Ok(Tick::new(ticks))
}

fn parse_optional_rate(value: Option<&Value>) -> Option<FrameRate> {
    let text = value?.as_str()?.trim();
    if text.is_empty() || text == "0/0" || text.eq_ignore_ascii_case("n/a") {
        return None;
    }
    FrameRate::from_str(text).ok()
}

fn parse_u64(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn parse_rotation(stream: &Value) -> i32 {
    if let Some(list) = stream.get("side_data_list").and_then(Value::as_array) {
        for entry in list {
            if let Some(rotation) = entry.get("rotation").and_then(Value::as_f64) {
                return rotation.round() as i32;
            }
        }
    }
    if let Some(tags) = stream.get("tags") {
        if let Some(rotate) = tags.get("rotate").and_then(Value::as_str) {
            if let Ok(parsed) = rotate.trim().parse::<f64>() {
                return parsed.round() as i32;
            }
        }
    }
    0
}

/// Parse the JSON printed by `ffprobe -print_format json -show_format -show_streams`.
pub fn parse_probe_json(path: &Path, value: &Value) -> Result<MediaProbe, MediaError> {
    let format = value
        .get("format")
        .ok_or_else(|| MediaError::InvalidProbe("missing 'format' object".into()))?;
    let container = format
        .get("format_name")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let format_long_name = format
        .get("format_long_name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let streams = value
        .get("streams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut video = None;
    let mut audio = None;
    for stream in &streams {
        let codec_type = stream
            .get("codec_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let index = stream
            .get("index")
            .and_then(Value::as_u64)
            .unwrap_or_default() as u32;
        let codec = stream
            .get("codec_name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        if codec_type == "video" && video.is_none() {
            // Skip embedded cover art (attached pictures).
            let disposition_attached = stream
                .pointer("/disposition/attached_pic")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if disposition_attached != 0 {
                continue;
            }
            let width = stream
                .get("width")
                .and_then(Value::as_u64)
                .unwrap_or_default() as u32;
            let height = stream
                .get("height")
                .and_then(Value::as_u64)
                .unwrap_or_default() as u32;
            let r_rate = parse_optional_rate(stream.get("r_frame_rate"));
            let avg_rate = parse_optional_rate(stream.get("avg_frame_rate"));
            let frame_rate = avg_rate.or(r_rate);
            let is_vfr = match (r_rate, avg_rate) {
                (Some(r), Some(a)) => r != a,
                _ => false,
            };
            let duration = stream
                .get("duration")
                .and_then(Value::as_str)
                .and_then(|text| parse_seconds_to_ticks(text).ok())
                .unwrap_or(Tick::ZERO);
            video = Some(VideoStreamInfo {
                index,
                codec,
                width,
                height,
                frame_rate,
                avg_frame_rate: avg_rate,
                rotation_degrees: parse_rotation(stream),
                pixel_format: stream
                    .get("pix_fmt")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                duration,
                frame_count: parse_u64(stream.get("nb_frames")),
                is_vfr,
            });
        } else if codec_type == "audio" && audio.is_none() {
            let sample_rate = stream
                .get("sample_rate")
                .and_then(Value::as_str)
                .and_then(|text| text.trim().parse::<u32>().ok())
                .unwrap_or(0);
            let channels = stream
                .get("channels")
                .and_then(Value::as_u64)
                .unwrap_or_default() as u16;
            let duration = stream
                .get("duration")
                .and_then(Value::as_str)
                .and_then(|text| parse_seconds_to_ticks(text).ok())
                .unwrap_or(Tick::ZERO);
            audio = Some(AudioStreamInfo {
                index,
                codec,
                sample_rate,
                channels,
                duration,
                bit_rate: parse_u64(stream.get("bit_rate")),
            });
        }
    }

    if video.is_none() && audio.is_none() {
        return Err(MediaError::NoMediaStreams(path.display().to_string()));
    }

    let mut duration = format
        .get("duration")
        .and_then(Value::as_str)
        .and_then(|text| parse_seconds_to_ticks(text).ok())
        .unwrap_or(Tick::ZERO);
    if duration <= Tick::ZERO {
        let video_duration = video.as_ref().map_or(Tick::ZERO, |info| info.duration);
        let audio_duration = audio.as_ref().map_or(Tick::ZERO, |info| info.duration);
        duration = video_duration.max(audio_duration);
    }

    Ok(MediaProbe {
        path: path.display().to_string(),
        container,
        format_long_name,
        duration,
        bit_rate: parse_u64(format.get("bit_rate")),
        size_bytes: parse_u64(format.get("size")),
        video,
        audio,
    })
}

/// Validate that a probe describes media supported by v1.
///
/// v1 accepts MP4/MOV containers with H.264 video and AAC audio, plus
/// WAV/MP3/M4A audio-only inputs and PCM/MP3/FLAC/AAC audio streams.
pub fn validate_v1_supported(path: &Path, probe: &MediaProbe) -> Result<(), MediaError> {
    let path_text = path.display().to_string();
    let container = probe.container.to_ascii_lowercase();
    let audio_only_container = container.contains("wav")
        || container.contains("mp3")
        || container.contains("flac")
        || container.contains("ogg")
        || container.contains("mov")
        || container.contains("mp4")
        || container.contains("m4a")
        || container.contains("aac");
    let mp4_mov = container.contains("mp4")
        || container.contains("mov")
        || container.contains("m4a")
        || container.contains("3gp");
    if probe.video.is_none() && probe.audio.is_none() {
        return Err(MediaError::NoMediaStreams(path_text));
    }
    if probe.video.is_some() && !mp4_mov {
        return Err(MediaError::UnsupportedContainer {
            path: path_text,
            container: probe.container.clone(),
        });
    }
    if probe.video.is_none() && !audio_only_container {
        return Err(MediaError::UnsupportedContainer {
            path: path_text,
            container: probe.container.clone(),
        });
    }
    if let Some(video) = &probe.video {
        if video.codec != "h264" {
            return Err(MediaError::UnsupportedVideoCodec {
                path: path_text,
                codec: video.codec.clone(),
            });
        }
        if video.width == 0 || video.height == 0 {
            return Err(MediaError::InvalidProbe(format!(
                "video stream in {path_text} has zero dimensions"
            )));
        }
    }
    if let Some(audio) = &probe.audio {
        let supported_audio = matches!(
            audio.codec.as_str(),
            "aac"
                | "pcm_s16le"
                | "pcm_s24le"
                | "pcm_s32le"
                | "pcm_f32le"
                | "pcm_u8"
                | "mp3"
                | "flac"
        );
        if !supported_audio {
            return Err(MediaError::UnsupportedAudioCodec {
                path: path_text,
                codec: audio.codec.clone(),
            });
        }
        if audio.sample_rate == 0 || audio.channels == 0 {
            return Err(MediaError::InvalidProbe(format!(
                "audio stream in {path_text} has invalid sample rate or channels"
            )));
        }
    }
    Ok(())
}

/// Run `ffprobe` and parse the result, without v1 validation.
pub fn probe_with(ffprobe: &Path, path: &Path) -> Result<MediaProbe, MediaError> {
    if !path.is_file() {
        return Err(MediaError::InvalidInput(format!(
            "media file '{}' does not exist",
            path.display()
        )));
    }
    let path_text = path.display().to_string();
    let output = run_capture(
        ffprobe,
        &[
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            &path_text,
        ],
    )?;
    let value: Value = serde_json::from_str(&output)?;
    let probe = parse_probe_json(path, &value)?;
    validate_v1_supported(path, &probe)?;
    Ok(probe)
}
