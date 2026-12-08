//! Отражения в экранном пространстве — значение «SSR» опции «Отражения» (`graphics::Reflections::Ssr`). У оригинала
//! их нет: блестящее отражает только кубическую карту материала (`lerp(color, Cubemap, Reflection)` шаблона CR).
//!
//! После прохода сцены сведённый кадр и его глубина пишутся в историю ([`FORMAT`]: rgb — цвет до яркости и плёнки,
//! a — глубина вдоль взгляда в метрах, небо — [`SKY_DEPTH`]), а за ней — её пирамида ([`MAX_LEVELS`] уровней: клетка 2×2
//! прошлого уровня, rgb — среднее, a — ближайшая глубина). В следующем кадре шейдеры моделей и воды (`ssr_trace` в
//! `globals.wgsl`) ведут луч отражения по экрану истории с камерой, которой она снята (`Globals::prev_*`), клетками
//! пирамиды (Hi-Z): клетку, где всё дальше луча, проходят целиком, у точки — сверяют. Так луч не перескакивает тонкое
//! (листва, столбы) и не теряет поверхность, видную вскользь (потолок тоннеля над водой). Сдвиг камеры за кадр картинку
//! не ломает, подвижное отражается с отставанием на кадр. Мимо истории (за край экрана, за спину камеры) — кубическая
//! карта; луч, ушедший в небо кадра, берёт само небо кадра. Дрожания лучей нет, копить кадры (TAA) не нужно.
//!
//! История — в половину разрешения кадра (проход в полном стоил на 2K ~1 мс видеокарты); без SSR — текстура 1×1,
//! память под кадр не держится.

/// Формат истории: глубине нужна точность больше восьми бит, а цвету — фильтрация выборки.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Глубина неба в истории: дальше любого луча, а `f16` её ещё держит.
pub const SKY_DEPTH: f32 = 60000.0;
/// Уровней пирамиды истории: клетка верхнего — 128×128 точек истории, лучу хватает.
pub const MAX_LEVELS: u32 = 8;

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

fn reflection_color(px: vec2<i32>) -> vec3<f32> {
    // До №447 цвет сцены ограничивал 8-битный UNORM. С плавающей точкой выход за этот диапазон,
    // включая NaN, попадает в отражение и через историю переносится на следующие кадры.
    let color = textureLoad(scene, px, 0).rgb;
    let magnitude = bitcast<vec3<u32>>(color) & vec3<u32>(0x7fffffffu);
    let clean = select(color, vec3<f32>(0.0), magnitude > vec3<u32>(0x7f800000u));
    return clamp(clean, vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // История — в половину кадра: точка истории — середина клетки 2×2 кадра (цвет — среднее четырёх, глубина — одна).
    let px = vec2<i32>(pos.xy) * 2;
    let color = (reflection_color(px) + reflection_color(px + vec2<i32>(1, 0))
        + reflection_color(px + vec2<i32>(0, 1)) + reflection_color(px + vec2<i32>(1, 1))) * 0.25;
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

/// Уровень пирамиды из прошлого: клетка 2×2 (у нечётной стороны последняя клетка берёт и лишний ряд), rgb — среднее,
/// a — ближайшая глубина. Вычислительный шейдер (№197): все уровни — одним проходом, по dispatch на уровень; проход
/// рисования на уровень стоил процессору ~25 мкс открытия и закрытия.
const DOWN_SHADER: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    let dst = vec2<i32>(id.xy);
    if (any(dst >= vec2<i32>(textureDimensions(out)))) {
        return;
    }
    let size = vec2<i32>(textureDimensions(src));
    let last = max(size / 2, vec2<i32>(1)) - 1;
    let lo = dst * 2;
    let hi = min(select(lo + 1, size - 1, dst == last), size - 1);
    var color = vec3<f32>(0.0);
    var near = 1.0e9;
    for (var y = lo.y; y <= hi.y; y = y + 1) {
        for (var x = lo.x; x <= hi.x; x = x + 1) {
            let t = textureLoad(src, vec2<i32>(x, y), 0);
            color = color + t.rgb;
            near = min(near, t.a);
        }
    }
    textureStore(out, dst, vec4<f32>(color / f32((hi.x - lo.x + 1) * (hi.y - lo.y + 1)), near));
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
    /// История для группы 0 кадра (`globals.wgsl`, binding 5) — со всеми уровнями пирамиды.
    pub history: wgpu::TextureView,
    /// Уровни истории по одному: цель прохода и источник следующего уровня.
    levels: Vec<wgpu::TextureView>,
    /// Группы прохода пирамиды: `down_binds[i]` читает `levels[i]` и пишет `levels[i + 1]`.
    down_binds: Vec<wgpu::BindGroup>,
    down_pipeline: wgpu::ComputePipeline,
    down_layout: wgpu::BindGroupLayout,
    size: (u32, u32),
    /// В истории есть кадр того же размера: без него лучи не идут.
    pub valid: bool,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Группа прохода истории и виды кадра и глубины, по которым она собрана.
    bind: Option<(wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup)>,
}

/// История с пирамидой: весь вид (для шейдеров кадра) и уровни по одному.
fn history_texture(device: &wgpu::Device, (width, height): (u32, u32)) -> (wgpu::TextureView, Vec<wgpu::TextureView>) {
    let count = (32 - width.max(height).leading_zeros()).min(MAX_LEVELS);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ssr history"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    });
    let levels = (0..count)
        .map(|level| texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: level, mip_level_count: Some(1), ..Default::default() }))
        .collect();
    (texture.create_view(&Default::default()), levels)
}

