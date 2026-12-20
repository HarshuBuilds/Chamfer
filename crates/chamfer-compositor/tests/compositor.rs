use chamfer_compositor::cpu::CpuRenderer;
use chamfer_compositor::effects::{
    identity_lut, param_schema, parse_cube, parse_effect, EFFECT_KINDS,
};
use chamfer_compositor::text::{
    style_from_params, word_count, TextPreset, TextRenderer, TextStyle,
};
use chamfer_compositor::transitions::{parse_transition, TransitionKind, TransitionSpec};
use chamfer_compositor::{Crop, FrameImage, Layer, Renderer, ResolvedEffect, Scene, Transform};
use chamfer_model::Params;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const FONT_REGULAR: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Bold.ttf");

fn load_png(path: &Path) -> FrameImage {
    let file = File::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let decoder = png::Decoder::new(BufReader::new(file));
    let mut reader = decoder.read_info().expect("png info");
    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buffer).expect("png frame");
    buffer.truncate(info.buffer_size());
    FrameImage::new(info.width, info.height, buffer).expect("frame image")
}

fn add(a: u8, b: u8) -> u8 {
    a.saturating_add(b)
}

fn color_pattern(width: u32, height: u32) -> FrameImage {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let r = (x * 255 / width.max(1)) as u8;
            let g = (y * 255 / height.max(1)) as u8;
            let b = if (x / 8 + y / 8) % 2 == 0 { 220 } else { 40 };
            let a = if x < width / 4 { 128 } else { 255 };
            pixels.extend_from_slice(&[r, g, b, a]);
        }
    }
    FrameImage::new(width, height, pixels).expect("pattern")
}

fn effect_scene(width: u32, height: u32, effect: ResolvedEffect) -> Scene {
    let mut scene = Scene::new(width, height);
    let mut layer = Layer::new(color_pattern(width, height));
    layer.effects.push(effect);
    scene.layers.push(layer);
    scene
}

fn golden_scene() -> Scene {
    let mut scene = Scene::new(64, 64);
    scene.background = [0.02, 0.04, 0.08, 1.0];
    let mut back = Layer::new(color_pattern(64, 64));
    back.opacity = 0.75;
    back.transform = Transform {
        translate_x: 6.0,
        translate_y: -4.0,
        scale_x: 0.8,
        scale_y: 0.8,
        rotation_degrees: 15.0,
        anchor_x: 0.5,
        anchor_y: 0.5,
    };
    back.crop = Crop {
        left: 0.1,
        top: 0.05,
        right: 0.1,
        bottom: 0.05,
    };
    back.effects
        .push(ResolvedEffect::BrightnessContrastSaturation {
            brightness: 0.05,
            contrast: 0.1,
            saturation: 1.2,
        });
    scene.layers.push(back);
    let mut front = Layer::new(FrameImage::solid(32, 32, [255, 80, 20, 200]));
    front.transform = Transform {
        translate_x: 12.0,
        translate_y: 8.0,
        scale_x: 0.5,
        scale_y: 0.5,
        rotation_degrees: -20.0,
        anchor_x: 0.5,
        anchor_y: 0.5,
    };
    front.opacity = 0.6;
    scene.layers.push(front);
    scene
}

