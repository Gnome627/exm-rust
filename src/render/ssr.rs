//! Отражения в экранном пространстве — значение «SSR» опции «Отражения» (`graphics::Reflections::Ssr`). У оригинала
//! их нет: блестящее отражает только кубическую карту материала (`lerp(color, Cubemap, Reflection)` шаблона CR).
//!
//! После прохода сцены сведённый кадр и его глубина пишутся в историю ([`FORMAT`]: rgb — цвет до яркости и плёнки,
//! a — глубина вдоль взгляда в метрах, небо — [`SKY_DEPTH`]). В следующем кадре шейдеры моделей и воды
//! (`ssr_trace` в `globals.wgsl`) ведут луч отражения по этой истории с камерой, которой она снята
//! (`Globals::prev_*`): точка луча проецируется её матрицей, так что сдвиг камеры за кадр картинку не ломает, а подвижное
//! отражается с отставанием на кадр. Мимо истории (за край экрана, в небо, за спину камеры) — кубическая карта.
//! Дрожания лучей нет (шаги одни и те же каждый кадр), поэтому копить кадры (TAA) отражениям не нужно.
//!
//! История — в половину разрешения кадра (проход в полном стоил на 2K ~1 мс видеокарты); без SSR — текстура 1×1,
//! память под кадр не держится.

/// Формат истории: глубине нужна точность больше восьми бит, а цвету — фильтрация выборки.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Глубина неба в истории: дальше любого луча, а `f16` её ещё держит.
pub const SKY_DEPTH: f32 = 60000.0;

const SHADER: &str = r#"
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depth: DEPTH_TYPE;
struct Params {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
};
@group(0) @binding(2) var<uniform> p: Params;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // История — в половину кадра: точка истории — середина клетки 2×2 кадра (цвет — среднее четырёх, глубина — одна).
    let px = vec2<i32>(pos.xy) * 2;
    let color = (textureLoad(scene, px, 0).rgb + textureLoad(scene, px + vec2<i32>(1, 0), 0).rgb
        + textureLoad(scene, px + vec2<i32>(0, 1), 0).rgb + textureLoad(scene, px + vec2<i32>(1, 1), 0).rgb) * 0.25;
    let d = textureLoad(depth, px, 0);
    if (d >= 1.0) {
        return vec4<f32>(color, SKY);
    }
    let size = vec2<f32>(textureDimensions(scene));
    let uv = (vec2<f32>(px) + 0.5) / size;
    let w = p.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return vec4<f32>(color, dot(w.xyz / w.w - p.camera.xyz, p.forward.xyz));
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
}

pub struct SsrPass {
    /// История для группы 0 кадра (`globals.wgsl`, binding 5).
    pub history: wgpu::TextureView,
    size: (u32, u32),
    /// В истории есть кадр того же размера: без него лучи не идут.
    pub valid: bool,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
}

fn history_texture(device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("ssr history"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl SsrPass {
    /// `samples` — выборок у глубины сцены (опция «Сглаживание»): с MSAA она читается многовыборочной, без — простой.
    pub fn new(device: &wgpu::Device, samples: u32) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssr"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: samples > 1,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ssr"),
            source: wgpu::ShaderSource::Wgsl(
                format!("const SKY: f32 = {SKY_DEPTH:.1};\n{SHADER}")
                    .replace("DEPTH_TYPE", if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" })
                    .into(),
            ),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("ssr"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssr"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ssr"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        SsrPass { history: history_texture(device, (1, 1)), size: (1, 1), valid: false, pipeline, layout, params }
    }

    /// История для кадра размером `frame` (в половину его) или 1×1 (`None` — без SSR). `true` — текстура новая: группу 0
    /// кадра пересобрать.
    pub fn ensure(&mut self, device: &wgpu::Device, frame: Option<(u32, u32)>) -> bool {
        let size = frame.map_or((1, 1), |(w, h)| ((w / 2).max(1), (h / 2).max(1)));
        if size == self.size {
            return false;
        }
        self.size = size;
        self.history = history_texture(device, size);
        self.valid = false;
        true
    }

    /// Кадр `scene` (сведённый, того же размера) и глубина сцены `depth` (с выборками, как у `new`) — в историю. `inv_view_proj`,
    /// `camera`, `forward` — камера этого кадра.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        inv_view_proj: glam::Mat4,
        camera: glam::Vec3,
        forward: glam::Vec3,
    ) {
        let params = Params { inv_view_proj: inv_view_proj.to_cols_array_2d(), camera: camera.extend(1.0).into(), forward: forward.extend(0.0).into() };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssr"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(scene) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(depth) },
                wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ssr history"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.history,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        self.valid = true;
    }
}
