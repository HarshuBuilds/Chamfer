use chamfer_audio::loudness::{measure, normalize};
use chamfer_audio::{
    apply_clip_effects, apply_track_effects, decode_wav, encode_wav_f32, limiter, mix_sequence,
    mix_with_decoder, peak_dbfs, read_wav, rms_dbfs, ticks_to_samples, write_wav_f32, AudioBuffer,
    AudioError, DEFAULT_LIMITER_CEILING_DB, SAMPLE_RATE,
};
use chamfer_media::{AudioBuffer as MediaAudioBuffer, FfmpegBackend, MIX_CHANNELS};
use chamfer_model::{
    Asset, AssetId, Clip, ClipId, Effect, EffectId, Project, SequenceId, Track, TrackId, TrackKind,
};
use chamfer_time::{Tick, TimeRange};
use serde_json::json;
use std::f32::consts::PI;

fn add_asset(project: &mut Project, id: &str, path: &str) {
    project
        .assets
        .push(Asset::new(AssetId::new(id), format!("{id}.wav"), path));
}

fn add_clip(
    project: &mut Project,
    track_key: &str,
    clip_id: &str,
    asset_id: &str,
    start: i64,
    duration: i64,
) {
    let clip = Clip::new(
        ClipId::new(clip_id),
        clip_id,
        Tick::from_seconds(start).unwrap(),
        Tick::from_seconds(duration).unwrap(),
    );
    let mut clip = clip;
    clip.asset_id = Some(AssetId::new(asset_id));
    let track = project.find_track_mut(track_key).expect("track");
    track.clips.push(clip);
}

fn clip_effect(
    project: &mut Project,
    track_key: &str,
    clip_id: &str,
    kind: &str,
    params: serde_json::Value,
) {
    let track = project.find_track_mut(track_key).expect("track");
    let clip = track.clip_mut(&ClipId::new(clip_id)).expect("clip");
    let mut effect = Effect::new(
        EffectId::new(format!("fx-{}", clip.effects.len() + 1)),
        kind,
    );
    if let Some(map) = params.as_object() {
        for (key, value) in map {
            effect.params.insert(key.clone(), value.clone());
        }
    }
    clip.effects.push(effect);
}

fn track_effect(project: &mut Project, track_key: &str, kind: &str, params: serde_json::Value) {
    let track = project.find_track_mut(track_key).expect("track");
    let mut effect = Effect::new(
        EffectId::new(format!("tfx-{}", track.effects.len() + 1)),
        kind,
    );
    if let Some(map) = params.as_object() {
        for (key, value) in map {
            effect.params.insert(key.clone(), value.clone());
        }
    }
    track.effects.push(effect);
}

fn constant_decoder(value: f32) -> impl FnMut(&Asset, &Clip) -> Result<AudioBuffer, AudioError> {
    move |_asset, clip| {
        let frames = ticks_to_samples(clip.duration.0);
        Ok(AudioBuffer {
            sample_rate: SAMPLE_RATE,
            channels: MIX_CHANNELS,
            samples: vec![value; frames * 2],
        })
    }
}

