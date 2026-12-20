//! `chamfer-audio` — offline 48 kHz stereo audio mixing (M1-09).
//!
//! The mixer decodes clips through [`chamfer_media::MediaBackend`], applies
//! per-clip and per-track audio effects (gain, pan, fades), sums audio-track
//! buses, and applies an offline master limiter at -1 dBFS by default.
//! Per-track buses are kept separate before summing so later milestones can
//! duck a music bus with a dialogue sidechain.

pub mod dsp;
pub mod error;
pub mod loudness;
pub mod wav;

pub use dsp::{
    apply_compressor, apply_eq, apply_noise_reduction, CompressorParams, EqMode, EqParams,
    NoiseReductionParams,
};
pub use error::AudioError;
pub use loudness::{
    integrated_lufs, measure as measure_loudness, normalize as normalize_loudness, true_peak_dbfs,
    LoudnessMeasurement, LoudnessNormalization,
};
pub use wav::{decode_wav, encode_wav_f32, read_wav, write_wav_f32};

pub use chamfer_media::AudioBuffer;
use chamfer_media::{MediaAsset, MediaBackend, MIX_CHANNELS, MIX_SAMPLE_RATE};
use chamfer_model::{Asset, Clip, Effect, Project, Sequence, Track, TrackId, TrackKind};
use chamfer_time::{Tick, TICKS_PER_SECOND};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Mix sample rate in Hz.
pub const SAMPLE_RATE: u32 = MIX_SAMPLE_RATE;
/// Mix channel count (stereo).
pub const CHANNELS: u16 = MIX_CHANNELS;
/// Master limiter ceiling in dBFS.
pub const DEFAULT_LIMITER_CEILING_DB: f32 = -1.0;

/// One mixed audio track bus.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackBus {
    pub track_id: TrackId,
    pub name: String,
    pub buffer: AudioBuffer,
}

/// Result of an offline sequence mix.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioMix {
    /// Summed, limited master mix at 48 kHz stereo.
    pub master: AudioBuffer,
    /// Per-track buses before summing (kept for ducking and diagnostics).
    pub buses: Vec<TrackBus>,
    /// Linear gain applied by the master limiter (1.0 = no reduction).
    pub limiter_gain: f32,
    /// Timeline duration that was mixed.
    pub duration_ticks: Tick,
    /// Integrated loudness and true peak of the limited master.
    pub loudness: LoudnessMeasurement,
}

impl AudioMix {
    /// Write the limited master mix as a float WAV file.
    pub fn write_wav(&self, path: &Path) -> Result<(), AudioError> {
        write_wav_f32(path, &self.master)
    }

    /// Master peak level in dBFS.
    #[must_use]
    pub fn peak_db(&self) -> f32 {
        peak_dbfs(&self.master.samples)
    }

    /// Master integrated loudness in LUFS.
    #[must_use]
    pub fn integrated_lufs(&self) -> f32 {
        self.loudness.integrated_lufs
    }

    /// Master true peak in dBTP.
    #[must_use]
    pub fn true_peak_db(&self) -> f32 {
        self.loudness.true_peak_db
    }
}

/// Convert timeline ticks to 48 kHz sample frames (rounded to nearest).
#[must_use]
pub fn ticks_to_samples(ticks: i64) -> usize {
    if ticks <= 0 {
        return 0;
    }
    let tps = i128::from(TICKS_PER_SECOND);
    let frames = (i128::from(ticks) * i128::from(SAMPLE_RATE) + tps / 2) / tps;
    usize::try_from(frames).unwrap_or(0)
}

/// Peak absolute sample value.
#[must_use]
pub fn peak_level(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0f32, |peak, sample| peak.max(sample.abs()))
}

/// Peak level in dBFS (`-inf` for silence).
#[must_use]
pub fn peak_dbfs(samples: &[f32]) -> f32 {
    amplitude_to_db(peak_level(samples))
}

