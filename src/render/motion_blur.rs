//! Размытие ближнего окружения при езде. Один кадр, скорость шасси и текущая проекция.
//! Маска по глубине сохраняет видимые выборки подвижных моделей, включая края MSAA.

use super::{bundle, group_commands, wgsl, ModelGpu, DEPTH_FORMAT, MODEL_BUFFERS};
use crate::camera::Camera;
use glam::Vec3;
use std::ops::Range;
use wgpu::*;

pub(super) fn travel(velocity: Vec3) -> Vec3 {
    let horizontal = Vec3::new(velocity.x, 0.0, velocity.z);
    let speed = horizontal.length();
    if !speed.is_finite() || speed <= 2.0 {
        return Vec3::ZERO;
    }
    let t = ((speed - 2.0) / 5.0).min(1.0);
    // Половина выдержки 1/30 с при 100%. Включаем плавно после 7 км/ч.
    horizontal * (t * t * (3.0 - 2.0 * t) / 60.0)
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    travel: [f32; 4],
    depth_scale: f32,
    max_radius: f32,
    _pad: [f32; 2],
}

pub(super) struct MotionBlur {
    pub scene: TextureView,
    mask: TextureView,
    mask_msaa: Option<TextureView>,
    mask_pipelines: [RenderPipeline; 2],
    mask_bundle: bundle::Cache,
    pipeline: RenderPipeline,
    bind: BindGroup,
    params: Buffer,
    samples: u32,
    mask_format: TextureFormat,
}

impl MotionBlur {
    pub fn new(
        device: &Device, format: TextureFormat, size: (u32, u32), samples: u32,
        depth: &TextureView, globals: &BindGroupLayout, material: &BindGroupLayout,
    ) -> Self {
        let color = |format, count| {
            if count > 1 {
                return super::attachment(device, format, size.0, size.1, count);
            }
            device.create_texture(&TextureDescriptor {
                label: Some("размытие при езде"),
                size: Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }).create_view(&Default::default())
        };
        let scene = color(format, 1);
        // R8 экономит пропускную способность. Для негарантированных 2× и 8×
        // берём формат, уже проверенный при отборе поддерживаемых режимов MSAA.
        let mask_format = if matches!(samples, 1 | 4) { TextureFormat::R8Unorm } else { TextureFormat::Rgba8Unorm };
        let mask = color(mask_format, 1);
        let mask_msaa = (samples > 1).then(|| color(mask_format, samples));
        let mask_shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("маска подвижных моделей"),
            source: ShaderSource::Wgsl(format!(
                "{}\n{}\n{}\n@fragment fn fs_motion_mask(in: VsOut) -> @location(0) vec4<f32> {{ return vec4<f32>(1.0); }}",
                wgsl::GLOBALS, wgsl::GRASSPRESS, wgsl::MODEL,
            ).into()),
        });
        let mask_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("маска подвижных моделей"),
            bind_group_layouts: &[globals, material],
            push_constant_ranges: &[],
        });
        let mask_pipelines = [Some(Face::Back), None].map(|cull_mode| device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("маска подвижных моделей"),
            layout: Some(&mask_layout),
            vertex: VertexState { module: &mask_shader, entry_point: Some("vs"), buffers: &MODEL_BUFFERS, compilation_options: Default::default() },
            fragment: Some(FragmentState {
                module: &mask_shader, entry_point: Some("fs_motion_mask"), compilation_options: Default::default(),
                targets: &[Some(ColorTargetState { format: mask_format, blend: None, write_mask: ColorWrites::RED })],
            }),
            primitive: PrimitiveState { front_face: FrontFace::Cw, cull_mode, ..Default::default() },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH_FORMAT, depth_write_enabled: false, depth_compare: CompareFunction::Equal,
                stencil: Default::default(), bias: Default::default(),
            }),
            multisample: MultisampleState { count: samples, ..Default::default() },
            multiview: None,
            cache: None,
        }));
        let layout_entry = |binding, ty| BindGroupLayoutEntry { binding, visibility: ShaderStages::FRAGMENT, ty, count: None };
        let tex = |binding, sample_type, multisampled| {
            layout_entry(binding, BindingType::Texture { sample_type, view_dimension: TextureViewDimension::D2, multisampled })
        };
        let filterable = TextureSampleType::Float { filterable: true };
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("размытие при езде"),
            entries: &[
                tex(0, filterable, false),
                tex(1, TextureSampleType::Depth, samples > 1),
                tex(2, filterable, false),
                layout_entry(3, BindingType::Sampler(SamplerBindingType::Filtering)),
                layout_entry(4, BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
            ],
        });
        let sampler = device.create_sampler(&SamplerDescriptor { mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, ..Default::default() });
        let params = device.create_buffer(&BufferDescriptor {
            label: Some("параметры размытия"),
            size: std::mem::size_of::<Params>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&BindGroupDescriptor {
            label: Some("размытие при езде"),
            layout: &layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&scene) },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(depth) },
                BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&mask) },
                BindGroupEntry { binding: 3, resource: BindingResource::Sampler(&sampler) },
                BindGroupEntry { binding: 4, resource: params.as_entire_binding() },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("размытие при езде"), bind_group_layouts: &[&layout], push_constant_ranges: &[],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("размытие при езде"),
            source: ShaderSource::Wgsl(include_str!("motion_blur.wgsl").replace(
                "DEPTH_TYPE", if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" },
            ).into()),
        });
        let constants = [("KEEP_MSAA".to_owned(), f64::from(u8::from(samples > 1)))].into();
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("размытие при езде"),
            layout: Some(&pipeline_layout),
            vertex: VertexState { module: &shader, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(FragmentState {
                module: &shader, entry_point: Some("fs"),
                compilation_options: PipelineCompilationOptions { constants: &constants, ..Default::default() },
                targets: &[Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: MultisampleState { count: samples, ..Default::default() },
            multiview: None,
            cache: None,
        });
        Self { scene, mask, mask_msaa, mask_pipelines, mask_bundle: Default::default(), pipeline, bind, params, samples, mask_format }
    }

    pub fn capture_mask(
        &mut self, device: &Device, encoder: &mut CommandEncoder, depth: &TextureView,
        globals: &BindGroup, models: &[ModelGpu], visible: &[Vec<Range<u32>>],
    ) {
        let commands = group_commands(self.mask_pipelines.each_ref(), None, None, None, models, visible, None);
        let bundle = self.mask_bundle.prepare(device, "маска подвижных моделей", (Some(self.mask_format), DEPTH_FORMAT, self.samples), globals, commands);
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("маска подвижных моделей"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: self.mask_msaa.as_ref().unwrap_or(&self.mask),
                resolve_target: self.mask_msaa.as_ref().map(|_| &self.mask),
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: if self.samples > 1 { StoreOp::Discard } else { StoreOp::Store },
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(Operations { load: LoadOp::Load, store: StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.execute_bundles(std::iter::once(bundle));
    }

    pub fn draw(
        &self, queue: &Queue, encoder: &mut CommandEncoder, target: &TextureView,
        camera: &Camera, size: (u32, u32), travel: Vec3, power: u32,
    ) {
        let vp = camera.view_proj(size.0 as f32 / size.1 as f32);
        let strength = power as f32 / 100.0;
        let params = Params {
            travel: (vp * (travel * strength).extend(0.0)).to_array(),
            depth_scale: 1.0 - camera.far.recip(),
            max_radius: 10.0 * size.1 as f32 / 1080.0 * strength.sqrt(),
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("размытие при езде"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: Operations {
                    load: if self.samples > 1 { LoadOp::Load } else { LoadOp::Clear(Color::TRANSPARENT) },
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