fn sine_wave(frequency: f32, seconds: f32, amplitude: f32) -> AudioBuffer {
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

#[test]
fn clip_gain_pan_and_fades() {
    let mut project = Project::new("audio");
    add_asset(&mut project, "a1", "a1.wav");
    add_clip(&mut project, "A1", "c1", "a1", 0, 1);
    clip_effect(
        &mut project,
        "A1",
        "c1",
        "audio.gain",
        json!({"gain_db": -6.0}),
    );
    clip_effect(&mut project, "A1", "c1", "audio.pan", json!({"pan": 1.0}));

    let sequence = project.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&project, &sequence, constant_decoder(0.5)).expect("mix");
    let frames = 48_000;
    assert_eq!(mix.master.sample_rate, 48_000);
    assert_eq!(mix.master.channels, 2);
    assert_eq!(mix.master.samples.len(), frames * 2);
    assert_eq!(mix.buses.len(), 1);
    assert_eq!(mix.buses[0].track_id, TrackId::new("A1"));
    assert!((mix.limiter_gain - 1.0).abs() < 1e-6);

    let expected_right = 0.5 * 10f32.powf(-6.0 / 20.0);
    let left = mix.master.samples[100 * 2];
    let right = mix.master.samples[100 * 2 + 1];
    assert!(left.abs() < 1e-6, "pan right silences left, got {left}");
    assert!(
        (right - expected_right).abs() < 1e-4,
        "right {right} vs {expected_right}"
    );

    // Fades: linear ramp over 0.5 s at both ends of a 1 s constant clip.
    let mut project = Project::new("fades");
    add_asset(&mut project, "a1", "a1.wav");
    add_clip(&mut project, "A1", "c1", "a1", 0, 1);
    clip_effect(
        &mut project,
        "A1",
        "c1",
        "audio.fades",
        json!({"fade_in": 0.5, "fade_out": 0.5}),
    );
    let sequence = project.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&project, &sequence, constant_decoder(0.8)).expect("mix");
    let s = &mix.master.samples;
    assert_eq!(s[0], 0.0);
    let half_in = 12_000 * 2; // frame 12000 -> 0.5 of 24000-frame ramp
    assert!(
        (s[half_in] - 0.4).abs() < 1e-3,
        "half fade in {}",
        s[half_in]
    );
    let full_in = 24_000 * 2;
    assert!(
        (s[full_in] - 0.8).abs() < 1e-3,
        "full fade in {}",
        s[full_in]
    );
    let last = (frames - 1) * 2;
    assert!(
        s[last].abs() < 1e-6,
        "fade out ends silent, got {}",
        s[last]
    );
    let mid_out = (frames - 12_000) * 2;
    assert!(
        (s[mid_out] - 0.4).abs() < 2e-3,
        "mid fade out {}",
        s[mid_out]
    );

    // Single fade kinds, including `duration` alias in seconds and milliseconds.
    let mut project = Project::new("fade-kind");
    add_asset(&mut project, "a1", "a1.wav");
    add_clip(&mut project, "A1", "c1", "a1", 0, 1);
    clip_effect(
        &mut project,
        "A1",
        "c1",
        "audio.fade_in",
        json!({"duration": 0.25}),
    );
    clip_effect(
        &mut project,
        "A1",
        "c1",
        "audio.fade_out",
        json!({"duration_ms": 250}),
    );
    let sequence = project.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&project, &sequence, constant_decoder(0.8)).expect("mix");
    assert_eq!(mix.master.samples[0], 0.0);
    assert!((mix.master.samples[6_000 * 2] - 0.4).abs() < 2e-3);
    assert!((mix.master.samples[24_000 * 2] - 0.8).abs() < 2e-3);
    assert!((mix.master.samples[42_000 * 2] - 0.4).abs() < 2e-3);
    assert!(mix.master.samples[(frames - 1) * 2].abs() < 1e-6);

    // Direct helper: invalid channels are rejected.
    let mut mono = AudioBuffer {
        sample_rate: SAMPLE_RATE,
        channels: 1,
        samples: vec![0.0; 10],
    };
    assert!(apply_clip_effects(&mut mono, &[]).is_err());
}

