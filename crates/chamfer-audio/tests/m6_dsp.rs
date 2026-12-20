//! M6-05 audio DSP: EQ, compressor, noise reduction, and richer ducking.

use chamfer_audio::{
    apply_clip_effects, mix_with_decoder, ticks_to_samples, AudioBuffer, AudioError, SAMPLE_RATE,
};
use chamfer_media::MIX_CHANNELS;
use chamfer_model::{
    Asset, AssetId, Clip, ClipId, Effect, EffectId, Project, Track, TrackId, TrackKind,
};
use chamfer_time::Tick;
use serde_json::{json, Value};
use std::f32::consts::PI;

fn effect(kind: &str, params: Value) -> Effect {
    let mut effect = Effect::new(EffectId::new("fx-1"), kind);
    if let Some(map) = params.as_object() {
        for (key, value) in map {
            effect.params.insert(key.clone(), value.clone());
        }
    }
    effect
}

fn sine_buffer(frequency: f32, seconds: f32, amplitude: f32) -> AudioBuffer {
    let frames = (seconds * SAMPLE_RATE as f32).round() as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let t = frame as f32 / SAMPLE_RATE as f32;
        let value = (2.0 * PI * frequency * t).sin() * amplitude;
        samples.push(value);
        samples.push(value);
    }
    AudioBuffer {
        sample_rate: SAMPLE_RATE,
        channels: MIX_CHANNELS,
        samples,
    }
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|value| value * value).sum::<f32>() / samples.len() as f32).sqrt()
}

fn steady_rms(samples: &[f32]) -> f32 {
    // Skip the first 100 ms so IIR filters and attack envelopes settle.
    let skip = ((0.1 * SAMPLE_RATE as f32) as usize) * 2;
    if samples.len() > skip * 2 {
        rms(&samples[skip..])
    } else {
        rms(samples)
    }
}

#[test]
fn eq_peaking_boosts_and_lowpass_attenuates() {
    let mut tone = sine_buffer(1000.0, 1.0, 0.2);
    let dry = steady_rms(&tone.samples);
    let mut boosted = tone.clone();
    apply_clip_effects(
        &mut boosted,
        &[effect(
            "audio.eq",
            json!({"mode": "peaking", "frequency": 1000.0, "gain_db": 6.0, "q": 1.0}),
        )],
    )
    .unwrap();
    assert!(
        steady_rms(&boosted.samples) > dry * 1.5,
        "EQ boost: {} vs dry {dry}",
        steady_rms(&boosted.samples)
    );

    let mut high_tone = sine_buffer(4000.0, 1.0, 0.2);
    let high_dry = steady_rms(&high_tone.samples);
    apply_clip_effects(
        &mut high_tone,
        &[effect(
            "audio.eq",
            json!({"mode": "lowpass", "frequency": 400.0, "q": 0.707}),
        )],
    )
    .unwrap();
    assert!(
        steady_rms(&high_tone.samples) < high_dry * 0.25,
        "lowpass should cut 4 kHz: {} vs {high_dry}",
        steady_rms(&high_tone.samples)
    );

    // Track effects reject audio.fades but accept the DSP effects.
    let mut buffer = sine_buffer(1000.0, 0.5, 0.2);
    let track_fx = vec![effect("audio.compressor", json!({"threshold_db": -20.0}))];
    chamfer_audio::apply_track_effects(&mut buffer, &track_fx).unwrap();
    let fade = vec![effect("audio.fades", json!({"fade_in": 0.1}))];
    assert!(chamfer_audio::apply_track_effects(&mut buffer, &fade).is_err());
    let _ = &mut tone;
}

#[test]
fn compressor_reduces_level_above_threshold() {
    // Constant full-scale-ish signal at 0.5. Threshold -20 dB (~0.1), ratio 4.
    let mut buffer = AudioBuffer {
        sample_rate: SAMPLE_RATE,
        channels: MIX_CHANNELS,
        samples: vec![0.5f32; 48_000 * 2],
    };
    apply_clip_effects(
        &mut buffer,
        &[effect(
            "audio.compressor",
            json!({
                "threshold_db": -20.0,
                "ratio": 4.0,
                "attack_ms": 1.0,
                "release_ms": 50.0,
                "makeup_db": 0.0
            }),
        )],
    )
    .unwrap();
    let level = steady_rms(&buffer.samples);
    // 0.5 is about -6 dB; 14 dB over threshold / ratio 4 => ~-16.5 dB => ~0.15.
    assert!(level < 0.25, "compressed level {level} should drop clearly");
    assert!(level > 0.1, "compressed level {level} should stay audible");
    assert!(
        level < 0.5 * 0.4,
        "compressed level {level} should be well below dry 0.5"
    );
}

#[test]
fn noise_reduction_attenuates_quiet_signal_and_keeps_loud_signal() {
    let mut quiet = sine_buffer(440.0, 1.0, 0.001);
    let quiet_dry = steady_rms(&quiet.samples);
    apply_clip_effects(
        &mut quiet,
        &[effect(
            "audio.noise_reduction",
            json!({"threshold_db": -20.0, "floor_db": -12.0, "attack_ms": 5.0, "release_ms": 40.0}),
        )],
    )
    .unwrap();
    assert!(
        steady_rms(&quiet.samples) < quiet_dry * 0.4,
        "noise reduction should gate quiet noise: {} vs {quiet_dry}",
        steady_rms(&quiet.samples)
    );

    // A signal that stays above the threshold keeps unity gain.
    let mut loud = AudioBuffer {
        sample_rate: SAMPLE_RATE,
        channels: MIX_CHANNELS,
        samples: vec![0.4f32; 24_000 * 2],
    };
    apply_clip_effects(
        &mut loud,
        &[effect(
            "audio.noise_reduction",
            json!({"threshold_db": -20.0, "floor_db": -12.0}),
        )],
    )
    .unwrap();
    assert!(
        (steady_rms(&loud.samples) - 0.4).abs() < 0.01,
        "loud signal should pass at unity: {}",
        steady_rms(&loud.samples)
    );
}