/// RMS level in dBFS (`-inf` for silence).
#[must_use]
pub fn rms_dbfs(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return f32::NEG_INFINITY;
    }
    let sum: f64 = samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum();
    let rms = (sum / samples.len() as f64).sqrt() as f32;
    amplitude_to_db(rms)
}

/// Convert a linear amplitude to dBFS.
#[must_use]
pub fn amplitude_to_db(amplitude: f32) -> f32 {
    if amplitude <= 0.0 || !amplitude.is_finite() {
        f32::NEG_INFINITY
    } else {
        20.0 * amplitude.log10()
    }
}

/// Convert a dB value to linear amplitude.
#[must_use]
pub fn db_to_amplitude(db: f32) -> f32 {
    if db.is_finite() {
        10f32.powf(db / 20.0)
    } else if db == f32::NEG_INFINITY {
        0.0
    } else {
        1.0
    }
}

/// Offline peak limiter: when the peak exceeds `ceiling_db`, scale the whole
/// buffer down so the peak lands at the ceiling. Returns the linear gain used.
pub fn limiter(samples: &mut [f32], ceiling_db: f32) -> f32 {
    let ceiling = db_to_amplitude(ceiling_db).clamp(1e-6, 16.0);
    let peak = peak_level(samples);
    if peak <= ceiling || peak <= 0.0 {
        return 1.0;
    }
    let gain = ceiling / peak;
    for sample in samples.iter_mut() {
        *sample *= gain;
    }
    gain
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ParsedAudioEffect {
    Gain(f32),
    Pan(f32),
    FadeIn(f32),
    FadeOut(f32),
    Eq(dsp::EqParams),
    Compressor(dsp::CompressorParams),
    NoiseReduction(dsp::NoiseReductionParams),
}

/// True when `kind` is an audio-domain effect kind handled by this crate.
#[must_use]
pub fn is_audio_effect_kind(kind: &str) -> bool {
    matches!(
        kind,
        "audio.gain"
            | "audio.pan"
            | "audio.fades"
            | "audio.fade_in"
            | "audio.fade_out"
            | "audio.duck"
            | "audio.eq"
            | "audio.compressor"
            | "audio.noise_reduction"
            | "audio.gate"
    )
}

/// Sidechain ducking parameters (`audio.duck`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckParams {
    pub threshold_db: f32,
    /// Bus gain in dB while the sidechain is above the threshold (negative).
    pub duck_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Sidechain lookahead in milliseconds (peak hold before ducking).
    pub lookahead_ms: f32,
    /// Optional one-pole highpass on the sidechain (0 = off), in Hz.
    pub highpass_hz: f32,
}

impl Default for DuckParams {
    fn default() -> Self {
        Self {
            threshold_db: -30.0,
            duck_db: -12.0,
            attack_ms: 40.0,
            release_ms: 250.0,
            lookahead_ms: 0.0,
            highpass_hz: 0.0,
        }
    }
}

fn parse_duck(effect: &Effect) -> Option<DuckParams> {
    if !effect.enabled || effect.kind != "audio.duck" {
        return None;
    }
    let mut params = DuckParams::default();
    if let Ok(Some(value)) = number_param(&effect.params, "threshold_db") {
        params.threshold_db = value;
    }
    let mut duck_value: Option<f32> = None;
    for key in ["duck_db", "gain_db", "reduction_db"] {
        if let Ok(Some(value)) = number_param(&effect.params, key) {
            duck_value = Some(value);
            break;
        }
    }
    if let Some(value) = duck_value {
        params.duck_db = if value > 0.0 { -value } else { value };
    }
    if let Ok(Some(value)) = number_param(&effect.params, "attack_ms") {
        params.attack_ms = value.max(1.0);
    }
    if let Ok(Some(value)) = number_param(&effect.params, "release_ms") {
        params.release_ms = value.max(1.0);
    }
    if let Ok(Some(value)) = number_param(&effect.params, "lookahead_ms") {
        params.lookahead_ms = value.clamp(0.0, 500.0);
    }
    if let Ok(Some(value)) = number_param(&effect.params, "highpass_hz") {
        params.highpass_hz = value.clamp(0.0, 8000.0);
    }
    Some(params)
}

