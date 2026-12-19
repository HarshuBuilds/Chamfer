//! Deterministic signal analysis: energy VAD/silence, beat/downbeat
//! estimation, scene histogram comparison, and filler-word ranges.

use crate::{BeatResult, Beats, SceneCut, Scenes, Silence, SilenceRange, TranscriptWord};
use chamfer_time::{Tick, TICKS_PER_SECOND};

/// Tunable silence/VAD detection thresholds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SilenceOptions {
    /// Energy threshold in dBFS; frames below it are silent.
    pub threshold_db: f32,
    /// Ignore silent runs shorter than this.
    pub min_silence_ms: i64,
    /// Keep this much audio around each detected speech boundary.
    pub padding_ms: i64,
}

impl Default for SilenceOptions {
    fn default() -> Self {
        Self {
            threshold_db: -38.0,
            min_silence_ms: 350,
            padding_ms: 100,
        }
    }
}

fn ms_to_ticks(ms: i64) -> i64 {
    (i128::from(ms.max(0)) * i128::from(TICKS_PER_SECOND) / 1000) as i64
}

/// Detect silent ranges from interleaved PCM using frame energy (VAD).
///
/// Works on any channel count and sample rate. `duration` bounds the result.
#[must_use]
pub fn detect_silence_pcm(
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
    duration: Tick,
    options: SilenceOptions,
) -> Silence {
    let channels = usize::from(channels.max(1));
    let sample_rate = sample_rate.max(1);
    let total_frames = samples.len() / channels;
    if total_frames == 0 || duration <= Tick::ZERO {
        return Silence { ranges: Vec::new() };
    }
    let frame_len = (sample_rate / 100).max(1) as usize; // 10 ms
    let threshold_amp = 10f32.powf(options.threshold_db / 20.0);
    let min_silence = ms_to_ticks(options.min_silence_ms);
    let padding = ms_to_ticks(options.padding_ms);
    let mut ranges = Vec::new();
    let mut run_start: Option<usize> = None;
    let total_10ms = total_frames.div_ceil(frame_len);
    let flush = |start: usize, end: usize, ranges: &mut Vec<SilenceRange>| {
        let start_ticks =
            (start as i128 * i128::from(TICKS_PER_SECOND) / i128::from(sample_rate)) as i64;
        let end_ticks =
            (end as i128 * i128::from(TICKS_PER_SECOND) / i128::from(sample_rate)) as i64;
        let end_ticks = end_ticks.min(duration.get());
        if end_ticks - start_ticks < min_silence {
            return;
        }
        let padded_start = (start_ticks + padding).min(end_ticks);
        let padded_end = (end_ticks - padding).max(padded_start);
        if padded_end > padded_start {
            ranges.push(SilenceRange {
                start_ticks: padded_start,
                end_ticks: padded_end,
            });
        }
    };
    for frame_index in 0..total_10ms {
        let start = frame_index * frame_len;
        let end = (start + frame_len).min(total_frames);
        let mut peak = 0.0f32;
        for frame in start..end {
            for channel in 0..channels {
                let sample = samples[frame * channels + channel].abs();
                if sample > peak {
                    peak = sample;
                }
            }
        }
        let silent = peak < threshold_amp;
        match (silent, run_start) {
            (true, None) => run_start = Some(start),
            (false, Some(run)) => {
                flush(run, start, &mut ranges);
                run_start = None;
            }
            _ => {}
        }
    }
    if let Some(run) = run_start {
        flush(run, total_frames, &mut ranges);
    }
    Silence { ranges }
}

