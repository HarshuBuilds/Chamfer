//! Content-keyed export segment cache (M6-16, ADR-022).
//!
//! Chunked exports (`ExportSettings::chunk_frames`) split video into
//! GOP-aligned segments. Before a chunk is encoded, its cache key is computed
//! from the encode settings, the encoder identity, and the evaluated
//! [`RenderPlan`](crate::eval::RenderPlan) of every frame in the chunk,
//! together with the descriptors and file fingerprints of the referenced
//! assets. Matching cached segments are reused; misses are encoded and stored
//! atomically under `<bundle>/cache/segments/<sha256>.mp4` (or
//! `<output folder>/.chamfer-cache/segments/<sha256>.mp4` when no base
//! directory is set).

use crate::error::RenderError;
use crate::eval::{PlanCaption, PlanLayer, PlanOp, RenderPlan};
use crate::manifest::asset_hash;
use chamfer_compositor::transitions::TransitionSpec;
use chamfer_compositor::{Crop, ResolvedEffect, Transform};
use chamfer_model::{AssetId, Params, Project, Sequence};
use chamfer_time::FrameRate;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Schema version mixed into every segment key. Bump when renderer semantics
/// or the hashed plan fields change.
pub const SEGMENT_CACHE_SCHEMA_VERSION: u32 = 1;

/// Encode-time settings that affect the bytes of an encoded chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentEncodeSpec {
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    /// Effective CRF passed to the encoder (defaults to 20 when unset).
    pub crf: u32,
    /// Resolved encoder codec plus toolchain version (see
    /// `MediaBackend::encoder_identity`).
    pub encoder: String,
    /// Compositor kind: `gpu` or `cpu`.
    pub renderer: String,
}

/// Where a renderer's segment cache lives.
///
/// With a bundle/base directory the cache is `<base>/cache/segments`; without
/// one it falls back to a hidden `.chamfer-cache/segments` folder beside the
/// export output.
#[must_use]
pub fn segment_cache_dir(base_dir: Option<&Path>, output: &Path) -> PathBuf {
    match base_dir {
        Some(dir) => dir.join("cache").join("segments"),
        None => {
            let parent = output
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            parent.join(".chamfer-cache").join("segments")
        }
    }
}

/// Compute the content key for frames `chunk_start..chunk_end` (offsets from
/// `start_frame`) of a chunked export.
pub fn chunk_cache_key(
    project: &Project,
    sequence: &Sequence,
    base_dir: Option<&Path>,
    start_frame: i64,
    chunk_start: u64,
    chunk_end: u64,
    spec: &SegmentEncodeSpec,
) -> Result<String, RenderError> {
    let mut hasher = Sha256::new();
    update_str(&mut hasher, "chamfer.export.segment");
    update_u32(&mut hasher, SEGMENT_CACHE_SCHEMA_VERSION);
    update_str(&mut hasher, env!("CARGO_PKG_VERSION"));
    update_u32(&mut hasher, spec.width);
    update_u32(&mut hasher, spec.height);
    update_u32(&mut hasher, spec.frame_rate.num);
    update_u32(&mut hasher, spec.frame_rate.den);
    update_u32(&mut hasher, spec.crf);
    update_str(&mut hasher, &spec.encoder);
    update_str(&mut hasher, &spec.renderer);

    let frame_count = chunk_end.saturating_sub(chunk_start);
    update_u64(&mut hasher, frame_count);

    let mut referenced: BTreeSet<AssetId> = BTreeSet::new();
    for local in chunk_start..chunk_end {
        let frame_time = sequence
            .frame_rate
            .frame_to_ticks(start_frame + local as i64)?;
        let plan = crate::eval::eval(project, sequence, frame_time, base_dir)?;
        collect_plan_assets(&plan, &mut referenced);
        hash_plan(&mut hasher, &plan);
    }

    update_u64(&mut hasher, referenced.len() as u64);
    for asset_id in &referenced {
        let asset = project.asset(asset_id).ok_or_else(|| {
            RenderError::Export(format!(
                "segment cache key: asset '{asset_id}' is missing from the project"
            ))
        })?;
        update_str(&mut hasher, asset_id.as_str());
        update_str(&mut hasher, &asset_hash(asset)?);
        let resolved = chamfer_audio::resolve_asset_path(&asset.path, base_dir);
        let canonical = std::fs::canonicalize(&resolved).unwrap_or(resolved);
        update_str(&mut hasher, &canonical.display().to_string());
        match std::fs::metadata(&canonical) {
            Ok(meta) => {
                update_u64(&mut hasher, meta.len());
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
                match modified {
                    Some(duration) => {
                        update_u64(&mut hasher, duration.as_secs());
                        update_u32(&mut hasher, duration.subsec_nanos());
                    }
                    None => {
                        update_u64(&mut hasher, 0);
                        update_u32(&mut hasher, 0);
                    }
                }
            }
            Err(_) => {
                update_u64(&mut hasher, 0);
                update_u64(&mut hasher, 0);
                update_u32(&mut hasher, 0);
            }
        }
    }
    Ok(hex(&hasher.finalize()))
}

