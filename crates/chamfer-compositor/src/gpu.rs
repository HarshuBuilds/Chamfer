//! wgpu compositor backend: RGBA16F linear targets, WGSL effect/transition
//! passes, and sRGB output. Mirrors the CPU reference renderer.

use crate::transitions::{kind_code, TransitionSpec};
use crate::{CompositorError, FrameImage, ResolvedEffect, Scene};
use wgpu::util::DeviceExt;

const KIND_LAYER: u32 = 0;
const KIND_BCS: u32 = 1;
const KIND_BLUR_H: u32 = 2;
const KIND_BLUR_V: u32 = 3;
const KIND_SHARPEN: u32 = 4;
const KIND_VIGNETTE: u32 = 5;
const KIND_GRAIN: u32 = 6;
const KIND_LUT: u32 = 7;
const KIND_COMPOSITE: u32 = 8;
const KIND_PRESENT: u32 = 9;
const KIND_TRANSITION: u32 = 10;
const KIND_HUE_SAT: u32 = 11;
const KIND_WHEELS: u32 = 12;
const KIND_TINT: u32 = 13;

const SHADER: &str = r#"
struct Uniforms {
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
    mode: vec4<u32>,
    out_size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var t0: texture_2d<f32>;
@group(0) @binding(2) var t1: texture_2d<f32>;
@group(0) @binding(3) var lut: texture_3d<f32>;
@group(0) @binding(4) var samp: sampler;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(corners[index], 0.0, 1.0);
}

fn srgb_to_linear_c(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn linear_to_srgb_c(c: f32) -> f32 {
    if (c <= 0.0031308) {
        return c * 12.92;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_c(c.r),
        srgb_to_linear_c(c.g),
        srgb_to_linear_c(c.b),
    );
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_c(c.r),
        linear_to_srgb_c(c.g),
        linear_to_srgb_c(c.b),
    );
}