#[test]
fn track_mix_mute_solo_and_track_effects() {
    let mut project = Project::new("tracks");
    add_asset(&mut project, "a1", "a1.wav");
    add_asset(&mut project, "a2", "a2.wav");
    add_clip(&mut project, "A1", "c1", "a1", 0, 1);
    project.sequence_mut().expect("seq").tracks.push(Track::new(
        TrackId::new("A2"),
        "A2",
        TrackKind::Audio,
    ));
    add_clip(&mut project, "A2", "c2", "a2", 0, 1);

    let decode = |asset: &Asset, clip: &Clip| {
        let value = if asset.id == AssetId::new("a1") {
            0.2
        } else {
            0.3
        };
        let frames = ticks_to_samples(clip.duration.0);
        Ok(AudioBuffer {
            sample_rate: SAMPLE_RATE,
            channels: MIX_CHANNELS,
            samples: vec![value; frames * 2],
        })
    };
    let sequence = project.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&project, &sequence, decode).expect("mix");
    assert!((mix.master.samples[0] - 0.5).abs() < 1e-6);
    assert_eq!(mix.buses.len(), 2);
    assert!((mix.buses[0].buffer.samples[0] - 0.2).abs() < 1e-6);
    assert!((mix.buses[1].buffer.samples[0] - 0.3).abs() < 1e-6);

    // Solo A1: only A1 contributes.
    let mut solo = project.clone();
    solo.find_track_mut("A1").expect("A1").solo = true;
    let sequence = solo.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&solo, &sequence, decode).expect("mix");
    assert_eq!(mix.buses.len(), 1);
    assert!((mix.master.samples[0] - 0.2).abs() < 1e-6);

    // Mute A1: only A2 contributes. A muted solo track does not silence others.
    let mut muted = project.clone();
    {
        let a1 = muted.find_track_mut("A1").expect("A1");
        a1.muted = true;
        a1.solo = true;
    }
    let sequence = muted.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&muted, &sequence, decode).expect("mix");
    assert_eq!(mix.buses.len(), 1);
    assert_eq!(mix.buses[0].track_id, TrackId::new("A2"));
    assert!((mix.master.samples[0] - 0.3).abs() < 1e-6);

    // Track gain and pan.
    let mut shaped = project.clone();
    track_effect(&mut shaped, "A1", "audio.gain", json!({"gain": 0.5}));
    track_effect(&mut shaped, "A1", "audio.pan", json!({"pan": -1.0}));
    let sequence = shaped.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&shaped, &sequence, decode).expect("mix");
    // A1 -> 0.1 on the left only; A2 -> 0.3 both sides.
    assert!((mix.master.samples[0] - 0.4).abs() < 1e-6);
    assert!((mix.master.samples[1] - 0.3).abs() < 1e-6);

    // Track fade is rejected; non-audio effects are ignored.
    let mut bad = project.clone();
    track_effect(&mut bad, "A1", "audio.fade_in", json!({"duration": 0.5}));
    let sequence = bad.sequence().expect("seq").clone();
    assert!(mix_with_decoder(&bad, &sequence, decode).is_err());

    let mut with_video_fx = project.clone();
    track_effect(&mut with_video_fx, "A1", "opacity", json!({"opacity": 0.2}));
    let sequence = with_video_fx.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&with_video_fx, &sequence, decode).expect("mix");
    assert!((mix.master.samples[0] - 0.5).abs() < 1e-6);

    // Disabled audio effect is ignored.
    let mut disabled = project.clone();
    {
        let track = disabled.find_track_mut("A1").expect("A1");
        let mut effect = Effect::new(EffectId::new("off"), "audio.gain");
        effect.enabled = false;
        effect.params.insert("gain".into(), json!(0.0));
        track.clips[0].effects.push(effect);
    }
    let sequence = disabled.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&disabled, &sequence, decode).expect("mix");
    assert!((mix.master.samples[0] - 0.5).abs() < 1e-6);
}

