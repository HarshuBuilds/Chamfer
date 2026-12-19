use chamfer_audio::{rms_dbfs, write_wav_f32, AudioBuffer};
use chamfer_media::{DecodeOpts, FfmpegBackend, Frame, MediaAsset, MediaBackend, PixelFormat};
use chamfer_model::{
    Asset, AssetId, AssetKind, Caption, CaptionId, Clip, ClipId, Effect, EffectId,
};
use chamfer_render::{
    contact_sheet, eval, export_mp4, load_png, sample_frame_times, sample_keyframes, save_png,
    ExportProgress, ExportSettings, ExportStage, FrameRenderer, PlanOp, RenderError,
};
use chamfer_time::{FrameRate, SampleRate, Tick, TimeRange, TICKS_PER_SECOND};
use serde_json::json;
use std::f32::consts::PI;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn sec(n: i64) -> Tick {
    Tick::from_seconds(n).expect("seconds")
}

fn ms(n: i64) -> Tick {
    Tick::from_millis(n).expect("millis")
}

fn add_asset(project: &mut chamfer_model::Project, id: &str, kind: AssetKind) {
    let mut asset = Asset::new(AssetId::new(id), format!("{id}.mp4"), format!("{id}.mp4"));
    asset.kind = kind;
    asset.duration = sec(10);
    asset.frame_rate = Some(FrameRate::FPS_30);
    asset.width = Some(64);
    asset.height = Some(36);
    project.assets.push(asset);
}

fn add_video_clip(
    project: &mut chamfer_model::Project,
    track: &str,
    clip_id: &str,
    asset_id: &str,
    start: Tick,
    duration: Tick,
) {
    let mut clip = Clip::new(ClipId::new(clip_id), clip_id, start, duration);
    clip.asset_id = Some(AssetId::new(asset_id));
    project
        .find_track_mut(track)
        .expect("track")
        .clips
        .push(clip);
}