fn smoothstep_c(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn hash_u32(x: u32, y: u32, seed: u32) -> f32 {
    var h: u32 = (x * 0x9E3779B1u) ^ (y * 0x85EBCA77u) ^ (seed * 0xC2B2AE3Du);
    h = h ^ (h >> 15u);
    h = h * 0x2C1B3C6Du;
    h = h ^ (h >> 12u);
    h = h * 0x297A2D39u;
    h = h ^ (h >> 15u);
    return f32(h) / 4294967295.0 * 2.0 - 1.0;
}

fn lut_fetch(n: i32, r: i32, g: i32, b: i32) -> vec3<f32> {
    let rc = clamp(r, 0, n - 1);
    let gc = clamp(g, 0, n - 1);
    let bc = clamp(b, 0, n - 1);
    return textureLoad(lut, vec3<i32>(rc, gc, bc), 0).rgb;
}

fn mix_straight(a: vec4<f32>, b: vec4<f32>, t: f32) -> vec4<f32> {
    let alpha = a.a + (b.a - a.a) * t;
    let premul = a.rgb * a.a * (1.0 - t) + b.rgb * b.a * t;
    let rgb = select(vec3<f32>(0.0), premul / alpha, alpha > 0.000001);
    return vec4<f32>(rgb, alpha);
}

fn over_straight(top: vec4<f32>, bottom: vec4<f32>) -> vec4<f32> {
    let alpha = top.a + bottom.a * (1.0 - top.a);
    let premul = top.rgb * top.a + bottom.rgb * bottom.a * (1.0 - top.a);
    let rgb = select(vec3<f32>(0.0), premul / alpha, alpha > 0.000001);
    return vec4<f32>(rgb, alpha);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let kind = u.mode.x;
    let out_w = u.out_size.x;
    let out_h = u.out_size.y;
    let uvw = pos.xy / vec2<f32>(out_w, out_h);

    if (kind == 0u) {
        let center = vec2<f32>(out_w * 0.5 + u.p0.x, out_h * 0.5 + u.p0.y);
        let anchor = vec2<f32>(u.p1.y * out_w, u.p1.z * out_h);
        let theta = -u.p1.x * 0.017453292519943295;
        let s = sin(theta);
        let c = cos(theta);
        let d = pos.xy - center;
        let rx = c * d.x - s * d.y;
        let ry = s * d.x + c * d.y;
        let base = vec2<f32>(rx / u.p0.z, ry / u.p0.w) + anchor;
        let sp = base / vec2<f32>(out_w, out_h);
        if (sp.x < 0.0 || sp.x > 1.0 || sp.y < 0.0 || sp.y > 1.0) {
            return vec4<f32>(0.0);
        }
        let crop = u.p2;
        let crop_w = max(1.0 - crop.x - crop.z, 0.000001);
        let crop_h = max(1.0 - crop.y - crop.w, 0.000001);
        let src_uv = vec2<f32>(sp.x * crop_w + crop.x, sp.y * crop_h + crop.y);
        let tex = textureSampleLevel(t0, samp, src_uv, 0.0);
        let lin = srgb_to_linear(tex.rgb);
        let alpha = tex.a * u.p1.w;
        return vec4<f32>(lin, alpha);
    }

    if (kind == 1u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        var rgb = src.rgb + vec3<f32>(u.p0.x);
        rgb = (rgb - vec3<f32>(0.5)) * (1.0 + u.p0.y) + vec3<f32>(0.5);
        let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        rgb = mix(vec3<f32>(luma), rgb, u.p0.z);
        return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), src.a);
    }

    if (kind == 2u || kind == 3u) {
        let sigma = u.p0.x;
        if (sigma <= 0.05) {
            return textureSampleLevel(t0, samp, uvw, 0.0);
        }
        let radius = i32(u.p0.y);
        var step = vec2<f32>(1.0 / out_w, 0.0);
        if (kind == 3u) {
            step = vec2<f32>(0.0, 1.0 / out_h);
        }
        var sum = vec4<f32>(0.0);
        var total = 0.0;
        for (var i: i32 = -radius; i <= radius; i = i + 1) {
            let x = f32(i) / sigma;
            let w = exp(-0.5 * x * x);
            sum = sum + textureSampleLevel(t0, samp, uvw + step * f32(i), 0.0) * w;
            total = total + w;
        }
        return sum / total;
    }

    if (kind == 4u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let px = vec2<f32>(1.0 / out_w, 1.0 / out_h);
        var sum = vec4<f32>(0.0);
        var total = 0.0;
        for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
            for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
                let wx = select(1.0, 2.0, dx == 0);
                let wy = select(1.0, 2.0, dy == 0);
                let weight = wx * wy;
                let uv = uvw + vec2<f32>(f32(dx), f32(dy)) * px;
                sum = sum + textureSampleLevel(t0, samp, uv, 0.0) * weight;
                total = total + weight;
            }
        }
        let blurred = sum.rgb / total;
        let rgb = clamp(src.rgb + u.p0.x * (src.rgb - blurred), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(rgb, src.a);
    }

    if (kind == 5u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let dx = uvw.x - 0.5;
        let dy = uvw.y - 0.5;
        let radial = sqrt(dx * dx + dy * dy) * 2.0;
        let start = 1.0 - u.p0.y * 0.9;
        let darken = smoothstep_c(start, 1.45, radial);
        let factor = 1.0 - u.p0.x * darken;
        return vec4<f32>(max(src.rgb * factor, vec3<f32>(0.0)), src.a);
    }

    if (kind == 6u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let px = vec2<u32>(floor(pos.xy));
        let noise = hash_u32(px.x, px.y, u.mode.w) * u.p0.x;
        let rgb = clamp(src.rgb + vec3<f32>(noise), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(rgb, src.a);
    }

    if (kind == 7u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let n = i32(u.p3.x);
        let maxv = f32(n - 1);
        let scaled = clamp(src.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * maxv;
        let low = vec3<i32>(floor(scaled));
        let frac = scaled - vec3<f32>(low);
        let c000 = lut_fetch(n, low.x, low.y, low.z);
        let c100 = lut_fetch(n, low.x + 1, low.y, low.z);
        let c010 = lut_fetch(n, low.x, low.y + 1, low.z);
        let c110 = lut_fetch(n, low.x + 1, low.y + 1, low.z);
        let c001 = lut_fetch(n, low.x, low.y, low.z + 1);
        let c101 = lut_fetch(n, low.x + 1, low.y, low.z + 1);
        let c011 = lut_fetch(n, low.x, low.y + 1, low.z + 1);
        let c111 = lut_fetch(n, low.x + 1, low.y + 1, low.z + 1);
        let x00 = mix(c000, c100, frac.x);
        let x10 = mix(c010, c110, frac.x);
        let x01 = mix(c001, c101, frac.x);
        let x11 = mix(c011, c111, frac.x);
        let y0 = mix(x00, x10, frac.y);
        let y1 = mix(x01, x11, frac.y);
        let rgb = clamp(mix(y0, y1, frac.z), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(rgb, src.a);
    }

    if (kind == 11u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let luma = dot(src.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let saturated = mix(vec3<f32>(luma), src.rgb, u.p0.y);
        let angle = u.p0.x * 0.017453292519943295;
        let c = cos(angle);
        let s = sin(angle);
        let m = mat3x3<f32>(
            vec3<f32>(0.213 + c * 0.787 - s * 0.213, 0.213 - c * 0.213 + s * 0.143, 0.213 - c * 0.213 - s * 0.787),
            vec3<f32>(0.715 - c * 0.715 - s * 0.715, 0.715 + c * 0.285 + s * 0.140, 0.715 - c * 0.715 + s * 0.715),
            vec3<f32>(0.072 - c * 0.072 + s * 0.928, 0.072 - c * 0.072 - s * 0.283, 0.072 + c * 0.928 + s * 0.072),
        );
        let rgb = clamp(m * saturated, vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(rgb, src.a);
    }

    if (kind == 12u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let lift = u.p0.xyz;
        let gamma = max(u.p1.xyz, vec3<f32>(0.1));
        let gain = u.p2.xyz;
        var rgb = src.rgb * gain + lift;
        rgb = pow(max(rgb, vec3<f32>(0.0)), vec3<f32>(1.0) / gamma);
        return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), src.a);
    }

    if (kind == 13u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let factor = vec3<f32>(1.0) + (u.p0.xyz - vec3<f32>(1.0)) * u.p0.w;
        let rgb = clamp(src.rgb * factor, vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(rgb, src.a);
    }

    if (kind == 8u) {
        let prev = textureSampleLevel(t0, samp, uvw, 0.0);
        let layer = textureSampleLevel(t1, samp, uvw, 0.0);
        let alpha = layer.a;
        let rgb = layer.rgb * alpha + prev.rgb * (1.0 - alpha);
        let out_a = alpha + prev.a * (1.0 - alpha);
        return vec4<f32>(rgb, out_a);
    }

    if (kind == 9u) {
        let src = textureSampleLevel(t0, samp, uvw, 0.0);
        let rgb = clamp(src.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(linear_to_srgb(rgb), 1.0);
    }

    if (kind == 10u) {
        let progress = u.p0.x;
        let direction = u.p0.y;
        let zoom = u.p0.z;
        let tk = u.mode.w;
        let inside = uvw.x >= 0.0 && uvw.x <= 1.0 && uvw.y >= 0.0 && uvw.y <= 1.0;

        if (tk == 0u) {
            var from_px = vec4<f32>(0.0);
            var to_px = vec4<f32>(0.0);
            if (inside) {
                let a = textureSampleLevel(t0, samp, uvw, 0.0);
                let b = textureSampleLevel(t1, samp, uvw, 0.0);
                from_px = vec4<f32>(srgb_to_linear(a.rgb), a.a);
                to_px = vec4<f32>(srgb_to_linear(b.rgb), b.a);
            }
            return mix_straight(from_px, to_px, progress);
        }
        if (tk == 1u || tk == 2u) {
            var color = vec4<f32>(0.0, 0.0, 0.0, 1.0);
            if (tk == 2u) {
                color = vec4<f32>(1.0, 1.0, 1.0, 1.0);
            }
            var from_px = vec4<f32>(0.0);
            var to_px = vec4<f32>(0.0);
            if (inside) {
                let a = textureSampleLevel(t0, samp, uvw, 0.0);
                let b = textureSampleLevel(t1, samp, uvw, 0.0);
                from_px = vec4<f32>(srgb_to_linear(a.rgb), a.a);
                to_px = vec4<f32>(srgb_to_linear(b.rgb), b.a);
            }
            if (progress < 0.5) {
                return mix_straight(from_px, color, clamp(progress * 2.0, 0.0, 1.0));
            }
            return mix_straight(color, to_px, clamp((progress - 0.5) * 2.0, 0.0, 1.0));
        }
        if (tk == 3u) {
            var incoming = false;
            if (direction < 0.5) {
                incoming = uvw.x < progress;
            } else if (direction < 1.5) {
                incoming = uvw.x > 1.0 - progress;
            } else if (direction < 2.5) {
                incoming = uvw.y < progress;
            } else {
                incoming = uvw.y > 1.0 - progress;
            }
            let tex = select(textureSampleLevel(t0, samp, uvw, 0.0), textureSampleLevel(t1, samp, uvw, 0.0), incoming);
            return vec4<f32>(srgb_to_linear(tex.rgb), tex.a);
        }
        if (tk == 4u) {
            var to_off = vec2<f32>(0.0);
            var from_off = vec2<f32>(0.0);
            if (direction < 0.5) {
                to_off = vec2<f32>(1.0 - progress, 0.0);
                from_off = vec2<f32>(-progress, 0.0);
            } else if (direction < 1.5) {
                to_off = vec2<f32>(-(1.0 - progress), 0.0);
                from_off = vec2<f32>(progress, 0.0);
            } else if (direction < 2.5) {
                to_off = vec2<f32>(0.0, 1.0 - progress);
                from_off = vec2<f32>(0.0, -progress);
            } else {
                to_off = vec2<f32>(0.0, -(1.0 - progress));
                from_off = vec2<f32>(0.0, progress);
            }
            let uv_to = uvw + to_off;
            let uv_from = uvw + from_off;
            var to_px = vec4<f32>(0.0);
            var from_px = vec4<f32>(0.0);
            if (uv_to.x >= 0.0 && uv_to.x <= 1.0 && uv_to.y >= 0.0 && uv_to.y <= 1.0) {
                let b = textureSampleLevel(t1, samp, uv_to, 0.0);
                to_px = vec4<f32>(srgb_to_linear(b.rgb), b.a);
            }
            if (uv_from.x >= 0.0 && uv_from.x <= 1.0 && uv_from.y >= 0.0 && uv_from.y <= 1.0) {
                let a = textureSampleLevel(t0, samp, uv_from, 0.0);
                from_px = vec4<f32>(srgb_to_linear(a.rgb), a.a);
            }
            return over_straight(to_px, from_px);
        }
        if (tk == 5u) {
            let scale_from = 1.0 + zoom * progress;
            let scale_to = 1.0 + zoom * (1.0 - progress);
            let uv_from = (uvw - vec2<f32>(0.5)) / scale_from + vec2<f32>(0.5);
            let uv_to = (uvw - vec2<f32>(0.5)) / scale_to + vec2<f32>(0.5);
            var from_px = vec4<f32>(0.0);
            var to_px = vec4<f32>(0.0);
            if (uv_from.x >= 0.0 && uv_from.x <= 1.0 && uv_from.y >= 0.0 && uv_from.y <= 1.0) {
                let a = textureSampleLevel(t0, samp, uv_from, 0.0);
                from_px = vec4<f32>(srgb_to_linear(a.rgb), a.a);
            }
            if (uv_to.x >= 0.0 && uv_to.x <= 1.0 && uv_to.y >= 0.0 && uv_to.y <= 1.0) {
                let b = textureSampleLevel(t1, samp, uv_to, 0.0);
                to_px = vec4<f32>(srgb_to_linear(b.rgb), b.a);
            }
            return mix_straight(from_px, to_px, progress);
        }
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    p0: [f32; 4],
    p1: [f32; 4],
    p2: [f32; 4],
    p3: [f32; 4],
    meta: [u32; 4],
    out_size: [f32; 4],
}

impl Uniforms {
    fn new(width: u32, height: u32, kind: u32) -> Self {
        Self {
            meta: [kind, 0, 0, 0],
            out_size: [width as f32, height as f32, 0.0, 0.0],
            ..Self::default()
        }
    }
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("chamfer-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }
}

/// wgpu-backed compositor.
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline_16f: wgpu::RenderPipeline,
    pipeline_8: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    _dummy_3d_texture: wgpu::Texture,
    dummy_2d: Target,
    dummy_3d: wgpu::TextureView,
}

impl GpuRenderer {
    /// Initialize wgpu, preferring hardware and falling back to a software adapter.
    pub fn new() -> Result<Self, CompositorError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let high = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: true,
        };
        let adapter = match pollster::block_on(instance.request_adapter(&high)) {
            Ok(adapter) => adapter,
            Err(first_err) => {
                let fallback = wgpu::RequestAdapterOptions {
                    force_fallback_adapter: true,
                    ..high
                };
                pollster::block_on(instance.request_adapter(&fallback)).map_err(|err| {
                    CompositorError::GpuInit(format!("no GPU adapter: {first_err}; {err}"))
                })?
            }
        };
        let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("chamfer-compositor"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            default_queue: wgpu::QueueDescriptor { label: None },
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|err| CompositorError::GpuInit(err.to_string()))?;

        let error_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("chamfer-compositor-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("chamfer-compositor-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("chamfer-compositor-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });

        let make_pipeline = |format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("chamfer-compositor-pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline_16f = make_pipeline(wgpu::TextureFormat::Rgba16Float);
        let pipeline_8 = make_pipeline(wgpu::TextureFormat::Rgba8Unorm);
        if let Some(err) = pollster::block_on(error_scope.pop()) {
            let info = pollster::block_on(shader.get_compilation_info());
            return Err(CompositorError::GpuInit(format!(
                "pipeline validation failed: {err}; {info:?}"
            )));
        }

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("chamfer-compositor-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let dummy_2d = Target::new(
            &device,
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let dummy_3d_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy-lut"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_3d = dummy_3d_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(Self {
            device,
            queue,
            pipeline_16f,
            pipeline_8,
            layout,
            sampler,
            _dummy_3d_texture: dummy_3d_texture,
            dummy_2d,
            dummy_3d,
        })
    }

    /// Render a scene to an sRGB RGBA8 frame.
    pub fn render(&mut self, scene: &Scene) -> Result<FrameImage, CompositorError> {
        let width = scene.width;
        let height = scene.height;
        let target_usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let mut canvas_front = Target::new(
            &self.device,
            width,
            height,
            wgpu::TextureFormat::Rgba16Float,
            target_usage,
        );
        let mut canvas_back = Target::new(
            &self.device,
            width,
            height,
            wgpu::TextureFormat::Rgba16Float,
            target_usage,
        );

        // Clear the initial canvas with the premultiplied background colour.
        let bg = scene.background;
        {
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear-canvas"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &canvas_front.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: f64::from(bg[0] * bg[3]),
                                g: f64::from(bg[1] * bg[3]),
                                b: f64::from(bg[2] * bg[3]),
                                a: f64::from(bg[3]),
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            }
            self.queue.submit(Some(encoder.finish()));
        }

        for layer in &scene.layers {
            let src_view = self.upload_srgb_image(&layer.image);
            let mut cur = Target::new(
                &self.device,
                width,
                height,
                wgpu::TextureFormat::Rgba16Float,
                target_usage,
            );
            let mut tmp = Target::new(
                &self.device,
                width,
                height,
                wgpu::TextureFormat::Rgba16Float,
                target_usage,
            );
            self.clear_view(&cur.view);

            // Layer transform/crop/opacity pass.
            let mut uniforms = Uniforms::new(width, height, KIND_LAYER);
            uniforms.p0 = [
                layer.transform.translate_x,
                layer.transform.translate_y,
                layer.transform.scale_x,
                layer.transform.scale_y,
            ];
            uniforms.p1 = [
                layer.transform.rotation_degrees,
                layer.transform.anchor_x,
                layer.transform.anchor_y,
                layer.opacity.clamp(0.0, 1.0),
            ];
            let crop = layer.crop.normalized();
            uniforms.p2 = [crop.left, crop.top, crop.right, crop.bottom];
            uniforms.p3 = [
                layer.image.width as f32,
                layer.image.height as f32,
                0.0,
                0.0,
            ];
            self.run_pass(
                false,
                &cur.view,
                &mut uniforms,
                &src_view,
                &self.dummy_2d.view,
                &self.dummy_3d,
            );

            for effect in &layer.effects {
                self.apply_gpu_effect(effect, &mut cur, &mut tmp, width, height);
            }

            // Composite layer over canvas.
            let mut composite = Uniforms::new(width, height, KIND_COMPOSITE);
            self.run_pass(
                false,
                &canvas_back.view,
                &mut composite,
                &canvas_front.view,
                &cur.view,
                &self.dummy_3d,
            );
            std::mem::swap(&mut canvas_front, &mut canvas_back);
        }

        let mut present = Uniforms::new(width, height, KIND_PRESENT);
        let output = Target::new(
            &self.device,
            width,
            height,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        self.run_pass(
            true,
            &output.view,
            &mut present,
            &canvas_front.view,
            &self.dummy_2d.view,
            &self.dummy_3d,
        );
        self.readback(&output.texture, width, height)
    }

    /// Render a transition at `progress` (`0` = from, `1` = to).
    pub fn render_transition(
        &mut self,
        spec: &TransitionSpec,
        progress: f32,
        from: &FrameImage,
        to: &FrameImage,
    ) -> Result<FrameImage, CompositorError> {
        if from.width != to.width || from.height != to.height {
            return Err(CompositorError::InvalidScene(
                "transition inputs must have the same dimensions".into(),
            ));
        }
        let width = from.width;
        let height = from.height;
        let t = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let from_view = self.upload_srgb_image(from);
        let to_view = self.upload_srgb_image(to);
        let temp = Target::new(
            &self.device,
            width,
            height,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        self.clear_view(&temp.view);
        let mut uniforms = Uniforms::new(width, height, KIND_TRANSITION);
        uniforms.p0 = [t, spec.direction.code(), spec.zoom_amount, 0.0];
        uniforms.meta[3] = kind_code(spec.kind);
        self.run_pass(
            false,
            &temp.view,
            &mut uniforms,
            &from_view,
            &to_view,
            &self.dummy_3d,
        );

        let output = Target::new(
            &self.device,
            width,
            height,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let mut present = Uniforms::new(width, height, KIND_PRESENT);
        self.run_pass(
            true,
            &output.view,
            &mut present,
            &temp.view,
            &self.dummy_2d.view,
            &self.dummy_3d,
        );
        self.readback(&output.texture, width, height)
    }

    fn apply_gpu_effect(
        &self,
        effect: &ResolvedEffect,
        cur: &mut Target,
        tmp: &mut Target,
        width: u32,
        height: u32,
    ) {
        match effect {
            ResolvedEffect::BrightnessContrastSaturation {
                brightness,
                contrast,
                saturation,
            } => {
                let mut uniforms = Uniforms::new(width, height, KIND_BCS);
                uniforms.p0 = [*brightness, *contrast, *saturation, 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::Blur { sigma } => {
                if *sigma <= 0.05 {
                    return;
                }
                let radius = ((*sigma * 3.0).ceil() as u32).min(64);
                let mut horizontal = Uniforms::new(width, height, KIND_BLUR_H);
                horizontal.p0 = [*sigma, radius as f32, 0.0, 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut horizontal,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
                let mut vertical = Uniforms::new(width, height, KIND_BLUR_V);
                vertical.p0 = [*sigma, radius as f32, 0.0, 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut vertical,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::Sharpen { amount } => {
                if *amount <= 0.0 {
                    return;
                }
                let mut uniforms = Uniforms::new(width, height, KIND_SHARPEN);
                uniforms.p0 = [*amount, 0.0, 0.0, 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::Vignette { amount, smoothness } => {
                let mut uniforms = Uniforms::new(width, height, KIND_VIGNETTE);
                uniforms.p0 = [*amount, *smoothness, 0.0, 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::Grain { amount, seed } => {
                let mut uniforms = Uniforms::new(width, height, KIND_GRAIN);
                uniforms.p0 = [*amount, 0.0, 0.0, 0.0];
                uniforms.meta[3] = *seed;
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::Lut3D { size, data } => {
                let lut_view = self.upload_lut(*size, data);
                let mut uniforms = Uniforms::new(width, height, KIND_LUT);
                uniforms.p3 = [*size as f32, 0.0, 0.0, 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &lut_view,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::ColorWheels { lift, gamma, gain } => {
                let mut uniforms = Uniforms::new(width, height, KIND_WHEELS);
                uniforms.p0 = [lift[0], lift[1], lift[2], 0.0];
                uniforms.p1 = [gamma[0], gamma[1], gamma[2], 0.0];
                uniforms.p2 = [gain[0], gain[1], gain[2], 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::HueSaturation {
                hue_degrees,
                saturation,
            } => {
                let mut uniforms = Uniforms::new(width, height, KIND_HUE_SAT);
                uniforms.p0 = [*hue_degrees, *saturation, 0.0, 0.0];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
            ResolvedEffect::Tint { color, amount } => {
                let mut uniforms = Uniforms::new(width, height, KIND_TINT);
                uniforms.p0 = [color[0], color[1], color[2], *amount];
                self.run_pass(
                    false,
                    &tmp.view,
                    &mut uniforms,
                    &cur.view,
                    &self.dummy_2d.view,
                    &self.dummy_3d,
                );
                std::mem::swap(cur, tmp);
            }
        }
    }

    fn upload_srgb_image(&self, image: &FrameImage) -> wgpu::TextureView {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("source-image"),
            size: wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &image.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
        );
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn upload_lut(&self, size: u32, data: &[f32]) -> wgpu::TextureView {
        let mut rgba = Vec::with_capacity(data.len() / 3 * 4);
        for chunk in data.as_chunks::<3>().0 {
            rgba.push([chunk[0], chunk[1], chunk[2], 1.0]);
        }
        let bytes = bytemuck::cast_slice(&rgba);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lut3d"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 16),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
        );
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn clear_view(&self, view: &wgpu::TextureView) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        self.queue.submit(Some(encoder.finish()));
    }

    // Render-pass dispatch needs the full pipeline state in one call.
    #[allow(clippy::too_many_arguments)]
    fn run_pass(
        &self,
        output_rgba8: bool,
        target: &wgpu::TextureView,
        uniforms: &mut Uniforms,
        t0: &wgpu::TextureView,
        t1: &wgpu::TextureView,
        lut: &wgpu::TextureView,
    ) {
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("chamfer-uniforms"),
                contents: bytemuck::bytes_of(uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("chamfer-bind-group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(t0),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(t1),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(lut),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let pipeline = if output_rgba8 {
            &self.pipeline_8
        } else {
            &self.pipeline_16f
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("chamfer-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
    }

    fn readback(
        &self,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
    ) -> Result<FrameImage, CompositorError> {
        let unpadded = width * 4;
        let padded = unpadded.div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        {
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            self.queue.submit(Some(encoder.finish()));
        }
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|err| CompositorError::GpuRender(format!("poll failed: {err}")))?;
        match receiver.recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                return Err(CompositorError::GpuRender(format!(
                    "buffer map failed: {err}"
                )))
            }
            Err(err) => {
                return Err(CompositorError::GpuRender(format!(
                    "buffer map callback failed: {err}"
                )))
            }
        }
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        {
            let data = slice
                .get_mapped_range()
                .map_err(|err| CompositorError::GpuRender(format!("mapped range: {err}")))?;
            for row in 0..height as usize {
                let start = row * padded as usize;
                let end = start + unpadded as usize;
                if end <= data.len() {
                    pixels.extend_from_slice(&data[start..end]);
                }
            }
        }
        buffer.unmap();
        FrameImage::new(width, height, pixels)
    }
}
