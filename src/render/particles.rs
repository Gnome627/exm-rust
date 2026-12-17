//! Проход частиц (`ParticlesServer::RenderNodeSet`): глубина проверяется, но не пишется, отсечения граней нет,
//! смешивание — по системе (`ApplyBlending`). Цвет — `ps_light.fx` (вершинный
//! цвет на текстуру, туманом к чёрному) и `ps_dust.fx` (ещё и освещение солнцем сверху и окружением); варианты без
//! тумана — `ps_nofog_*`.

use super::DEPTH_FORMAT;
use crate::formats::dds;
use crate::particles::{Blend, Frame, Vertex};
use std::collections::HashMap;
use std::path::PathBuf;

const BLENDS: [Blend; 4] = [Blend::Add, Blend::Alpha, Blend::AddSmooth, Blend::AddSigned];

pub struct ParticlePass {
    /// Конвейер для каждого режима смешивания.
    pipelines: Vec<[wgpu::RenderPipeline; 2]>,
    layout: wgpu::BindGroupLayout,
    depth_layout: wgpu::BindGroupLayout,
    depth_bind: Option<wgpu::BindGroup>,
    sampler: wgpu::Sampler,
    white: wgpu::BindGroup,
    textures: HashMap<PathBuf, usize>,
    bindings: Vec<Option<wgpu::BindGroup>>,
    buffers: Vec<Option<(wgpu::Buffer, u64)>>,
    /// Куски последнего кадра.
    draws: Vec<PreparedDraw>,
    source_draws: usize,
    vertex_counts: Vec<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_particle_draws_keep_primitive_order_and_state() {
        let first = PreparedDraw { layer: 0, blend: 1, texture: 2, soft_glow: false, first: 0, count: 6 };
        let source = vec![first,
            PreparedDraw { first: 6, count: 12, ..first },
            PreparedDraw { texture: 3, first: 18, ..first },
            PreparedDraw { soft_glow: true, first: 24, ..first },
            PreparedDraw { layer: 1, first: 0, ..first },
            PreparedDraw { layer: 1, first: 12, ..first },
            PreparedDraw { blend: 0, layer: 1, first: 18, ..first }];
        let expanded = |draws: &[PreparedDraw]| draws.iter().flat_map(|d|
            (d.first..d.first+d.count).map(move |v| (d.layer, d.blend, d.texture, d.soft_glow, v))).collect::<Vec<_>>();
        let mut merged = Vec::new();
        for &draw in &source { push_draw(&mut merged, draw); }
        assert_eq!(expanded(&source), expanded(&merged));
        assert_eq!(merged.len(), source.len()-1);
    }