#[test]
fn limiter_caps_peak_at_ceiling() {
    let mut project = Project::new("hot");
    add_asset(&mut project, "a1", "a1.wav");
    add_asset(&mut project, "a2", "a2.wav");
    add_clip(&mut project, "A1", "c1", "a1", 0, 1);
    project.sequence_mut().expect("seq").tracks.push(Track::new(
        TrackId::new("A2"),
        "A2",
        TrackKind::Audio,
    ));
    add_clip(&mut project, "A2", "c2", "a2", 0, 1);

    let decode = |_asset: &Asset, clip: &Clip| {
        let frames = ticks_to_samples(clip.duration.0);
        Ok(AudioBuffer {
            sample_rate: SAMPLE_RATE,
            channels: MIX_CHANNELS,
            samples: vec![0.8; frames * 2],
        })
    };
    let sequence = project.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&project, &sequence, decode).expect("mix");
    let ceiling = 10f32.powf(DEFAULT_LIMITER_CEILING_DB / 20.0);
    let peak = mix
        .master
        .samples
        .iter()
        .fold(0.0f32, |p, s| p.max(s.abs()));
    assert!(
        peak <= ceiling + 1e-6,
        "peak {peak} above ceiling {ceiling}"
    );
    assert!((peak - ceiling).abs() < 1e-5);
    assert!((peak_dbfs(&mix.master.samples) + 1.0).abs() < 0.01);
    let expected_gain = ceiling / 1.6;
    assert!((mix.limiter_gain - expected_gain).abs() < 1e-5);
    // Bus buffers stay un-limited; only the master is limited.
    let bus_peak = mix.buses[0]
        .buffer
        .samples
        .iter()
        .fold(0.0f32, |p, s| p.max(s.abs()));
    assert!((bus_peak - 0.8).abs() < 1e-6);

    // Direct limiter leaves quiet material untouched.
    let mut quiet = vec![0.25f32; 16];
    assert_eq!(limiter(&mut quiet, -1.0), 1.0);
    assert_eq!(quiet[0], 0.25);
    let mut hot = vec![1.5f32, -0.75, 0.5];
    let gain = limiter(&mut hot, -6.0);
    let expected_gain = 10f32.powf(-6.0 / 20.0) / 1.5;
    assert!((gain - expected_gain).abs() < 1e-4);
    assert!((hot[0] - 0.5).abs() < 0.01);
}

#[test]
fn effect_errors_are_typed() {
    let mut project = Project::new("bad");
    add_asset(&mut project, "a1", "a1.wav");
    add_clip(&mut project, "A1", "c1", "a1", 0, 1);
    let mut bad_number = project.clone();
    clip_effect(
        &mut bad_number,
        "A1",
        "c1",
        "audio.gain",
        json!({"gain": "abc"}),
    );
    let seq = bad_number.sequence().expect("seq").clone();
    assert!(matches!(
        mix_with_decoder(&bad_number, &seq, constant_decoder(0.1)),
        Err(AudioError::InvalidParams { .. })
    ));

    let mut unknown = project.clone();
    clip_effect(&mut unknown, "A1", "c1", "audio.echo", json!({}));
    let seq = unknown.sequence().expect("seq").clone();
    assert!(matches!(
        mix_with_decoder(&unknown, &seq, constant_decoder(0.1)),
        Err(AudioError::UnknownEffect(kind)) if kind == "audio.echo"
    ));

    let mut negative = project.clone();
    clip_effect(
        &mut negative,
        "A1",
        "c1",
        "audio.gain",
        json!({"gain": -1.0}),
    );
    let seq = negative.sequence().expect("seq").clone();
    assert!(matches!(
        mix_with_decoder(&negative, &seq, constant_decoder(0.1)),
        Err(AudioError::InvalidParams { .. })
    ));

    let mut missing_asset = project.clone();
    add_clip(&mut missing_asset, "A1", "c2", "missing", 2, 1);
    let seq = missing_asset.sequence().expect("seq").clone();
    assert!(matches!(
        mix_with_decoder(&missing_asset, &seq, constant_decoder(0.1)),
        Err(AudioError::UnknownAsset { .. })
    ));

    let mut buffer = AudioBuffer {
        sample_rate: SAMPLE_RATE,
        channels: 2,
        samples: vec![1.0; 8],
    };
    let mut fx = Effect::new(EffectId::new("fx"), "audio.pan");
    fx.params.insert("pan".into(), json!("left"));
    assert!(apply_track_effects(&mut buffer, &[fx]).is_err());
}