/// Result of beat analysis including confidence.
pub fn detect_beats_pcm(
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
    duration: Tick,
) -> BeatResult {
    let channels = usize::from(channels.max(1));
    let sample_rate = sample_rate.max(1);
    let total_frames = samples.len() / channels;
    let fallback = BeatResult {
        beats: Beats {
            bpm: 0.0,
            beats_ticks: Vec::new(),
            downbeats_ticks: Vec::new(),
        },
        confidence: 0.0,
    };
    if total_frames == 0 || duration <= Tick::ZERO {
        return fallback;
    }
    let hop = 512usize;
    let win = 1024usize;
    let frames = (total_frames.saturating_sub(win) / hop) + 1;
    if frames < 8 {
        return fallback;
    }
    let mut energy = Vec::with_capacity(frames);
    for frame in 0..frames {
        let start = frame * hop;
        let mut sum = 0.0f64;
        for index in 0..win {
            let sample = f64::from(samples[(start + index) * channels]);
            sum += sample * sample;
        }
        energy.push(sum / win as f64);
    }
    let mut onset = Vec::with_capacity(frames);
    onset.push(0.0f64);
    for pair in energy.windows(2) {
        onset.push((pair[1] - pair[0]).max(0.0));
    }
    let mean_onset: f64 = onset.iter().sum::<f64>() / onset.len() as f64;
    if mean_onset <= 1e-9 {
        return fallback;
    }
    let normalized: Vec<f64> = onset.iter().map(|value| value - mean_onset).collect();
    let frame_rate = f64::from(sample_rate) / hop as f64;
    let lag_min = ((frame_rate * 60.0 / 180.0).floor() as usize).max(2);
    let lag_max = ((frame_rate * 60.0 / 60.0).ceil() as usize).min(frames / 2);
    if lag_max <= lag_min {
        return fallback;
    }
    let mut best_lag = lag_min;
    let mut best_score = f64::NEG_INFINITY;
    let mut scores = vec![0.0f64; lag_max + 2];
    for lag in lag_min..=lag_max {
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for index in 0..(frames - lag) {
            if onset[index] > 0.0 || onset[index + lag] > 0.0 {
                sum += normalized[index] * normalized[index + lag];
                count += 1;
            }
        }
        let score = if count > 0 { sum / count as f64 } else { 0.0 };
        scores[lag] = score;
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }
    if !best_score.is_finite() || best_score <= 0.0 {
        return fallback;
    }
    // Parabolic refinement around the best lag.
    let mut refined_lag = best_lag as f64;
    if best_lag > lag_min && best_lag < lag_max {
        let left = scores[best_lag - 1];
        let center = scores[best_lag];
        let right = scores[best_lag + 1];
        let denom = left - 2.0 * center + right;
        if denom.abs() > 1e-12 {
            refined_lag += 0.5 * (left - right) / denom;
        }
    }
    let bpm = (60.0 * frame_rate / refined_lag).clamp(30.0, 240.0);
    // Phase from the strongest onset near the start of the clip.
    let (peak_index, _) = onset
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .unwrap_or((0, &0.0));
    let period_ticks = ((TICKS_PER_SECOND as f64 * 60.0 / bpm).round() as i64).max(1);
    let mut phase = (peak_index as i128 * i128::from(hop as i64) * i128::from(TICKS_PER_SECOND)
        / i128::from(sample_rate)) as i64;
    // Shift phase back by whole periods when peaks start before the first beat.
    phase = phase.rem_euclid(period_ticks);
    // Prefer a grid that starts near zero if a beat lands within 30 ms of zero.
    let tolerance = TICKS_PER_SECOND / 30;
    if phase < tolerance || period_ticks - phase < tolerance {
        phase = 0;
    }
    let mut beats_ticks = Vec::new();
    let mut downbeats_ticks = Vec::new();
    let mut at = phase;
    let mut index = 0i64;
    while at < duration.get() {
        if at >= 0 {
            beats_ticks.push(at);
            if index % 4 == 0 {
                downbeats_ticks.push(at);
            }
        }
        at += period_ticks;
        index += 1;
    }
    BeatResult {
        beats: Beats {
            bpm: (bpm * 10.0).round() / 10.0,
            beats_ticks,
            downbeats_ticks,
        },
        confidence: (best_score / (mean_onset * mean_onset + 1e-9)).clamp(0.0, 1.0),
    }
}

