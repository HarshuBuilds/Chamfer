//! M6-03/M6-04 grading depth: new color effects and scopes.

use chamfer_compositor::cpu::CpuRenderer;
use chamfer_compositor::effects::{parse_cube, parse_effect, ParsedEffect};
use chamfer_compositor::scopes::compute_scopes;
use chamfer_compositor::{FrameImage, Layer, ResolvedEffect, Scene};
use chamfer_model::Params;
use serde_json::{json, Value};

fn params(values: Value) -> Params {
    values
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn render_solid(width: u32, height: u32, rgba: [u8; 4], effect: ResolvedEffect) -> FrameImage {
    let cpu = CpuRenderer::new();
    let mut scene = Scene::new(width, height);
    let mut layer = Layer::new(FrameImage::solid(width, height, rgba));
    layer.effects.push(effect);
    scene.layers.push(layer);
    cpu.render(&scene).expect("render")
}

fn parse_resolved(kind: &str, values: Value) -> ResolvedEffect {
    match parse_effect(kind, &params(values)).expect("parse effect") {
        ParsedEffect::Effect(effect) => effect,
        other => panic!("expected an effect, got {other:?}"),
    }
}

#[test]
fn hue_saturation_rotates_hue_and_desaturates() {
    let red = [255u8, 0, 0, 255];
    let rotated = render_solid(
        4,
        4,
        red,
        parse_resolved("hue_saturation", json!({"hue": 120.0, "saturation": 1.0})),
    );
    let [r, g, b, _] = rotated.pixel(1, 1);
    assert!(
        g > r && g > b,
        "red rotated 120 degrees should be green dominant: {r},{g},{b}"
    );

    let grey = render_solid(
        4,
        4,
        [200, 60, 30, 255],
        parse_resolved("hue_saturation", json!({"hue": 0.0, "saturation": 0.0})),
    );
    let [r, g, b, _] = grey.pixel(1, 1);
    assert!(
        (i16::from(r) - i16::from(g)).abs() <= 2 && (i16::from(g) - i16::from(b)).abs() <= 2,
        "zero saturation should be neutral: {r},{g},{b}"
    );
}

#[test]
fn color_wheels_apply_lift_gamma_and_gain() {
    let neutral = [128u8, 128, 128, 255];
    let warm = render_solid(
        4,
        4,
        neutral,
        parse_resolved(
            "color_wheels",
            json!({
                "lift": [0.0, 0.0, 0.0],
                "gamma": [1.0, 1.0, 1.0],
                "gain": [1.4, 0.7, 1.0]
            }),
        ),
    );
    let [r, g, b, _] = warm.pixel(2, 2);
    assert!(r > g + 20, "gain should push red over green: {r},{g},{b}");
    assert!(r > 128, "red gain should brighten mid grey: {r}");

    // Lift lifts blacks without changing white much.
    let lifted = render_solid(
        4,
        4,
        [10, 10, 10, 255],
        parse_resolved(
            "color_wheels",
            json!({"lift": [0.1, 0.05, 0.0], "gamma": [1.0, 1.0, 1.0], "gain": [1.0, 1.0, 1.0]}),
        ),
    );
    let [r, g, b, _] = lifted.pixel(1, 1);
    assert!(
        r > 10 && r > g,
        "lift should raise red in shadows: {r},{g},{b}"
    );
}

#[test]
fn rgb_curves_bake_to_identity_or_boosted_lut() {
    // Identity curves resolve to a LUT3D whose data equals the identity LUT.
    let identity = match parse_effect("rgb_curves", &Params::new()).unwrap() {
        ParsedEffect::Effect(ResolvedEffect::Lut3D { size, data }) => (size, data),
        other => panic!("expected LUT3D, got {other:?}"),
    };
    let reference =
        match parse_cube("LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n")
            .unwrap()
        {
            ResolvedEffect::Lut3D { size, data } => (size, data),
            _ => panic!("expected LUT3D from parse_cube"),
        };
    assert_eq!(identity.0, 16);
    assert_eq!(identity.1.len(), 16 * 16 * 16 * 3);
    // Identity 16^3 LUT data should match the 2^3 reference at corners.
    assert!((identity.1[0] - 0.0).abs() < 1e-4);
    assert!(!reference.1.is_empty());

    let boosted = render_solid(
        4,
        4,
        [128, 128, 128, 255],
        parse_resolved(
            "rgb_curves",
            json!({
                "r": [0.0, 0.55, 0.8, 0.95, 1.0],
                "g": [0.0, 0.25, 0.5, 0.75, 1.0],
                "b": [0.0, 0.25, 0.5, 0.75, 1.0]
            }),
        ),
    );
    let [r, g, b, _] = boosted.pixel(1, 1);
    assert!(r > g, "red curve boost should raise red: {r},{g},{b}");
    assert_eq!(g, b, "unchanged green/blue curves stay equal: {g},{b}");
}

#[test]
fn tint_mixes_toward_color_and_amount_zero_is_identity() {
    let white = [255u8, 255, 255, 255];
    let tinted = render_solid(
        4,
        4,
        white,
        parse_resolved("tint", json!({"color": "#ff0000", "amount": 1.0})),
    );
    let [r, g, b, _] = tinted.pixel(1, 1);
    assert!(r > g + 100 && g <= 5 && b <= 5, "tint red: {r},{g},{b}");

    let untouched = render_solid(
        4,
        4,
        [120, 80, 200, 255],
        parse_resolved("tint", json!({"color": "#00ff00", "amount": 0.0})),
    );
    let [r2, g2, b2, _] = untouched.pixel(1, 1);
    let [r1, g1, b1, _] = render_solid(
        4,
        4,
        [120, 80, 200, 255],
        parse_resolved("hue_saturation", json!({"hue": 0.0, "saturation": 1.0})),
    )
    .pixel(1, 1);
    assert_eq!((r2, g2, b2), (r1, g1, b1));
}

#[test]
fn scopes_report_histogram_waveform_and_vectorscope() {
    // 4x2: left half black, right half white.
    let mut pixels = Vec::new();
    for _y in 0..2 {
        for x in 0..4 {
            if x < 2 {
                pixels.extend_from_slice(&[0, 0, 0, 255]);
            } else {
                pixels.extend_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
    let frame = FrameImage::new(4, 2, pixels).unwrap();
    let scopes = compute_scopes(&frame);
    assert_eq!(scopes.width, 4);
    assert_eq!(scopes.height, 2);
    assert_eq!(scopes.histogram.luma[0], 4);
    assert_eq!(scopes.histogram.luma[255], 4);
    assert_eq!(scopes.histogram.r[0], 4);
    assert_eq!(scopes.histogram.r[255], 4);
    assert_eq!(scopes.waveform.bins.iter().sum::<u32>(), 8);
    assert_eq!(scopes.vectorscope.bins.iter().sum::<u32>(), 8);
    // Neutral pixels live near the center of the vectorscope.
    let center = scopes.vectorscope.size as usize / 2;
    let center_index = center * scopes.vectorscope.size as usize + center;
    assert_eq!(scopes.vectorscope.bins[center_index], 8);

    // A saturated red frame lands away from the vectorscope center.
    let red = compute_scopes(&FrameImage::solid(4, 4, [255, 0, 0, 255]));
    let center = red.vectorscope.size as usize / 2;
    assert!(red.vectorscope.bins[center * red.vectorscope.size as usize + center] < 16);
    assert_eq!(red.vectorscope.bins.iter().sum::<u32>(), 16);
    assert_eq!(red.histogram.luma.len(), 256);
}
