//! Frame renderer: decodes media for a [`RenderPlan`] and composites with the
//! CPU/GPU compositor plus text rasterizer. Preview and export share this path.

use crate::error::RenderError;
use crate::eval::{eval, PlanCaption, PlanLayer, PlanOp, PlanTransition, RenderPlan};
use chamfer_compositor::text::{style_from_params, TextRenderer};
use chamfer_compositor::{
    CompositorError, FrameImage, Layer as CompLayer, Renderer as CompositorRenderer, Scene,
};
use chamfer_media::{DecodeOpts, FrameStream, MediaAsset, MediaBackend};
use chamfer_model::{Project, Sequence};
use chamfer_time::{FrameRate, Tick};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const FONT_REGULAR: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Bold.ttf");
const FRAME_CACHE_CAPACITY: usize = 16;
const MAX_STREAMS: usize = 8;
const MAX_STREAM_SKIP: i64 = 120;

/// Per-asset sequential decode state used for playback/export.
struct StreamState {
    stream: Option<Box<dyn FrameStream>>,
    next_index: i64,
}

/// Stateful frame renderer used by preview, thumbnails, contact sheets, and export.
pub struct FrameRenderer {
    backend: Arc<dyn MediaBackend>,
    base_dir: Option<PathBuf>,
    renderer: CompositorRenderer,
    text: TextRenderer,
    assets: HashMap<String, MediaAsset>,
    frame_cache: HashMap<(String, Tick), FrameImage>,
    streams: HashMap<String, StreamState>,
}

impl FrameRenderer {
    /// Create a renderer, preferring the wgpu backend with CPU fallback.
    #[must_use]
    pub fn new(backend: Arc<dyn MediaBackend>, base_dir: Option<PathBuf>) -> Self {
        Self::with_renderer(backend, base_dir, CompositorRenderer::new())
    }

    /// Create a deterministic CPU-only renderer (used by golden tests).
    #[must_use]
    pub fn new_cpu(backend: Arc<dyn MediaBackend>, base_dir: Option<PathBuf>) -> Self {
        Self::with_renderer(backend, base_dir, CompositorRenderer::new_cpu())
    }

    /// Create a renderer with an explicit compositor backend.
    #[must_use]
    pub fn with_renderer(
        backend: Arc<dyn MediaBackend>,
        base_dir: Option<PathBuf>,
        renderer: CompositorRenderer,
    ) -> Self {
        Self {
            backend,
            base_dir,
            renderer,
            text: TextRenderer::with_font_data(&[FONT_REGULAR, FONT_BOLD]),
            assets: HashMap::new(),
            frame_cache: HashMap::new(),
            streams: HashMap::new(),
        }
    }

    /// True when the compositor uses wgpu.
    #[must_use]
    pub fn is_gpu(&self) -> bool {
        self.renderer.is_gpu()
    }

    /// Base directory for relative media paths.
    #[must_use]
    pub fn base_dir(&self) -> Option<&Path> {
        self.base_dir.as_deref()
    }

    /// Media backend used for probing, decoding, and encoding.
    #[must_use]
    pub fn backend(&self) -> &Arc<dyn MediaBackend> {
        &self.backend
    }

    /// Evaluate the timeline at `time` into a render plan.
    pub fn eval_plan(
        &self,
        project: &Project,
        sequence: &Sequence,
        time: Tick,
    ) -> Result<RenderPlan, RenderError> {
        eval(project, sequence, time, self.base_dir.as_deref())
    }

    /// Evaluate and render one frame using the single shared evaluation path.
    pub fn render_at(
        &mut self,
        project: &Project,
        sequence: &Sequence,
        time: Tick,
    ) -> Result<(RenderPlan, FrameImage), RenderError> {
        let plan = self.eval_plan(project, sequence, time)?;
        let frame = self.render_plan(&plan, project)?;
        Ok((plan, frame))
    }

