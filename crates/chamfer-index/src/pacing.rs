//! Pacing profiles, false-start/stutter detection, and JSON cut receipts.
//!
//! Pure functions over word-timed transcripts. Every decision is
//! deterministic: the same words, duration, profile, and optional vocal
//! energy produce the same removed ranges and receipt.

use crate::TranscriptWord;
use chamfer_time::{Tick, TICKS_PER_SECOND};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::str::FromStr;

/// Named pacing profile for pause shortening.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PacingProfile {
    /// Shorten pauses of 180 ms or more down to 60 ms.
    Tight,
    /// Shorten pauses of 300 ms or more down to 140 ms.
    #[default]
    Natural,
    /// Shorten pauses of 450 ms or more down to 220 ms.
    Conversational,
}

impl PacingProfile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tight => "tight",
            Self::Natural => "natural",
            Self::Conversational => "conversational",
        }
    }

    /// Minimum pause length (ms) that the profile shortens.
    #[must_use]
    pub const fn min_pause_ms(self) -> i64 {
        match self {
            Self::Tight => 180,
            Self::Natural => 300,
            Self::Conversational => 450,
        }
    }

    /// Pause length (ms) kept after shortening.
    #[must_use]
    pub const fn kept_pause_ms(self) -> i64 {
        match self {
            Self::Tight => 60,
            Self::Natural => 140,
            Self::Conversational => 220,
        }
    }
}

impl fmt::Display for PacingProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PacingProfile {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.trim().to_ascii_lowercase().as_str() {
            "tight" => Ok(Self::Tight),
            "natural" => Ok(Self::Natural),
            "conversational" => Ok(Self::Conversational),
            other => Err(format!(
                "unknown pacing profile '{other}'; use tight, natural, or conversational"
            )),
        }
    }
}

/// Why a time range was cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutReason {
    Pause,
    Stutter,
    FalseStart,
    Retake,
    Filler,
}

impl CutReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Stutter => "stutter",
            Self::FalseStart => "false_start",
            Self::Retake => "retake",
            Self::Filler => "filler",
        }
    }
}

/// One removed range with its reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CutDecision {
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub reason: CutReason,
    pub detail: String,
}

impl CutDecision {
    #[must_use]
    pub fn duration_ticks(&self) -> i64 {
        (self.end_ticks - self.start_ticks).max(0)
    }
}

/// Vocal energy samples used as a check before cutting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VocalEnergy {
    /// Duration of one energy frame in milliseconds.
    pub frame_ms: u32,
    /// RMS energy per frame, in the range 0.0 to 1.0.
    pub rms: Vec<f32>,
}

/// Default RMS threshold below which a frame counts as quiet.
pub const DEFAULT_ENERGY_THRESHOLD: f32 = 0.02;

impl VocalEnergy {
    /// Mean RMS over `[start_ticks, end_ticks)`, or `None` when it cannot be sampled.
    #[must_use]
    pub fn mean_rms(&self, start_ticks: i64, end_ticks: i64) -> Option<f32> {
        if self.rms.is_empty() || self.frame_ms == 0 || end_ticks <= start_ticks {
            return None;
        }
        let frame_ticks = (i64::from(self.frame_ms) * TICKS_PER_SECOND / 1000).max(1);
        let first = (start_ticks.max(0) / frame_ticks) as usize;
        let last_exclusive = ((end_ticks.max(0) + frame_ticks - 1) / frame_ticks) as usize;
        if first >= self.rms.len() {
            return None;
        }
        let last_exclusive = last_exclusive.min(self.rms.len());
        if last_exclusive <= first {
            return None;
        }
        let sum: f32 = self.rms[first..last_exclusive].iter().sum();
        Some(sum / (last_exclusive - first) as f32)
    }
}

/// JSON-serializable cut receipt written after a cut run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CutReceipt {
    /// Stable schema tag for tooling.
    pub schema: String,
    pub profile: String,
    pub duration_ticks: i64,
    pub kept_ticks: i64,
    pub removed_ticks: i64,
    pub removed_ranges: Vec<CutDecision>,
}

impl CutReceipt {
    /// Deterministic JSON value for the receipt artifact.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "schema": self.schema,
            "profile": self.profile,
            "duration_ticks": self.duration_ticks,
            "kept_ticks": self.kept_ticks,
            "removed_ticks": self.removed_ticks,
            "removed_ranges": self.removed_ranges
        })
    }
}

fn ms_to_ticks(ms: i64) -> i64 {
    (i128::from(ms.max(0)) * i128::from(TICKS_PER_SECOND) / 1000) as i64
}

fn normalize_word(text: &str) -> String {
    text.trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase()
}