    /// Один неизменный кадр: прежний общий буфер/команда на кусок против отдельных слоёв и объединения.
    /// Проверяет GPU-смешивание, смену текстур и частичное перекрытие свечения.
    #[test]
    fn layered_particles_match_packed_reference_on_gpu() {
        use wgpu::util::DeviceExt;
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[
            wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
            // Туман частиц (`apply_fog`) читает сетку воздуха (№210) — она есть в группе, но без опции не читается.
            wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            super::super::froxel::layout_entry(),
            // Свет фонарей в воздухе (`air_glow`, №230) — источники и их тени; источников нет, не читаются. Туман частиц
            // считается по вершине (№317) — и привязки видны вершине.
            wgpu::BindGroupLayoutEntry { binding: 4, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison), count: None },
            // Пыль освещена с тенью солнца (№257): каскады, облака и горизонт рельефа — у вершины; теней в кадре нет.
            wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 11, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 12, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 13, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            super::super::terrainshadow::layout_entry(),
            wgpu::BindGroupLayoutEntry { binding: 27, visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
        ].into_iter().chain([1, 10].map(|binding| wgpu::BindGroupLayoutEntry {
            binding, visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        })).chain(super::super::lights::layout_entries().map(|mut e| {
            e.visibility |= wgpu::ShaderStages::VERTEX;
            e
        })).collect::<Vec<_>>() });
        let mut globals: super::super::Globals = bytemuck::Zeroable::zeroed();
        globals.view_proj = glam::Mat4::IDENTITY.to_cols_array_2d();
        globals.clip_origin = [0.0, 0.0, -1.0, 1.0];
        globals.ambient = [1.0; 4];
        globals.params[2] = 100.0;
        globals.params[3] = 200.0;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None,
            contents: bytemuck::bytes_of(&globals), usage: wgpu::BufferUsages::UNIFORM });
        let fog_sampler = device.create_sampler(&Default::default());
        let fog = device.create_texture(&wgpu::TextureDescriptor { label: None,
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
            dimension: wgpu::TextureDimension::D3, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] })
            .create_view(&Default::default());
        let compare = device.create_sampler(&wgpu::SamplerDescriptor { compare: Some(wgpu::CompareFunction::LessEqual), ..Default::default() });
        let storage = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: super::super::lights::LIGHT_FRAME_SIZE as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let texture = |dimension, format, layers| device.create_texture(&wgpu::TextureDescriptor { label: None,
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
            dimension, format, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] })
            .create_view(&wgpu::TextureViewDescriptor { dimension: Some(layers), ..Default::default() });
        let atlas = texture(wgpu::TextureDimension::D2, wgpu::TextureFormat::Depth32Float, wgpu::TextureViewDimension::D2);
        let projectors = texture(wgpu::TextureDimension::D2, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureViewDimension::D2Array);
        let cascades = texture(wgpu::TextureDimension::D2, wgpu::TextureFormat::Depth32Float, wgpu::TextureViewDimension::D2Array);
        let flat = texture(wgpu::TextureDimension::D2, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureViewDimension::D2);
        let vehicle_sky = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: std::mem::size_of::<[super::super::vehicle_sky::Projection; 3]>() as u64,
            usage: wgpu::BufferUsages::UNIFORM, mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&flat) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&fog_sampler) },
                wgpu::BindGroupEntry { binding: 20, resource: wgpu::BindingResource::TextureView(&fog) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&compare) },
                wgpu::BindGroupEntry { binding: 6, resource: storage.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: storage.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&atlas) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&projectors) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&flat) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&cascades) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&flat) },
                wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::TextureView(&flat) },
                wgpu::BindGroupEntry { binding: 13, resource: wgpu::BindingResource::Sampler(&fog_sampler) },
                wgpu::BindGroupEntry { binding: 21, resource: wgpu::BindingResource::TextureView(&flat) },
                wgpu::BindGroupEntry { binding: 27, resource: vehicle_sky.as_entire_binding() },
            ] });
        let mut particles = ParticlePass::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, &layout, 1);
        for (name, color) in [("red", [220, 40, 15, 160]), ("green", [10, 190, 80, 200])] {
            let tex = device.create_texture(&wgpu::TextureDescriptor { label: None,
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
                dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
            queue.write_texture(tex.as_image_copy(), &color, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) }, tex.size());
            particles.textures.insert(PathBuf::from(name), particles.bindings.len());
            particles.bindings.push(Some(ParticlePass::bind(&device, &particles.layout, &particles.sampler, &tex.create_view(&Default::default()))));
        }
        particles.textures.insert(PathBuf::from("missing"), particles.bindings.len());
        particles.bindings.push(None);
        let mut frames = [Frame::default(), Frame::default(), Frame::default()];
        for (layer, frame) in frames.iter_mut().enumerate() {
            for i in 0..8 {
                let first = frame.vertices.len() as u32;
                let x = -0.9 + i as f32 * 0.12;
                let y = -0.9 + layer as f32 * 0.15;
                for [x,y] in [[x,y],[x+0.8,y],[x,y+1.3],[x+0.8,y],[x+0.8,y+1.3],[x,y+1.3]] {
                    frame.vertices.push(Vertex { pos: [x,y,if i%2==0 { 1.2 } else { 1.8 }], color: 0x906080A0,
                        uv: [0.5,0.5], shader: if layer==0 { 4.0 } else if layer==1 { 7.0 } else { 3.0 }, glow_depth: 0.0 });
                }
                frame.draws.push(crate::particles::Draw { texture: match i { 0..=2 => Some(PathBuf::from("red")), 3..=4 => Some(PathBuf::from("green")), 5 => Some(PathBuf::from("missing")), _ => None },
                    blend: if layer<2 { Blend::Alpha } else { BLENDS[i%4] }, soft_glow: false, first, count: 6 });
            }
        }
        // В верхней части кадра глубина 0,5 пересекает два спрайта. У свечения слева есть переход.
        let frame = &mut frames[2];
        for (left, right, glow_depth) in [(-0.5, 0.5, 0.0), (-0.95, -0.55, 0.25)] {
            let first = frame.vertices.len() as u32;
            let corners = [[left, 0.55, 1.2], [right, 0.55, 1.95], [right, 0.95, 1.95], [left, 0.95, 1.2]];
            for i in [0, 1, 2, 2, 3, 0] {
                frame.vertices.push(Vertex { pos: corners[i], color: 0xffff_ffff, uv: [0.5; 2], shader: crate::particles::LENS_SHADER, glow_depth });
            }
            frame.draws.push(crate::particles::Draw { texture: None, blend: Blend::Add, soft_glow: glow_depth > 0.0, first, count: 6 });
        }
        let mut packed = Frame::default();
        for frame in &frames {
            let shift = packed.vertices.len() as u32;
            packed.vertices.extend_from_slice(&frame.vertices);
            packed.draws.extend(frame.draws.iter().cloned().map(|mut d| { d.first += shift; d }));
        }
        let reference = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None,
            contents: bytemuck::cast_slice(&packed.vertices), usage: wgpu::BufferUsages::VERTEX });
        particles.prepare(&device, &queue, &frames.iter().collect::<Vec<_>>());
        let size = wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 };
        let depth_view = device.create_texture(&wgpu::TextureDescriptor { label: None, size,
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] })
            .create_view(&Default::default());
        particles.bind_depth(&device, &depth_view);
        let render = |legacy: bool| {
            let target = device.create_texture(&wgpu::TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1,
                dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
            let view = target.create_view(&Default::default());
            let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 64*256,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &depth_view,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.5), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                    timestamp_writes: None, occlusion_query_set: None });
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.1, g: 0.2, b: 0.3, a: 1.0 }), store: wgpu::StoreOp::Store } })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &depth_view,
                        depth_ops: None, stencil_ops: None }),
                    timestamp_writes: None, occlusion_query_set: None });
                pass.set_bind_group(0, &bind, &[]);
                if legacy {
                    pass.set_vertex_buffer(0, reference.slice(..));
                    for d in &packed.draws {
                        let blend = BLENDS.iter().position(|&b| b==d.blend).unwrap();
                        pass.set_pipeline(&particles.pipelines[blend][usize::from(d.soft_glow)]);
                        if d.soft_glow {
                            pass.set_bind_group(2, particles.depth_bind.as_ref().unwrap(), &[]);
                        }
                        let texture = d.texture.as_ref().and_then(|p| particles.textures.get(p)).and_then(|&i| particles.bindings[i].as_ref()).unwrap_or(&particles.white);
                        pass.set_bind_group(1, texture, &[]);
                        pass.draw(d.first..d.first+d.count, 0..1);
                    }
                } else { particles.draw(&mut pass); }
            }
            encoder.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(64) } }, target.size());
            queue.submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            read.slice(..).map_async(wgpu::MapMode::Read, move |result| { tx.send(result).unwrap(); });
            let _ = device.poll(wgpu::Maintain::Wait);
            rx.recv().unwrap().unwrap();
            let bytes = read.slice(..).get_mapped_range().to_vec();
            bytes
        };
        let legacy = render(true);
        assert!(legacy.chunks_exact(4).collect::<std::collections::HashSet<_>>().len()>3, "проверка должна рисовать перекрывающиеся цветные частицы");
        let layered = render(false);
        assert_eq!(legacy, layered);
        let pixel = |x: usize, y: usize| &layered[y * 256 + x * 4..][..4];
        assert_eq!(pixel(24, 8), [255; 4]);
        let background = pixel(1, 8);
        assert_eq!(pixel(40, 8), background);
        assert_eq!(pixel(4, 8), [255; 4]);
        assert!(pixel(9, 8)[0] > background[0] && pixel(9, 8)[0] < 255);
        assert_eq!(pixel(13, 8), background);
    }
}