fn duck_params_for_track(track: &Track) -> Option<DuckParams> {
    track.effects.iter().find_map(parse_duck).or_else(|| {
        track
            .clips
            .iter()
            .flat_map(|clip| clip.effects.iter())
            .find_map(parse_duck)
    })
}

/// Duck each bus with an `audio.duck` effect against the summed signal of all
/// other non-ducked buses (dialogue sidechain).
fn apply_bus_ducking(buses: &mut [TrackBus], configs: &[Option<DuckParams>]) {
    let Some(frames) = buses
        .first()
        .map(|bus| bus.buffer.samples.len() / 2)
        .filter(|frames| *frames > 0)
    else {
        return;
    };
    let sample_rate = SAMPLE_RATE as f32;
    let count = buses.len();
    for index in 0..count {
        let Some(config) = configs.get(index).copied().flatten() else {
            continue;
        };
        let mut sidechain = vec![0.0f32; frames];
        for (other_index, bus) in buses.iter().enumerate() {
            if other_index == index || configs.get(other_index).is_some_and(Option::is_some) {
                continue;
            }
            let samples = &bus.buffer.samples;
            let other_frames = (samples.len() / 2).min(frames);
            for frame in 0..other_frames {
                let peak = samples[frame * 2].abs().max(samples[frame * 2 + 1].abs());
                if peak > sidechain[frame] {
                    sidechain[frame] = peak;
                }
            }
        }
        // Richer ducking (M6-05): optional sidechain highpass and lookahead.
        if config.highpass_hz > 0.0 {
            let rc = 1.0 / (2.0 * std::f32::consts::PI * config.highpass_hz);
            let dt = 1.0 / sample_rate;
            let alpha = rc / (rc + dt);
            let mut prev_x = 0.0f32;
            let mut prev_y = 0.0f32;
            for value in &mut sidechain {
                let x = *value;
                prev_y = alpha * (prev_y + x - prev_x);
                prev_x = x;
                *value = prev_y.abs();
            }
        }
        if config.lookahead_ms > 0.0 {
            let lookahead = ((config.lookahead_ms / 1000.0 * sample_rate).round() as usize)
                .min(frames.saturating_sub(1));
            if lookahead > 0 {
                let original = sidechain.clone();
                for frame in 0..frames {
                    let end = (frame + lookahead).min(frames - 1);
                    let mut peak = 0.0f32;
                    for value in &original[frame..=end] {
                        if *value > peak {
                            peak = *value;
                        }
                    }
                    sidechain[frame] = peak;
                }
            }
        }
        let attack = (-1.0 / (config.attack_ms / 1000.0 * sample_rate)).exp();
        let release = (-1.0 / (config.release_ms / 1000.0 * sample_rate)).exp();
        let ducked_gain = db_to_amplitude(config.duck_db).clamp(0.0, 1.0);
        let mut gain = 1.0f32;
        let samples = &mut buses[index].buffer.samples;
        for frame in 0..frames {
            let level_db = amplitude_to_db(sidechain[frame]);
            let target = if level_db > config.threshold_db {
                ducked_gain
            } else {
                1.0
            };
            let coefficient = if target < gain { attack } else { release };
            gain = target + (gain - target) * coefficient;
            samples[frame * 2] *= gain;
            samples[frame * 2 + 1] *= gain;
        }
    }
}

fn number_param(params: &chamfer_model::Params, key: &str) -> Result<Option<f32>, AudioError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .map(Some)
            .ok_or_else(|| AudioError::InvalidParams {
                kind: "audio".into(),
                message: format!("param '{key}' must be a finite number"),
            }),
        Some(Value::String(text)) => text
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
            .map(Some)
            .ok_or_else(|| AudioError::InvalidParams {
                kind: "audio".into(),
                message: format!("param '{key}' is not a number"),
            }),
        Some(_) => Err(AudioError::InvalidParams {
            kind: "audio".into(),
            message: format!("param '{key}' must be a number"),
        }),
    }
}