fn bounded_word(word: &TranscriptWord, duration: Tick) -> Option<(i64, i64)> {
    let start = word.start_ticks.max(0).min(duration.get());
    let end = word.end_ticks.max(start).min(duration.get());
    (end > start).then_some((start, end))
}

/// Pause ranges that the profile shortens, plus retake/stutter/false-start ranges.
#[must_use]
pub fn detect_pacing_cuts(
    words: &[TranscriptWord],
    fillers: &[&str],
    duration: Tick,
    profile: PacingProfile,
    energy: Option<&VocalEnergy>,
) -> Vec<CutDecision> {
    let mut cuts: Vec<CutDecision> = Vec::new();
    if words.is_empty() || duration <= Tick::ZERO {
        return cuts;
    }
    let min_pause = ms_to_ticks(profile.min_pause_ms());
    let keep = ms_to_ticks(profile.kept_pause_ms());

    // Stutter: the same word repeated within 350 ms.
    let restutter = ms_to_ticks(350);
    // Phrase repeats (retakes): up to four words repeated immediately.
    let mut index = 1usize;
    while index < words.len() {
        let current = normalize_word(&words[index].text);
        let previous = normalize_word(&words[index - 1].text);
        let (Some((cur_start, _cur_end)), Some((_prev_start, prev_end))) = (
            bounded_word(&words[index], duration),
            bounded_word(&words[index - 1], duration),
        ) else {
            index += 1;
            continue;
        };
        if !current.is_empty() && current == previous && cur_start - prev_end <= restutter {
            cuts.push(CutDecision {
                start_ticks: prev_end.saturating_sub(restutter.min(prev_end)).max(0),
                end_ticks: cur_start,
                reason: CutReason::Stutter,
                detail: format!("repeated word '{current}'"),
            });
        }
        index += 1;
    }

    // Retake: one to four leading words repeated right after themselves.
    let normalized: Vec<String> = words
        .iter()
        .map(|word| normalize_word(&word.text))
        .collect();
    let mut position = 0usize;
    while position < words.len() {
        let mut matched = 0usize;
        for len in (1..=4).rev() {
            if position + 2 * len > words.len() {
                continue;
            }
            let first = &normalized[position..position + len];
            let second = &normalized[position + len..position + 2 * len];
            if first.iter().all(|word| !word.is_empty()) && first == second {
                matched = len;
                break;
            }
        }
        if matched == 0 {
            position += 1;
            continue;
        }
        let Some((first_start, _)) = bounded_word(&words[position], duration) else {
            position += 1;
            continue;
        };
        let Some((_, second_end)) = bounded_word(&words[position + 2 * matched - 1], duration)
        else {
            position += 1;
            continue;
        };
        let Some((retake_start, _)) = bounded_word(&words[position + matched], duration) else {
            position += 1;
            continue;
        };
        let phrase = normalized[position..position + matched].join(" ");
        cuts.push(CutDecision {
            start_ticks: first_start,
            end_ticks: retake_start,
            reason: CutReason::Retake,
            detail: format!("phrase '{phrase}' repeated (keep the second take)"),
        });
        let _ = second_end;
        position += 2 * matched;
    }

    // False start: restart cue word before a real pause.
    let cues = ["wait", "sorry", "actually", "hold", "stop", "restart"];
    let cue_pause = ms_to_ticks(400);
    for (index, word) in words.iter().enumerate() {
        let normalized_word = normalize_word(&word.text);
        if !cues.contains(&normalized_word.as_str()) {
            continue;
        }
        let Some((start, end)) = bounded_word(word, duration) else {
            continue;
        };
        let next_start = words
            .get(index + 1)
            .and_then(|next| bounded_word(next, duration))
            .map(|(next_start, _)| next_start);
        if let Some(next_start) = next_start {
            if next_start - end >= cue_pause {
                cuts.push(CutDecision {
                    start_ticks: start,
                    end_ticks: next_start,
                    reason: CutReason::FalseStart,
                    detail: format!("restart cue '{normalized_word}' before a pause"),
                });
            }
        }
    }

    // Fillers from the caller's list.
    let filler_set: Vec<String> = fillers
        .iter()
        .map(|filler| filler.trim().to_ascii_lowercase())
        .collect();
    for word in words {
        let normalized_word = normalize_word(&word.text);
        if filler_set.iter().any(|filler| filler == &normalized_word) {
            if let Some((start, end)) = bounded_word(word, duration) {
                cuts.push(CutDecision {
                    start_ticks: start,
                    end_ticks: end,
                    reason: CutReason::Filler,
                    detail: format!("filler word '{normalized_word}'"),
                });
            }
        }
    }

    // Pauses between consecutive words (and around the transcript ends).
    let bounds: Vec<(i64, i64)> = words
        .iter()
        .filter_map(|word| bounded_word(word, duration))
        .collect();
    if bounds.is_empty() {
        return finalize(cuts, duration, energy);
    }
    let mut gaps: Vec<(i64, i64)> = Vec::new();
    if bounds[0].0 >= min_pause {
        gaps.push((0, bounds[0].0));
    }
    for pair in bounds.windows(2) {
        if pair[1].0 > pair[0].1 {
            gaps.push((pair[0].1, pair[1].0));
        }
    }
    let last_end = bounds[bounds.len() - 1].1;
    if duration.get() - last_end >= min_pause {
        gaps.push((last_end, duration.get()));
    }
    for (gap_start, gap_end) in gaps {
        if gap_end - gap_start < min_pause {
            continue;
        }
        // Shorten the pause to the kept amount, split around the short pause.
        let cut_start = gap_start + keep / 2;
        let cut_end = gap_end - (keep - keep / 2);
        if cut_end > cut_start {
            cuts.push(CutDecision {
                start_ticks: cut_start,
                end_ticks: cut_end,
                reason: CutReason::Pause,
                detail: format!("pause shortened to {} ms", profile.kept_pause_ms()),
            });
        }
    }

    finalize(cuts, duration, energy)
}