fn duck_project(duck_params: Value) -> Project {
    let mut project = Project::new("duck-dsp");
    for (id, path) in [("voice", "voice.wav"), ("music", "music.wav")] {
        let mut asset = Asset::new(AssetId::new(id), format!("{id}.wav"), path);
        asset.kind = chamfer_model::AssetKind::Audio;
        asset.duration = Tick::from_seconds(2).unwrap();
        project.assets.push(asset);
    }
    project.sequence_mut().unwrap().tracks.push(Track::new(
        TrackId::new("A2"),
        "A2",
        TrackKind::Audio,
    ));
    let voice = Clip::new(
        ClipId::new("voice"),
        "voice",
        Tick::ZERO,
        Tick::from_seconds(1).unwrap(),
    );
    let music = Clip::new(
        ClipId::new("music"),
        "music",
        Tick::ZERO,
        Tick::from_seconds(2).unwrap(),
    );
    let sequence = project.sequence_mut().unwrap();
    let mut voice = voice;
    voice.asset_id = Some(AssetId::new("voice"));
    let mut music = music;
    music.asset_id = Some(AssetId::new("music"));
    sequence
        .track_mut(&TrackId::new("A1"))
        .unwrap()
        .clips
        .push(voice);
    sequence
        .track_mut(&TrackId::new("A2"))
        .unwrap()
        .clips
        .push(music);
    sequence
        .track_mut(&TrackId::new("A2"))
        .unwrap()
        .effects
        .push(effect("audio.duck", duck_params));
    project
}

fn decode_duck(
    voice_start_seconds: f32,
    voice_frequency: f32,
) -> impl FnMut(&Asset, &Clip) -> Result<AudioBuffer, AudioError> {
    move |asset, clip| {
        let frames = ticks_to_samples(clip.duration.0);
        let mut samples = Vec::with_capacity(frames * 2);
        let voice_start = (voice_start_seconds * SAMPLE_RATE as f32) as usize;
        for frame in 0..frames {
            let value = if asset.id == AssetId::new("music") {
                0.25
            } else if frame >= voice_start && frame < voice_start + SAMPLE_RATE as usize {
                let t = (frame - voice_start) as f32 / SAMPLE_RATE as f32;
                (2.0 * PI * voice_frequency * t).sin() * 0.5
            } else {
                0.0
            };
            samples.push(value);
            samples.push(value);
        }
        Ok(AudioBuffer {
            sample_rate: SAMPLE_RATE,
            channels: MIX_CHANNELS,
            samples,
        })
    }
}

fn music_sample(
    project: &Project,
    voice_start: f32,
    voice_frequency: f32,
    sample_index: usize,
) -> f32 {
    let sequence = project.sequence().unwrap().clone();
    let mix = mix_with_decoder(
        project,
        &sequence,
        decode_duck(voice_start, voice_frequency),
    )
    .unwrap();
    let music = mix
        .buses
        .iter()
        .find(|bus| bus.track_id == TrackId::new("A2"))
        .expect("music bus");
    music.buffer.samples[sample_index * 2]
}

#[test]
fn ducking_lookahead_starts_before_voice_and_highpass_ignores_rumble() {
    let lookahead = json!({
        "duck_db": -12.0,
        "threshold_db": -30.0,
        "attack_ms": 5.0,
        "release_ms": 80.0,
        "lookahead_ms": 100.0
    });
    // Voice starts at 0.2 s and is a 1 kHz tone.
    let with_lookahead = duck_project(lookahead.clone());
    let without_lookahead = duck_project(json!({
        "duck_db": -12.0,
        "threshold_db": -30.0,
        "attack_ms": 5.0,
        "release_ms": 80.0
    }));
    let sample = (0.15 * SAMPLE_RATE as f32) as usize; // 0.15 s: 50 ms before voice starts
    let ducked_early = music_sample(&with_lookahead, 0.2, 1000.0, sample);
    let dry_early = music_sample(&without_lookahead, 0.2, 1000.0, sample);
    assert!(
        (dry_early - 0.25).abs() < 0.01,
        "without lookahead music is full at 0.15s: {dry_early}"
    );
    assert!(
        ducked_early < 0.15,
        "with 100ms lookahead music is already ducked at 0.15s: {ducked_early}"
    );

    // Highpass on the sidechain: a 100 Hz rumble is ignored, so it does not duck.
    let highpass = duck_project(json!({
        "duck_db": -12.0,
        "threshold_db": -30.0,
        "attack_ms": 5.0,
        "release_ms": 80.0,
        "highpass_hz": 4000.0
    }));
    let mid = (0.5 * SAMPLE_RATE as f32) as usize;
    let no_hp = music_sample(&without_lookahead, 0.0, 100.0, mid);
    let with_hp = music_sample(&highpass, 0.0, 100.0, mid);
    assert!(
        no_hp < 0.15,
        "100 Hz sidechain should duck music without highpass: {no_hp}"
    );
    assert!(
        with_hp > 0.2,
        "highpass should ignore 100 Hz rumble and keep music near 0.25: {with_hp}"
    );
}
