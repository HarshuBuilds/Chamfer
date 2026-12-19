//! EBU R128 / ITU-R BS.1770 loudness measurement, true-peak estimation, and
//! loudness normalization at the 48 kHz stereo mix rate.

use crate::{amplitude_to_db, db_to_amplitude, SAMPLE_RATE};
use serde::{Deserialize, Serialize};

/// Loudness measurement for a 48 kHz stereo buffer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoudnessMeasurement {
    /// Gated integrated loudness in LUFS (`-inf` for silence).
    pub integrated_lufs: f32,
    /// Estimated true peak in dBTP (4x interpolated).
    pub true_peak_db: f32,
    /// Raw sample peak in dBFS.
    pub sample_peak_db: f32,
    /// Duration in seconds.
    pub duration_seconds: f64,
}

/// Result of loudness normalization.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoudnessNormalization {
    pub input_lufs: f32,
    pub input_true_peak_db: f32,
    pub gain_db: f32,
    pub output_lufs: f32,
    pub output_true_peak_db: f32,
    /// True when the gain was reduced to respect the true-peak ceiling.
    pub limited_by_true_peak: bool,
}

fn biquad(input: &[f64], b: [f64; 3], a: [f64; 3]) -> Vec<f64> {
    let mut out = Vec::with_capacity(input.len());
    let mut x1 = 0.0f64;
    let mut x2 = 0.0f64;
    let mut y1 = 0.0f64;
    let mut y2 = 0.0f64;
    let a0 = a[0];
    for &sample in input {
        let x0 = sample;
        let y0 = (b[0] * x0 + b[1] * x1 + b[2] * x2 - a[1] * y1 - a[2] * y2) / a0;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        out.push(y0);
    }
    out
}

fn k_weight(samples: &[f32], channels: usize) -> Vec<f64> {
    // BS.1770 coefficients for 48 kHz.
    let shelf_b = [
        1.535_124_859_586_97,
        -2.691_696_189_406_38,
        1.198_392_810_852_85,
    ];
    let shelf_a = [1.0, -1.690_659_293_182_41, 0.732_480_774_215_85];
    let highpass_b = [1.0, -2.0, 1.0];
    let highpass_a = [1.0, -1.990_047_454_833_98, 0.990_072_250_366_21];
    let frames = samples.len() / channels.max(1);
    let mut out = vec![0.0f64; frames * 2];
    for channel in 0..2usize {
        if channel >= channels {
            continue;
        }
        let channel_samples: Vec<f64> = (0..frames)
            .map(|frame| f64::from(samples[frame * channels + channel]))
            .collect();
        let shelf = biquad(&channel_samples, shelf_b, shelf_a);
        let filtered = biquad(&shelf, highpass_b, highpass_a);
        for (frame, value) in filtered.into_iter().enumerate() {
            out[frame * 2 + channel] = value;
        }
    }
    out
}

/// Integrated loudness in LUFS (BS.1770-4 gating: 400 ms blocks, 75%
/// overlap, absolute gate -70 LUFS, relative gate -10 LU).
#[must_use]
pub fn integrated_lufs(samples: &[f32], channels: u16, sample_rate: u32) -> f32 {
    if sample_rate != SAMPLE_RATE {
        return f32::NEG_INFINITY;
    }
    let channels = usize::from(channels.max(1));
    let frames = samples.len() / channels;
    let weighted = k_weight(samples, channels);
    let block_frames = (sample_rate as usize * 400) / 1000;
    let step_frames = (sample_rate as usize * 100) / 1000;
    if frames < block_frames || block_frames == 0 || step_frames == 0 {
        return f32::NEG_INFINITY;
    }
    let mut block_powers: Vec<f64> = Vec::new();
    let mut start = 0usize;
    while start + block_frames <= frames {
        let mut sum = 0.0f64;
        for frame in start..start + block_frames {
            // Channel weights are both 1.0 for left and right.
            let left = weighted[frame * 2];
            let right = weighted[frame * 2 + 1];
            sum += left * left + right * right;
        }
        block_powers.push(sum / block_frames as f64);
        start += step_frames;
    }
    let block_loudness = |power: f64| -> f64 {
        if power <= 0.0 {
            f64::NEG_INFINITY
        } else {
            -0.691 + 10.0 * power.log10()
        }
    };
    let absolute_threshold = -70.0;
    let gated: Vec<f64> = block_powers
        .iter()
        .copied()
        .filter(|power| block_loudness(*power) > absolute_threshold)
        .collect();
    if gated.is_empty() {
        return f32::NEG_INFINITY;
    }
    let absolute_mean = gated.iter().sum::<f64>() / gated.len() as f64;
    let relative_threshold = block_loudness(absolute_mean) - 10.0;
    let relative: Vec<f64> = gated
        .into_iter()
        .filter(|power| block_loudness(*power) > relative_threshold)
        .collect();
    if relative.is_empty() {
        return f32::NEG_INFINITY;
    }
    block_loudness(relative.iter().sum::<f64>() / relative.len() as f64) as f32
}