fn add_clip_effect(
    project: &mut chamfer_model::Project,
    track: &str,
    clip_id: &str,
    kind: &str,
    params: serde_json::Value,
) {
    let clip = project
        .find_track_mut(track)
        .expect("track")
        .clip_mut(&ClipId::new(clip_id))
        .expect("clip");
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

fn add_keyframe(
    project: &mut chamfer_model::Project,
    track: &str,
    clip_id: &str,
    property: &str,
    time: Tick,
    value: f64,
) -> chamfer_model::KeyframeId {
    let clip = project
        .find_track_mut(track)
        .expect("track")
        .clip_mut(&ClipId::new(clip_id))
        .expect("clip");
    let id = chamfer_model::KeyframeId::new(format!("key-{}", clip.keyframes.len() + 1));
    clip.keyframes.push(chamfer_model::Keyframe::new(
        id.clone(),
        property,
        time,
        value,
    ));
    id
}

fn base_project() -> chamfer_model::Project {
    let mut project = chamfer_model::Project::new_with_rate(
        "render-test",
        FrameRate::FPS_30,
        chamfer_model::Resolution {
            width: 64,
            height: 36,
        },
    );
    add_asset(&mut project, "a1", AssetKind::Video);
    add_asset(&mut project, "a2", AssetKind::Video);
    add_asset(&mut project, "a3", AssetKind::Video);
    add_video_clip(&mut project, "V1", "c1", "a1", Tick::ZERO, sec(2));
    add_video_clip(&mut project, "V1", "c2", "a2", sec(2), sec(2));
    project
}

#[test]
fn export_reports_offline_media_without_creating_output() {
    let backend = match FfmpegBackend::discover() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("skipping offline export test: {err}");
            return;
        }
    };
    let project = base_project();
    let sequence = project.sequence().expect("sequence").clone();
    let mut renderer = FrameRenderer::new_cpu(Arc::new(backend), None);
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("offline.mp4");
    let settings = ExportSettings::new(&output);
    let result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &settings,
        &AtomicBool::new(false),
        |_progress| {},
    );
    match result {
        Err(RenderError::MissingMedia { asset, path }) => {
            assert_eq!(asset.as_str(), "a1");
            assert!(path.ends_with("a1.mp4"));
        }
        other => panic!("expected MissingMedia, got {other:?}"),
    }
    assert!(!output.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn eval_resolves_layers_effects_and_keyframes() {
    let mut project = base_project();
    add_clip_effect(&mut project, "V1", "c1", "opacity", json!({"value": 0.25}));
    add_clip_effect(
        &mut project,
        "V1",
        "c1",
        "transform",
        json!({"translate_x": 10.0, "scale": 0.8}),
    );
    add_clip_effect(
        &mut project,
        "V1",
        "c1",
        "brightness_contrast_saturation",
        json!({"brightness": 0.2, "contrast": 0.0, "saturation": 1.0}),
    );
    // Keyframes override clip property and effect params at local time.
    add_keyframe(&mut project, "V1", "c1", "opacity", Tick::ZERO, 0.0);
    add_keyframe(&mut project, "V1", "c1", "opacity", sec(2), 1.0);
    add_keyframe(
        &mut project,
        "V1",
        "c1",
        "brightness_contrast_saturation.brightness",
        Tick::ZERO,
        0.0,
    );
    add_keyframe(
        &mut project,
        "V1",
        "c1",
        "brightness_contrast_saturation.brightness",
        sec(2),
        1.0,
    );
    add_keyframe(
        &mut project,
        "V1",
        "c1",
        "transform.translate_y",
        Tick::ZERO,
        4.0,
    );
    project.validate().expect("valid project");
    let sequence = project.sequence().expect("sequence").clone();

    let plan = eval(&project, &sequence, ms(1_000), None).expect("eval 1s");
    assert_eq!(plan.width, 64);
    assert_eq!(plan.height, 36);
    assert_eq!(plan.frame_index, 30);
    assert_eq!(plan.duration, sec(4));
    let PlanOp::Layer(layer) = &plan.ops[0] else {
        panic!("expected layer at 1s");
    };
    assert_eq!(layer.clip_id, ClipId::new("c1"));
    assert_eq!(layer.source_time, ms(1_000));
    assert!(
        (layer.opacity - 0.5).abs() < 1e-6,
        "opacity {}",
        layer.opacity
    );
    assert!((layer.transform.translate_x - 10.0).abs() < 1e-6);
    assert!((layer.transform.translate_y - 4.0).abs() < 1e-6);
    assert!((layer.transform.scale_x - 0.8).abs() < 1e-6);
    match &layer.effects[0] {
        chamfer_compositor::ResolvedEffect::BrightnessContrastSaturation { brightness, .. } => {
            assert!((brightness - 0.5).abs() < 1e-6, "brightness {brightness}");
        }
        other => panic!("unexpected effect {other:?}"),
    }

    // Before c1 starts its effect values are the first keyframe values.
    let plan0 = eval(&project, &sequence, Tick::ZERO, None).expect("eval 0");
    let PlanOp::Layer(layer0) = &plan0.ops[0] else {
        panic!("layer at 0");
    };
    assert!(layer0.opacity.abs() < 1e-6);

    // At 2s (no transition yet) the second clip is active.
    let plan2 = eval(&project, &sequence, sec(2), None).expect("eval 2s");
    let PlanOp::Layer(layer2) = &plan2.ops[0] else {
        panic!("layer at 2s");
    };
    assert_eq!(layer2.clip_id, ClipId::new("c2"));
    assert_eq!(layer2.source_time, Tick::ZERO);
}

#[test]
fn eval_handles_transitions_tracks_and_captions() {
    let mut project = base_project();
    // The transition sits at the cut between c1 (ends 2s) and c2 (starts 2s).
    let transition = chamfer_model::Transition::new(
        chamfer_model::TransitionId::new("t1"),
        "crossfade",
        sec(2),
        sec(1),
    );
    project
        .find_track_mut("V1")
        .expect("V1")
        .transitions
        .push(transition);
    // Second video track above V1, with a clip spanning the whole timeline.
    project
        .sequence_mut()
        .expect("seq")
        .tracks
        .push(chamfer_model::Track::new(
            chamfer_model::TrackId::new("V2"),
            "V2",
            chamfer_model::TrackKind::Video,
        ));
    add_video_clip(&mut project, "V2", "c3", "a3", Tick::ZERO, sec(4));
    // Audio clip on A1 and a karaoke caption.
    add_video_clip(&mut project, "A1", "aud", "a1", Tick::ZERO, sec(4));
    let mut caption = Caption::new(
        CaptionId::new("cap-1"),
        "HELLO WORLD",
        TimeRange::new(sec(2), sec(4)).expect("range"),
    )
    .expect("caption");
    caption.style.insert("preset".into(), json!("karaoke"));
    project.captions.push(caption);
    let mut plain = Caption::new(
        CaptionId::new("cap-2"),
        "PLAIN",
        TimeRange::new(Tick::ZERO, sec(1)).expect("range"),
    )
    .expect("caption");
    plain.style.insert("preset".into(), json!("clean"));
    project.captions.push(plain);
    project.validate().expect("valid");
    let sequence = project.sequence().expect("seq").clone();

    // Inside the transition range (1.5s .. 2.5s) the track emits a transition op.
    let at_175 = eval(&project, &sequence, ms(1_750), None).expect("eval 1.75");
    assert_eq!(at_175.ops.len(), 2, "transition on V1 plus layer on V2");
    let PlanOp::Transition(t) = &at_175.ops[0] else {
        panic!("expected transition op at 1.75s, got {:?}", at_175.ops[0]);
    };
    assert_eq!(t.track_id, chamfer_model::TrackId::new("V1"));
    assert_eq!(t.transition_id, chamfer_model::TransitionId::new("t1"));
    assert_eq!(
        t.spec.kind,
        chamfer_compositor::transitions::TransitionKind::Crossfade
    );
    assert!((t.progress - 0.25).abs() < 1e-6, "progress {}", t.progress);
    assert_eq!(t.from.clip_id, ClipId::new("c1"));
    assert_eq!(t.from.source_time, ms(1_750));
    assert_eq!(t.to.clip_id, ClipId::new("c2"));
    assert_eq!(
        t.to.source_time,
        Tick::ZERO,
        "incoming handle clamps at zero"
    );
    let PlanOp::Layer(v2) = &at_175.ops[1] else {
        panic!("expected V2 layer second");
    };
    assert_eq!(v2.track_id, chamfer_model::TrackId::new("V2"));

    let at_225 = eval(&project, &sequence, ms(2_250), None).expect("eval 2.25");
    let PlanOp::Transition(t2) = &at_225.ops[0] else {
        panic!("transition at 2.25s");
    };
    assert!((t2.progress - 0.75).abs() < 1e-6);
    assert_eq!(t2.from.source_time, ms(2_250));
    assert_eq!(t2.to.source_time, ms(250));

    // Before and after the transition only the respective clip is active.
    let before = eval(&project, &sequence, ms(1_000), None).expect("eval 1s");
    let PlanOp::Layer(layer) = &before.ops[0] else {
        panic!("layer before transition");
    };
    assert_eq!(layer.clip_id, ClipId::new("c1"));
    let after = eval(&project, &sequence, ms(3_000), None).expect("eval 3s");
    let PlanOp::Layer(layer) = &after.ops[0] else {
        panic!("layer after transition");
    };
    assert_eq!(layer.clip_id, ClipId::new("c2"));
    assert_eq!(layer.source_time, sec(1));

    // Audio track clips do not produce video ops (ops only V1/V2).
    assert!(before.ops.iter().all(|op| match op {
        PlanOp::Layer(layer) => layer.track_id != chamfer_model::TrackId::new("A1"),
        PlanOp::Transition(_) => true,
    }));

    // Karaoke caption highlights the word matching timeline progress.
    let cap_start = eval(&project, &sequence, sec(2), None).expect("cap start");
    let karaoke = cap_start
        .captions
        .iter()
        .find(|c| c.caption_id == CaptionId::new("cap-1"))
        .expect("karaoke caption active");
    assert_eq!(karaoke.highlight_word, Some(0));
    let cap_mid = eval(&project, &sequence, sec(3), None).expect("cap mid");
    let karaoke = cap_mid
        .captions
        .iter()
        .find(|c| c.caption_id == CaptionId::new("cap-1"))
        .expect("karaoke mid");
    assert_eq!(karaoke.highlight_word, Some(1));
    let cap_end = eval(&project, &sequence, ms(3_999), None).expect("cap end");
    assert_eq!(
        cap_end
            .captions
            .iter()
            .find(|c| c.caption_id == CaptionId::new("cap-1"))
            .and_then(|c| c.highlight_word),
        Some(1)
    );
    // Non-karaoke caption has no highlight; outside range no caption.
    let plain_plan = eval(&project, &sequence, ms(500), None).expect("plain");
    let plain_cap = plain_plan
        .captions
        .iter()
        .find(|c| c.caption_id == CaptionId::new("cap-2"))
        .expect("plain caption");
    assert_eq!(plain_cap.highlight_word, None);
    let outside = eval(&project, &sequence, ms(3_500), None).expect("outside");
    assert!(outside
        .captions
        .iter()
        .all(|c| c.caption_id != CaptionId::new("cap-2")));
}

#[test]
fn keyframe_interpolation_modes() {
    let mut clip = Clip::new(ClipId::new("c"), "c", Tick::ZERO, sec(2));
    clip.keyframes.push(chamfer_model::Keyframe::new(
        chamfer_model::KeyframeId::new("k0"),
        "opacity",
        Tick::ZERO,
        0.0,
    ));
    clip.keyframes.push(chamfer_model::Keyframe::new(
        chamfer_model::KeyframeId::new("k1"),
        "opacity",
        sec(1),
        1.0,
    ));
    // Linear interpolation at the midpoint.
    assert!((sample_keyframes(&clip, "opacity", ms(500)).expect("linear") - 0.5).abs() < 1e-6);
    // Out-of-range times clamp to first/last values.
    assert_eq!(sample_keyframes(&clip, "opacity", ms(-500)), Some(0.0));
    assert_eq!(sample_keyframes(&clip, "opacity", sec(5)), Some(1.0));
    assert_eq!(sample_keyframes(&clip, "missing", ms(500)), None);

    // Hold interpolation stays at the previous value until the next key.
    clip.keyframes[0].interpolation = chamfer_model::Interpolation::Hold;
    assert_eq!(sample_keyframes(&clip, "opacity", ms(999)), Some(0.0));
    assert_eq!(sample_keyframes(&clip, "opacity", sec(1)), Some(1.0));

    // Ease (smoothstep) at t = 0.25 gives 0.15625.
    clip.keyframes[0].interpolation = chamfer_model::Interpolation::Ease;
    let ease = sample_keyframes(&clip, "opacity", ms(250)).expect("ease");
    assert!((ease - 0.15625).abs() < 1e-6, "ease {ease}");

    // Bezier with symmetric control points matches the midpoint.
    clip.keyframes[0].interpolation = chamfer_model::Interpolation::Bezier;
    clip.keyframes[0].bezier = Some([0.42, 0.0, 0.58, 1.0]);
    let bezier_mid = sample_keyframes(&clip, "opacity", ms(500)).expect("bezier");
    assert!((bezier_mid - 0.5).abs() < 1e-3, "bezier mid {bezier_mid}");
    let bezier_early = sample_keyframes(&clip, "opacity", ms(100)).expect("bezier early");
    assert!(
        bezier_early > 0.0 && bezier_early < 0.1,
        "bezier early {bezier_early}"
    );
}

#[test]
fn eval_reports_typed_errors() {
    let project = base_project();
    let sequence = project.sequence().expect("seq").clone();
    assert!(matches!(
        eval(&project, &sequence, Tick::new(-1), None),
        Err(RenderError::InvalidRequest(_))
    ));

    // Unknown keyframe property.
    let mut bad_kf = base_project();
    add_keyframe(&mut bad_kf, "V1", "c1", "sparkle.power", ms(500), 1.0);
    let seq = bad_kf.sequence().expect("seq").clone();
    assert!(matches!(
        eval(&bad_kf, &seq, ms(500), None),
        Err(RenderError::InvalidKeyframe { property, .. }) if property == "sparkle.power"
    ));

    // Unknown effect kind.
    let mut bad_fx = base_project();
    add_clip_effect(&mut bad_fx, "V1", "c1", "sparkle", json!({}));
    let seq = bad_fx.sequence().expect("seq").clone();
    assert!(matches!(
        eval(&bad_fx, &seq, ms(500), None),
        Err(RenderError::Compositor(_))
    ));

    // Clip without asset and unknown asset.
    let mut no_asset = base_project();
    no_asset.find_track_mut("V1").expect("V1").clips[0].asset_id = None;
    let seq = no_asset.sequence().expect("seq").clone();
    assert!(matches!(
        eval(&no_asset, &seq, ms(500), None),
        Err(RenderError::ClipHasNoAsset { .. })
    ));
    let mut missing = base_project();
    missing
        .assets
        .retain(|asset| asset.id != AssetId::new("a1"));
    let seq = missing.sequence().expect("seq").clone();
    assert!(matches!(
        eval(&missing, &seq, ms(500), None),
        Err(RenderError::MissingAsset { .. })
    ));

    // Transition with no clips at its cut point.
    let mut bad_transition = base_project();
    bad_transition
        .find_track_mut("V1")
        .expect("V1")
        .transitions
        .push(chamfer_model::Transition::new(
            chamfer_model::TransitionId::new("t-bad"),
            "crossfade",
            sec(5),
            sec(1),
        ));
    let seq = bad_transition.sequence().expect("seq").clone();
    assert!(matches!(
        eval(&bad_transition, &seq, sec(5), None),
        Err(RenderError::TransitionClipsMissing { .. })
    ));

    // LUT 3D from a relative `.cube` file path resolved via base_dir.
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("id.cube"),
        "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
    )
    .expect("cube");
    let mut lut_project = base_project();
    add_clip_effect(
        &mut lut_project,
        "V1",
        "c1",
        "lut3d",
        json!({"path": "id.cube"}),
    );
    let seq = lut_project.sequence().expect("seq").clone();
    let plan = eval(&lut_project, &seq, ms(500), Some(dir.path())).expect("lut eval");
    let PlanOp::Layer(layer) = &plan.ops[0] else {
        panic!("layer");
    };
    assert!(matches!(
        layer.effects.first(),
        Some(chamfer_compositor::ResolvedEffect::Lut3D { size: 2, .. })
    ));
    assert!(eval(&lut_project, &seq, ms(500), None).is_err());
}