#[test]
fn wav_roundtrip_and_errors() {
    let mix = sine_wave(440.0, 0.1, 0.5);
    let bytes = encode_wav_f32(&mix).expect("encode");
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    let decoded = decode_wav(&bytes).expect("decode");
    assert_eq!(decoded.sample_rate, 48_000);
    assert_eq!(decoded.channels, 2);
    assert_eq!(decoded.samples, mix.samples);

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nested/mix.wav");
    write_wav_f32(&path, &mix).expect("write");
    let read = read_wav(&path).expect("read");
    assert_eq!(read, mix);

    // Pcm16 decoding is supported for reading simple references.
    let pcm16 = {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&48_000u32.to_le_bytes());
        out.extend_from_slice(&96_000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&16384i16.to_le_bytes());
        out.extend_from_slice(&(-16384i16).to_le_bytes());
        out
    };
    let decoded = decode_wav(&pcm16).expect("pcm16");
    assert_eq!(decoded.channels, 1);
    assert!((decoded.samples[0] - 0.5).abs() < 1e-4);
    assert!((decoded.samples[1] + 0.5).abs() < 1e-4);

    assert!(matches!(
        decode_wav(b"not a wav"),
        Err(AudioError::InvalidWav(_))
    ));
    assert!(matches!(
        decode_wav(&bytes[..20]),
        Err(AudioError::InvalidWav(_))
    ));
    let zero_channels = MediaAudioBuffer {
        sample_rate: 48_000,
        channels: 0,
        samples: Vec::new(),
    };
    assert!(encode_wav_f32(&zero_channels).is_err());

    // Level helpers.
    assert_eq!(rms_dbfs(&[]), f32::NEG_INFINITY);
    assert_eq!(peak_dbfs(&[0.0, 0.0]), f32::NEG_INFINITY);
    let ones = vec![1.0f32; 100];
    assert!(rms_dbfs(&ones).abs() < 1e-4);
}

#[test]
fn ffmpeg_mix_matches_reference_levels() {
    let backend = match FfmpegBackend::discover() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("skipping FFmpeg audio mix test: {err}");
            return;
        }
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let tone_path = dir.path().join("tone.wav");
    let tone = sine_wave(440.0, 1.0, 0.5);
    write_wav_f32(&tone_path, &tone).expect("write tone");

    let mut project = Project::new("ffmpeg-mix");
    add_asset(&mut project, "tone", "tone.wav");
    add_clip(&mut project, "A1", "c1", "tone", 0, 1);
    clip_effect(
        &mut project,
        "A1",
        "c1",
        "audio.gain",
        json!({"gain_db": -6.0}),
    );

    let sequence = project.sequence().expect("seq").clone();
    let mix = mix_sequence(&project, &sequence, &backend, Some(dir.path())).expect("mix");
    assert_eq!(mix.master.samples.len(), 48_000 * 2);
    assert!((mix.limiter_gain - 1.0).abs() < 1e-6);
    // 440 Hz sine at 0.5 peak has RMS -9.03 dBFS; -6 dB gain gives -15.05 dBFS.
    let rms = rms_dbfs(&mix.master.samples);
    assert!((rms + 15.05).abs() < 0.2, "rms {rms} dBFS");
    let peak = peak_dbfs(&mix.master.samples);
    assert!((peak + 12.05).abs() < 0.3, "peak {peak} dBFS");

    // Count zero crossings on the left channel to confirm the 440 Hz tone.
    let left: Vec<f32> = mix
        .master
        .samples
        .as_chunks::<2>()
        .0
        .iter()
        .map(|f| f[0])
        .collect();
    let crossings = left
        .windows(2)
        .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0))
        .count();
    assert!(
        (850..=910).contains(&crossings),
        "expected ~880 zero crossings, got {crossings}"
    );

    // Relative path resolution and cache reuse across split clips.
    let mut split = project.clone();
    add_clip(&mut split, "A1", "c2", "tone", 1, 1);
    clip_effect(
        &mut split,
        "A1",
        "c2",
        "audio.gain",
        json!({"gain_db": -6.0}),
    );
    let seq = split.sequence().expect("seq").clone();
    let mix2 = mix_sequence(&split, &seq, &backend, Some(dir.path())).expect("mix2");
    assert_eq!(mix2.master.samples.len(), 96_000 * 2);
    let rms2 = rms_dbfs(&mix2.master.samples);
    assert!((rms2 + 15.05).abs() < 0.25, "rms2 {rms2} dBFS");

    // Missing asset file fails with a media error rather than panicking.
    let mut missing = project.clone();
    missing.assets[0].path = "missing.wav".into();
    let seq = missing.sequence().expect("seq").clone();
    assert!(mix_sequence(&missing, &seq, &backend, Some(dir.path())).is_err());

    let _ = TimeRange {
        start: Tick::ZERO,
        end: Tick::from_seconds(1).unwrap(),
    };
    let _ = SequenceId::new("unused");
}