fn fade_seconds(
    params: &chamfer_model::Params,
    keys: &[&str],
    kind: &str,
) -> Result<f32, AudioError> {
    for key in keys {
        if let Some(millis) = number_param(params, &format!("{key}_ms"))? {
            return Ok((millis / 1000.0).max(0.0));
        }
        if let Some(seconds) = number_param(params, key)? {
            return Ok(seconds.max(0.0));
        }
    }
    let _ = kind;
    Ok(0.0)
}

fn parse_audio_effect(effect: &Effect) -> Result<Option<ParsedAudioEffect>, AudioError> {
    if !effect.enabled {
        return Ok(None);
    }
    let kind = effect.kind.as_str();
    if !kind.starts_with("audio.") {
        // Non-audio effects (video effects) do not apply to audio buses.
        return Ok(None);
    }
    let params = &effect.params;
    let parsed = match kind {
        "audio.gain" => {
            let linear = number_param(params, "gain")?.unwrap_or(1.0);
            if linear < 0.0 {
                return Err(AudioError::InvalidParams {
                    kind: kind.into(),
                    message: "param 'gain' must not be negative".into(),
                });
            }
            let db = number_param(params, "gain_db")?.or(number_param(params, "db")?);
            let gain = (linear * db.map(db_to_amplitude).unwrap_or(1.0)).clamp(0.0, 64.0);
            ParsedAudioEffect::Gain(gain)
        }
        "audio.pan" => {
            let pan = number_param(params, "pan")?
                .or(number_param(params, "value")?)
                .unwrap_or(0.0);
            ParsedAudioEffect::Pan(pan.clamp(-1.0, 1.0))
        }
        "audio.fades" => {
            // Both fades are stored as separate operations; return a combined
            // marker via the clip-level parser below.
            return Err(AudioError::InvalidParams {
                kind: kind.into(),
                message: "use parse_clip_effects for audio.fades".into(),
            });
        }
        "audio.fade_in" => {
            ParsedAudioEffect::FadeIn(fade_seconds(params, &["duration", "seconds"], kind)?)
        }
        "audio.fade_out" => {
            ParsedAudioEffect::FadeOut(fade_seconds(params, &["duration", "seconds"], kind)?)
        }
        // Ducking needs the other buses and is applied after bus mixing.
        "audio.duck" => return Ok(None),
        "audio.eq" => {
            let mut eq = dsp::EqParams::default();
            if let Some(mode) = params.get("mode").and_then(Value::as_str) {
                eq.mode = match mode.trim().to_ascii_lowercase().as_str() {
                    "peak" | "peaking" | "bell" => dsp::EqMode::Peak,
                    "lowpass" | "low_pass" | "lp" => dsp::EqMode::LowPass,
                    "highpass" | "high_pass" | "hp" => dsp::EqMode::HighPass,
                    "lowshelf" | "low_shelf" => dsp::EqMode::LowShelf,
                    "highshelf" | "high_shelf" => dsp::EqMode::HighShelf,
                    other => {
                        return Err(AudioError::InvalidParams {
                            kind: kind.into(),
                            message: format!("unknown eq mode '{other}'"),
                        })
                    }
                };
            }
            if let Some(value) =
                number_param(params, "frequency")?.or(number_param(params, "freq")?)
            {
                eq.frequency = value;
            }
            if let Some(value) = number_param(params, "gain_db")?.or(number_param(params, "gain")?)
            {
                eq.gain_db = value;
            }
            if let Some(value) = number_param(params, "q")? {
                eq.q = value;
            }
            ParsedAudioEffect::Eq(eq)
        }
        "audio.compressor" => {
            let mut comp = dsp::CompressorParams::default();
            if let Some(value) = number_param(params, "threshold_db")? {
                comp.threshold_db = value;
            }
            if let Some(value) = number_param(params, "ratio")? {
                comp.ratio = value.max(1.0);
            }
            if let Some(value) = number_param(params, "attack_ms")? {
                comp.attack_ms = value.max(0.1);
            }
            if let Some(value) = number_param(params, "release_ms")? {
                comp.release_ms = value.max(0.1);
            }
            if let Some(value) = number_param(params, "makeup_db")? {
                comp.makeup_db = value.clamp(-24.0, 24.0);
            }
            if let Some(value) = number_param(params, "knee_db")? {
                comp.knee_db = value.max(0.0);
            }
            ParsedAudioEffect::Compressor(comp)
        }
        "audio.noise_reduction" | "audio.gate" => {
            let mut nr = dsp::NoiseReductionParams::default();
            if let Some(value) = number_param(params, "threshold_db")? {
                nr.threshold_db = value;
            }
            if let Some(value) =
                number_param(params, "floor_db")?.or(number_param(params, "reduction_db")?)
            {
                nr.floor_db = value.min(0.0);
            }
            if let Some(value) = number_param(params, "attack_ms")? {
                nr.attack_ms = value.max(0.1);
            }
            if let Some(value) = number_param(params, "release_ms")? {
                nr.release_ms = value.max(0.1);
            }
            ParsedAudioEffect::NoiseReduction(nr)
        }
        other => return Err(AudioError::UnknownEffect(other.to_owned())),
    };
    Ok(Some(parsed))
}