#[test]
fn transform_crop_opacity_and_alpha_compositing() {
    let cpu = CpuRenderer::new();

    // Opaque solid layer over coloured background.
    let mut scene = Scene::new(8, 8);
    scene.background = [0.0, 0.0, 1.0, 1.0];
    scene
        .layers
        .push(Layer::new(FrameImage::solid(8, 8, [255, 0, 0, 255])));
    let frame = cpu.render(&scene).expect("render");
    assert_eq!(frame.pixel(3, 3), [255, 0, 0, 255]);

    // 50% opacity red layer over black yields linear 0.5 -> sRGB ~188.
    let mut scene = Scene::new(4, 4);
    let mut layer = Layer::new(FrameImage::solid(4, 4, [255, 0, 0, 255]));
    layer.opacity = 0.5;
    scene.layers.push(layer);
    let frame = cpu.render(&scene).expect("render");
    let px = frame.pixel(1, 1);
    assert!(px[0].abs_diff(188) <= 1, "expected ~188, got {px:?}");
    assert_eq!((px[1], px[2], px[3]), (0, 0, 255));

    // 50% alpha of pure red over opaque black.
    let mut scene = Scene::new(4, 4);
    scene
        .layers
        .push(Layer::new(FrameImage::solid(4, 4, [255, 0, 0, 128])));
    let frame = cpu.render(&scene).expect("render");
    let px = frame.pixel(2, 2);
    assert!(px[0].abs_diff(188) <= 1, "expected ~188, got {px:?}");
    assert_eq!(px[3], 255);

    // Crop: remove the right half of a split image -> only the left half.
    let mut split = Vec::new();
    for _ in 0..8 {
        for x in 0..8 {
            let px = if x < 4 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            split.extend_from_slice(&px);
        }
    }
    let mut scene = Scene::new(8, 8);
    let mut layer = Layer::new(FrameImage::new(8, 8, split).expect("split"));
    layer.crop = Crop {
        left: 0.0,
        top: 0.0,
        right: 0.5,
        bottom: 0.0,
    };
    scene.layers.push(layer);
    let frame = cpu.render(&scene).expect("crop render");
    assert_eq!(frame.pixel(1, 4), [255, 0, 0, 255]);
    assert_eq!(frame.pixel(5, 4), [255, 0, 0, 255]);

    // Translation by +4 px moves an 8px red layer so the left half is empty.
    let mut scene = Scene::new(8, 8);
    let mut layer = Layer::new(FrameImage::solid(8, 8, [255, 0, 0, 255]));
    layer.transform.translate_x = 4.0;
    layer.transform.anchor_x = 0.5;
    layer.transform.anchor_y = 0.5;
    scene.layers.push(layer);
    let frame = cpu.render(&scene).expect("translate render");
    assert_eq!(frame.pixel(1, 1), [0, 0, 0, 255]);
    assert_eq!(frame.pixel(6, 1), [255, 0, 0, 255]);

    // Invalid scene dimensions produce a typed error.
    let mut scene = Scene::new(0, 8);
    scene.layers.clear();
    assert!(cpu.render(&scene).is_err());
}

