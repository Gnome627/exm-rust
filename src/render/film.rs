//! Постэффект «старая плёнка» (`PostEffectManager::Render`, переменная `Film`; числа — из `posteffects::Frame`): им
//! оригинал покрывает картинку под меню игры и в городе (`BWFadeIn`) и в конце гибели (`Dead`). Кадр после прохода
//! `post.rs` ложится в свою текстуру, и полноэкранный проход рисует её в цель, как `post_film_vs11`/`post_film_ps11`:
//! сепия (`dp3` яркости с 0,3/0,59/0,11 × цвет сепии, `lrp` с долей сепии) × рамка (`Fr169.dds` — её грузит exe
//! Community Remaster; `Frame.dds` оригинала с чёрными полями по 10% высоты он не берёт; доля рамки `FilmFrameVis`
//! увеличивает её середину) × царапины (`Scrach_dsdt.shader`: кадры `scrach%%.dds` по 15 в секунду) × мерцание
//! (треугольная волна 0,875…1 от `FilmIntensity`), а сверху и снизу — чёрные полосы кадра высотой `letterboxH`
//! (25 из 768 высоты интерфейса), нарисованные в кадр до плёнки.
//!
//! Прокат кадра (`texbem` по `Shift.bmp` 4×4: верхняя половина 0, нижняя — зелёный 255, матрица (1, 0, 0, −1)):
//! кадр берётся на `v + frac(FilmShift)`, а где эта сумма за 1, `texbem` отнимает 1 — кадр уезжает вверх, и снизу
//! выходит его же верх (`Dead`: «соскок» плёнки). Полосы кадра едут вместе с ним.

use crate::formats::dds;
use crate::posteffects::Film;
use std::path::Path;
use std::time::Instant;

/// Высота полосы кадра в долях высоты (`letterboxH` 25 из 768).
const LETTERBOX: f32 = 25.0 / 768.0;
/// Кадров царапин в секунду (`FPS` в описании анимированной текстуры).
const SCRATCH_FPS: f32 = 15.0;

const SHADER: &str = r#"
struct Params {
    sepia: vec4<f32>,
    // x — мерцание, y — полоса кадра (доля высоты), z — `frac(FilmShift)`, w — доля рамки.
    misc: vec4<f32>,
};

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var frame: texture_2d<f32>;
@group(0) @binding(2) var scratch: texture_2d<f32>;
@group(0) @binding(3) var clamp_sampler: sampler;
@group(0) @binding(4) var wrap_sampler: sampler;
@group(0) @binding(5) var<uniform> params: Params;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VsOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VsOut;
    out.clip = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(p.x, 1.0 - p.y);
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // Прокат: `texbem` отнимает 1 там, где `v + frac(сдвига)` за 1.
    let v = fract(in.uv.y + params.misc.z);
    var c = textureSample(scene, clamp_sampler, vec2<f32>(in.uv.x, v)).rgb;
    // Полосы кадра рисуются в сцену до плёнки.
    if (v < params.misc.y || v > 1.0 - params.misc.y) {
        c = vec3<f32>(0.0);
    }
    let lum = dot(c, vec3<f32>(0.3, 0.59, 0.11));
    var r = mix(c, lum * params.sepia.rgb, params.sepia.a);
    r = r * textureSample(frame, clamp_sampler, in.uv * params.misc.w + (1.0 - params.misc.w) * 0.5).rgb;
    r = r * textureSample(scratch, wrap_sampler, in.uv).rgb;
    return vec4<f32>(r * params.misc.x, 1.0);
}
"#;

pub struct FilmPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    clamp: wgpu::Sampler,
    wrap: wgpu::Sampler,
    frame: wgpu::TextureView,
    scratches: Vec<wgpu::TextureView>,
    params: wgpu::Buffer,
    format: wgpu::TextureFormat,
    /// Кадр после прохода постэффектов (`post.rs`).
    pub scene: wgpu::TextureView,
    started: Instant,
}

fn scene_texture(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("film scene"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl FilmPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, root: &Path, width: u32, height: u32) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("film"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let samp = |binding| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("film"),
            entries: &[
                tex(0),
                tex(1),
                tex(2),
                samp(3),
                samp(4),
                wgpu::BindGroupLayoutEntry { binding: 5, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("film"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("film"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })], compilation_options: Default::default() }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let sampler = |mode| device.create_sampler(&wgpu::SamplerDescriptor { address_mode_u: mode, address_mode_v: mode, mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let white = || super::upload_texture(device, queue, &dds::Texture::from_rgba(1, 1, vec![255; 4]));
        let load = |p: &Path| dds::load(p).ok().map(|t| super::upload_texture(device, queue, &t));
        let dir = root.join("data/textures/OldFilm");
        let frame = load(&dir.join("fr169.dds")).or_else(|| load(&dir.join("frame.dds"))).unwrap_or_else(white);
        // Кадры царапин — по образцу `scrach%%.dds` из описания текстуры, по порядку, пока есть.
        let pattern = std::fs::read_to_string(dir.join("scrach_dsdt.shader")).ok().and_then(|t| {
            let start = t.find("name=\"FRAME\">")? + "name=\"FRAME\">".len();
            let end = t[start..].find('<')? + start;
            Some(t[start..end].trim().replace('\\', "/"))
        });
        let mut scratches = Vec::new();
        if let Some(p) = pattern {
            for i in 0..100 {
                let Some(view) = load(&root.join(p.replace("%%", &format!("{i:02}")))) else { break };
                scratches.push(view);
            }
        }
        if scratches.is_empty() {
            scratches.push(white());
        }
        let params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("film"), size: 32, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        FilmPass { pipeline, layout, clamp: sampler(wgpu::AddressMode::ClampToEdge), wrap: sampler(wgpu::AddressMode::Repeat), frame, scratches, params, format, scene: scene_texture(device, format, width, height), started: Instant::now() }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.scene = scene_texture(device, self.format, width, height);
    }

    /// Нарисовать плёнку из кадра `scene` в `target`: плёнка `film`, цвет и доля сепии `sepia`.
    pub fn draw(&self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, film: &Film, sepia: ([f32; 3], f32)) {
        let t = self.started.elapsed().as_secs_f32();
        let (c, a) = sepia;
        let p = [c[0], c[1], c[2], a, film.flicker, LETTERBOX, film.shift.rem_euclid(1.0), film.frame];
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&p));
        let scratch = &self.scratches[(t * SCRATCH_FPS) as usize % self.scratches.len()];
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("film"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&self.scene) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.frame) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(scratch) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.clamp) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.wrap) },
                wgpu::BindGroupEntry { binding: 5, resource: self.params.as_entire_binding() },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("film"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