fn collect_plan_assets(plan: &RenderPlan, assets: &mut BTreeSet<AssetId>) {
    for op in &plan.ops {
        match op {
            PlanOp::Layer(layer) => {
                assets.insert(layer.asset_id.clone());
            }
            PlanOp::Transition(transition) => {
                assets.insert(transition.from.asset_id.clone());
                assets.insert(transition.to.asset_id.clone());
            }
        }
    }
}

fn hash_plan(hasher: &mut Sha256, plan: &RenderPlan) {
    update_u32(hasher, plan.width);
    update_u32(hasher, plan.height);
    update_u32(hasher, plan.frame_rate.num);
    update_u32(hasher, plan.frame_rate.den);
    for channel in plan.background {
        update_f32(hasher, channel);
    }
    update_u64(hasher, plan.ops.len() as u64);
    for op in &plan.ops {
        match op {
            PlanOp::Layer(layer) => {
                update_u8(hasher, 0);
                hash_layer(hasher, layer);
            }
            PlanOp::Transition(transition) => {
                update_u8(hasher, 1);
                hash_transition_spec(hasher, &transition.spec);
                update_f32(hasher, transition.progress);
                hash_layer(hasher, &transition.from);
                hash_layer(hasher, &transition.to);
            }
        }
    }
    update_u64(hasher, plan.captions.len() as u64);
    for caption in &plan.captions {
        hash_caption(hasher, caption);
    }
}

fn hash_layer(hasher: &mut Sha256, layer: &PlanLayer) {
    update_str(hasher, layer.asset_id.as_str());
    update_i64(hasher, layer.source_time.0);
    hash_transform(hasher, layer.transform);
    hash_crop(hasher, layer.crop);
    update_f32(hasher, layer.opacity);
    update_u64(hasher, layer.effects.len() as u64);
    for effect in &layer.effects {
        hash_effect(hasher, effect);
    }
}

fn hash_transform(hasher: &mut Sha256, transform: Transform) {
    update_f32(hasher, transform.translate_x);
    update_f32(hasher, transform.translate_y);
    update_f32(hasher, transform.scale_x);
    update_f32(hasher, transform.scale_y);
    update_f32(hasher, transform.rotation_degrees);
    update_f32(hasher, transform.anchor_x);
    update_f32(hasher, transform.anchor_y);
}

fn hash_crop(hasher: &mut Sha256, crop: Crop) {
    update_f32(hasher, crop.left);
    update_f32(hasher, crop.top);
    update_f32(hasher, crop.right);
    update_f32(hasher, crop.bottom);
}

fn hash_transition_spec(hasher: &mut Sha256, spec: &TransitionSpec) {
    update_str(hasher, spec.kind.as_str());
    update_f32(hasher, spec.direction.code());
    update_f32(hasher, spec.zoom_amount);
}