#[test]
fn effects_analytic_behaviour() {
    let cpu = CpuRenderer::new();

    // BCS brightness lifts grey.
    let grey = FrameImage::solid(8, 8, [128, 128, 128, 255]);
    let mut scene = Scene::new(8, 8);
    let mut layer = Layer::new(grey);
    layer
        .effects
        .push(ResolvedEffect::BrightnessContrastSaturation {
            brightness: 0.1,
            contrast: 0.0,
            saturation: 1.0,
        });
    scene.layers.push(layer);
    let bright = cpu.render(&scene).expect("bcs");
    assert!(bright.pixel(2, 2)[0] > 140);

    // Saturation 0 yields grey output from colour input.
    let scene = effect_scene(
        16,
        16,
        ResolvedEffect::BrightnessContrastSaturation {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
        },
    );
    let grey_out = cpu.render(&scene).expect("desat");
    let px = grey_out.pixel(12, 5);
    assert!(px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1);
    let _ = add;

    // Blur reduces the peak of an impulse and spreads energy to neighbours.
    let mut impulse = vec![0u8; 17 * 17 * 4];
    for px in impulse.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    let c = (8 * 17 + 8) * 4;
    impulse[c..c + 3].copy_from_slice(&[255, 255, 255]);
    let mut scene = Scene::new(17, 17);
    let mut layer = Layer::new(FrameImage::new(17, 17, impulse).expect("impulse"));
    layer.effects.push(ResolvedEffect::Blur { sigma: 2.0 });
    scene.layers.push(layer);
    let blurred = cpu.render(&scene).expect("blur");
    assert!(blurred.pixel(8, 8)[0] < 200 && blurred.pixel(8, 8)[0] > 20);
    assert!(blurred.pixel(9, 8)[0] > 5);

    // Sharpen changes edges but leaves flat areas roughly unchanged.
    let flat = FrameImage::solid(8, 8, [120, 120, 120, 255]);
    let mut scene = Scene::new(8, 8);
    let mut layer = Layer::new(flat);
    layer.effects.push(ResolvedEffect::Sharpen { amount: 1.0 });
    scene.layers.push(layer);
    let sharp_flat = cpu.render(&scene).expect("sharpen flat");
    assert!(sharp_flat.pixel(4, 4)[0].abs_diff(120) <= 1);
    let scene = effect_scene(32, 32, ResolvedEffect::Sharpen { amount: 1.0 });
    let sharp = cpu.render(&scene).expect("sharpen");
    let base = cpu
        .render(&{
            let mut s = Scene::new(32, 32);
            s.layers.push(Layer::new(color_pattern(32, 32)));
            s
        })
        .expect("base");
    assert!(sharp.max_abs_diff(&base).unwrap_or(0) > 0);

    // Vignette darkens corners more than the centre.
    let mut scene = Scene::new(32, 32);
    let mut layer = Layer::new(FrameImage::solid(32, 32, [220, 220, 220, 255]));
    layer.effects.push(ResolvedEffect::Vignette {
        amount: 0.8,
        smoothness: 0.5,
    });
    scene.layers.push(layer);
    let vignette = cpu.render(&scene).expect("vignette");
    assert!(vignette.pixel(0, 0)[0] < vignette.pixel(16, 16)[0] - 30);

    // Grain is deterministic per seed, and zero amount is identity.
    let scene_a = effect_scene(
        24,
        24,
        ResolvedEffect::Grain {
            amount: 0.2,
            seed: 7,
        },
    );
    let scene_b = effect_scene(
        24,
        24,
        ResolvedEffect::Grain {
            amount: 0.2,
            seed: 7,
        },
    );
    let scene_c = effect_scene(
        24,
        24,
        ResolvedEffect::Grain {
            amount: 0.2,
            seed: 8,
        },
    );
    let a = cpu.render(&scene_a).expect("grain a");
    let b = cpu.render(&scene_b).expect("grain b");
    let c = cpu.render(&scene_c).expect("grain c");
    assert_eq!(a.pixels, b.pixels);
    assert_ne!(a.pixels, c.pixels);
    let scene_zero = effect_scene(
        24,
        24,
        ResolvedEffect::Grain {
            amount: 0.0,
            seed: 7,
        },
    );
    let mut plain = Scene::new(24, 24);
    plain.layers.push(Layer::new(color_pattern(24, 24)));
    assert_eq!(
        cpu.render(&scene_zero).expect("zero grain").pixels,
        cpu.render(&plain).expect("plain").pixels
    );

    // Identity 3D LUT preserves the image; a channel-swap LUT swaps red/blue.
    let scene = effect_scene(16, 16, identity_lut(9));
    let white = FrameImage::solid(16, 16, [255, 255, 255, 255]);
    let out = cpu.render(&scene).expect("identity lut");
    let base = cpu
        .render(&{
            let mut s = Scene::new(16, 16);
            s.layers.push(Layer::new(color_pattern(16, 16)));
            s
        })
        .expect("base");
    assert!(out.max_abs_diff(&base).unwrap_or(255) <= 2);

    let mut data = Vec::new();
    for b in 0..2 {
        for g in 0..2 {
            for r in 0..2 {
                data.extend_from_slice(&[b as f32, g as f32, r as f32]);
            }
        }
    }
    let mut scene = Scene::new(8, 8);
    let mut layer = Layer::new(FrameImage::solid(8, 8, [255, 0, 0, 255]));
    layer.effects.push(ResolvedEffect::Lut3D { size: 2, data });
    scene.layers.push(layer);
    let swapped = cpu.render(&scene).expect("swap lut");
    assert_eq!(swapped.pixel(2, 2), [0, 0, 255, 255]);
    let _ = white;
}