/// Путь текстуры разрешён при подготовке; сам проход работает с числовыми ключами.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreparedDraw {
    layer: usize,
    blend: usize,
    texture: usize,
    soft_glow: bool,
    first: u32,
    count: u32,
}

fn push_draw(draws: &mut Vec<PreparedDraw>, draw: PreparedDraw) {
    if let Some(last) = draws.last_mut().filter(|d| d.layer == draw.layer && d.blend == draw.blend
        && d.texture == draw.texture && d.soft_glow == draw.soft_glow && d.first + d.count == draw.first) {
        last.count += draw.count;
    } else {
        draws.push(draw);
    }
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
        let depth_layout = Self::depth_layout(device, samples);
        let pipelines = Self::pipelines(device, format, globals_layout, &layout, &depth_layout, samples);
        let white_view = super::upload_texture(device, queue, &dds::Texture::from_rgba(1, 1, vec![255; 4]));
        let white = Self::bind(device, &layout, &sampler, &white_view);
        ParticlePass { pipelines, layout, depth_layout, depth_bind: None, sampler, white, textures: HashMap::new(), bindings: Vec::new(), buffers: Vec::new(), draws: Vec::new(), source_draws: 0, vertex_counts: Vec::new() }
    }

    /// Конвейеры под другое число выборок сцены (опция «Сглаживание»); кэш текстур остаётся.
    pub fn set_samples(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, globals_layout: &wgpu::BindGroupLayout, samples: u32) {
        self.depth_layout = Self::depth_layout(device, samples);
        self.depth_bind = None;
        self.pipelines = Self::pipelines(device, format, globals_layout, &self.layout, &self.depth_layout, samples);
    }

    fn depth_layout(device: &wgpu::Device, samples: u32) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glow scene depth"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: samples > 1 },
                count: None,
            }],
        })
    }

    pub fn bind_depth(&mut self, device: &wgpu::Device, view: &wgpu::TextureView) {
        self.depth_bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glow scene depth"),
            layout: &self.depth_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }],
        }));
    }

    pub fn has_soft_glows(&self) -> bool {
        self.draws.iter().any(|draw| draw.soft_glow)
    }

    fn pipelines(device: &wgpu::Device, format: wgpu::TextureFormat, globals_layout: &wgpu::BindGroupLayout, layout: &wgpu::BindGroupLayout, depth_layout: &wgpu::BindGroupLayout, samples: u32) -> Vec<[wgpu::RenderPipeline; 2]> {
        let (depth_type, sample_arg, sample_index) = if samples > 1 {
            ("texture_depth_multisampled_2d", ", @builtin(sample_index) sample: u32", "i32(sample)")
        } else {
            ("texture_depth_2d", "", "0")
        };
        let shader = crate::render::wgsl::PARTICLES.replace("GLOW_DEPTH_TYPE", depth_type)
            .replace("GLOW_SAMPLE_ARG", sample_arg).replace("GLOW_SAMPLE_INDEX", sample_index);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particles"),
            source: wgpu::ShaderSource::Wgsl(format!("{}\n{shader}", crate::render::wgsl::GLOBALS).into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("particles"), bind_group_layouts: &[globals_layout, layout], push_constant_ranges: &[] });
        let glow_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("soft glows"), bind_group_layouts: &[globals_layout, layout, depth_layout], push_constant_ranges: &[] });
        let vertex = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4, 2 => Float32x2, 3 => Float32, 4 => Float32],
        };
        let make = |b: Blend, glow: bool| {
            let fragment = match (glow, b == Blend::Alpha) {
                (false, false) => "fs",
                (false, true) => "fs_alpha",
                (true, false) => "fs_glow",
                (true, true) => "fs_glow_alpha",
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("particles"),
                layout: Some(if glow { &glow_pl } else { &pl }),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[vertex.clone()], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: Some(blend_state(b)), write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: false,
                    depth_compare: if glow { wgpu::CompareFunction::Always } else { wgpu::CompareFunction::LessEqual },
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                multiview: None,
                cache: None,
            })
        };
        BLENDS.into_iter().map(|b| [make(b, false), make(b, true)]).collect()
    }

    fn bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particles"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
        })
    }

    /// Слои в прежнем порядке: следы, декали, частицы. Каждый — в свой буфер, без перекладывания
    /// всей истории следов и частиц в один растущий Vec каждый кадр.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frames: &[&Frame]) {
        self.draws.clear();
        self.source_draws = 0;
        self.vertex_counts.clear();
        self.buffers.resize_with(frames.len(), || None);
        for (layer, frame) in frames.iter().enumerate() {
            self.source_draws += frame.draws.len();
            self.vertex_counts.push(frame.vertices.len());
            if frame.vertices.is_empty() { continue; }
            let bytes: &[u8] = bytemuck::cast_slice(&frame.vertices);
            let need = bytes.len() as u64;
            if self.buffers[layer].as_ref().is_none_or(|b| b.1 < need) {
                let size = need.next_power_of_two().max(64 * 1024);
                self.buffers[layer] = Some((device.create_buffer(&wgpu::BufferDescriptor { label: Some("particles layer"), size, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), size));
            }
            queue.write_buffer(&self.buffers[layer].as_ref().unwrap().0, 0, bytes);
            for d in &frame.draws {
                let texture = d.texture.as_ref().map_or(usize::MAX, |p| self.load(device, queue, p));
                push_draw(&mut self.draws, PreparedDraw { layer, blend: BLENDS.iter().position(|&b| b == d.blend).unwrap_or(2),
                    texture, soft_glow: d.soft_glow, first: d.first, count: d.count });
            }
        }
    }

    pub fn diag(&self) -> String {
        format!("геометрия частиц: вершины [следы, декали, эффекты] {:?}, команды {} из {}", self.vertex_counts, self.draws.len(), self.source_draws)
    }

    /// Текстура частиц в кэш (при первой встрече или заранее, на заставке — `Renderer::preload`).
    pub fn load(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &std::path::Path) -> usize {
        if let Some(&index) = self.textures.get(path) {
            return index;
        }
        let bind = match dds::load(path) {
            Ok(t) => Some(Self::bind(device, &self.layout, &self.sampler, &super::upload_texture(device, queue, &t))),
            Err(e) => {
                eprintln!("частицы: {}: {e:#}", path.display());
                None
            }
        };
        let index = self.bindings.len();
        self.bindings.push(bind);
        self.textures.insert(path.to_path_buf(), index);
        index
    }

    /// Декали в окне с моделью (`Renderer::draw_previews`): свой буфер вершин окна, куски — (текстура из
    /// [`load`](Self::load), первая вершина, число), как декали мира — по альфе с проверкой глубины без записи.
    pub fn draw_decals<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, vertices: &'a wgpu::Buffer, draws: &[(usize, u32, u32)]) {
        if draws.is_empty() {
            return;
        }
        let blend = BLENDS.iter().position(|&b| b == Blend::Alpha).unwrap_or(1);
        pass.set_pipeline(&self.pipelines[blend][0]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        for &(texture, first, count) in draws {
            let tex = self.bindings.get(texture).and_then(|t| t.as_ref()).unwrap_or(&self.white);
            pass.set_bind_group(1, tex, &[]);
            pass.draw(first..first + count, 0..1);
        }
    }

    /// Нарисовать куски кадра (глобальные данные — группа 0, уже привязаны).
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.draws.is_empty() {
            return;
        }
        let (mut layer, mut pipeline, mut texture) = (None, None, None);
        for d in &self.draws {
            if layer != Some(d.layer) {
                pass.set_vertex_buffer(0, self.buffers[d.layer].as_ref().unwrap().0.slice(..));
                layer = Some(d.layer);
            }
            let state = (d.blend, d.soft_glow);
            if pipeline != Some(state) {
                pass.set_pipeline(&self.pipelines[d.blend][usize::from(d.soft_glow)]);
                if d.soft_glow {
                    pass.set_bind_group(2, self.depth_bind.as_ref().expect("глубина сцены для свечений"), &[]);
                }
                pipeline = Some(state);
            }
            if texture != Some(d.texture) {
                let tex = self.bindings.get(d.texture).and_then(|t| t.as_ref()).unwrap_or(&self.white);
                pass.set_bind_group(1, tex, &[]);
                texture = Some(d.texture);
            }
            pass.draw(d.first..d.first + d.count, 0..1);
        }
    }
}