#[test]
fn sidechain_ducking_lowers_music_while_dialogue_is_active() {
    let mut project = Project::new("duck");
    add_asset(&mut project, "voice", "voice.wav");
    add_asset(&mut project, "music", "music.wav");
    add_clip(&mut project, "A1", "voice", "voice", 0, 1);
    project.sequence_mut().expect("seq").tracks.push(Track::new(
        TrackId::new("A2"),
        "A2",
        TrackKind::Audio,
    ));
    add_clip(&mut project, "A2", "music", "music", 0, 2);
    track_effect(
        &mut project,
        "A2",
        "audio.duck",
        json!({"duck_db": -12.0, "threshold_db": -30.0, "attack_ms": 10.0, "release_ms": 50.0}),
    );
    let decode = |asset: &Asset, clip: &Clip| {
        let value = if asset.id == AssetId::new("voice") {
            0.5
        } else {
            0.25
        };
        let frames = ticks_to_samples(clip.duration.0);
        Ok(AudioBuffer {
            sample_rate: SAMPLE_RATE,
            channels: MIX_CHANNELS,
            samples: vec![value; frames * 2],
        })
    };
    let sequence = project.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&project, &sequence, decode).expect("mix");
    let music = mix
        .buses
        .iter()
        .find(|bus| bus.track_id == TrackId::new("A2"))
        .expect("music bus");
    let ducked = 0.25 * 10f32.powf(-12.0 / 20.0);
    // 0.5 s: attack has settled, music is ducked by 12 dB while voice is present.
    let mid = 24_000 * 2;
    assert!(
        (music.buffer.samples[mid] - ducked).abs() < 0.005,
        "ducked music {} vs {ducked}",
        music.buffer.samples[mid]
    );
    // 1.5 s: voice has ended, release returns the music to full level.
    let late = 72_000 * 2;
    assert!(
        (music.buffer.samples[late] - 0.25).abs() < 0.005,
        "released music {} vs 0.25",
        music.buffer.samples[late]
    );
    // Without the effect the music bus stays at full level.
    let mut dry = project.clone();
    dry.find_track_mut("A2").expect("A2").effects.clear();
    let sequence = dry.sequence().expect("seq").clone();
    let mix = mix_with_decoder(&dry, &sequence, decode).expect("dry mix");
    assert!((mix.buses[1].buffer.samples[mid] - 0.25).abs() < 1e-6);

    // Loudness normalization hits a target and limits gain at the true-peak ceiling.
    let mut tone = sine_wave(440.0, 1.0, 0.2);
    let before = measure(&tone.samples, tone.channels, tone.sample_rate);
    let normalized = normalize(
        &mut tone.samples,
        tone.channels,
        tone.sample_rate,
        -20.0,
        -1.0,
    );
    assert!(!normalized.limited_by_true_peak);
    assert!((normalized.input_lufs - before.integrated_lufs).abs() < 1e-4);
    assert!((normalized.output_lufs + 20.0).abs() < 0.2);
    assert!(normalized.output_true_peak_db <= -1.0 + 1e-3);

    let mut hot = sine_wave(440.0, 1.0, 0.8);
    let limited = normalize(&mut hot.samples, hot.channels, hot.sample_rate, -5.0, -6.0);
    assert!(limited.limited_by_true_peak);
    assert!(limited.output_true_peak_db <= -6.0 + 0.05);
    assert!(limited.output_lufs < -5.0);
}