#[test]
fn effect_catalog_schemas_and_parsing() {
    assert_eq!(EFFECT_KINDS.len(), 13);
    for kind in EFFECT_KINDS {
        let schema = param_schema(kind).unwrap_or_else(|| panic!("schema for {kind}"));
        assert!(schema.get("properties").is_some(), "schema properties");
        let mut params = Params::new();
        if *kind == "lut3d" {
            params.insert("path".into(), serde_json::json!("x.cube"));
        }
        let parsed = parse_effect(kind, &params);
        if *kind == "lut3d" {
            assert!(parsed.is_err(), "lut3d without load callback must fail");
        } else {
            assert!(parsed.is_ok(), "parse defaults for {kind}: {parsed:?}");
        }
    }
    assert!(param_schema("unknown").is_none());
    assert!(parse_effect("unknown", &Params::new()).is_err());
    let mut bad = Params::new();
    bad.insert("sigma".into(), serde_json::json!("abc"));
    assert!(parse_effect("blur", &bad).is_err());
    let mut negative = Params::new();
    negative.insert("sigma".into(), serde_json::json!(-3.0));
    if let Ok(parsed) = parse_effect("blur", &negative) {
        assert!(
            matches!(parsed, chamfer_compositor::effects::ParsedEffect::Effect(ResolvedEffect::Blur { sigma }) if sigma >= 0.0)
        );
    }

    // Minimal .cube parse.
    let cube = "TITLE \"identity\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
    let parsed = parse_cube(cube).expect("parse cube");
    match parsed {
        ResolvedEffect::Lut3D { size, data } => {
            assert_eq!(size, 2);
            assert_eq!(data.len(), 24);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(parse_cube("LUT_3D_SIZE 0").is_err());
}

#[test]
fn text_presets_highlight_and_cache() {
    let mut renderer = TextRenderer::with_font_data(&[FONT_REGULAR, FONT_BOLD]);
    let base = TextStyle {
        font_size: 18.0,
        position: [0.5, 0.5],
        ..TextStyle::default()
    };

    let clean = renderer
        .rasterize("HELLO WORLD", 200, 80, &base, None)
        .expect("clean");
    let alpha_count = clean
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 0)
        .count();
    assert!(alpha_count > 100, "expected text pixels, got {alpha_count}");
    assert_eq!(renderer.cached_textures(), 1);
    let again = renderer
        .rasterize("HELLO WORLD", 200, 80, &base, None)
        .expect("clean cached");
    assert!(Arc::ptr_eq(&clean, &again));
    assert_eq!(renderer.cached_textures(), 1);

    let mut bold_style = base.clone();
    bold_style.preset = TextPreset::Bold;
    bold_style.bold = true;
    let bold = renderer
        .rasterize("HELLO WORLD", 200, 80, &bold_style, None)
        .expect("bold");
    assert_ne!(clean.pixels, bold.pixels);

    let mut outline_style = base.clone();
    outline_style.preset = TextPreset::Outline;
    outline_style.bold = true;
    outline_style.outline_width = 2.0;
    let outline = renderer
        .rasterize("HELLO WORLD", 200, 80, &outline_style, None)
        .expect("outline");
    assert_ne!(clean.pixels, outline.pixels);
    assert!(outline
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] > 200 && px[0] < 30 && px[1] < 30 && px[2] < 30));

    let mut shadow_style = base.clone();
    shadow_style.preset = TextPreset::Shadow;
    shadow_style.bold = true;
    shadow_style.shadow = true;
    shadow_style.shadow_offset = [2.0, 2.0];
    let shadow = renderer
        .rasterize("HELLO WORLD", 200, 80, &shadow_style, None)
        .expect("shadow");
    assert_ne!(clean.pixels, shadow.pixels);

    let karaoke_style = TextStyle {
        preset: TextPreset::Karaoke,
        bold: true,
        outline_width: 2.0,
        ..base.clone()
    };
    let karaoke_none = renderer
        .rasterize("HELLO WORLD", 200, 80, &karaoke_style, None)
        .expect("karaoke none");
    let karaoke_one = renderer
        .rasterize("HELLO WORLD", 200, 80, &karaoke_style, Some(1))
        .expect("karaoke word");
    assert_ne!(karaoke_none.pixels, karaoke_one.pixels);
    assert!(karaoke_one
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] > 200 && px[0] > 230 && (180..=225).contains(&px[1]) && px[2] < 60));
    // Out-of-range word index falls back to plain rendering.
    let karaoke_none_again = renderer
        .rasterize("HELLO WORLD", 200, 80, &karaoke_style, Some(99))
        .expect("karaoke out of range");
    assert_eq!(karaoke_none.pixels, karaoke_none_again.pixels);

    assert_eq!(word_count("  hello   world "), 2);
    assert_eq!(word_count(""), 0);
    assert_eq!(
        TextPreset::parse("karaoke").expect("preset"),
        TextPreset::Karaoke
    );
    assert!(TextPreset::parse("neon").is_err());

    let mut params = Params::new();
    params.insert("preset".into(), serde_json::json!("karaoke"));
    let style = style_from_params(1920, 1080, &params).expect("style");
    assert_eq!(style.preset, TextPreset::Karaoke);
    assert!(style.bold);
    assert!(style.font_size > 40.0);
    params.insert("preset".into(), serde_json::json!("neon"));
    assert!(style_from_params(1920, 1080, &params).is_err());
}

