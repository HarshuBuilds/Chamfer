//! Caption workflow helpers: SRT/VTT import/export, presets, and
//! reading-speed warnings.

use crate::Transcript;
use chamfer_time::TICKS_PER_SECOND;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Maximum comfortable reading speed in characters per second.
pub const MAX_READING_CPS: f64 = 25.0;
/// Maximum recommended characters in one caption cue.
pub const MAX_CAPTION_CHARS: usize = 42;

/// One parsed caption cue with exact tick timing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptionCue {
    pub text: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// Warning raised while importing or exporting captions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptionWarning {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub cue_index: Option<usize>,
    #[serde(default)]
    pub value: Option<f64>,
}

fn ticks_from_millis(millis: i64) -> Result<i64, String> {
    if millis < 0 {
        return Err("timestamp must not be negative".into());
    }
    let ticks = i128::from(millis) * i128::from(TICKS_PER_SECOND) / 1000;
    i64::try_from(ticks).map_err(|_| "timestamp overflow".to_owned())
}

fn parse_timestamp(input: &str) -> Result<i64, String> {
    let text = input.trim();
    let parts: Vec<&str> = text.split(':').collect();
    let (hours, minutes, seconds_part) = match parts.as_slice() {
        [h, m, s] => (*h, *m, *s),
        [m, s] => ("0", *m, *s),
        _ => return Err(format!("invalid timestamp '{input}'")),
    };
    let hours: i64 = hours
        .parse()
        .map_err(|_| format!("invalid timestamp '{input}'"))?;
    let minutes: i64 = minutes
        .parse()
        .map_err(|_| format!("invalid timestamp '{input}'"))?;
    let (seconds_text, millis_text) = if let Some((s, ms)) = seconds_part.split_once(',') {
        (s, ms)
    } else if let Some((s, ms)) = seconds_part.split_once('.') {
        (s, ms)
    } else {
        (seconds_part, "0")
    };
    let seconds: i64 = seconds_text
        .parse()
        .map_err(|_| format!("invalid timestamp '{input}'"))?;
    let millis: i64 = if millis_text.is_empty() {
        0
    } else {
        let padded = format!("{:0<3}", millis_text);
        padded[..3]
            .parse()
            .map_err(|_| format!("invalid timestamp '{input}'"))?
    };
    ticks_from_millis(((hours * 60 + minutes) * 60 + seconds) * 1000 + millis)
}

fn parse_cue_timing(line: &str) -> Result<(i64, i64), String> {
    let (start, rest) = line
        .split_once("-->")
        .ok_or_else(|| format!("missing '-->' in timing line '{line}'"))?;
    let end = rest
        .split_whitespace()
        .next()
        .ok_or_else(|| format!("missing end timestamp in '{line}'"))?;
    Ok((parse_timestamp(start)?, parse_timestamp(end)?))
}

fn parse_blocks(input: &str, vtt: bool) -> Result<Vec<CaptionCue>, String> {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let normalized = normalized.strip_prefix('\u{feff}').unwrap_or(&normalized);
    let mut cues = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut in_note = false;
    for line in normalized.lines() {
        if line.trim().is_empty() {
            if !block.is_empty() {
                blocks.push(std::mem::take(&mut block));
            }
            in_note = false;
            continue;
        }
        if vtt && line.trim_start().starts_with("NOTE") {
            in_note = true;
        }
        if !in_note {
            block.push(line);
        }
    }
    if !block.is_empty() {
        blocks.push(block);
    }
    for block in blocks {
        if vtt
            && block
                .first()
                .is_some_and(|line| line.trim_start().starts_with("WEBVTT"))
        {
            continue;
        }
        let timing_index = block.iter().position(|line| line.contains("-->"));
        let Some(timing_index) = timing_index else {
            if vtt {
                continue;
            }
            return Err("caption block has no timing line".into());
        };
        let (start_ticks, end_ticks) = parse_cue_timing(block[timing_index])?;
        if end_ticks <= start_ticks {
            return Err("caption cue end must be after start".into());
        }
        let text = block[timing_index + 1..]
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            return Err("caption cue has no text".into());
        }
        cues.push(CaptionCue {
            text,
            start_ticks,
            end_ticks,
        });
    }
    Ok(cues)
}

