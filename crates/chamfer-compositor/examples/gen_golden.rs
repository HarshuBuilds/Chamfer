//! Generate golden-frame fixtures for M1-12 under `tests/golden/compositor`.

use chamfer_compositor::cpu::CpuRenderer;
use chamfer_compositor::effects::identity_lut;
use chamfer_compositor::text::{TextPreset, TextRenderer, TextStyle};
use chamfer_compositor::transitions::{TransitionKind, TransitionSpec};
use chamfer_compositor::{Crop, FrameImage, Layer, ResolvedEffect, Scene, Transform};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

const GOLDEN_FONT_REGULAR: &[u8] =
    include_bytes!("../../../tests/fixtures/fonts/Roboto-Regular.ttf");
const GOLDEN_FONT_BOLD: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Bold.ttf");

fn save_png(image: &FrameImage, path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create golden dir");
    }
    let file = File::create(path).expect("create png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png = encoder.write_header().expect("png header");
    png.write_image_data(&image.pixels).expect("png data");
}

fn pattern(width: u32, height: u32) -> FrameImage {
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

fn add(a: u8, b: u8) -> u8 {
    a.saturating_add(b)
}

fn scene_image(cpu: &CpuRenderer, scene: &Scene) -> FrameImage {
    cpu.render(scene).expect("render")
}

fn effect_scene(effect: ResolvedEffect) -> Scene {
    let mut scene = Scene::new(64, 64);
    let mut layer = Layer::new(pattern(64, 64));
    layer.effects.push(effect);
    scene.layers.push(layer);
    scene
}

fn main() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let golden = manifest.join("../../tests/golden/compositor");
    let cpu = CpuRenderer::new();

    // Transform + crop + opacity + alpha compositing golden.
    let mut scene = Scene::new(64, 64);
    scene.background = [0.02, 0.04, 0.08, 1.0];
    let mut back = Layer::new(pattern(64, 64));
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
    save_png(
        &scene_image(&cpu, &scene),
        &golden.join("transform_crop_alpha.png"),
    );

    // Effects.
    save_png(
        &scene_image(
            &cpu,
            &effect_scene(ResolvedEffect::BrightnessContrastSaturation {
                brightness: 0.1,
                contrast: 0.3,
                saturation: 0.4,
            }),
        ),
        &golden.join("effect_bcs.png"),
    );
    save_png(
        &scene_image(&cpu, &effect_scene(ResolvedEffect::Blur { sigma: 2.0 })),
        &golden.join("effect_blur.png"),
    );
    save_png(
        &scene_image(&cpu, &effect_scene(ResolvedEffect::Sharpen { amount: 1.0 })),
        &golden.join("effect_sharpen.png"),
    );
    save_png(
        &scene_image(
            &cpu,
            &effect_scene(ResolvedEffect::Vignette {
                amount: 0.8,
                smoothness: 0.5,
            }),
        ),
        &golden.join("effect_vignette.png"),
    );
    save_png(
        &scene_image(
            &cpu,
            &effect_scene(ResolvedEffect::Grain {
                amount: 0.2,
                seed: 7,
            }),
        ),
        &golden.join("effect_grain.png"),
    );
    save_png(
        &scene_image(&cpu, &effect_scene(identity_lut(9))),
        &golden.join("effect_lut3d.png"),
    );

    // Transitions at the midpoint.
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
        let spec = TransitionSpec::new(kind);
        let frame = cpu
            .render_transition(&spec, 0.5, &from, &to)
            .expect("transition");
        save_png(
            &frame,
            &golden.join(format!("transition_{}.png", kind.as_str())),
        );
    }

    // Text presets and word highlight (deterministic bundled Roboto font).
    let mut text_renderer = TextRenderer::with_font_data(&[GOLDEN_FONT_REGULAR, GOLDEN_FONT_BOLD]);
    let base_style = TextStyle {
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
        let mut style = base_style.clone();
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
        let image = text_renderer
            .rasterize("HELLO WORLD", 200, 80, &style, None)
            .expect("text");
        save_png(
            &image,
            &golden.join(format!("text_{}.png", preset.as_str())),
        );
    }
    let mut karaoke_style = base_style;
    karaoke_style.preset = TextPreset::Karaoke;
    karaoke_style.bold = true;
    karaoke_style.outline_width = 2.0;
    let highlighted = text_renderer
        .rasterize("HELLO WORLD", 200, 80, &karaoke_style, Some(1))
        .expect("highlight");
    save_png(&highlighted, &golden.join("text_highlight_word1.png"));

    let _ = add;
    println!("golden frames written to {}", golden.display());
}