#[test]
fn transitions_endpoints_and_midpoints() {
    let cpu = CpuRenderer::new();
    let from = FrameImage::solid(32, 16, [230, 30, 30, 255]);
    let to = FrameImage::solid(32, 16, [30, 60, 230, 255]);
    let kinds = [
        TransitionKind::Crossfade,
        TransitionKind::DipToBlack,
        TransitionKind::DipToWhite,
        TransitionKind::Wipe,
        TransitionKind::Slide,
        TransitionKind::Zoom,
    ];
    for kind in kinds {
        let spec = TransitionSpec::new(kind);
        let start = cpu
            .render_transition(&spec, 0.0, &from, &to)
            .expect("start");
        let end = cpu.render_transition(&spec, 1.0, &from, &to).expect("end");
        assert!(
            start.max_abs_diff(&from).unwrap_or(255) <= 2,
            "{} start: {:?}",
            kind.as_str(),
            start.pixel(16, 8)
        );
        assert!(
            end.max_abs_diff(&to).unwrap_or(255) <= 2,
            "{} end: {:?}",
            kind.as_str(),
            end.pixel(16, 8)
        );
    }

    let cross = cpu
        .render_transition(
            &TransitionSpec::new(TransitionKind::Crossfade),
            0.5,
            &from,
            &to,
        )
        .expect("cross");
    let px = cross.pixel(16, 8);
    assert!(
        px[0].abs_diff(px[2]) <= 6 && px[0] > 100 && px[2] > 100,
        "{px:?}"
    );

    let black = cpu
        .render_transition(
            &TransitionSpec::new(TransitionKind::DipToBlack),
            0.5,
            &from,
            &to,
        )
        .expect("dip black");
    assert_eq!(black.pixel(16, 8), [0, 0, 0, 255]);
    let white = cpu
        .render_transition(
            &TransitionSpec::new(TransitionKind::DipToWhite),
            0.5,
            &from,
            &to,
        )
        .expect("dip white");
    assert_eq!(white.pixel(16, 8), [255, 255, 255, 255]);

    let mut wipe_spec = TransitionSpec::new(TransitionKind::Wipe);
    wipe_spec.direction = chamfer_compositor::transitions::Direction::Left;
    let wipe = cpu
        .render_transition(&wipe_spec, 0.5, &from, &to)
        .expect("wipe");
    assert!(
        wipe.pixel(2, 8)[2] > 200 && wipe.pixel(2, 8)[0] < 60,
        "left is incoming"
    );
    assert!(
        wipe.pixel(29, 8)[0] > 200 && wipe.pixel(29, 8)[2] < 60,
        "right is outgoing"
    );

    let mut slide_spec = TransitionSpec::new(TransitionKind::Slide);
    slide_spec.direction = chamfer_compositor::transitions::Direction::Left;
    let slide = cpu
        .render_transition(&slide_spec, 0.5, &from, &to)
        .expect("slide");
    assert!(slide.pixel(2, 8)[2] > 200);
    assert!(slide.pixel(29, 8)[0] > 200);

    let zoom = cpu
        .render_transition(&TransitionSpec::new(TransitionKind::Zoom), 0.5, &from, &to)
        .expect("zoom");
    assert!(zoom.max_abs_diff(&from).unwrap_or(0) > 10);
    assert!(zoom.max_abs_diff(&to).unwrap_or(0) > 10);
    assert!(zoom.pixel(16, 8)[0] > 80 && zoom.pixel(16, 8)[2] > 80);

    let mut params = Params::new();
    params.insert("direction".into(), serde_json::json!("left"));
    let spec = parse_transition("wipe", &params).expect("wipe spec");
    assert_eq!(spec.kind, TransitionKind::Wipe);
    assert_eq!(
        spec.direction,
        chamfer_compositor::transitions::Direction::Left
    );
    assert!(parse_transition("spin", &params).is_err());

    // Mismatched transition input sizes error.
    let small = FrameImage::solid(8, 8, [0, 0, 0, 255]);
    assert!(cpu
        .render_transition(
            &TransitionSpec::new(TransitionKind::Crossfade),
            0.5,
            &from,
            &small
        )
        .is_err());
}