fn parse_clip_effects(effects: &[Effect]) -> Result<Vec<ParsedAudioEffect>, AudioError> {
    let mut parsed = Vec::new();
    for effect in effects {
        if !effect.enabled || !effect.kind.starts_with("audio.") {
            continue;
        }
        if effect.kind == "audio.fades" {
            let fade_in = fade_seconds(&effect.params, &["fade_in"], "audio.fades")?;
            let fade_out = fade_seconds(&effect.params, &["fade_out"], "audio.fades")?;
            if fade_in > 0.0 {
                parsed.push(ParsedAudioEffect::FadeIn(fade_in));
            }
            if fade_out > 0.0 {
                parsed.push(ParsedAudioEffect::FadeOut(fade_out));
            }
            continue;
        }
        if let Some(item) = parse_audio_effect(effect)? {
            parsed.push(item);
        }
    }
    Ok(parsed)
}

fn apply_parsed(
    buffer: &mut AudioBuffer,
    parsed: &[ParsedAudioEffect],
    allow_fades: bool,
) -> Result<(), AudioError> {
    if buffer.channels != u16::try_from(2).unwrap_or(2) {
        return Err(AudioError::Mix(format!(
            "expected stereo audio, got {} channels",
            buffer.channels
        )));
    }
    let frames = buffer.samples.len() / 2;
    for effect in parsed {
        match *effect {
            ParsedAudioEffect::Gain(gain) => {
                for sample in buffer.samples.iter_mut() {
                    *sample *= gain;
                }
            }
            ParsedAudioEffect::Pan(pan) => {
                let pan = pan.clamp(-1.0, 1.0);
                let left_gain = if pan > 0.0 { 1.0 - pan } else { 1.0 };
                let right_gain = if pan < 0.0 { 1.0 + pan } else { 1.0 };
                for frame in buffer.samples.as_chunks_mut::<2>().0 {
                    frame[0] *= left_gain;
                    frame[1] *= right_gain;
                }
            }
            ParsedAudioEffect::FadeIn(seconds) => {
                if !allow_fades {
                    return Err(AudioError::InvalidParams {
                        kind: "audio.fade".into(),
                        message: "fade effects apply to clips, not tracks".into(),
                    });
                }
                let ramp = ((seconds * SAMPLE_RATE as f32).round() as usize).min(frames);
                if ramp > 1 {
                    for frame in 0..ramp {
                        let gain = frame as f32 / (ramp - 1) as f32;
                        buffer.samples[frame * 2] *= gain;
                        buffer.samples[frame * 2 + 1] *= gain;
                    }
                }
            }
            ParsedAudioEffect::FadeOut(seconds) => {
                if !allow_fades {
                    return Err(AudioError::InvalidParams {
                        kind: "audio.fade".into(),
                        message: "fade effects apply to clips, not tracks".into(),
                    });
                }
                let ramp = ((seconds * SAMPLE_RATE as f32).round() as usize).min(frames);
                if ramp > 1 {
                    let start = frames - ramp;
                    for i in 0..ramp {
                        let gain = 1.0 - i as f32 / (ramp - 1) as f32;
                        let frame = start + i;
                        buffer.samples[frame * 2] *= gain;
                        buffer.samples[frame * 2 + 1] *= gain;
                    }
                }
            }
            ParsedAudioEffect::Eq(eq) => dsp::apply_eq(&mut buffer.samples, &eq),
            ParsedAudioEffect::Compressor(comp) => {
                dsp::apply_compressor(&mut buffer.samples, &comp)
            }
            ParsedAudioEffect::NoiseReduction(nr) => {
                dsp::apply_noise_reduction(&mut buffer.samples, &nr)
            }
        }
    }
    Ok(())
}