/// Cubic Hermite interpolation at fractional position `t` between `y1` and
/// `y2` (with neighbours `y0` and `y3`).
fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

/// True-peak estimate in dBTP using 4x cubic interpolation.
#[must_use]
pub fn true_peak_dbfs(samples: &[f32], channels: u16) -> f32 {
    let channels = usize::from(channels.max(1));
    let frames = samples.len() / channels;
    if frames == 0 {
        return f32::NEG_INFINITY;
    }
    let mut peak = 0.0f32;
    for channel in 0..channels {
        let at = |frame: isize| -> f32 {
            if frame < 0 || frame as usize >= frames {
                0.0
            } else {
                samples[frame as usize * channels + channel]
            }
        };
        for frame in 0..frames {
            let y1 = at(frame as isize);
            peak = peak.max(y1.abs());
            if frame + 1 >= frames {
                continue;
            }
            let y0 = at(frame as isize - 1);
            let y2 = at(frame as isize + 1);
            let y3 = at(frame as isize + 2);
            for phase in [0.25f32, 0.5, 0.75] {
                peak = peak.max(hermite(y0, y1, y2, y3, phase).abs());
            }
        }
    }
    amplitude_to_db(peak)
}

/// Measure integrated loudness and true peak of a 48 kHz stereo buffer.
#[must_use]
pub fn measure(samples: &[f32], channels: u16, sample_rate: u32) -> LoudnessMeasurement {
    let channels = usize::from(channels.max(1));
    let frames = samples.len() / channels;
    let sample_peak = samples
        .iter()
        .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    LoudnessMeasurement {
        integrated_lufs: integrated_lufs(samples, channels as u16, sample_rate),
        true_peak_db: true_peak_dbfs(samples, channels as u16),
        sample_peak_db: amplitude_to_db(sample_peak),
        duration_seconds: frames as f64 / f64::from(sample_rate.max(1)),
    }
}