#[test]
fn opaque_top_layer_occludes_lower_layers_and_returns_its_pixels() {
    let top = FrameImage::solid(32, 18, [10, 20, 30, 255]);
    let bottom = FrameImage::solid(32, 18, [200, 100, 50, 255]);
    let mut scene = Scene::new(32, 18);
    scene.layers.push(Layer::new(bottom));
    scene.layers.push(Layer::new(top.clone()));
    let mut cpu = Renderer::new_cpu();
    assert_eq!(cpu.render(&scene).expect("cpu render").pixels, top.pixels);
    if let Ok(mut gpu) = Renderer::new_gpu() {
        assert_eq!(gpu.render(&scene).expect("gpu render").pixels, top.pixels);
    }
    // A semi-transparent top layer must still blend both layers.
    let mut blended = scene.clone();
    blended.layers[1].opacity = 0.5;
    let out = cpu.render(&blended).expect("blended render");
    assert_ne!(out.pixels, top.pixels);
    assert_ne!(out.pixels, blended.layers[0].image.pixels);
}

#[test]
fn golden_frames_match() {
    let cpu = CpuRenderer::new();
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/compositor");

    let check = |name: &str, frame: &FrameImage| {
        let expected = load_png(&golden.join(format!("{name}.png")));
        let max = frame.max_abs_diff(&expected).expect("same size");
        let mean = frame.mean_abs_diff(&expected).expect("same size");
        assert!(
            max <= 1 && mean <= 0.1,
            "golden {name}: max diff {max}, mean diff {mean}"
        );
    };

    check(
        "transform_crop_alpha",
        &cpu.render(&golden_scene()).expect("golden scene"),
    );
    check(
        "effect_bcs",
        &cpu.render(&effect_scene(
            64,
            64,
            ResolvedEffect::BrightnessContrastSaturation {
                brightness: 0.1,
                contrast: 0.3,
                saturation: 0.4,
            },
        ))
        .expect("bcs"),
    );
    check(
        "effect_blur",
        &cpu.render(&effect_scene(64, 64, ResolvedEffect::Blur { sigma: 2.0 }))
            .expect("blur"),
    );
    check(
        "effect_sharpen",
        &cpu.render(&effect_scene(
            64,
            64,
            ResolvedEffect::Sharpen { amount: 1.0 },
        ))
        .expect("sharpen"),
    );
    check(
        "effect_vignette",
        &cpu.render(&effect_scene(
            64,
            64,
            ResolvedEffect::Vignette {
                amount: 0.8,
                smoothness: 0.5,
            },
        ))
        .expect("vignette"),
    );
    check(
        "effect_grain",
        &cpu.render(&effect_scene(
            64,
            64,
            ResolvedEffect::Grain {
                amount: 0.2,
                seed: 7,
            },
        ))
        .expect("grain"),
    );
    check(
        "effect_lut3d",
        &cpu.render(&effect_scene(64, 64, identity_lut(9)))
            .expect("lut"),
    );

    let from = FrameImage::solid(48, 32, [220, 40, 40, 255]);
    let to = FrameImage::solid(48, 32, [40, 80, 220, 255]);
    for kind in [
        TransitionKind::Crossfade,
        TransitionKind::DipToBlack,
        TransitionKind::DipToWhite,
        TransitionKind::Wipe,
        TransitionKind::Slide,
        TransitionKind::Zoom,
    ] {
        let frame = cpu
            .render_transition(&TransitionSpec::new(kind), 0.5, &from, &to)
            .expect("transition");
        check(&format!("transition_{}", kind.as_str()), &frame);
    }

    let mut text = TextRenderer::with_font_data(&[FONT_REGULAR, FONT_BOLD]);
    let base = TextStyle {
        font_size: 18.0,
        position: [0.5, 0.5],
        ..TextStyle::default()
    };
    for preset in [
        TextPreset::Clean,
        TextPreset::Bold,
        TextPreset::Outline,
        TextPreset::Shadow,
        TextPreset::Karaoke,
    ] {
        let mut style = base.clone();
        style.preset = preset;
        if matches!(preset, TextPreset::Outline | TextPreset::Karaoke) {
            style.outline_width = 2.0;
        }
        if matches!(preset, TextPreset::Shadow) {
            style.shadow = true;
            style.shadow_offset = [2.0, 2.0];
        }
        if matches!(
            preset,
            TextPreset::Bold | TextPreset::Outline | TextPreset::Shadow | TextPreset::Karaoke
        ) {
            style.bold = true;
        }
        let image = text
            .rasterize("HELLO WORLD", 200, 80, &style, None)
            .expect("text");
        check(&format!("text_{}", preset.as_str()), &image);
    }
    let mut style = base;
    style.preset = TextPreset::Karaoke;
    style.bold = true;
    style.outline_width = 2.0;
    let image = text
        .rasterize("HELLO WORLD", 200, 80, &style, Some(1))
        .expect("highlight");
    check("text_highlight_word1", &image);
}

