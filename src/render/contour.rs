//! Обводка цели (`SceneGraph::RenderContouredNodes`): узлы объекта сведений и захваченного ракетами — после всего
//! кадра. Сначала их силуэт без теста глубины (у оригинала — в трафарет, `SingleLayerStencilStart`; здесь — в свою
//! маску R8, у кадра нет трафарета), потом те же узлы, раздутые вершинным шейдером `contour.fx` на долю экрана, — с
//! тестом глубины, цветом обводки и только вне маски. Так видна кайма вокруг силуэта, а сам объект не закрашен.

const SHADER: &str = r#"
struct Contour {
    color: vec4<f32>,
    // x — ширина (`ContourWidth`, доля экрана).
    width: vec4<f32>,
};
@group(1) @binding(0) var mask: texture_2d<f32>;
@group(1) @binding(1) var<uniform> contour: Contour;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
};

@vertex
fn vs_mask(in: VsIn) -> @builtin(position) vec4<f32> {
    let world = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3) * vec4<f32>(in.pos, 1.0);
    return project_position(world.xyz);
}

@fragment
fn fs_mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}

// `contour.fx`, ширина от расстояния не зависит: вершина выносится от центра узла (вчетверо сильнее, чем по нормали) —
// направление этого выноса на экране, умноженное на глубину и ширину, и есть сдвиг.
@vertex
fn vs(in: VsIn) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var n = in.normal;
    if (length(in.pos) > 1e-6) {
        let dir_out = normalize(in.pos);
        if (dot(dir_out, in.normal) > 0.0) {
            n = normalize(dir_out * 4.0 + in.normal);
        }
    }
    let shifted = project_position((model * vec4<f32>(in.pos + n, 1.0)).xyz);
    let pos = project_position((model * vec4<f32>(in.pos, 1.0)).xyz);
    let d = shifted - pos;
    var dir = vec2<f32>(0.0);
    if (length(d) > 0.0) {
        dir = normalize(d).xy * pos.z * contour.width.x;
    }
    return pos + vec4<f32>(dir, 0.0, 0.0);
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    if (textureLoad(mask, vec2<i32>(at.xy), 0).r > 0.5) {
        discard;
    }
    return contour.color;
}
"#;

/// Сколько обводок за кадр: объект сведений и захваченный (`UpdateInfoContour`, `UpdateCapturedContour`).
pub const SLOTS: usize = 2;
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub struct ContourPass {
    pub mask_pipeline: wgpu::RenderPipeline,
    pub outline_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: [wgpu::Buffer; SLOTS],
    /// Маска силуэтов, без сглаживания (её читает выборка одного пикселя).
    pub mask: wgpu::TextureView,
    pub binds: [wgpu::BindGroup; SLOTS],
}

fn mask_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("contour mask"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MASK_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl ContourPass {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        globals_layout: &wgpu::BindGroupLayout,
        buffers: &[wgpu::VertexBufferLayout],
        (width, height): (u32, u32),
        samples: u32,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contour"),
            source: wgpu::ShaderSource::Wgsl(format!("{}\n{}", crate::render::wgsl::GLOBALS, SHADER).into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("contour"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let mask_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("contour mask"), bind_group_layouts: &[globals_layout], push_constant_ranges: &[] });
        let outline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("contour"), bind_group_layouts: &[globals_layout, &layout], push_constant_ranges: &[] });
        // Силуэт — обе стороны граней (у тонких двусторонних деталей лицевая бывает и с изнанки), без глубины.
        let mask_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("contour mask"),
            layout: Some(&mask_layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_mask"), buffers, compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_mask"),
                targets: &[Some(wgpu::ColorTargetState { format: MASK_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        // Кайма: без отсечения граней (`M3DCULL_NONE`), с тестом глубины кадра, глубину не пишет, смешивание по альфе.
        let outline_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("contour"),
            layout: Some(&outline_layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers, compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: super::DEPTH_FORMAT,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
            multiview: None,
            cache: None,
        });
        let params = std::array::from_fn(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("contour"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let mask = mask_texture(device, width, height);
        let binds = Self::binds(device, &layout, &mask, &params);
        Self { mask_pipeline, outline_pipeline, layout, params, mask, binds }
    }

    fn binds(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, mask: &wgpu::TextureView, params: &[wgpu::Buffer; SLOTS]) -> [wgpu::BindGroup; SLOTS] {
        std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("contour"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(mask) },
                    wgpu::BindGroupEntry { binding: 1, resource: params[i].as_entire_binding() },
                ],
            })
        })
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.mask = mask_texture(device, width, height);
        self.binds = Self::binds(device, &self.layout, &self.mask, &self.params);
    }

    /// Цвет (ARGB, как `SetTFactor`) и ширина обводки в ячейке `slot`.
    pub fn set(&self, queue: &wgpu::Queue, slot: usize, argb: u32, width: f32) {
        let c = |shift: u32| ((argb >> shift) & 0xFF) as f32 / 255.0;
        let data = [c(16), c(8), c(0), c(24), width, 0.0, 0.0, 0.0];
        queue.write_buffer(&self.params[slot], 0, bytemuck::cast_slice(&data));
    }
}