fn down_binds(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, levels: &[wgpu::TextureView]) -> Vec<wgpu::BindGroup> {
    levels
        .windows(2)
        .map(|pair| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ssr pyramid"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&pair[0]) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&pair[1]) },
                ],
            })
        })
        .collect()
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
        let down_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssr pyramid"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });
        let down_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("ssr pyramid"), source: wgpu::ShaderSource::Wgsl(DOWN_SHADER.into()) });
        let down_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("ssr pyramid"), bind_group_layouts: &[&down_layout], push_constant_ranges: &[] });
        let down_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ssr pyramid"),
            layout: Some(&down_pl),
            module: &down_module,
            entry_point: Some("cs"),
            compilation_options: Default::default(),
            cache: None,
        });
        let (history, levels) = history_texture(device, (1, 1));
        SsrPass { history, levels, down_binds: Vec::new(), down_pipeline, down_layout, size: (1, 1), valid: false, pipeline, layout, params, bind: None }
    }

    /// История для кадра размером `frame` (в половину его) или 1×1 (`None` — без SSR). `true` — текстура новая: группу 0
    /// кадра пересобрать.
    pub fn ensure(&mut self, device: &wgpu::Device, frame: Option<(u32, u32)>) -> bool {
        let size = frame.map_or((1, 1), |(w, h)| ((w / 2).max(1), (h / 2).max(1)));
        if size == self.size {
            return false;
        }
        self.size = size;
        (self.history, self.levels) = history_texture(device, size);
        self.down_binds = down_binds(device, &self.down_layout, &self.levels);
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
        // Группа — по видам кадра и глубины (№197): они меняются только со сменой размера или MSAA.
        if self.bind.as_ref().is_none_or(|(s, d, _)| s != scene || d != depth) {
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ssr"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(scene) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(depth) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
                ],
            });
            self.bind = Some((scene.clone(), depth.clone(), bind));
        }
        let bind = &self.bind.as_ref().unwrap().2;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ssr history"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.levels[0],
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        // Уровни пирамиды — одним вычислительным проходом: wgpu ставит барьер между dispatch (уровень пишется, потом
        // читается следующим).
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ssr pyramid"), timestamp_writes: None });
        pass.set_pipeline(&self.down_pipeline);
        for (level, bind) in self.down_binds.iter().enumerate() {
            let (w, h) = ((self.size.0 >> (level + 1)).max(1), (self.size.1 >> (level + 1)).max(1));
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        }
        drop(pass);
        self.valid = true;
    }
}