fn write_sine(path: &Path, seconds: f32, amplitude: f32, frequency: f32) {
    let frames = (seconds * 48_000.0).round() as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let t = frame as f32 / 48_000.0;
        let value = (2.0 * PI * frequency * t).sin() * amplitude;
        samples.push(value);
        samples.push(value);
    }
    write_wav_f32(
        path,
        &AudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            samples,
        },
    )
    .expect("write wav");
}

fn make_video(ffmpeg: &Path, path: &Path) {
    let status = Command::new(ffmpeg)
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=30:duration=2",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(path)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success(), "ffmpeg test media generation failed");
}

fn video_asset_from_probe(id: &str, path: &str, probe: &chamfer_media::MediaProbe) -> Asset {
    let mut asset = Asset::new(AssetId::new(id), id, path);
    asset.kind = AssetKind::Video;
    asset.duration = probe.duration;
    asset.frame_rate = probe.video.as_ref().and_then(|video| video.frame_rate);
    asset.width = probe.video.as_ref().map(|video| video.width);
    asset.height = probe.video.as_ref().map(|video| video.height);
    asset
}

fn audio_asset_from_probe(id: &str, path: &str, probe: &chamfer_media::MediaProbe) -> Asset {
    let mut asset = Asset::new(AssetId::new(id), id, path);
    asset.kind = AssetKind::Audio;
    asset.duration = probe.duration;
    asset.sample_rate = probe.audio.as_ref().map(|a| SampleRate(a.sample_rate));
    asset.channels = probe.audio.as_ref().map(|a| a.channels);
    asset
}