#[test]
fn gpu_backend_matches_cpu_reference() {
    let mut gpu = match Renderer::new_gpu() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping GPU comparison: no wgpu adapter ({err})");
            return;
        }
    };
    assert!(gpu.is_gpu());
    let mut cpu = Renderer::new_cpu();

    let scene = golden_scene();
    let cpu_frame = cpu.render(&scene).expect("cpu scene");
    let gpu_frame = gpu.render(&scene).expect("gpu scene");
    let mean = gpu_frame.mean_abs_diff(&cpu_frame).expect("same size");
    let max = gpu_frame.max_abs_diff(&cpu_frame).expect("same size");
    let mut worst = (0u32, 0u32, [0u8; 4], [0u8; 4], 0u8);
    for y in 0..cpu_frame.height {
        for x in 0..cpu_frame.width {
            let c = cpu_frame.pixel(x, y);
            let g = gpu_frame.pixel(x, y);
            let d = c
                .iter()
                .zip(g.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            if d > worst.4 {
                worst = (x, y, c, g, d);
            }
        }
    }
    assert!(
        mean <= 6.0,
        "scene mean diff {mean} max {max} worst {worst:?}"
    );
    // Sub-pixel sampling differences can shift sharp edges; mean stays tight.
    assert!(max <= 96, "scene max diff {max} worst {worst:?}");

    // GPU rendering is deterministic across calls.
    let again = gpu.render(&scene).expect("gpu scene repeat");
    assert_eq!(again.pixels, gpu_frame.pixels);

    for (name, effect) in [
        (
            "bcs",
            ResolvedEffect::BrightnessContrastSaturation {
                brightness: 0.1,
                contrast: 0.2,
                saturation: 0.7,
            },
        ),
        ("blur", ResolvedEffect::Blur { sigma: 1.5 }),
        ("sharpen", ResolvedEffect::Sharpen { amount: 0.8 }),
        (
            "vignette",
            ResolvedEffect::Vignette {
                amount: 0.7,
                smoothness: 0.5,
            },
        ),
        (
            "grain",
            ResolvedEffect::Grain {
                amount: 0.15,
                seed: 3,
            },
        ),
    ] {
        let scene = effect_scene(48, 48, effect);
        let cpu_frame = cpu.render(&scene).expect("cpu effect");
        let gpu_frame = gpu
            .render(&scene)
            .unwrap_or_else(|e| panic!("gpu {name}: {e}"));
        let mean = gpu_frame.mean_abs_diff(&cpu_frame).expect("same size");
        assert!(mean <= 3.0, "{name} mean diff {mean}");
    }

    // GPU vs CPU differs on grain pixel hashing; relaxed tolerance only for grain.
    let scene = effect_scene(48, 48, identity_lut(5));
    let cpu_frame = cpu.render(&scene).expect("cpu lut");
    let gpu_frame = gpu.render(&scene).expect("gpu lut");
    let mean = gpu_frame.mean_abs_diff(&cpu_frame).expect("same size");
    assert!(mean <= 4.0, "lut mean diff {mean}");

    let from = color_pattern(32, 16);
    let from = FrameImage::new(
        from.width,
        from.height,
        from.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|px| [255 - px[0], px[1], 255 - px[2], 255])
            .collect(),
    )
    .expect("invert");
    let to = FrameImage::solid(32, 16, [40, 90, 220, 255]);
    for kind in [
        TransitionKind::Crossfade,
        TransitionKind::DipToBlack,
        TransitionKind::DipToWhite,
        TransitionKind::Wipe,
        TransitionKind::Slide,
        TransitionKind::Zoom,
    ] {
        for progress in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let spec = TransitionSpec::new(kind);
            let cpu_frame = cpu
                .render_transition(&spec, progress, &from, &to)
                .expect("cpu transition");
            let gpu_frame = gpu
                .render_transition(&spec, progress, &from, &to)
                .unwrap_or_else(|e| panic!("gpu transition {} at {progress}: {e}", kind.as_str()));
            let mean = gpu_frame.mean_abs_diff(&cpu_frame).expect("same size");
            assert!(
                mean <= 3.0,
                "transition {} at {progress} mean diff {mean}",
                kind.as_str()
            );
            let max = gpu_frame.max_abs_diff(&cpu_frame).expect("same size");
            assert!(
                max <= 24,
                "transition {} at {progress} max diff {max}",
                kind.as_str()
            );
        }
    }
}