/// Signature of a video frame: a normalized 4x4x4 RGB histogram.
#[must_use]
pub fn frame_signature(rgba: &[u8], width: u32, height: u32) -> Vec<f32> {
    let pixels = (width as usize).saturating_mul(height as usize);
    if pixels == 0 || rgba.len() < pixels * 4 {
        return vec![0.0; 64];
    }
    let stride = (pixels / 4096).max(1);
    let mut hist = [0f32; 64];
    let mut counted = 0u32;
    let mut index = 0usize;
    while index < pixels {
        let offset = index * 4;
        let r = (rgba[offset] >> 6) as usize;
        let g = (rgba[offset + 1] >> 6) as usize;
        let b = (rgba[offset + 2] >> 6) as usize;
        hist[(r << 4) | (g << 2) | b] += 1.0;
        counted += 1;
        index += stride;
    }
    if counted > 0 {
        for value in &mut hist {
            *value /= counted as f32;
        }
    }
    hist.to_vec()
}

/// L1/2 histogram distance in `[0, 1]`.
#[must_use]
pub fn signature_distance(a: &[f32], b: &[f32]) -> f32 {
    let len = a.len().min(b.len());
    let mut sum = 0.0f32;
    for index in 0..len {
        sum += (a[index] - b[index]).abs();
    }
    (sum * 0.5).clamp(0.0, 1.0)
}

/// Detect scene cuts from ordered `(time_ticks, signature)` samples.
#[must_use]
pub fn scenes_from_signatures(
    samples: &[(i64, Vec<f32>)],
    threshold: f32,
    min_gap_ticks: i64,
) -> Scenes {
    let mut cuts: Vec<SceneCut> = Vec::new();
    let mut last_cut = i64::MIN / 2;
    for pair in samples.windows(2) {
        let (previous_time, previous_sig) = &pair[0];
        let (current_time, current_sig) = &pair[1];
        if *current_time <= 0 {
            continue;
        }
        let distance = signature_distance(previous_sig, current_sig);
        if distance >= threshold && current_time - last_cut >= min_gap_ticks {
            let _ = previous_time;
            cuts.push(SceneCut {
                at_ticks: *current_time,
                thumbnail: None,
            });
            last_cut = *current_time;
        }
    }
    Scenes { cuts }
}

/// Default spoken filler tokens removed by `filler-cut`.
pub const FILLER_WORDS: &[&str] = &[
    "um",
    "uh",
    "erm",
    "ah",
    "hmm",
    "mm",
    "like",
    "basically",
    "literally",
];