#[test]
fn preview_export_audio_oracle_and_chunking() {
    let backend = match FfmpegBackend::discover() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("skipping render/export integration test: {err}");
            return;
        }
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let base_video_path = dir.path().join("base.mp4");
    make_video(&backend.sidecar().ffmpeg, &base_video_path);
    let tone_path = dir.path().join("tone.wav");
    write_sine(&tone_path, 2.0, 0.5, 440.0);

    let video_probe = backend.probe(&base_video_path).expect("probe video");
    let tone_probe = backend.probe(&tone_path).expect("probe tone");
    assert_eq!(video_probe.duration, sec(2));

    let mut project = chamfer_model::Project::new_with_rate(
        "integration",
        FrameRate::FPS_30,
        chamfer_model::Resolution {
            width: 160,
            height: 120,
        },
    );
    project
        .assets
        .push(video_asset_from_probe("v1", "base.mp4", &video_probe));
    project
        .assets
        .push(audio_asset_from_probe("tone", "tone.wav", &tone_probe));
    add_video_clip(&mut project, "V1", "c1", "v1", Tick::ZERO, sec(1));
    add_video_clip(&mut project, "V1", "c2", "v1", sec(1), sec(1));
    {
        let c2 = project
            .find_track_mut("V1")
            .expect("V1")
            .clip_mut(&ClipId::new("c2"))
            .expect("c2");
        c2.source_start = sec(1);
    }
    add_clip_effect(
        &mut project,
        "V1",
        "c1",
        "brightness_contrast_saturation",
        json!({"brightness": 0.05, "contrast": 0.1, "saturation": 1.1}),
    );
    add_clip_effect(&mut project, "V1", "c1", "vignette", json!({"amount": 0.3}));
    project
        .find_track_mut("V1")
        .expect("V1")
        .transitions
        .push(chamfer_model::Transition::new(
            chamfer_model::TransitionId::new("t1"),
            "crossfade",
            sec(1),
            ms(400),
        ));
    add_video_clip(&mut project, "A1", "music", "tone", Tick::ZERO, sec(2));
    add_clip_effect(
        &mut project,
        "A1",
        "music",
        "audio.gain",
        json!({"gain_db": -6.0}),
    );
    let mut caption = Caption::new(
        CaptionId::new("cap"),
        "HELLO WORLD",
        TimeRange::new(Tick::ZERO, sec(2)).expect("range"),
    )
    .expect("caption");
    caption.style.insert("preset".into(), json!("karaoke"));
    project.captions.push(caption);
    project.validate().expect("valid project");
    let sequence = project.sequence().expect("seq").clone();

    let backend_arc: Arc<dyn MediaBackend> = Arc::new(backend.clone());
    let mut renderer = FrameRenderer::new_cpu(backend_arc.clone(), Some(dir.path().to_path_buf()));

    // Preview is deterministic and rendered through the shared evaluator.
    let (_plan, preview_500) = renderer
        .render_at(&project, &sequence, ms(500))
        .expect("preview 0.5s");
    let (_plan, preview_500_again) = renderer
        .render_at(&project, &sequence, ms(500))
        .expect("preview repeat");
    assert_eq!(preview_500.pixels, preview_500_again.pixels);
    let (_plan, preview_1000) = renderer
        .render_at(&project, &sequence, sec(1))
        .expect("preview 1s");
    assert_eq!(preview_500.width, 160);
    assert_eq!(preview_500.height, 120);
    assert!(preview_500.max_abs_diff(&preview_1000).unwrap_or(0) > 5);

    let png_path = dir.path().join("preview.png");
    save_png(&png_path, &preview_500).expect("save png");
    assert_eq!(load_png(&png_path).expect("load png"), preview_500);

    // Export full 2 s at 30 fps.
    let output_path = dir.path().join("out.mp4");
    let cancel = AtomicBool::new(false);
    let mut events: Vec<ExportProgress> = Vec::new();
    let settings = ExportSettings {
        crf: Some(18),
        keep_audio_wav: true,
        ..ExportSettings::new(&output_path)
    };
    let result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &settings,
        &cancel,
        |progress| events.push(*progress),
    )
    .expect("export");
    assert_eq!(result.frames, 60);
    assert_eq!(result.width, 160);
    assert_eq!(result.height, 120);
    assert!(result.bytes > 1000, "bytes {}", result.bytes);
    assert_eq!(result.duration_ticks, sec(2));
    assert!(result.audio_wav.as_ref().is_some_and(|path| path.exists()));
    let wav = chamfer_audio::read_wav(result.audio_wav.as_ref().expect("wav path")).expect("wav");
    assert_eq!(wav.sample_rate, 48_000);
    assert_eq!(wav.channels, 2);
    assert!((rms_dbfs(&wav.samples) + 15.05).abs() < 0.3);
    assert!(events
        .first()
        .is_some_and(|e| e.stage == ExportStage::Audio));
    assert_eq!(events.last().map(|e| e.stage), Some(ExportStage::Done));
    let video_events: Vec<&ExportProgress> = events
        .iter()
        .filter(|e| e.stage == ExportStage::Video)
        .collect();
    assert_eq!(video_events.len(), 60);
    assert!(video_events
        .windows(2)
        .all(|w| w[1].frames_done > w[0].frames_done));
    assert_eq!(video_events.last().expect("last").frames_done, 60);
    assert!(events.iter().any(|e| e.stage == ExportStage::Mux));

    let out_probe = backend.probe(&output_path).expect("probe output");
    let out_video = out_probe.video.as_ref().expect("output video stream");
    assert_eq!(out_video.codec, "h264");
    assert_eq!((out_video.width, out_video.height), (160, 120));
    assert_eq!(out_video.frame_rate, Some(FrameRate::FPS_30));
    let out_audio = out_probe.audio.as_ref().expect("output audio stream");
    assert_eq!(out_audio.codec, "aac");
    assert_eq!(out_audio.sample_rate, 48_000);
    assert_eq!(out_audio.channels, 2);
    let diff = (out_probe.duration - sec(2)).0.abs();
    assert!(
        diff < TICKS_PER_SECOND / 4,
        "duration mismatch {diff} ticks"
    );

    // Preview frames match decoded export frames within lossy tolerance.
    let out_asset = MediaAsset {
        path: output_path.clone(),
        probe: out_probe.clone(),
    };
    let opts = DecodeOpts {
        target_frame_rate: Some(FrameRate::FPS_30),
    };
    for (time, reference) in [(ms(500), &preview_500), (sec(1), &preview_1000)] {
        let decoded = backend
            .decode_frame(&out_asset, time, &opts)
            .expect("decode exported frame");
        let exported =
            chamfer_compositor::FrameImage::new(decoded.width, decoded.height, decoded.data)
                .expect("frame image");
        let mean = exported.mean_abs_diff(reference).expect("same dimensions");
        assert!(
            mean <= 10.0,
            "preview vs export at {time}: mean diff {mean}"
        );
    }

    // Audio oracle from the exported MP4 (AAC decode).
    let decoded_audio = backend
        .decode_audio(
            &out_asset,
            TimeRange::new(Tick::ZERO, sec(2)).expect("range"),
        )
        .expect("decode exported audio");
    assert_eq!(decoded_audio.sample_rate, 48_000);
    assert_eq!(decoded_audio.channels, 2);
    let frames = decoded_audio.samples.len() / 2;
    assert!(
        (frames as i64 - 96_000).abs() <= 2_000,
        "decoded audio frames {frames}"
    );
    let rms = rms_dbfs(&decoded_audio.samples);
    assert!((rms + 15.05).abs() < 0.6, "exported audio rms {rms} dBFS");
    let left: Vec<f32> = decoded_audio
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
        (1730..=1790).contains(&crossings),
        "expected ~1760 zero crossings over 2 s, got {crossings}"
    );

    // Chunked export: 25-frame segments concatenated, then audio muxed.
    let chunk_path = dir.path().join("chunked.mp4");
    let mut chunk_events = Vec::new();
    let chunk_settings = ExportSettings {
        crf: Some(18),
        chunk_frames: Some(25),
        ..ExportSettings::new(&chunk_path)
    };
    let chunk_result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &chunk_settings,
        &AtomicBool::new(false),
        |progress| chunk_events.push(*progress),
    )
    .expect("chunked export");
    assert_eq!(chunk_result.frames, 60);
    assert!(chunk_result.audio_wav.is_none());
    assert!(chunk_result.bytes > 1000);
    let chunk_probe = backend.probe(&chunk_path).expect("probe chunked");
    let chunk_video = chunk_probe.video.as_ref().expect("chunked video");
    assert_eq!((chunk_video.width, chunk_video.height), (160, 120));
    assert!(
        chunk_probe.audio.is_some(),
        "chunked export still has audio"
    );
    let chunk_diff = (chunk_probe.duration - sec(2)).0.abs();
    assert!(
        chunk_diff < TICKS_PER_SECOND / 4,
        "chunked duration mismatch {chunk_diff}"
    );
    let chunk_asset = MediaAsset {
        path: chunk_path.clone(),
        probe: chunk_probe,
    };
    let decoded = backend
        .decode_frame(&chunk_asset, ms(500), &opts)
        .expect("decode chunked frame");
    let exported = chamfer_compositor::FrameImage::new(decoded.width, decoded.height, decoded.data)
        .expect("frame");
    let mean = exported
        .mean_abs_diff(&preview_500)
        .expect("same dimensions");
    assert!(mean <= 10.0, "chunked preview vs export mean diff {mean}");
    // Temporary chunk and audio files are cleaned up.
    let leftovers: Vec<String> = std::fs::read_dir(dir.path())
        .expect("read dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("chunk-") || name.contains("audio.tmp"))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

    // Cancellation stops the encode and cleans up output.
    let cancel_path = dir.path().join("cancelled.mp4");
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let flag_for_callback = Arc::clone(&cancel_flag);
    let cancel_settings = ExportSettings::new(&cancel_path);
    let result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &cancel_settings,
        &cancel_flag,
        |progress| {
            if progress.stage == ExportStage::Video && progress.frames_done >= 5 {
                flag_for_callback.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(
        matches!(result, Err(RenderError::Cancelled)),
        "cancel result {result:?}"
    );
    assert!(
        !cancel_path.exists(),
        "cancelled export must not leave output"
    );

    // Contact sheet uses the same evaluator path and writes a PNG.
    let sheet_path = dir.path().join("sheet.png");
    let times = vec![ms(250), ms(750), sec(1), ms(1_500)];
    let sheet = contact_sheet(
        &mut renderer,
        &project,
        &sequence,
        &times,
        2,
        80,
        60,
        4,
        Some(&sheet_path),
    )
    .expect("contact sheet");
    assert_eq!(
        (sheet.width, sheet.height),
        (2 * 80 + 3 * 4, 2 * 60 + 3 * 4)
    );
    assert_eq!(load_png(&sheet_path).expect("load sheet"), sheet);
    // Cell (0,0) differs from cell (1,1) because the frames differ.
    let cell_origin = |col: u32, row: u32| (4 + col * 84, 4 + row * 64);
    let (x0, y0) = cell_origin(0, 0);
    let (x1, y1) = cell_origin(1, 1);
    let mut diff_pixels = 0usize;
    for y in 0..60 {
        for x in 0..80 {
            if sheet.pixel(x0 + x, y0 + y) != sheet.pixel(x1 + x, y1 + y) {
                diff_pixels += 1;
            }
        }
    }
    assert!(
        diff_pixels > 100,
        "cells look identical ({diff_pixels} diffs)"
    );
    let sampled = sample_frame_times(&sequence, 3).expect("sample times");
    assert_eq!(
        sampled,
        vec![
            Tick::ZERO,
            FrameRate::FPS_30.frame_to_ticks(20).expect("frame 20"),
            FrameRate::FPS_30.frame_to_ticks(40).expect("frame 40"),
        ]
    );
}

#[test]
fn export_normalizes_loudness_to_target_with_true_peak_ceiling() {
    let backend = match FfmpegBackend::discover() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("skipping loudness export test: {err}");
            return;
        }
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let video_path = dir.path().join("base.mp4");
    make_video(&backend.sidecar().ffmpeg, &video_path);
    let tone_path = dir.path().join("tone.wav");
    write_sine(&tone_path, 2.0, 0.25, 440.0);
    let video_probe = backend.probe(&video_path).expect("probe video");
    let tone_probe = backend.probe(&tone_path).expect("probe tone");
    let mut project = chamfer_model::Project::new_with_rate(
        "loudness",
        FrameRate::FPS_30,
        chamfer_model::Resolution {
            width: 160,
            height: 120,
        },
    );
    project
        .assets
        .push(video_asset_from_probe("v1", "base.mp4", &video_probe));
    project
        .assets
        .push(audio_asset_from_probe("tone", "tone.wav", &tone_probe));
    add_video_clip(&mut project, "V1", "c1", "v1", Tick::ZERO, sec(1));
    add_video_clip(&mut project, "A1", "music", "tone", Tick::ZERO, sec(1));
    let sequence = project.sequence().expect("seq").clone();
    let backend_arc: Arc<dyn MediaBackend> = Arc::new(backend.clone());
    let mut renderer = FrameRenderer::new_cpu(backend_arc, Some(dir.path().to_path_buf()));
    let output_path = dir.path().join("normalized.mp4");
    let settings = ExportSettings {
        crf: Some(28),
        target_lufs: Some(-20.0),
        true_peak_db: -1.0,
        ..ExportSettings::new(&output_path)
    };
    let cancel = AtomicBool::new(false);
    let result = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &settings,
        &cancel,
        |_progress| {},
    )
    .expect("export");
    assert_eq!(result.frames, 30);
    assert!(result.bytes > 0);
    assert!(
        result.loudness_before_lufs.is_finite(),
        "before loudness {}",
        result.loudness_before_lufs
    );
    assert!(
        (result.integrated_lufs + 20.0).abs() < 0.5,
        "got {}",
        result.integrated_lufs
    );
    assert!(result.loudness_gain_db < 0.0);
    assert!(
        (result.loudness_before_lufs + result.loudness_gain_db - result.integrated_lufs).abs()
            < 0.25
    );
    assert!(
        result.true_peak_db <= -1.0 + 0.25,
        "true peak {}",
        result.true_peak_db
    );

    // Without a target the gain is 0 and the measurement matches the mix.
    let plain_path = dir.path().join("plain.mp4");
    let plain_settings = ExportSettings {
        crf: Some(28),
        ..ExportSettings::new(&plain_path)
    };
    let plain = export_mp4(
        &mut renderer,
        &project,
        &sequence,
        &plain_settings,
        &cancel,
        |_progress| {},
    )
    .expect("plain export");
    assert_eq!(plain.loudness_gain_db, 0.0);
    assert!((plain.integrated_lufs - plain.loudness_before_lufs).abs() < 1e-3);
}

#[test]
fn frame_encoder_roundtrip_helper() {
    // Ensure Frame can be built from a rendered image and PNG helpers handle errors.
    let frame = Frame::new(2, 2, PixelFormat::Rgba8, Tick::ZERO, vec![0u8; 16]).expect("frame");
    assert_eq!(frame.width, 2);
    assert!(Frame::new(2, 2, PixelFormat::Rgba8, Tick::ZERO, vec![0u8; 4]).is_err());
}