fn finalize(
    mut cuts: Vec<CutDecision>,
    duration: Tick,
    energy: Option<&VocalEnergy>,
) -> Vec<CutDecision> {
    // Energy check: pause cuts only apply to quiet ranges; speech cuts must
    // have audible energy when samples are supplied.
    if let Some(energy) = energy {
        cuts.retain(
            |cut| match energy.mean_rms(cut.start_ticks, cut.end_ticks) {
                Some(rms) if cut.reason == CutReason::Pause => rms <= DEFAULT_ENERGY_THRESHOLD,
                Some(rms) => rms > DEFAULT_ENERGY_THRESHOLD || cut.reason == CutReason::Pause,
                None => cut.reason == CutReason::Pause,
            },
        );
    }
    // Clamp, sort, and merge overlapping ranges (first reason wins).
    cuts.retain(|cut| {
        let start = cut.start_ticks.max(0).min(duration.get());
        let end = cut.end_ticks.max(0).min(duration.get());
        end > start
    });
    for cut in &mut cuts {
        cut.start_ticks = cut.start_ticks.max(0).min(duration.get());
        cut.end_ticks = cut.end_ticks.max(0).min(duration.get());
    }
    cuts.sort_by(|a, b| {
        a.start_ticks
            .cmp(&b.start_ticks)
            .then_with(|| a.end_ticks.cmp(&b.end_ticks))
    });
    let mut merged: Vec<CutDecision> = Vec::new();
    for cut in cuts {
        if let Some(last) = merged.last_mut() {
            if cut.start_ticks <= last.end_ticks {
                last.end_ticks = last.end_ticks.max(cut.end_ticks);
                continue;
            }
        }
        merged.push(cut);
    }
    merged
}