fn hash_effect(hasher: &mut Sha256, effect: &ResolvedEffect) {
    // Exhaustive match: a new ResolvedEffect variant must be hashed here (and
    // the cache schema version bumped if renderer semantics change).
    match effect {
        ResolvedEffect::BrightnessContrastSaturation {
            brightness,
            contrast,
            saturation,
        } => {
            update_u8(hasher, 0);
            update_f32(hasher, *brightness);
            update_f32(hasher, *contrast);
            update_f32(hasher, *saturation);
        }
        ResolvedEffect::Blur { sigma } => {
            update_u8(hasher, 1);
            update_f32(hasher, *sigma);
        }
        ResolvedEffect::Sharpen { amount } => {
            update_u8(hasher, 2);
            update_f32(hasher, *amount);
        }
        ResolvedEffect::Vignette { amount, smoothness } => {
            update_u8(hasher, 3);
            update_f32(hasher, *amount);
            update_f32(hasher, *smoothness);
        }
        ResolvedEffect::Grain { amount, seed } => {
            update_u8(hasher, 4);
            update_f32(hasher, *amount);
            update_u32(hasher, *seed);
        }
        ResolvedEffect::Lut3D { size, data } => {
            update_u8(hasher, 5);
            update_u32(hasher, *size);
            update_u64(hasher, data.len() as u64);
            for value in data {
                update_f32(hasher, *value);
            }
        }
        ResolvedEffect::ColorWheels { lift, gamma, gain } => {
            update_u8(hasher, 6);
            for value in lift {
                update_f32(hasher, *value);
            }
            for value in gamma {
                update_f32(hasher, *value);
            }
            for value in gain {
                update_f32(hasher, *value);
            }
        }
        ResolvedEffect::HueSaturation {
            hue_degrees,
            saturation,
        } => {
            update_u8(hasher, 7);
            update_f32(hasher, *hue_degrees);
            update_f32(hasher, *saturation);
        }
        ResolvedEffect::Tint { color, amount } => {
            update_u8(hasher, 8);
            for value in color {
                update_f32(hasher, *value);
            }
            update_f32(hasher, *amount);
        }
    }
}

fn hash_caption(hasher: &mut Sha256, caption: &PlanCaption) {
    update_str(hasher, &caption.text);
    match caption.highlight_word {
        Some(word) => {
            update_u8(hasher, 1);
            update_u64(hasher, word as u64);
        }
        None => update_u8(hasher, 0),
    }
    hash_params(hasher, &caption.style);
}

fn hash_params(hasher: &mut Sha256, params: &Params) {
    update_u64(hasher, params.len() as u64);
    for (key, value) in params {
        update_str(hasher, key);
        hash_json(hasher, value);
    }
}

fn hash_json(hasher: &mut Sha256, value: &Value) {
    match value {
        Value::Null => update_u8(hasher, 0),
        Value::Bool(flag) => {
            update_u8(hasher, 1);
            update_u8(hasher, u8::from(*flag));
        }
        Value::Number(number) => {
            update_u8(hasher, 2);
            update_str(hasher, &number.to_string());
        }
        Value::String(text) => {
            update_u8(hasher, 3);
            update_str(hasher, text);
        }
        Value::Array(items) => {
            update_u8(hasher, 4);
            update_u64(hasher, items.len() as u64);
            for item in items {
                hash_json(hasher, item);
            }
        }
        Value::Object(map) => {
            update_u8(hasher, 5);
            update_u64(hasher, map.len() as u64);
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                update_str(hasher, key);
                if let Some(entry) = map.get(key) {
                    hash_json(hasher, entry);
                }
            }
        }
    }
}

fn update_u8(hasher: &mut Sha256, value: u8) {
    hasher.update([value]);
}

fn update_u32(hasher: &mut Sha256, value: u32) {
    hasher.update(value.to_le_bytes());
}

fn update_u64(hasher: &mut Sha256, value: u64) {
    hasher.update(value.to_le_bytes());
}

fn update_i64(hasher: &mut Sha256, value: i64) {
    hasher.update(value.to_le_bytes());
}

fn update_f32(hasher: &mut Sha256, value: f32) {
    hasher.update(value.to_bits().to_le_bytes());
}

