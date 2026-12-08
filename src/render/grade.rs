//! Вывод сцены с коррекцией яркости, FXAA (№312) и дизерингом (№447).
//! Дизеринг применяется при квантовании готового кадра. Интерфейс рисуется после этого прохода.

const SHADER: &str = r#"
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
// x — 1/гамма, y — FXAA, z — шаг квантования цвета цели, w — цель кодирует sRGB.
@group(0) @binding(2) var<uniform> params: vec4<f32>;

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

// Сглаживание FXAA (№312, `graphics::Graphics::fxaa`) — FXAA 3.11 Тимоти Лоттеса, пресет «качество 12»: край ищется
// по яркости, точка сдвигается поперёк края на долю до его конца. Цвет кадра — в гамма-пространстве, как ждёт FXAA.
// Яркость — зелёный канал (`FXAA_GREEN_AS_LUMA`): крест 3×3 для раннего выхода — двумя `textureGather` вместо пяти
// выборок (большинство точек выходит на нём).
fn at(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(scene, scene_sampler, uv, 0.0).rgb;
}

fn lum(uv: vec2<f32>) -> f32 {
    return textureSampleLevel(scene, scene_sampler, uv, 0.0).g;
}

const STEPS = array<f32, 12>(1.0, 1.0, 1.0, 1.0, 1.0, 1.5, 2.0, 2.0, 2.0, 2.0, 4.0, 8.0);

