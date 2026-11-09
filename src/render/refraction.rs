//! Преломление улучшенной воды (опция «Вода» — «Улучшенная», решение пользователя 02.11.2026). У оригинала его нет:
//! вода — полупрозрачная плоскость поверх дна (`waterTest_ps20`), сквозь неё видно дно без искажения и без толщи.
//!
//! Проход сцены делится надвое: непрозрачное (небо, модели, трава, земля, обрывы, дороги) сводится в кадр, потом этот
//! кадр и его глубина копируются сюда ([`COLOR`] — цвет, [`DEPTH`] — глубина вдоль взгляда в метрах, небо —
//! [`SKY_DEPTH`]), и уже потом рисуется вода — она сама смешивает дно со своим цветом: искажение по нормали волн,
//! поглощение толщей по каналам (красный гаснет первым), пена у предметов в воде, каустики на мелком дне. Глубина —
//! настоящая, до любого предмета под водой, а не только до рельефа.
//!
//! Без улучшенной воды или без воды на карте — текстуры 1×1, память под кадр не держится. Вода не в кадре — проход
//! не делится (`WaterPass::screen_rect`), вода берёт прежнее смешивание альфой.

/// Цвет непрозрачной сцены: кадр 8 бит, фильтруемый — вода берёт его со смещением.
pub const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Глубина вдоль взгляда: `f16` на 500 м даёт шаг 0,25 м — у кромки видно ступенями.
pub const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// Глубина неба: дальше любой воды.
pub const SKY_DEPTH: f32 = 1.0e6;

const SHADER: &str = r#"
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depth: DEPTH_TYPE;
struct Params {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
};
@group(0) @binding(2) var<uniform> p: Params;

struct Out { @location(0) color: vec4<f32>, @location(1) depth: f32 };

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> Out {
    let px = vec2<i32>(pos.xy);
    var o: Out;
    o.color = vec4<f32>(textureLoad(scene, px, 0).rgb, 1.0);
    let d = textureLoad(depth, px, 0);
    if (d >= 1.0) {
        o.depth = SKY;
        return o;
    }
    let size = vec2<f32>(textureDimensions(scene));
    let uv = (vec2<f32>(px) + 0.5) / size;
    let w = p.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    o.depth = dot(w.xyz / w.w - p.camera.xyz, p.forward.xyz);
    return o;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
}

pub struct Refraction {
    pub color: wgpu::TextureView,
    pub depth: wgpu::TextureView,
    size: (u32, u32),
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Группа прохода и виды кадра и глубины, по которым она собрана (№197): меняются только со сменой размера или MSAA.
    bind: std::cell::RefCell<Option<(wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup)>>,
}

fn target(device: &wgpu::Device, format: wgpu::TextureFormat, (width, height): (u32, u32)) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("преломление воды"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl Refraction {
    /// `samples` — выборок у глубины сцены (опция «Сглаживание»), как у `SsrPass::new`.
    pub fn new(device: &wgpu::Device, samples: u32) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("преломление"),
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
            label: Some("преломление"),
            source: wgpu::ShaderSource::Wgsl(
                format!("const SKY: f32 = {SKY_DEPTH:.1};\n{SHADER}")
                    .replace("DEPTH_TYPE", if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" })
                    .into(),
            ),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("преломление"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("преломление"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[
                    Some(wgpu::ColorTargetState { format: COLOR, blend: None, write_mask: wgpu::ColorWrites::ALL }),
                    Some(wgpu::ColorTargetState { format: DEPTH, blend: None, write_mask: wgpu::ColorWrites::ALL }),
                ],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("преломление"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Refraction { color: target(device, COLOR, (1, 1)), depth: target(device, DEPTH, (1, 1)), size: (1, 1), pipeline, layout, params, bind: Default::default() }
    }

    /// Текстуры в размер кадра `frame` или 1×1 (`None` — улучшенной воды нет). `true` — текстуры новые: привязки воды
    /// пересобрать.
    pub fn ensure(&mut self, device: &wgpu::Device, frame: Option<(u32, u32)>) -> bool {
        let size = frame.unwrap_or((1, 1));
        if size == self.size {
            return false;
        }
        self.size = size;
        self.color = target(device, COLOR, size);
        self.depth = target(device, DEPTH, size);
        true
    }

    /// Сведённый кадр непрозрачного `scene` и глубина сцены `depth` (с выборками, как у `new`) — сюда, только в
    /// прямоугольнике `rect`, где видна вода (`WaterPass::screen_rect`); камера — этого кадра.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        inv_view_proj: glam::Mat4,
        camera: glam::Vec3,
        forward: glam::Vec3,
        rect: [u32; 4],
    ) {
        let params = Params { inv_view_proj: inv_view_proj.to_cols_array_2d(), camera: camera.extend(1.0).into(), forward: forward.extend(0.0).into() };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let mut cached = self.bind.borrow_mut();
        if cached.as_ref().is_none_or(|(s, d, _)| s != scene || d != depth) {
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("преломление"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(scene) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(depth) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
                ],
            });
            *cached = Some((scene.clone(), depth.clone(), bind));
        }
        let bind = cached.as_ref().map(|c| c.2.clone()).unwrap();
        drop(cached);
        let attach = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("преломление воды"),
            color_attachments: &[attach(&self.color), attach(&self.depth)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        let [x, y, w, h] = rect;
        let (x, y) = (x.min(self.size.0 - 1), y.min(self.size.1 - 1));
        pass.set_scissor_rect(x, y, w.min(self.size.0 - x), h.min(self.size.1 - y));
        pass.draw(0..3, 0..1);
    }
}