/// Ranges of filler words in transcript order. Comparisons ignore case and
/// surrounding punctuation.
#[must_use]
pub fn filler_ranges_from_words(
    words: &[TranscriptWord],
    fillers: &[&str],
    duration: Tick,
) -> Silence {
    let filler_set: Vec<String> = fillers
        .iter()
        .map(|word| word.trim().to_ascii_lowercase())
        .collect();
    let mut ranges: Vec<SilenceRange> = Vec::new();
    for word in words {
        let normalized = word
            .text
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_ascii_lowercase();
        if filler_set.iter().any(|filler| filler == &normalized) {
            let start = word.start_ticks.max(0).min(duration.get());
            let end = word.end_ticks.max(start).min(duration.get());
            if end > start {
                if let Some(last) = ranges.last_mut() {
                    if start <= last.end_ticks {
                        last.end_ticks = last.end_ticks.max(end);
                        continue;
                    }
                }
                ranges.push(SilenceRange {
                    start_ticks: start,
                    end_ticks: end,
                });
            }
        }
    }
    Silence { ranges }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticks_ms(ms: i64) -> i64 {
        ms_to_ticks(ms)
    }

    fn push_tone(samples: &mut Vec<f32>, duration_ms: i64, amplitude: f32) {
        let frames = (48_000 * duration_ms / 1000) as usize;
        for index in 0..frames {
            let t = index as f32 / 48_000.0;
            let value = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * amplitude;
            samples.push(value);
            samples.push(value);
        }
    }

    #[test]
    fn energy_vad_finds_silence_with_padding() {
        let mut samples = Vec::new();
        push_tone(&mut samples, 500, 0.0);
        push_tone(&mut samples, 1000, 0.5);
        push_tone(&mut samples, 600, 0.0);
        push_tone(&mut samples, 1000, 0.5);
        push_tone(&mut samples, 400, 0.0);
        let duration = Tick(ticks_ms(3500));
        let silence = detect_silence_pcm(&samples, 2, 48_000, duration, SilenceOptions::default());
        assert_eq!(silence.ranges.len(), 3, "{silence:?}");
        assert_eq!(silence.ranges[0].start_ticks, ticks_ms(100));
        assert_eq!(silence.ranges[0].end_ticks, ticks_ms(400));
        assert_eq!(silence.ranges[1].start_ticks, ticks_ms(1600));
        assert_eq!(silence.ranges[1].end_ticks, ticks_ms(2000));
        assert!(silence.ranges[2].end_ticks <= duration.get());
        assert_eq!(silence.ranges[2].start_ticks, ticks_ms(3200));
    }

    #[test]
    fn beat_detector_finds_click_grid_and_bpm() {
        // 120 BPM click track: short burst every 500 ms for 10 seconds.
        let frames = 48_000 * 10;
        let mut samples = vec![0.0f32; frames * 2];
        for beat in 0..20 {
            let start = beat * 24_000;
            for index in 0..2_400 {
                let t = index as f32 / 48_000.0;
                let value = (2.0 * std::f32::consts::PI * 1_200.0 * t).sin() * 0.8;
                let pos = start + index;
                if pos < frames {
                    samples[pos * 2] = value;
                    samples[pos * 2 + 1] = value;
                }
            }
        }
        let duration = Tick::from_seconds(10).unwrap();
        let result = detect_beats_pcm(&samples, 2, 48_000, duration);
        assert!(
            (result.beats.bpm - 120.0).abs() < 2.0,
            "bpm {}",
            result.beats.bpm
        );
        assert!(
            (result.beats.beats_ticks.len() as i64 - 20).abs() <= 2,
            "beats {}",
            result.beats.beats_ticks.len()
        );
        assert!(!result.beats.downbeats_ticks.is_empty());
        assert!(result.confidence >= 0.0);
    }

    #[test]
    fn scene_signatures_detect_color_changes() {
        let red = [255u8, 0, 0, 255].repeat(64);
        let blue = [0u8, 0, 255, 255].repeat(64);
        let sig_red = frame_signature(&red, 8, 8);
        let sig_blue = frame_signature(&blue, 8, 8);
        assert!(signature_distance(&sig_red, &sig_red) < 1e-6);
        assert!(signature_distance(&sig_red, &sig_blue) > 0.9);
        let sec = TICKS_PER_SECOND;
        let samples = vec![
            (0, sig_red.clone()),
            (sec / 2, sig_red.clone()),
            (sec, sig_blue.clone()),
            (sec * 3 / 2, sig_blue.clone()),
            (sec * 2, sig_red),
        ];
        let scenes = scenes_from_signatures(&samples, 0.5, sec / 2);
        let cuts: Vec<i64> = scenes.cuts.iter().map(|cut| cut.at_ticks).collect();
        assert_eq!(cuts, vec![sec, sec * 2]);
    }

    #[test]
    fn filler_ranges_cover_only_filler_words() {
        let words = vec![
            TranscriptWord {
                text: "Um,".into(),
                start_ticks: ticks_ms(100),
                end_ticks: ticks_ms(300),
            },
            TranscriptWord {
                text: "hello".into(),
                start_ticks: ticks_ms(400),
                end_ticks: ticks_ms(700),
            },
            TranscriptWord {
                text: "uh".into(),
                start_ticks: ticks_ms(800),
                end_ticks: ticks_ms(900),
            },
        ];
        let ranges = filler_ranges_from_words(&words, FILLER_WORDS, Tick(ticks_ms(2000)));
        assert_eq!(ranges.ranges.len(), 2);
        assert_eq!(ranges.ranges[0].start_ticks, ticks_ms(100));
        assert_eq!(ranges.ranges[1].start_ticks, ticks_ms(800));
    }
}