/// Apply per-clip audio effects to a clip buffer in order.
pub fn apply_clip_effects(buffer: &mut AudioBuffer, effects: &[Effect]) -> Result<(), AudioError> {
    let parsed = parse_clip_effects(effects)?;
    apply_parsed(buffer, &parsed, true)
}

/// Apply per-track audio effects (gain and pan) to a track bus.
pub fn apply_track_effects(buffer: &mut AudioBuffer, effects: &[Effect]) -> Result<(), AudioError> {
    let mut parsed = Vec::new();
    for effect in effects {
        if !effect.enabled || !effect.kind.starts_with("audio.") {
            continue;
        }
        match effect.kind.as_str() {
            "audio.fades" | "audio.fade_in" | "audio.fade_out" => {
                return Err(AudioError::InvalidParams {
                    kind: effect.kind.clone(),
                    message: "fade effects apply to clips, not tracks".into(),
                });
            }
            _ => {
                if let Some(item) = parse_audio_effect(effect)? {
                    parsed.push(item);
                }
            }
        }
    }
    apply_parsed(buffer, &parsed, false)
}

/// Sequence timeline duration: the latest clip end across all tracks.
#[must_use]
pub fn sequence_duration(sequence: &Sequence) -> Tick {
    sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .map(Clip::end)
        .max()
        .unwrap_or(Tick::ZERO)
}

