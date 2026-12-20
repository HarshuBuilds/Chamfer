//! Audio DSP processors (M6-05): parametric EQ, compressor, and broadband
//! noise reduction. All processors are deterministic, offline, and operate on
//! 48 kHz stereo float PCM.

use crate::{amplitude_to_db, db_to_amplitude, SAMPLE_RATE};
use std::f32::consts::PI;

/// EQ filter shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqMode {
    Peak,
    LowPass,
    HighPass,
    LowShelf,
    HighShelf,
}

impl EqMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Peak => "peak",
            Self::LowPass => "lowpass",
            Self::HighPass => "highpass",
            Self::LowShelf => "lowshelf",
            Self::HighShelf => "highshelf",
        }
    }
}

/// Parameters for `audio.eq`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqParams {
    pub mode: EqMode,
    pub frequency: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for EqParams {
    fn default() -> Self {
        Self {
            mode: EqMode::Peak,
            frequency: 1000.0,
            gain_db: 0.0,
            q: 0.707,
        }
    }
}

/// Parameters for `audio.compressor`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorParams {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
    pub knee_db: f32,
}

impl Default for CompressorParams {
    fn default() -> Self {
        Self {
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            makeup_db: 0.0,
            knee_db: 6.0,
        }
    }
}

/// Parameters for `audio.noise_reduction` / `audio.gate`: a downward expander
/// that attenuates signal below `threshold_db` toward `floor_db`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseReductionParams {
    pub threshold_db: f32,
    pub floor_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Default for NoiseReductionParams {
    fn default() -> Self {
        Self {
            threshold_db: -45.0,
            floor_db: -24.0,
            attack_ms: 5.0,
            release_ms: 80.0,
        }
    }
}

fn normalized_coeffs(params: &EqParams) -> ([f32; 3], [f32; 2]) {
    let sample_rate = SAMPLE_RATE as f32;
    let frequency = params.frequency.clamp(10.0, sample_rate * 0.49);
    let q = params.q.clamp(0.05, 20.0);
    let a = 10.0f32.powf(params.gain_db.clamp(-24.0, 24.0) / 40.0);
    let w0 = 2.0 * PI * frequency / sample_rate;
    let (sin_w0, cos_w0) = w0.sin_cos();
    let alpha = sin_w0 / (2.0 * q);
    let (b0, b1, b2, a0, a1, a2) = match params.mode {
        EqMode::Peak => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        EqMode::LowPass => (
            (1.0 - cos_w0) / 2.0,
            1.0 - cos_w0,
            (1.0 - cos_w0) / 2.0,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqMode::HighPass => (
            (1.0 + cos_w0) / 2.0,
            -(1.0 + cos_w0),
            (1.0 + cos_w0) / 2.0,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqMode::LowShelf | EqMode::HighShelf => {
            let shelf_alpha = sin_w0 / 2.0 * 2.0f32.sqrt();
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * shelf_alpha;
            if params.mode == EqMode::LowShelf {
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            } else {
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
        }
    };
    if a0.abs() < 1e-12 {
        return ([1.0, 0.0, 0.0], [0.0, 0.0]);
    }
    ([b0 / a0, b1 / a0, b2 / a0], [a1 / a0, a2 / a0])
}

/// Apply one biquad EQ band to stereo PCM in place.
pub fn apply_eq(samples: &mut [f32], params: &EqParams) {
    let (b, a) = normalized_coeffs(params);
    for channel in 0..2 {
        let mut x1 = 0.0f32;
        let mut x2 = 0.0f32;
        let mut y1 = 0.0f32;
        let mut y2 = 0.0f32;
        for frame in samples.chunks_mut(2) {
            if channel >= frame.len() {
                break;
            }
            let x0 = frame[channel];
            let y0 = b[0] * x0 + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
            x2 = x1;
            x1 = x0;
            y2 = y1;
            y1 = y0;
            frame[channel] = y0;
        }
    }
}

/// Apply a stereo-linked feed-forward compressor to PCM in place.
pub fn apply_compressor(samples: &mut [f32], params: &CompressorParams) {
    let sample_rate = SAMPLE_RATE as f32;
    let attack = (-1.0 / (params.attack_ms.max(0.1) / 1000.0 * sample_rate)).exp();
    let release = (-1.0 / (params.release_ms.max(0.1) / 1000.0 * sample_rate)).exp();
    let ratio = params.ratio.max(1.0);
    let knee = params.knee_db.max(0.0);
    let makeup = db_to_amplitude(params.makeup_db);
    let mut gain = 1.0f32;
    for frame in samples.chunks_mut(2) {
        let peak = frame
            .iter()
            .fold(0.0f32, |acc, sample| acc.max(sample.abs()));
        let level_db = amplitude_to_db(peak);
        let over = level_db - params.threshold_db;
        let reduction_db = if over <= -knee / 2.0 {
            0.0
        } else if over >= knee / 2.0 || knee <= 0.0 {
            over * (1.0 - 1.0 / ratio)
        } else {
            let x = over + knee / 2.0;
            (1.0 - 1.0 / ratio) * x * x / (2.0 * knee)
        };
        let target = db_to_amplitude(-reduction_db) * makeup;
        let coefficient = if target < gain { attack } else { release };
        gain = target + (gain - target) * coefficient;
        for sample in frame.iter_mut() {
            *sample *= gain;
        }
    }
}

/// Apply a stereo-linked broadband noise reduction (downward expander).
pub fn apply_noise_reduction(samples: &mut [f32], params: &NoiseReductionParams) {
    let sample_rate = SAMPLE_RATE as f32;
    let attack = (-1.0 / (params.attack_ms.max(0.1) / 1000.0 * sample_rate)).exp();
    let release = (-1.0 / (params.release_ms.max(0.1) / 1000.0 * sample_rate)).exp();
    let floor = db_to_amplitude(params.floor_db.clamp(-80.0, 0.0));
    let mut gain = 1.0f32;
    for frame in samples.chunks_mut(2) {
        let peak = frame
            .iter()
            .fold(0.0f32, |acc, sample| acc.max(sample.abs()));
        let level_db = amplitude_to_db(peak);
        let target = if level_db < params.threshold_db {
            floor
        } else {
            1.0
        };
        let coefficient = if target < gain { attack } else { release };
        gain = target + (gain - target) * coefficient;
        for sample in frame.iter_mut() {
            *sample *= gain;
        }
    }
}