/// Build a full cut receipt for a run.
#[must_use]
pub fn plan_pacing_cuts(
    words: &[TranscriptWord],
    fillers: &[&str],
    duration: Tick,
    profile: PacingProfile,
    energy: Option<&VocalEnergy>,
) -> CutReceipt {
    let removed_ranges = detect_pacing_cuts(words, fillers, duration, profile, energy);
    let removed_ticks: i64 = removed_ranges.iter().map(CutDecision::duration_ticks).sum();
    CutReceipt {
        schema: "chamfer.cut_receipt.v0".to_owned(),
        profile: profile.as_str().to_owned(),
        duration_ticks: duration.get(),
        kept_ticks: (duration.get() - removed_ticks).max(0),
        removed_ticks,
        removed_ranges,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start_ms: i64, end_ms: i64) -> TranscriptWord {
        TranscriptWord {
            text: text.to_owned(),
            start_ticks: ms_to_ticks(start_ms),
            end_ticks: ms_to_ticks(end_ms),
        }
    }

    fn secs(secs: i64) -> Tick {
        Tick::from_seconds(secs).unwrap()
    }

    #[test]
    fn profiles_parse_and_have_distinct_thresholds() {
        assert_eq!(
            "tight".parse::<PacingProfile>().unwrap(),
            PacingProfile::Tight
        );
        assert_eq!(
            "natural".parse::<PacingProfile>().unwrap(),
            PacingProfile::Natural
        );
        assert_eq!(
            "conversational".parse::<PacingProfile>().unwrap(),
            PacingProfile::Conversational
        );
        assert!("wild".parse::<PacingProfile>().is_err());
        assert_eq!(PacingProfile::Tight.as_str(), "tight");
        assert!(PacingProfile::Tight.min_pause_ms() < PacingProfile::Natural.min_pause_ms());
        assert!(
            PacingProfile::Natural.min_pause_ms() < PacingProfile::Conversational.min_pause_ms()
        );
    }

    #[test]
    fn tight_profile_cuts_longer_pauses_than_conversational() {
        // Words at 0..300 ms and 700..1000 ms: a 400 ms pause.
        let words = vec![word("one", 0, 300), word("two", 700, 1000)];
        // End 200 ms after the last word so the trailing pause is short.
        let duration = Tick::from_millis(1200).unwrap();
        let tight = plan_pacing_cuts(&words, &[], duration, PacingProfile::Tight, None);
        let natural = plan_pacing_cuts(&words, &[], duration, PacingProfile::Natural, None);
        let conversational =
            plan_pacing_cuts(&words, &[], duration, PacingProfile::Conversational, None);
        assert_eq!(tight.profile, "tight");
        assert_eq!(tight.schema, "chamfer.cut_receipt.v0");
        assert!(tight
            .removed_ranges
            .iter()
            .all(|cut| cut.reason == CutReason::Pause));
        let removed = |receipt: &CutReceipt| receipt.removed_ticks;
        assert!(removed(&tight) > removed(&natural), "tight cuts more");
        assert!(
            removed(&natural) > removed(&conversational),
            "natural cuts more"
        );
        assert_eq!(
            removed(&conversational),
            0,
            "400 ms pause is kept by conversational"
        );
        for receipt in [&tight, &natural] {
            assert_eq!(
                receipt.kept_ticks + receipt.removed_ticks,
                receipt.duration_ticks
            );
        }
    }

    #[test]
    fn detects_stutter_retake_false_start_and_fillers() {
        let words = vec![
            word("I", 0, 200),
            word("I", 250, 450),
            word("think", 500, 800),
            word("we", 900, 1100),
            word("go", 1200, 1400),
            word("we", 1500, 1700),
            word("go", 1800, 2000),
            word("um", 2150, 2300),
            word("wait", 2600, 2900),
            word("again", 3500, 3900),
        ];
        let duration = secs(4);
        let cuts = detect_pacing_cuts(&words, &["um"], duration, PacingProfile::Natural, None);
        let reasons: Vec<CutReason> = cuts.iter().map(|cut| cut.reason).collect();
        assert!(reasons.contains(&CutReason::Stutter), "{cuts:?}");
        assert!(reasons.contains(&CutReason::Retake), "{cuts:?}");
        assert!(reasons.contains(&CutReason::FalseStart), "{cuts:?}");
        assert!(reasons.contains(&CutReason::Filler), "{cuts:?}");
        // Ranges are sorted and never overlap.
        for pair in cuts.windows(2) {
            assert!(pair[0].end_ticks < pair[1].start_ticks, "overlap: {cuts:?}");
        }
        // Deterministic: the same input gives the same receipt.
        let first = plan_pacing_cuts(&words, &["um"], duration, PacingProfile::Natural, None);
        let second = plan_pacing_cuts(&words, &["um"], duration, PacingProfile::Natural, None);
        assert_eq!(first, second);
        let json = first.to_json();
        assert_eq!(json["profile"], "natural");
        assert!(json["removed_ranges"].is_array());
    }

    #[test]
    fn energy_checks_gate_pause_and_speech_cuts() {
        let words = vec![word("one", 0, 300), word("two", 900, 1200)];
        let duration = secs(2);
        // Loud energy at the pause (300..900 ms): pause must not be cut.
        let loud = VocalEnergy {
            frame_ms: 100,
            rms: vec![0.5; 20],
        };
        let receipt = plan_pacing_cuts(&words, &[], duration, PacingProfile::Tight, Some(&loud));
        assert!(
            receipt
                .removed_ranges
                .iter()
                .all(|cut| cut.reason != CutReason::Pause),
            "{receipt:?}"
        );
        // Quiet pause frames allow the pause cut.
        let mut quiet_rms = vec![0.5; 20];
        for value in quiet_rms.iter_mut().take(9).skip(3) {
            *value = 0.001;
        }
        let quiet = VocalEnergy {
            frame_ms: 100,
            rms: quiet_rms,
        };
        let receipt = plan_pacing_cuts(&words, &[], duration, PacingProfile::Tight, Some(&quiet));
        assert!(receipt
            .removed_ranges
            .iter()
            .any(|cut| cut.reason == CutReason::Pause));
        assert_eq!(quiet.mean_rms(0, 0), None);
        assert_eq!(quiet.mean_rms(0, -1), None);
    }
}
