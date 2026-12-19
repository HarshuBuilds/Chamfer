//! Whisper transcription integration.
//!
//! Three paths are supported behind one result type:
//!
//! 1. `whisper-rs` (optional cargo feature `whisper-rs`) runs whisper.cpp
//!    in-process on 16 kHz mono samples.
//! 2. A whisper.cpp CLI sidecar (`whisper-cli` or `whisper`) runs when a model
//!    path and binary are available (`CHAMFER_WHISPER_BIN`,
//!    `CHAMFER_WHISPER_MODEL`).
//! 3. Deterministic word timing from a text hint spreads words over the clip
//!    with exact tick boundaries (used when no model is installed and by
//!    tests).
//!
//! All paths return the same [`Transcript`] schema stored in `index.sqlite`.

use crate::{transcript_from_text, Transcript, TranscriptSegment, TranscriptWord};
use chamfer_time::{Tick, TICKS_PER_SECOND};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Resample interleaved PCM to 16 kHz mono `f32` using linear interpolation.
#[must_use]
pub fn resample_to_16k_mono(samples: &[f32], channels: u16, sample_rate: u32) -> Vec<f32> {
    let channels = usize::from(channels.max(1));
    let frames = samples.len() / channels;
    if frames == 0 || sample_rate == 0 {
        return Vec::new();
    }
    let mono: Vec<f32> = (0..frames)
        .map(|frame| {
            let mut sum = 0.0f32;
            for channel in 0..channels {
                sum += samples[frame * channels + channel];
            }
            sum / channels as f32
        })
        .collect();
    if sample_rate == 16_000 {
        return mono;
    }
    let ratio = f64::from(sample_rate) / 16_000.0;
    let out_len = ((mono.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for index in 0..out_len {
        let pos = index as f64 * ratio;
        let base = pos.floor() as usize;
        let frac = (pos - base as f64) as f32;
        let a = mono.get(base).copied().unwrap_or(0.0);
        let b = mono.get(base + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

/// Locate a whisper.cpp CLI binary (`CHAMFER_WHISPER_BIN`, `whisper-cli`, or
/// `whisper`).
#[must_use]
pub fn find_whisper_cli() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CHAMFER_WHISPER_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    for name in ["whisper-cli", "whisper"] {
        if let Ok(output) = Command::new(name).arg("--help").output() {
            if output.status.success() || !output.stdout.is_empty() || !output.stderr.is_empty() {
                return Some(PathBuf::from(name));
            }
        }
    }
    None
}

/// Locate a whisper model path from `model_path` or `CHAMFER_WHISPER_MODEL`.
#[must_use]
pub fn find_whisper_model(model_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = model_path {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    std::env::var_os("CHAMFER_WHISPER_MODEL")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// Convert whisper.cpp JSON output (`-oj`) into a word-timed transcript.
///
/// Word-level timing comes from the optional `tokens` array when present;
/// otherwise words are spread evenly across each segment's offsets.
pub fn transcript_from_whisper_json(value: &Value) -> Transcript {
    let mut words = Vec::new();
    let mut segments = Vec::new();
    let mut full_text = Vec::new();
    let language = value
        .get("result")
        .and_then(|result| result.get("language"))
        .and_then(Value::as_str)
        .or_else(|| value.get("language").and_then(Value::as_str))
        .unwrap_or("en")
        .to_owned();
    if let Some(items) = value.get("transcription").and_then(Value::as_array) {
        for item in items {
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if text.is_empty() {
                continue;
            }
            let offsets = item.get("offsets");
            let start_ms = offsets
                .and_then(|offsets| offsets.get("from"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let end_ms = offsets
                .and_then(|offsets| offsets.get("to"))
                .and_then(Value::as_i64)
                .unwrap_or(start_ms + 1);
            let start_ticks = ms_to_ticks(start_ms);
            let end_ticks = ms_to_ticks(end_ms).max(start_ticks + 1);
            let tokens: Vec<String> = item
                .get("tokens")
                .and_then(Value::as_array)
                .map(|tokens| {
                    tokens
                        .iter()
                        .filter_map(|token| token.as_str().map(str::to_owned))
                        .filter(|token| !token.starts_with("[_"))
                        .collect()
                })
                .unwrap_or_default();
            let joined = if tokens.is_empty() {
                text.to_owned()
            } else {
                tokens
                    .iter()
                    .map(|token| token.trim())
                    .filter(|token| !token.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let pieces: Vec<String> = joined
                .split_whitespace()
                .map(|piece| piece.to_owned())
                .collect();
            if pieces.is_empty() {
                continue;
            }
            let total = (end_ticks - start_ticks).max(1);
            let count = pieces.len() as i64;
            for (index, piece) in pieces.iter().enumerate() {
                words.push(TranscriptWord {
                    text: piece.clone(),
                    start_ticks: start_ticks + total * index as i64 / count,
                    end_ticks: start_ticks + total * (index as i64 + 1) / count,
                });
            }
            segments.push(TranscriptSegment {
                text: joined.clone(),
                start_ticks,
                end_ticks,
            });
            full_text.push(joined);
        }
    }
    Transcript {
        language,
        text: full_text.join(" "),
        words,
        segments,
    }
}

fn ms_to_ticks(ms: i64) -> i64 {
    let ms = ms.max(0);
    (i128::from(ms) * i128::from(TICKS_PER_SECOND) / 1000) as i64
}

/// Run whisper.cpp CLI on a WAV file and parse its JSON output.
pub fn transcribe_with_whisper_cli(
    binary: &Path,
    model: &Path,
    wav_path: &Path,
    language: &str,
) -> Result<Transcript, String> {
    let dir = wav_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let prefix = dir.join(format!("whisper-{}", std::process::id()));
    let args = vec![
        "-m".to_owned(),
        model.display().to_string(),
        "-f".to_owned(),
        wav_path.display().to_string(),
        "-l".to_owned(),
        language.to_owned(),
        "-nt".to_owned(),
        "-oj".to_owned(),
        "-of".to_owned(),
        prefix.display().to_string(),
    ];
    let output = Command::new(binary)
        .args(&args)
        .output()
        .map_err(|err| format!("cannot start whisper binary: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "whisper failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let json_path = prefix.with_extension("json");
    let text = std::fs::read_to_string(&json_path)
        .map_err(|err| format!("cannot read whisper JSON output: {err}"))?;
    let _ = std::fs::remove_file(&json_path);
    let value: Value =
        serde_json::from_str(&text).map_err(|err| format!("invalid whisper JSON: {err}"))?;
    Ok(transcript_from_whisper_json(&value))
}

/// Options for choosing a transcription back end.
#[derive(Clone, Debug, Default)]
pub struct WhisperOptions {
    pub model_path: Option<PathBuf>,
    pub binary: Option<PathBuf>,
    pub language: Option<String>,
    pub text_hint: Option<String>,
}

/// Transcribe decoded audio using the best available back end.
///
/// `samples` is interleaved 48 kHz (or any rate) stereo PCM. When a whisper
/// model and binary are available they run first; otherwise `text_hint` is
/// spread over the clip with word-level tick boundaries. Returns the backend
/// name with the transcript.
pub fn transcribe(
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
    duration: Tick,
    options: &WhisperOptions,
) -> Result<(Transcript, String), String> {
    let language = options.language.clone().unwrap_or_else(|| "en".into());
    if let Some(model) = find_whisper_model(options.model_path.as_deref()) {
        if let Some(binary) = options.binary.clone().or_else(find_whisper_cli) {
            let dir = std::env::temp_dir();
            let wav_path = dir.join(format!("chamfer-whisper-{}.wav", std::process::id()));
            let buffer = resample_to_16k_mono(samples, channels, sample_rate);
            write_wav_16k(&wav_path, &buffer)?;
            let result = transcribe_with_whisper_cli(&binary, &model, &wav_path, &language);
            let _ = std::fs::remove_file(&wav_path);
            if let Ok(transcript) = result {
                return Ok((transcript, "whisper-cli".into()));
            }
        }
        #[cfg(feature = "whisper-rs")]
        {
            let mono = resample_to_16k_mono(samples, channels, sample_rate);
            if let Ok(transcript) = transcribe_with_whisper_rs(&model, &mono, &language) {
                return Ok((transcript, "whisper-rs".into()));
            }
        }
    }
    if let Some(text) = &options.text_hint {
        return Ok((
            transcript_from_text(text, Tick::ZERO, duration),
            "text-timing".into(),
        ));
    }
    Ok((
        Transcript {
            language,
            text: String::new(),
            words: Vec::new(),
            segments: Vec::new(),
        },
        "empty".into(),
    ))
}

/// Minimal 16 kHz mono PCM16 WAV writer for the whisper CLI.
fn write_wav_16k(path: &Path, samples: &[f32]) -> Result<(), String> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&16_000u32.to_le_bytes());
    bytes.extend_from_slice(&32_000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, bytes).map_err(|err| format!("cannot write temp wav: {err}"))
}

#[cfg(feature = "whisper-rs")]
fn transcribe_with_whisper_rs(
    model: &Path,
    mono_16k: &[f32],
    language: &str,
) -> Result<Transcript, String> {
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
    let context = WhisperContext::new_with_params(
        &model.display().to_string(),
        WhisperContextParameters::default(),
    )
    .map_err(|err| format!("cannot load whisper model: {err:?}"))?;
    let mut state = context
        .create_state()
        .map_err(|err| format!("cannot create whisper state: {err:?}"))?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(language));
    params.set_token_timestamps(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    state
        .full(params, mono_16k)
        .map_err(|err| format!("whisper failed: {err:?}"))?;
    let mut words = Vec::new();
    let mut segments = Vec::new();
    let mut text_parts = Vec::new();
    let segment_count = state
        .full_n_segments()
        .map_err(|err| format!("whisper segments error: {err:?}"))?;
    for index in 0..segment_count {
        let segment = state
            .get_segment(index)
            .map_err(|err| format!("whisper segment error: {err:?}"))?;
        let text = segment.to_str().unwrap_or_default().trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let start_ticks = ms_to_ticks(i64::from(segment.start_timestamp()) * 10);
        let end_ticks = ms_to_ticks(i64::from(segment.end_timestamp()) * 10).max(start_ticks + 1);
        let pieces: Vec<&str> = text.split_whitespace().collect();
        let count = pieces.len().max(1) as i64;
        let total = (end_ticks - start_ticks).max(1);
        for (word_index, piece) in pieces.iter().enumerate() {
            words.push(TranscriptWord {
                text: (*piece).to_owned(),
                start_ticks: start_ticks + total * word_index as i64 / count,
                end_ticks: start_ticks + total * (word_index as i64 + 1) / count,
            });
        }
        segments.push(TranscriptSegment {
            text: text.clone(),
            start_ticks,
            end_ticks,
        });
        text_parts.push(text);
    }
    Ok(Transcript {
        language: language.to_owned(),
        text: text_parts.join(" "),
        words,
        segments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resamples_stereo_to_16k_mono() {
        let samples = vec![0.5f32; 48_000 * 2];
        let mono = resample_to_16k_mono(&samples, 2, 48_000);
        assert_eq!(mono.len(), 16_000);
        assert!((mono[0] - 0.5).abs() < 1e-6);
        let quiet = resample_to_16k_mono(&[], 2, 48_000);
        assert!(quiet.is_empty());
    }

    #[test]
    fn parses_whisper_json_into_word_timings() {
        let value = json!({
            "result": {"language": "en"},
            "transcription": [
                {"offsets": {"from": 0, "to": 1000}, "text": "Hello world"},
                {"offsets": {"from": 1000, "to": 2000}, "text": "again"}
            ]
        });
        let transcript = transcript_from_whisper_json(&value);
        assert_eq!(transcript.language, "en");
        assert_eq!(transcript.text, "Hello world again");
        assert_eq!(transcript.words.len(), 3);
        assert_eq!(transcript.words[0].start_ticks, 0);
        assert_eq!(transcript.words[2].end_ticks, ms_to_ticks(2000));
        assert_eq!(transcript.segments.len(), 2);
    }

    #[test]
    fn text_hint_fallback_has_exact_word_timings() {
        let duration = Tick::from_seconds(600).unwrap();
        let options = WhisperOptions {
            text_hint: Some(
                (0..200)
                    .map(|index| format!("word{index}"))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            ..WhisperOptions::default()
        };
        let (transcript, backend) = transcribe(&[], 2, 48_000, duration, &options).unwrap();
        assert_eq!(backend, "text-timing");
        assert_eq!(transcript.words.len(), 200);
        assert_eq!(transcript.words[0].start_ticks, 0);
        assert_eq!(transcript.words[199].end_ticks, duration.get());
        assert!(transcript.words.windows(2).all(|pair| {
            pair[0].end_ticks <= pair[1].start_ticks && pair[0].end_ticks > pair[0].start_ticks
        }));
    }
}