    /// Render a pre-evaluated plan to an sRGB RGBA8 frame.
    pub fn render_plan(
        &mut self,
        plan: &RenderPlan,
        project: &Project,
    ) -> Result<FrameImage, RenderError> {
        let mut base: Option<FrameImage> = None;
        let mut pending: Vec<CompLayer> = Vec::new();
        // Occlusion culling: a full-canvas opaque identity video layer with no
        // effects hides every earlier layer. Skip decoding those layers unless
        // a transition needs them as a base.
        let has_transition = plan
            .ops
            .iter()
            .any(|op| matches!(op, PlanOp::Transition(_)));
        let start_index = if has_transition {
            0
        } else {
            plan.ops
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, op)| match op {
                    PlanOp::Layer(layer) if layer_occludes_plan(layer, project, plan) => {
                        Some(index)
                    }
                    _ => None,
                })
                .unwrap_or(0)
        };

        for op in &plan.ops[start_index..] {
            match op {
                PlanOp::Layer(layer) => {
                    let image = self.resolve_layer_image(layer, project, plan)?;
                    pending.push(comp_layer(layer, image));
                }
                PlanOp::Transition(transition) => {
                    if !pending.is_empty() {
                        base = Some(self.render_scene(base.as_ref(), &pending, plan)?);
                        pending.clear();
                    }
                    let from_image = self.resolve_layer_image(&transition.from, project, plan)?;
                    let to_image = self.resolve_layer_image(&transition.to, project, plan)?;
                    let from_frame = self.render_scene(
                        base.as_ref(),
                        &[comp_layer(&transition.from, from_image)],
                        plan,
                    )?;
                    let to_frame = self.render_scene(
                        base.as_ref(),
                        &[comp_layer(&transition.to, to_image)],
                        plan,
                    )?;
                    let blended = self.renderer.render_transition(
                        &transition.spec,
                        transition.progress,
                        &from_frame,
                        &to_frame,
                    )?;
                    base = Some(blended);
                }
            }
        }

        let mut caption_layers = Vec::new();
        for caption in &plan.captions {
            caption_layers.push(self.caption_layer(caption, plan)?);
        }
        pending.extend(caption_layers);
        self.render_scene_owned(base, pending, plan)
    }

    fn caption_layer(
        &mut self,
        caption: &PlanCaption,
        plan: &RenderPlan,
    ) -> Result<CompLayer, RenderError> {
        let style = style_from_params(plan.width, plan.height, &caption.style)?;
        let texture = self.text.rasterize(
            &caption.text,
            plan.width,
            plan.height,
            &style,
            caption.highlight_word,
        )?;
        Ok(CompLayer::new((*texture).clone()))
    }

    fn render_scene(
        &mut self,
        base: Option<&FrameImage>,
        layers: &[CompLayer],
        plan: &RenderPlan,
    ) -> Result<FrameImage, RenderError> {
        self.render_scene_owned(base.cloned(), layers.to_vec(), plan)
    }

    fn render_scene_owned(
        &mut self,
        base: Option<FrameImage>,
        layers: Vec<CompLayer>,
        plan: &RenderPlan,
    ) -> Result<FrameImage, RenderError> {
        let mut scene = Scene::new(plan.width, plan.height);
        if let Some(base_image) = base {
            scene.background = [0.0, 0.0, 0.0, 1.0];
            scene.layers.push(CompLayer::new(base_image));
        } else {
            scene.background = plan.background;
        }
        scene.layers.extend(layers);
        Ok(self.renderer.render(&scene)?)
    }

    fn resolve_layer_image(
        &mut self,
        layer: &PlanLayer,
        project: &Project,
        plan: &RenderPlan,
    ) -> Result<FrameImage, RenderError> {
        let asset = project
            .asset(&layer.asset_id)
            .ok_or_else(|| RenderError::MissingAsset {
                clip: layer.clip_id.clone(),
                asset: layer.asset_id.clone(),
            })?;
        let path = chamfer_audio::resolve_asset_path(&asset.path, self.base_dir.as_deref());
        if !path.is_file() {
            return Err(RenderError::MissingMedia {
                asset: layer.asset_id.clone(),
                path: path.display().to_string(),
            });
        }
        // Include the resolved path so a relink invalidates cached probes,
        // decoded frames, and sequential streams for this renderer instance.
        let asset_key = format!("{}|{}", asset.id, path.display());
        let media = if let Some(media) = self.assets.get(&asset_key) {
            media.clone()
        } else {
            let probe = self.backend.probe(&path)?;
            let media = MediaAsset { path, probe };
            self.assets.insert(asset_key.clone(), media.clone());
            media
        };
        let source_time = clamp_source_time(asset, layer.source_time);
        let cache_key = (asset_key.clone(), source_time);
        if let Some(cached) = self.frame_cache.get(&cache_key) {
            return Ok(cached.clone());
        }
        let target_frame_rate = if media.probe.video.as_ref().is_some_and(|video| video.is_vfr) {
            Some(plan.frame_rate)
        } else {
            None
        };
        let opts = DecodeOpts { target_frame_rate };
        // One sequential cursor per clip: two clips referencing the same asset
        // advance through it independently (e.g. an overlay offset by 400 ms).
        // The asset key includes the resolved path so relinking restarts it.
        let stream_key = format!("{}|{}", layer.clip_id, asset_key);
        let image = match self.stream_frame(&stream_key, &media, source_time, &opts)? {
            Some(image) => image,
            None => {
                let frame = self.backend.decode_frame(&media, source_time, &opts)?;
                FrameImage::new(frame.width, frame.height, frame.data)?
            }
        };
        if self.frame_cache.len() >= FRAME_CACHE_CAPACITY {
            self.frame_cache.clear();
        }
        self.frame_cache.insert(cache_key, image.clone());
        Ok(image)
    }

    /// Try to satisfy one frame request from a persistent sequential decoder
    /// for the asset. Returns `Ok(None)` when the backend cannot stream or the
    /// requested frame cannot be produced sequentially (caller decodes directly).
    fn stream_frame(
        &mut self,
        stream_key: &str,
        media: &MediaAsset,
        source_time: Tick,
        opts: &DecodeOpts,
    ) -> Result<Option<FrameImage>, RenderError> {
        let Some(video) = media.probe.video.as_ref() else {
            return Ok(None);
        };
        let rate = opts
            .target_frame_rate
            .or(video.frame_rate)
            .or(video.avg_frame_rate)
            .unwrap_or(FrameRate::FPS_30);
        let index = rate.ticks_to_frame(source_time);

        let needs_restart = match self.streams.get(stream_key) {
            None => true,
            Some(state) => index < state.next_index || index - state.next_index > MAX_STREAM_SKIP,
        };
        if needs_restart {
            let backend = Arc::clone(&self.backend);
            let Some(mut stream) = backend.open_frame_stream(media, source_time, opts)? else {
                return Ok(None);
            };
            let Some(frame) = stream.next_frame()? else {
                return Ok(None);
            };
            let image = FrameImage::new(frame.width, frame.height, frame.data)?;
            if self.streams.len() >= MAX_STREAMS && !self.streams.contains_key(stream_key) {
                self.streams.clear();
            }
            self.streams.insert(
                stream_key.to_owned(),
                StreamState {
                    stream: Some(stream),
                    next_index: index + 1,
                },
            );
            return Ok(Some(image));
        }

        let state = self
            .streams
            .get_mut(stream_key)
            .expect("stream state exists after restart check");
        while state.next_index <= index {
            let next = match state.stream.as_mut() {
                Some(stream) => stream.next_frame()?,
                None => None,
            };
            match next {
                Some(frame) => {
                    let frame_index = state.next_index;
                    state.next_index += 1;
                    if frame_index == index {
                        let image = FrameImage::new(frame.width, frame.height, frame.data)?;
                        return Ok(Some(image));
                    }
                }
                None => {
                    state.stream = None;
                    // End of source: fall back to per-frame decode (which
                    // clamps to the last frame) so the frame cache fills.
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }

    /// Rasterize a caption directly (used for caption preview/diagnostics).
    pub fn rasterize_caption(
        &mut self,
        caption: &PlanCaption,
        plan: &RenderPlan,
    ) -> Result<FrameImage, CompositorError> {
        let style = style_from_params(plan.width, plan.height, &caption.style)?;
        let texture = self.text.rasterize(
            &caption.text,
            plan.width,
            plan.height,
            &style,
            caption.highlight_word,
        )?;
        Ok((*texture).clone())
    }
}

fn layer_occludes_plan(layer: &PlanLayer, project: &Project, plan: &RenderPlan) -> bool {
    if !layer.transform.is_identity()
        || !layer.crop.is_identity()
        || layer.opacity < 1.0
        || !layer.effects.is_empty()
    {
        return false;
    }
    let Some(asset) = project.asset(&layer.asset_id) else {
        return false;
    };
    // H.264 video frames are always opaque; images may carry alpha.
    asset.kind == chamfer_model::AssetKind::Video
        && asset.width == Some(plan.width)
        && asset.height == Some(plan.height)
}

fn comp_layer(layer: &PlanLayer, image: FrameImage) -> CompLayer {
    CompLayer {
        image,
        transform: layer.transform,
        crop: layer.crop,
        opacity: layer.opacity,
        effects: layer.effects.clone(),
    }
}

fn clamp_source_time(asset: &chamfer_model::Asset, source_time: Tick) -> Tick {
    let source_time = source_time.max(Tick::ZERO);
    if asset.duration <= Tick::ZERO {
        return source_time;
    }
    let frame_ticks = asset
        .frame_rate
        .and_then(|rate| rate.frame_to_ticks(1).ok())
        .unwrap_or_else(|| Tick::from_millis(1).unwrap_or(Tick::ZERO));
    let max_time = asset.duration.saturating_sub(frame_ticks).max(Tick::ZERO);
    source_time.min(max_time)
}

/// Resolve a transition plan for a given time range (helper for tests/tools).
#[must_use]
pub fn transition_plan(op: &PlanOp) -> Option<&PlanTransition> {
    match op {
        PlanOp::Transition(transition) => Some(transition.as_ref()),
        PlanOp::Layer(_) => None,
    }
}