/// Parse an SRT document into cues.
pub fn parse_srt(input: &str) -> Result<Vec<CaptionCue>, String> {
    parse_blocks(input, false)
}

/// Parse a WebVTT document into cues.
pub fn parse_vtt(input: &str) -> Result<Vec<CaptionCue>, String> {
    parse_blocks(input, true)
}

/// Parse either SRT or VTT based on content.
pub fn parse_captions(input: &str) -> Result<(Vec<CaptionCue>, &'static str), String> {
    let trimmed = input.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with("WEBVTT") {
        Ok((parse_vtt(input)?, "vtt"))
    } else {
        Ok((parse_srt(input)?, "srt"))
    }
}

fn format_timestamp(ticks: i64, separator: char) -> String {
    let total_ms = i128::from(ticks.max(0)) * 1000 / i128::from(TICKS_PER_SECOND);
    let millis = (total_ms % 1000) as i64;
    let total_seconds = total_ms / 1000;
    let seconds = (total_seconds % 60) as i64;
    let minutes = ((total_seconds / 60) % 60) as i64;
    let hours = (total_seconds / 3600) as i64;
    format!("{hours:02}:{minutes:02}:{seconds:02}{separator}{millis:03}")
}

/// Serialize cues as SRT. Cue indices start at 1.
#[must_use]
pub fn export_srt(cues: &[CaptionCue]) -> String {
    let mut out = String::new();
    for (index, cue) in cues.iter().enumerate() {
        out.push_str(&format!("{}\n", index + 1));
        out.push_str(&format!(
            "{} --> {}\n",
            format_timestamp(cue.start_ticks, ','),
            format_timestamp(cue.end_ticks, ',')
        ));
        out.push_str(&cue.text);
        out.push_str("\n\n");
    }
    out
}

/// Serialize cues as WebVTT.
#[must_use]
pub fn export_vtt(cues: &[CaptionCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        out.push_str(&format!(
            "{} --> {}\n",
            format_timestamp(cue.start_ticks, '.'),
            format_timestamp(cue.end_ticks, '.')
        ));
        out.push_str(&cue.text);
        out.push_str("\n\n");
    }
    out
}

/// Reading speed of one cue: `(characters, characters_per_second)`.
#[must_use]
pub fn reading_speed(cue: &CaptionCue) -> (usize, f64) {
    let chars = cue.text.chars().count();
    let seconds = (cue.end_ticks - cue.start_ticks).max(1) as f64 / TICKS_PER_SECOND as f64;
    (chars, chars as f64 / seconds)
}

/// Inspect cues for reading-speed, line-length, overlap, and outside-range
/// warnings. `timeline_end_ticks` is optional; when set, cues past the end are
/// flagged.
#[must_use]
pub fn caption_warnings(
    cues: &[CaptionCue],
    timeline_end_ticks: Option<i64>,
) -> Vec<CaptionWarning> {
    let mut warnings = Vec::new();
    for (index, cue) in cues.iter().enumerate() {
        let (chars, cps) = reading_speed(cue);
        if cps > MAX_READING_CPS {
            warnings.push(CaptionWarning {
                code: "caption_reading_speed".into(),
                message: format!(
                    "cue {} is {:.1} chars/sec (limit {:.0})",
                    index + 1,
                    cps,
                    MAX_READING_CPS
                ),
                cue_index: Some(index),
                value: Some((cps * 10.0).round() / 10.0),
            });
        }
        if chars > MAX_CAPTION_CHARS {
            warnings.push(CaptionWarning {
                code: "caption_line_length".into(),
                message: format!(
                    "cue {} is {chars} chars (limit {MAX_CAPTION_CHARS})",
                    index + 1
                ),
                cue_index: Some(index),
                value: Some(chars as f64),
            });
        }
        if let Some(end) = timeline_end_ticks {
            if cue.end_ticks > end {
                warnings.push(CaptionWarning {
                    code: "caption_outside_timeline".into(),
                    message: format!("cue {} ends after the timeline", index + 1),
                    cue_index: Some(index),
                    value: None,
                });
            }
        }
        if cue.end_ticks <= cue.start_ticks {
            warnings.push(CaptionWarning {
                code: "caption_empty_range".into(),
                message: format!("cue {} has no duration", index + 1),
                cue_index: Some(index),
                value: None,
            });
        }
    }
    let mut sorted: Vec<(usize, &CaptionCue)> = cues.iter().enumerate().collect();
    sorted.sort_by_key(|(_, cue)| cue.start_ticks);
    for pair in sorted.windows(2) {
        if pair[0].1.end_ticks > pair[1].1.start_ticks {
            warnings.push(CaptionWarning {
                code: "caption_overlap".into(),
                message: format!("cues {} and {} overlap", pair[0].0 + 1, pair[1].0 + 1),
                cue_index: Some(pair[1].0),
                value: None,
            });
        }
    }
    warnings
}