/// Mix a sequence using a caller-provided decoder closure.
///
/// Useful for deterministic tests and for callers that already hold decoded
/// media. `decode` receives the asset and clip and returns 48 kHz stereo PCM
/// for the clip's source range.
pub fn mix_with_decoder<F>(
    project: &Project,
    sequence: &Sequence,
    mut decode: F,
) -> Result<AudioMix, AudioError>
where
    F: FnMut(&Asset, &Clip) -> Result<AudioBuffer, AudioError>,
{
    let duration_ticks = sequence_duration(sequence);
    let total_frames = ticks_to_samples(duration_ticks.0);
    let audio_tracks: Vec<&Track> = sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio && track.enabled && !track.muted)
        .collect();
    let any_solo = audio_tracks.iter().any(|track| track.solo);

    let mut buses = Vec::new();
    for track in &audio_tracks {
        if any_solo && !track.solo {
            continue;
        }
        let mut bus = AudioBuffer {
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS,
            samples: vec![0.0; total_frames * 2],
        };
        for clip in &track.clips {
            let Some(asset_id) = &clip.asset_id else {
                continue;
            };
            let Some(asset) = project.asset(asset_id) else {
                return Err(AudioError::UnknownAsset {
                    track: track.id.to_string(),
                    asset: asset_id.to_string(),
                });
            };
            let clip_frames = ticks_to_samples(clip.duration.0);
            if clip_frames == 0 {
                continue;
            }
            let decoded = decode(asset, clip)?;
            if decoded.sample_rate != SAMPLE_RATE || decoded.channels != CHANNELS {
                return Err(AudioError::Mix(format!(
                    "asset '{}' decoded as {} Hz/{} ch, expected {SAMPLE_RATE} Hz/{CHANNELS} ch",
                    asset.id, decoded.sample_rate, decoded.channels
                )));
            }
            let mut clip_buffer = AudioBuffer {
                sample_rate: SAMPLE_RATE,
                channels: CHANNELS,
                samples: vec![0.0; clip_frames * 2],
            };
            let copy_samples = clip_buffer.samples.len().min(decoded.samples.len());
            clip_buffer.samples[..copy_samples].copy_from_slice(&decoded.samples[..copy_samples]);
            apply_clip_effects(&mut clip_buffer, &clip.effects)?;

            let start_frame = ticks_to_samples(clip.start.0);
            if start_frame >= total_frames {
                continue;
            }
            let copy_frames = clip_frames.min(total_frames - start_frame);
            let dst = start_frame * 2;
            let src_len = copy_frames * 2;
            bus.samples[dst..dst + src_len].copy_from_slice(&clip_buffer.samples[..src_len]);
        }
        apply_track_effects(&mut bus, &track.effects)?;
        buses.push(TrackBus {
            track_id: track.id.clone(),
            name: track.name.clone(),
            buffer: bus,
        });
    }

    let duck_configs: Vec<Option<DuckParams>> = audio_tracks
        .iter()
        .filter(|track| !(any_solo && !track.solo))
        .map(|track| duck_params_for_track(track))
        .collect();
    apply_bus_ducking(&mut buses, &duck_configs);

    let mut master = AudioBuffer {
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS,
        samples: vec![0.0; total_frames * 2],
    };
    for bus in &buses {
        for (sum, sample) in master.samples.iter_mut().zip(bus.buffer.samples.iter()) {
            *sum += *sample;
        }
    }
    let limiter_gain = limiter(&mut master.samples, DEFAULT_LIMITER_CEILING_DB);
    let loudness = measure_loudness(&master.samples, CHANNELS, SAMPLE_RATE);
    Ok(AudioMix {
        master,
        buses,
        limiter_gain,
        duration_ticks,
        loudness,
    })
}

/// Mix the audio tracks of a sequence using the FFmpeg-backed media backend.
///
/// Relative asset paths are resolved against `base_dir` when supplied (the
/// project bundle directory in the CLI).
pub fn mix_sequence(
    project: &Project,
    sequence: &Sequence,
    backend: &dyn MediaBackend,
    base_dir: Option<&Path>,
) -> Result<AudioMix, AudioError> {
    let mut assets: HashMap<String, MediaAsset> = HashMap::new();
    let mut cache: HashMap<(String, i64, i64), AudioBuffer> = HashMap::new();
    mix_with_decoder(project, sequence, |asset, clip| {
        let key = (asset.id.to_string(), clip.source_start.0, clip.duration.0);
        if let Some(cached) = cache.get(&key) {
            return Ok(cached.clone());
        }
        let media = if let Some(media) = assets.get(&asset.id.to_string()) {
            media.clone()
        } else {
            let path = resolve_asset_path(&asset.path, base_dir);
            let probe = backend.probe(&path)?;
            let media = MediaAsset { path, probe };
            assets.insert(asset.id.to_string(), media.clone());
            media
        };
        let buffer = backend.decode_audio(&media, clip.source_range())?;
        cache.insert(key, buffer.clone());
        Ok(buffer)
    })
}

/// Resolve an asset path, joining relative paths onto `base_dir`.
#[must_use]
pub fn resolve_asset_path(path: &str, base_dir: Option<&Path>) -> PathBuf {
    let candidate = PathBuf::from(path);
    match base_dir {
        Some(base) if candidate.is_relative() => base.join(candidate),
        _ => candidate,
    }
}
