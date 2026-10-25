//! Проход частиц (`ParticlesServer::RenderNodeSet`): глубина проверяется, но не пишется, отсечения граней нет,
//! смешивание — по системе (`ApplyBlending`), у `GlowQuad` глубина не проверяется. Цвет — `ps_light.fx` (вершинный
//! цвет на текстуру, туманом к чёрному) и `ps_dust.fx` (ещё и освещение солнцем сверху и окружением); варианты без
//! тумана — `ps_nofog_*`.

use super::DEPTH_FORMAT;
use crate::formats::dds;
use crate::particles::{Blend, Frame, Vertex};
use std::collections::HashMap;
use std::path::PathBuf;

const BLENDS: [Blend; 4] = [Blend::Add, Blend::Alpha, Blend::AddSmooth, Blend::AddSigned];

pub struct ParticlePass {
    /// Конвейеры: смешивание × (с проверкой глубины, без).
    pipelines: Vec<[wgpu::RenderPipeline; 2]>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::BindGroup,
    textures: HashMap<PathBuf, Option<wgpu::BindGroup>>,
    buffer: Option<(wgpu::Buffer, u64)>,
    /// Куски последнего кадра.
    draws: Vec<crate::particles::Draw>,
}

fn blend_state(b: Blend) -> wgpu::BlendState {
    use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as O};
    let comp = |src, dst| C { src_factor: src, dst_factor: dst, operation: O::Add };
    match b {
        // `BM_1_1`.
        Blend::Add => wgpu::BlendState { color: comp(F::One, F::One), alpha: comp(F::One, F::One) },
        // `BM_ALPHA`.
        Blend::Alpha => wgpu::BlendState::ALPHA_BLENDING,
        // `BM_1_ISCOLOR`: dst · (1 − src) + src.
        Blend::AddSmooth => wgpu::BlendState { color: comp(F::One, F::OneMinusSrc), alpha: comp(F::One, F::OneMinusSrcAlpha) },
        // `BM_SCOLOR_1`: src · src + dst.
        Blend::AddSigned => wgpu::BlendState { color: comp(F::Src, F::One), alpha: comp(F::SrcAlpha, F::One) },
    }
}

impl ParticlePass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, globals_layout: &wgpu::BindGroupLayout, samples: u32) -> ParticlePass {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particles"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        // `TM_WRAP_*` = 3 (зажим к краю), фильтр 2 (линейный).
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("particles"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipelines = Self::pipelines(device, format, globals_layout, &layout, samples);
        let white_view = super::upload_texture(device, queue, &dds::Texture::from_rgba(1, 1, vec![255; 4]));
        let white = Self::bind(device, &layout, &sampler, &white_view);
        ParticlePass { pipelines, layout, sampler, white, textures: HashMap::new(), buffer: None, draws: Vec::new() }
    }

    /// Конвейеры под другое число выборок сцены (опция «Сглаживание»); кэш текстур остаётся.
    pub fn set_samples(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, globals_layout: &wgpu::BindGroupLayout, samples: u32) {
        self.pipelines = Self::pipelines(device, format, globals_layout, &self.layout, samples);
    }

    fn pipelines(device: &wgpu::Device, format: wgpu::TextureFormat, globals_layout: &wgpu::BindGroupLayout, layout: &wgpu::BindGroupLayout, samples: u32) -> Vec<[wgpu::RenderPipeline; 2]> {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particles"),
            source: wgpu::ShaderSource::Wgsl(format!("{}\n{}", include_str!("globals.wgsl"), include_str!("particles.wgsl")).into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("particles"), bind_group_layouts: &[globals_layout, layout], push_constant_ranges: &[] });
        let vertex = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4, 2 => Float32x2, 3 => Float32],
        };
        let make = |b: Blend, depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("particles"),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[vertex.clone()], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(if b == Blend::Alpha { "fs_alpha" } else { "fs" }),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: Some(blend_state(b)), write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: false,
                    depth_compare: if depth { wgpu::CompareFunction::LessEqual } else { wgpu::CompareFunction::Always },
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                multiview: None,
                cache: None,
            })
        };
        BLENDS.iter().map(|&b| [make(b, true), make(b, false)]).collect()
    }

    fn bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particles"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
        })
    }

    /// Вершины кадра — в буфер, текстуры кусков — в кэш.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &Frame) {
        self.draws = frame.draws.clone();
        if frame.vertices.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&frame.vertices);
        let need = bytes.len() as u64;
        if self.buffer.as_ref().is_none_or(|b| b.1 < need) {
            let size = need.next_power_of_two().max(64 * 1024);
            self.buffer = Some((device.create_buffer(&wgpu::BufferDescriptor { label: Some("particles"), size, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), size));
        }
        if let Some((b, _)) = &self.buffer {
            queue.write_buffer(b, 0, bytes);
        }
        for path in frame.draws.iter().filter_map(|d| d.texture.as_ref()) {
            self.load(device, queue, path);
        }
    }

    /// Текстура частиц в кэш (при первой встрече или заранее, на заставке — `Renderer::preload`).
    pub fn load(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &std::path::Path) {
        if self.textures.contains_key(path) {
            return;
        }
        let bind = match crate::perf::disk(crate::perf::Disk::Texture, || dds::load(path)) {
            Ok(t) => Some(Self::bind(device, &self.layout, &self.sampler, &super::upload_texture(device, queue, &t))),
            Err(e) => {
                eprintln!("частицы: {}: {e:#}", path.display());
                None
            }
        };
        self.textures.insert(path.to_path_buf(), bind);
    }

    /// Нарисовать куски кадра (глобальные данные — группа 0, уже привязаны).
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some((buffer, _)) = &self.buffer else { return };
        if self.draws.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, buffer.slice(..));
        for d in &self.draws {
            let b = BLENDS.iter().position(|&x| x == d.blend).unwrap_or(2);
            pass.set_pipeline(&self.pipelines[b][if d.depth { 0 } else { 1 }]);
            let tex = d.texture.as_ref().and_then(|p| self.textures.get(p)).and_then(|t| t.as_ref()).unwrap_or(&self.white);
            pass.set_bind_group(1, tex, &[]);
            pass.draw(d.first..d.first + d.count, 0..1);
        }
    }
}