/// Built-in caption presets with default style parameters (consumed by the
/// evaluator's text renderer).
#[must_use]
pub fn caption_presets() -> Value {
    json!({
        "clean": {"preset": "clean", "bold": false, "outline_width": 0.0, "shadow": false},
        "bold": {"preset": "bold", "bold": true, "outline_width": 0.0, "shadow": false},
        "outline": {"preset": "outline", "bold": true, "outline_width": "auto", "shadow": false},
        "shadow": {"preset": "shadow", "bold": true, "outline_width": 0.0, "shadow": true},
        "karaoke": {
            "preset": "karaoke",
            "bold": true,
            "word_highlight": true,
            "highlight_bg": "#FFD600EB",
            "highlight_fg": "#101010"
        }
    })
}

/// Build caption cues from transcript words grouped into chunks.
#[must_use]
pub fn cues_from_transcript(transcript: &Transcript, words_per_caption: usize) -> Vec<CaptionCue> {
    let chunk_size = words_per_caption.clamp(1, 12);
    let mut cues = Vec::new();
    for chunk in transcript.words.chunks(chunk_size) {
        let start_ticks = chunk[0].start_ticks;
        let mut end_ticks = chunk[chunk.len() - 1].end_ticks;
        if end_ticks <= start_ticks {
            end_ticks = start_ticks + 1;
        }
        cues.push(CaptionCue {
            text: chunk
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            start_ticks,
            end_ticks,
        });
    }
    cues
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: i64) -> i64 {
        ticks_from_millis(value).unwrap()
    }

    #[test]
    fn srt_and_vtt_round_trip() {
        let cues = vec![
            CaptionCue {
                text: "Hello world".into(),
                start_ticks: ms(0),
                end_ticks: ms(1500),
            },
            CaptionCue {
                text: "Second line".into(),
                start_ticks: ms(2000),
                end_ticks: ms(3250),
            },
        ];
        let srt = export_srt(&cues);
        assert!(srt.contains("00:00:00,000 --> 00:00:01,500"));
        let parsed = parse_srt(&srt).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].text, "Hello world");
        assert_eq!(parsed[1].start_ticks, ms(2000));
        assert_eq!(parsed[1].end_ticks, ms(3250));

        let vtt = export_vtt(&cues);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:02.000 --> 00:00:03.250"));
        let parsed = parse_vtt(&vtt).unwrap();
        assert_eq!(parsed, cues);

        let (auto, format) = parse_captions("1\n00:00:01,000 --> 00:00:02,000\nAuto\n").unwrap();
        assert_eq!(format, "srt");
        assert_eq!(auto[0].text, "Auto");
        assert!(parse_srt("not a cue").is_err());
        assert!(parse_vtt("WEBVTT\n\nNOTE ignore\n\n").unwrap().is_empty());
    }

    #[test]
    fn reading_speed_warnings_and_presets() {
        let slow = CaptionCue {
            text: "Short".into(),
            start_ticks: ms(0),
            end_ticks: ms(2000),
        };
        let fast = CaptionCue {
            text: "This caption is far too fast for anyone to read comfortably".into(),
            start_ticks: ms(0),
            end_ticks: ms(500),
        };
        let warnings = caption_warnings(&[slow, fast], Some(ms(1000)));
        assert!(warnings
            .iter()
            .any(|warning| warning.code == "caption_reading_speed"));
        assert!(warnings
            .iter()
            .any(|warning| warning.code == "caption_line_length"));
        assert!(warnings
            .iter()
            .any(|warning| warning.code == "caption_outside_timeline"));
        let presets = caption_presets();
        for name in ["clean", "bold", "outline", "shadow", "karaoke"] {
            assert!(presets.get(name).is_some());
        }
    }
}
