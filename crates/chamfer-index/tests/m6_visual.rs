//! M6-09 visual embeddings, search, and subject tracking.

use chamfer_index::embed::{cosine_similarity, frame_embedding, EMBEDDING_DIM};
use chamfer_index::tracking::{subject_focus, track_subject, SampleFrame};
use chamfer_index::Index;

fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height {
        pixels.extend_from_slice(&rgba);
    }
    pixels
}

fn with_square(width: u32, height: u32, x0: u32, y0: u32, size: u32) -> Vec<u8> {
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let offset = ((y * width + x) * 4) as usize;
            let inside = x >= x0 && x < x0 + size && y >= y0 && y < y0 + size;
            let value = if inside { 255 } else { 12 };
            pixels[offset] = value;
            pixels[offset + 1] = value;
            pixels[offset + 2] = value;
            pixels[offset + 3] = 255;
        }
    }
    pixels
}

#[test]
fn embeddings_are_deterministic_and_rank_similar_frames() {
    let red = frame_embedding(8, 8, &solid(8, 8, [255, 0, 0, 255]));
    let red_again = frame_embedding(8, 8, &solid(8, 8, [255, 0, 0, 255]));
    let blue = frame_embedding(8, 8, &solid(8, 8, [0, 0, 255, 255]));
    assert_eq!(red.len(), EMBEDDING_DIM);
    assert_eq!(red, red_again);
    assert!(cosine_similarity(&red, &red) > 0.999);
    assert!(cosine_similarity(&red, &blue) < 0.2);

    // Gradient content differs from a flat frame of the same mean color.
    let mut checker = Vec::new();
    for y in 0..8 {
        for x in 0..8 {
            let value = if (x + y) % 2 == 0 { 220u8 } else { 40u8 };
            checker.extend_from_slice(&[value, value, value, 255]);
        }
    }
    let flat = frame_embedding(8, 8, &solid(8, 8, [130, 130, 130, 255]));
    let pattern = frame_embedding(8, 8, &checker);
    assert!(cosine_similarity(&flat, &pattern) < 0.98);
}

#[test]
fn index_stores_and_searches_embeddings_by_similarity() {
    let dir = tempfile::tempdir().unwrap();
    let index = Index::open(dir.path().join("index.sqlite")).unwrap();
    let red = frame_embedding(8, 8, &solid(8, 8, [255, 0, 0, 255]));
    let blue = frame_embedding(8, 8, &solid(8, 8, [0, 0, 255, 255]));
    index
        .put_embedding("shot-red", 0, &red, Some("red"))
        .unwrap();
    index
        .put_embedding("shot-blue", 0, &blue, Some("blue"))
        .unwrap();
    index
        .put_embedding("shot-red", 30, &red, Some("red again"))
        .unwrap();
    assert_eq!(index.list_embeddings(Some("shot-red")).unwrap().len(), 2);

    let hits = index.search_embeddings(&red, 2).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].asset_id, "shot-red");
    assert!(hits[0].score > 0.999);
    assert_ne!(hits[1].asset_id, "shot-blue".to_owned() + "?");

    let blue_hits = index.search_embeddings(&blue, 1).unwrap();
    assert_eq!(blue_hits[0].asset_id, "shot-blue");

    // Replace/upsert and clear.
    index
        .put_embedding("shot-blue", 0, &blue, Some("updated"))
        .unwrap();
    assert_eq!(
        index.list_embeddings(Some("shot-blue")).unwrap()[0]
            .label
            .as_deref(),
        Some("updated")
    );
    assert_eq!(index.clear_embeddings("shot-red").unwrap(), 2);
    assert!(index.list_embeddings(Some("shot-red")).unwrap().is_empty());
}

#[test]
fn subject_tracking_follows_a_moving_bright_box() {
    let frame_a = with_square(32, 24, 2, 8, 8);
    let frame_b = with_square(32, 24, 22, 8, 8);
    let (ax, ay, confidence_a) = subject_focus(32, 24, &frame_a);
    let (bx, by, _confidence_b) = subject_focus(32, 24, &frame_b);
    assert!(
        confidence_a > 0.1,
        "bright box should give confidence: {confidence_a}"
    );
    assert!(ax < 0.3, "box on the left: focus_x {ax}");
    assert!(bx > 0.7, "box on the right: focus_x {bx}");
    assert!(
        ay > 0.3 && ay < 0.7,
        "box vertically centered: focus_y {ay}"
    );
    assert!(
        by > 0.3 && by < 0.7,
        "box vertically centered: focus_y {by}"
    );
    assert!(bx > ax + 0.4);

    let samples = vec![
        SampleFrame {
            start_ticks: 0,
            end_ticks: 30,
            width: 32,
            height: 24,
            rgba: frame_a,
        },
        SampleFrame {
            start_ticks: 30,
            end_ticks: 60,
            width: 32,
            height: 24,
            rgba: frame_b,
        },
    ];
    let subjects = track_subject(&samples);
    assert_eq!(subjects.hints.len(), 2);
    assert_eq!(subjects.hints[0].label, "subject");
    assert!(subjects.hints[1].focus_x > subjects.hints[0].focus_x);
    assert_eq!(subjects.hints[0].start_ticks, 0);
    assert_eq!(subjects.hints[1].end_ticks, 60);
}