fn fxaa(uv: vec2<f32>, px: vec2<f32>) -> vec3<f32> {
    // Сбор четвёрки: x — (лево, низ), y — (право, низ), z — (право, верх), w — (лево, верх); v растёт вниз.
    let a = textureGather(1, scene, scene_sampler, uv - 0.5 * px);
    let b = textureGather(1, scene, scene_sampler, uv + 0.5 * px);
    let m = a.y;
    let n = a.z;
    let w = a.x;
    let e = b.z;
    let s = b.x;
    let lo = min(m, min(min(n, s), min(e, w)));
    let hi = max(m, max(max(n, s), max(e, w)));
    let range = hi - lo;
    if range < max(0.0312, hi * 0.125) {
        return at(uv);
    }
    let nw = a.w;
    let se = b.y;
    let ne = lum(uv + vec2<f32>(px.x, -px.y));
    let sw = lum(uv + vec2<f32>(-px.x, px.y));
    let ns = n + s;
    let we = w + e;
    let west = nw + sw;
    let east = ne + se;
    let north = nw + ne;
    let south = sw + se;
    let edge_h = abs(-2.0 * w + west) + abs(-2.0 * m + ns) * 2.0 + abs(-2.0 * e + east);
    let edge_v = abs(-2.0 * n + north) + abs(-2.0 * m + we) * 2.0 + abs(-2.0 * s + south);
    let horizontal = edge_h >= edge_v;
    // Соседи поперёк края: 1 — сверху (слева), 2 — снизу (справа).
    let l1 = select(w, n, horizontal);
    let l2 = select(e, s, horizontal);
    let g1 = l1 - m;
    let g2 = l2 - m;
    let first = abs(g1) >= abs(g2);
    let grad = 0.25 * max(abs(g1), abs(g2));
    var step = select(px.x, px.y, horizontal);
    var avg = 0.5 * (l2 + m);
    if first {
        step = -step;
        avg = 0.5 * (l1 + m);
    }
    // Вдоль края — в обе стороны, пока перепад яркости не сменится.
    var mid = uv;
    if horizontal {
        mid.y += step * 0.5;
    } else {
        mid.x += step * 0.5;
    }
    let along = select(vec2<f32>(0.0, px.y), vec2<f32>(px.x, 0.0), horizontal);
    var uv1 = mid - along;
    var uv2 = mid + along;
    var end1 = lum(uv1) - avg;
    var end2 = lum(uv2) - avg;
    var done1 = abs(end1) >= grad;
    var done2 = abs(end2) >= grad;
    for (var i = 0u; i < 12u && !(done1 && done2); i++) {
        if !done1 {
            uv1 -= along * STEPS[i];
            end1 = lum(uv1) - avg;
            done1 = abs(end1) >= grad;
        }
        if !done2 {
            uv2 += along * STEPS[i];
            end2 = lum(uv2) - avg;
            done2 = abs(end2) >= grad;
        }
    }
    let d1 = select(uv.y - uv1.y, uv.x - uv1.x, horizontal);
    let d2 = select(uv2.y - uv.y, uv2.x - uv.x, horizontal);
    let near1 = d1 < d2;
    let shift = 0.5 - min(d1, d2) / (d1 + d2);
    // Сдвиг — только если ближний конец края с той же стороны перепада, что и точка.
    let right = (select(end2, end1, near1) < 0.0) != (m < avg);
    var offset = select(0.0, shift, right);
    // Ступени тоньше точки — по средней 3×3.
    let mean = (2.0 * (ns + we) + west + east) / 12.0;
    let sub1 = clamp(abs(mean - m) / range, 0.0, 1.0);
    let sub2 = (-2.0 * sub1 + 3.0) * sub1 * sub1;
    offset = max(offset, sub2 * sub2 * 0.75);
    var out = uv;
    if horizontal {
        out.y += offset * step;
    } else {
        out.x += offset * step;
    }
    return at(out);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    var c: vec3<f32>;
    if params.y > 0.5 {
        let px = 1.0 / vec2<f32>(textureDimensions(scene));
        c = fxaa(in.clip.xy * px, px);
    } else {
        c = textureLoad(scene, vec2<i32>(in.clip.xy), 0).rgb;
    }
    c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    if params.x != 1.0 {
        c = pow(c, vec3<f32>(params.x));
    }
    // Шум градиента Хименеса, общий для RGB и закреплённый за пикселем: ±половина шага цвета.
    let noise = fract(52.9829189 * fract(dot(floor(in.clip.xy), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    var step = vec3<f32>(params.z);
    if params.w > 0.5 {
        // Переводим один кодовый шаг sRGB в линейную величину по производной кривой.
        let slope = select(vec3<f32>(12.92), (1.055 / 2.4) * pow(max(c, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4 - 1.0)), c > vec3<f32>(0.0031308));
        step /= slope;
    }
    return vec4<f32>(c + noise * step, 1.0);
}
"#;

pub struct GradePass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    quantization: [f32; 2],
    /// Кадр сцены (и плёнки), сведённый для прохода.
    pub scene: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

fn scene_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("grade scene"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: super::SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl GradePass {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("grade"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grade"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("grade"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("grade"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })], compilation_options: Default::default() }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        // Кадр того же размера, что цель: в серединах точек линейная выборка — точка в точку; FXAA берёт и между ними.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("grade"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let scene = scene_texture(device, width, height);
        let bind = Self::bind(device, &layout, &scene, &sampler, &params);
        let step = match format {
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            | wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb => 1.0 / 255.0,
            wgpu::TextureFormat::Rgb10a2Unorm => 1.0 / 1023.0,
            _ => 0.0,
        };
        let quantization = [step, format.is_srgb() as u8 as f32];
        GradePass { pipeline, layout, sampler, params, quantization, scene, bind }
    }

    fn bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, scene: &wgpu::TextureView, sampler: &wgpu::Sampler, params: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grade"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(scene) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: params.as_entire_binding() },
            ],
        })
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.scene = scene_texture(device, width, height);
        self.bind = Self::bind(device, &self.layout, &self.scene, &self.sampler, &self.params);
    }

    /// Кадр из `scene` — в `target` с гаммой `gamma`, со сглаживанием FXAA при `fxaa`.
    pub fn draw(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, gamma: f32, fxaa: bool) {
        let inv_gamma = if (gamma - 1.0).abs() > 0.005 || fxaa { 1.0 / gamma } else { 1.0 };
        let [step, srgb] = self.quantization;
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&[inv_gamma, fxaa as u8 as f32, step, srgb]));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grade"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