fn update_str(hasher: &mut Sha256, value: &str) {
    update_u64(hasher, value.len() as u64);
    hasher.update(value.as_bytes());
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_model::{
        Asset, AssetKind, Caption, Clip, ClipId, Effect, Project, Resolution, SequenceId, TrackId,
    };
    use chamfer_time::{Tick, TimeRange};
    use serde_json::json;

    fn sample_plan() -> RenderPlan {
        let mut style = Params::new();
        style.insert("preset".to_owned(), json!("karaoke"));
        style.insert("size".to_owned(), json!({"w": 42, "h": 18}));
        RenderPlan {
            sequence_id: SequenceId::new("seq-1"),
            width: 160,
            height: 120,
            frame_rate: FrameRate::FPS_30,
            time: Tick::ZERO,
            frame_index: 0,
            duration: Tick::from_seconds(2).expect("duration"),
            background: [0.0, 0.0, 0.0, 1.0],
            ops: vec![PlanOp::Layer(PlanLayer {
                track_id: TrackId::new("V1"),
                clip_id: ClipId::new("c1"),
                asset_id: AssetId::new("asset-1"),
                source_time: Tick::from_millis(500).expect("source"),
                transform: Transform::default(),
                crop: Crop::default(),
                opacity: 1.0,
                effects: vec![
                    ResolvedEffect::BrightnessContrastSaturation {
                        brightness: 0.1,
                        contrast: 1.0,
                        saturation: 1.0,
                    },
                    ResolvedEffect::Lut3D {
                        size: 2,
                        data: vec![0.0, 0.5, 1.0, 0.25, 0.75, 0.5, 0.1, 0.2, 0.3],
                    },
                ],
            })],
            captions: vec![PlanCaption {
                caption_id: chamfer_model::CaptionId::new("cap-1"),
                text: "HELLO WORLD".to_owned(),
                style,
                highlight_word: Some(0),
            }],
        }
    }

    fn plan_digest(plan: &RenderPlan) -> String {
        let mut hasher = Sha256::new();
        hash_plan(&mut hasher, plan);
        hex(&hasher.finalize())
    }

    #[test]
    fn plan_digest_is_deterministic_and_content_sensitive() {
        let base = sample_plan();
        let digest = plan_digest(&base);
        assert_eq!(digest.len(), 64);
        assert_eq!(plan_digest(&base.clone()), digest);

        let mut moved = base.clone();
        let PlanOp::Layer(layer) = &mut moved.ops[0] else {
            panic!("layer");
        };
        layer.transform.translate_x = 5.0;
        assert_ne!(plan_digest(&moved), digest);

        let mut faded = base.clone();
        let PlanOp::Layer(layer) = &mut faded.ops[0] else {
            panic!("layer");
        };
        layer.opacity = 0.5;
        assert_ne!(plan_digest(&faded), digest);

        let mut lut = base.clone();
        let PlanOp::Layer(layer) = &mut lut.ops[0] else {
            panic!("layer");
        };
        let ResolvedEffect::Lut3D { data, .. } = &mut layer.effects[1] else {
            panic!("lut");
        };
        data[0] = 0.9;
        assert_ne!(plan_digest(&lut), digest);

        let mut caption_text = base.clone();
        caption_text.captions[0].text = "HELLO THERE".to_owned();
        assert_ne!(plan_digest(&caption_text), digest);

        let mut caption_style = base.clone();
        caption_style.captions[0]
            .style
            .insert("preset".to_owned(), json!("clean"));
        assert_ne!(plan_digest(&caption_style), digest);

        let mut highlight = base.clone();
        highlight.captions[0].highlight_word = None;
        assert_ne!(plan_digest(&highlight), digest);

        let mut background = base.clone();
        background.background = [1.0, 0.0, 0.0, 1.0];
        assert_ne!(plan_digest(&background), digest);
    }

    fn project_with_media(dir: &Path) -> (Project, Sequence) {
        let media = dir.join("clip.mp4");
        std::fs::write(&media, b"0123456789").expect("write media");
        let mut project = Project::new_with_rate(
            "segment-key",
            FrameRate::FPS_30,
            Resolution {
                width: 160,
                height: 120,
            },
        );
        let mut asset = Asset::new(AssetId::new("asset-1"), "Clip", media.display().to_string());
        asset.kind = AssetKind::Video;
        asset.duration = Tick::from_seconds(2).expect("duration");
        asset.width = Some(160);
        asset.height = Some(120);
        asset.frame_rate = Some(FrameRate::FPS_30);
        project.assets.push(asset);
        let track = project.find_track_mut("V1").expect("video track");
        let mut clip = Clip::new(
            ClipId::new("c1"),
            "Clip",
            Tick::ZERO,
            Tick::from_seconds(2).expect("duration"),
        );
        clip.asset_id = Some(AssetId::new("asset-1"));
        track.clips.push(clip);
        let sequence = project.sequence().expect("sequence").clone();
        (project, sequence)
    }

    fn base_spec() -> SegmentEncodeSpec {
        SegmentEncodeSpec {
            width: 160,
            height: 120,
            frame_rate: FrameRate::FPS_30,
            crf: 20,
            encoder: "libx264@ffmpeg test".to_owned(),
            renderer: "cpu".to_owned(),
        }
    }

    #[test]
    fn chunk_key_tracks_settings_content_and_media() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (project, sequence) = project_with_media(dir.path());
        let spec = base_spec();
        let baseline =
            chunk_cache_key(&project, &sequence, None, 0, 0, 10, &spec).expect("baseline key");
        assert_eq!(baseline.len(), 64);
        assert_eq!(
            chunk_cache_key(&project, &sequence, None, 0, 0, 10, &spec).expect("repeat"),
            baseline,
            "same content and settings must produce the same key"
        );

        // Encode settings and renderer/encoder identity invalidate.
        let mut crf = spec.clone();
        crf.crf = 28;
        assert_ne!(
            chunk_cache_key(&project, &sequence, None, 0, 0, 10, &crf).expect("crf"),
            baseline
        );
        let mut encoder = spec.clone();
        encoder.encoder = "h264_qsv@ffmpeg 9.1".to_owned();
        assert_ne!(
            chunk_cache_key(&project, &sequence, None, 0, 0, 10, &encoder).expect("encoder"),
            baseline
        );
        let mut gpu = spec.clone();
        gpu.renderer = "gpu".to_owned();
        assert_ne!(
            chunk_cache_key(&project, &sequence, None, 0, 0, 10, &gpu).expect("renderer"),
            baseline
        );

        // Different frame ranges of the same sequence have different content.
        let second_chunk =
            chunk_cache_key(&project, &sequence, None, 0, 10, 20, &spec).expect("second chunk");
        assert_ne!(second_chunk, baseline);

        // Timeline content changes invalidate the affected chunk.
        let mut trimmed = project.clone();
        trimmed
            .find_clip_mut(&ClipId::new("c1"))
            .expect("clip")
            .source_start = Tick::from_millis(250).expect("source start");
        let trimmed_sequence = trimmed.sequence().expect("sequence").clone();
        assert_ne!(
            chunk_cache_key(&trimmed, &trimmed_sequence, None, 0, 0, 10, &spec).expect("trimmed"),
            baseline
        );

        // Effects and captions are part of the content key.
        let mut graded = project.clone();
        let clip = graded.find_clip_mut(&ClipId::new("c1")).expect("clip");
        let mut effect = Effect::new(
            chamfer_model::EffectId::new("fx-1"),
            "brightness_contrast_saturation",
        );
        effect.params.insert("brightness".to_owned(), json!(0.2));
        clip.effects.push(effect);
        let graded_sequence = graded.sequence().expect("sequence").clone();
        assert_ne!(
            chunk_cache_key(&graded, &graded_sequence, None, 0, 0, 10, &spec).expect("graded"),
            baseline
        );
        let mut captioned = project.clone();
        captioned.captions.push(
            Caption::new(
                chamfer_model::CaptionId::new("cap-1"),
                "HELLO",
                TimeRange::new(Tick::ZERO, Tick::from_seconds(1).expect("range")).expect("range"),
            )
            .expect("caption"),
        );
        let captioned_sequence = captioned.sequence().expect("sequence").clone();
        assert_ne!(
            chunk_cache_key(&captioned, &captioned_sequence, None, 0, 0, 10, &spec)
                .expect("captioned"),
            baseline
        );

        // Media file fingerprint (size/mtime) and asset path invalidate too.
        let media = PathBuf::from(&project.assets[0].path);
        std::fs::write(&media, b"0123456789-changed").expect("rewrite media");
        assert_ne!(
            chunk_cache_key(&project, &sequence, None, 0, 0, 10, &spec).expect("media changed"),
            baseline
        );
        let other = dir.path().join("other.mp4");
        std::fs::write(&other, b"another file").expect("other media");
        let mut relinked = project.clone();
        relinked.assets[0].path = other.display().to_string();
        assert_ne!(
            chunk_cache_key(&project, &sequence, None, 0, 0, 10, &spec).expect("before"),
            chunk_cache_key(&relinked, &sequence, None, 0, 0, 10, &spec).expect("relinked")
        );
    }

    #[test]
    fn cache_dir_uses_bundle_cache_or_hidden_output_folder() {
        assert_eq!(
            segment_cache_dir(Some(Path::new("bundle")), Path::new("out/video.mp4")),
            PathBuf::from("bundle").join("cache").join("segments")
        );
        assert_eq!(
            segment_cache_dir(None, Path::new("out/video.mp4")),
            PathBuf::from("out").join(".chamfer-cache").join("segments")
        );
        assert_eq!(
            segment_cache_dir(None, Path::new("video.mp4")),
            PathBuf::from(".").join(".chamfer-cache").join("segments")
        );
    }
}