/// Scale a buffer toward `target_lufs` while keeping the true-peak estimate
/// at or below `true_peak_db`.
pub fn normalize(
    samples: &mut [f32],
    channels: u16,
    sample_rate: u32,
    target_lufs: f32,
    true_peak_db: f32,
) -> LoudnessNormalization {
    let input = measure(samples, channels, sample_rate);
    if !input.integrated_lufs.is_finite() {
        return LoudnessNormalization {
            input_lufs: input.integrated_lufs,
            input_true_peak_db: input.true_peak_db,
            gain_db: 0.0,
            output_lufs: input.integrated_lufs,
            output_true_peak_db: input.true_peak_db,
            limited_by_true_peak: false,
        };
    }
    let mut gain_db = target_lufs - input.integrated_lufs;
    let mut limited = false;
    if input.true_peak_db.is_finite() {
        let max_gain = true_peak_db - input.true_peak_db;
        if gain_db > max_gain {
            gain_db = max_gain;
            limited = true;
        }
    }
    let gain = db_to_amplitude(gain_db);
    for sample in samples.iter_mut() {
        *sample *= gain;
    }
    let output = measure(samples, channels, sample_rate);
    LoudnessNormalization {
        input_lufs: input.integrated_lufs,
        input_true_peak_db: input.true_peak_db,
        gain_db,
        output_lufs: output.integrated_lufs,
        output_true_peak_db: output.true_peak_db,
        limited_by_true_peak: limited,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amplitude: f32, seconds: f32, phase: f32) -> Vec<f32> {
        let frames = (SAMPLE_RATE as f32 * seconds) as usize;
        let mut out = Vec::with_capacity(frames * 2);
        for index in 0..frames {
            let t = index as f32 / SAMPLE_RATE as f32;
            let value = (2.0 * std::f32::consts::PI * freq * t + phase).sin() * amplitude;
            out.push(value);
            out.push(value);
        }
        out
    }

    #[test]
    fn sine_loudness_matches_reference_level() {
        // A 1 kHz stereo sine at -18 dBFS peak (-21 dBFS RMS per channel)
        // measures -18 LUFS after stereo summing and K-weighting.
        let samples = sine(1000.0, 0.125_892_54, 3.0, 0.0);
        let lufs = integrated_lufs(&samples, 2, SAMPLE_RATE);
        assert!((lufs - (-18.0)).abs() < 0.5, "lufs {lufs}");
        let stats = measure(&samples, 2, SAMPLE_RATE);
        assert!((stats.duration_seconds - 3.0).abs() < 0.01);
        assert!((stats.sample_peak_db - (-18.0)).abs() < 0.1);
        assert!((stats.true_peak_db - (-18.0)).abs() < 0.5);
    }

    #[test]
    fn gating_ignores_silence_and_quiet_blocks() {
        let mut samples = sine(1000.0, 0.125_892_54, 2.0, 0.0);
        samples.extend(std::iter::repeat_n(0.0f32, SAMPLE_RATE as usize * 4 * 2));
        let lufs = integrated_lufs(&samples, 2, SAMPLE_RATE);
        assert!((lufs - (-18.0)).abs() < 0.6, "lufs {lufs}");
        let silence = vec![0.0f32; SAMPLE_RATE as usize * 2];
        assert_eq!(integrated_lufs(&silence, 2, SAMPLE_RATE), f32::NEG_INFINITY);
        assert_eq!(true_peak_dbfs(&[], 2), f32::NEG_INFINITY);
    }

    #[test]
    fn true_peak_finds_intersample_peak() {
        // 12 kHz at 48 kHz lands on samples at 0.3536 / 0.3536 / -0.3536 ...
        // when the amplitude is 0.5 and phase is pi/4, so the sample peak is
        // ~3 dB below the real peak of 0.5.
        let samples = sine(12_000.0, 0.5, 0.2, std::f32::consts::FRAC_PI_4);
        let stats = measure(&samples, 2, SAMPLE_RATE);
        assert!(
            stats.sample_peak_db < -8.5,
            "sample {}",
            stats.sample_peak_db
        );
        assert!(stats.true_peak_db > -7.3, "true {}", stats.true_peak_db);
    }

    #[test]
    fn normalize_hits_target_and_respects_ceiling() {
        let mut samples = sine(1000.0, 0.125_892_54, 3.0, 0.0);
        let result = normalize(&mut samples, 2, SAMPLE_RATE, -14.0, -1.0);
        assert!((result.output_lufs - (-14.0)).abs() < 0.3, "{result:?}");
        assert!(result.output_true_peak_db <= -0.9, "{result:?}");
        assert!((result.gain_db - 4.0).abs() < 0.5, "{result:?}");
        assert!(!result.limited_by_true_peak);

        let mut quiet = sine(1000.0, 0.01, 3.0, 0.0);
        let result = normalize(&mut quiet, 2, SAMPLE_RATE, -4.0, -6.0);
        assert!(result.limited_by_true_peak, "{result:?}");
        assert!(result.output_true_peak_db <= -5.8, "{result:?}");
        assert!(result.gain_db < 35.0, "{result:?}");

        let mut silent = vec![0.0f32; SAMPLE_RATE as usize * 2 * 2];
        let result = normalize(&mut silent, 2, SAMPLE_RATE, -14.0, -1.0);
        assert_eq!(result.gain_db, 0.0);
    }
}
