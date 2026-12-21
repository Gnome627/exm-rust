//! Затенение окружения моделей (№307, пользователь 18.11.2026: объём машин до уровня retruxx — их GTAO, `r_ssgi`).
//! У оригинала его нет.
//!
//! Глубина только непрозрачных моделей до травы и грунта. На уменьшенной карте
//! ищем горизонты над касательной. Пока прошлую карту ещё можно читать, переносим из неё
//! видимость с проверкой глубины. Последний проход ограничивает историю по свежему окружению.
//! Карта читается моделями на следующем кадре. Грунт получает отдельную тень машин.

/// Формат карты: глубине для сверки нужна точность больше восьми бит; `rgba16float` пишется из вычислительного шейдера.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Во сколько раз карта меньше кадра по стороне: затенение плавное, края держит выборка по глубине у модели.
pub fn scale(height: u32) -> u32 {
    // До 1200p берём каждую вторую точку, для 1440p — третью, для 4K — четвёртую.
    height.div_ceil(600).clamp(2, 4)
}

#[test]
fn ao_grid_covers_frame_without_sampling_past_last_pixel() {
    for (height, expected) in [(720, 2), (1080, 2), (1200, 2), (1440, 3), (2160, 4)] {
        assert_eq!(scale(height), expected);
        for width in [1u32, 1365, 1920, 2560, 3840] {
            let last = (width.div_ceil(expected) - 1) * expected;
            assert!(last < width && last + expected >= width);
        }
    }
}
/// Радиус, в котором ищется горизонт на моделях, м: щели и выступы машин.
const RADIUS: f32 = 1.25;
/// Направлений по экрану и шагов на каждом.
const DIRS: u32 = 4;
const STEPS: u32 = 3;
/// Дальше этого (глубина вдоль взгляда, м) затенения нет: машины там — десяток точек кадра.
pub const FAR: f32 = 80.0;
/// Синус угла над касательной плоскостью, ниже которого горизонт не затеняет: грани низкополигональных моделей,
/// уменьшенная карта и точность нормали иначе затеняют саму плоскость.
const BIAS: f32 = 0.17;

// Глубина в метрах сразу при разрыве прохода перед травой.
const MODEL_DEPTH_SHADER: &str = r#"
@group(0) @binding(0) var depth: DEPTH_TYPE;
@group(0) @binding(1) var lin: texture_storage_2d<r32float, write>;
@group(0) @binding(2) var<uniform> projection: vec4<f32>;

@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    let px = vec2<i32>(id.xy);
    if (all(px < vec2<i32>(textureDimensions(lin)))) {
        let d = textureLoad(depth, px * i32(projection.w), 0);
        // z_ndc = A + B/z. Без вычитания мировых координат в километрах.
        let z = projection.y / (d - projection.x);
        textureStore(lin, px, vec4<f32>(select(z, SKY, d >= 1.0)));
    }
}
"#;

const SHADER: &str = r#"
@group(0) @binding(0) var lin: texture_2d<f32>;
@group(0) @binding(1) var out: texture_storage_2d<rgba16float, write>;
struct Params {
    projection: vec4<f32>,
    previous: mat4x4<f32>,
    corner: vec4<f32>,
    across: vec4<f32>,
    down: vec4<f32>,
    size: vec4<f32>,
};
@group(0) @binding(2) var<uniform> p: Params;

@group(0) @binding(3) var history: texture_2d<f32>;

// Точка относительно камеры, w — глубина вдоль взгляда.
fn view_at(px: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(lin));
    let c = clamp(px, vec2<i32>(0), size - 1);
    let d = textureLoad(lin, c, 0).r;
    // Точка карты снята с точки кадра SCALE·c: её середина — c + 0,5/SCALE точки карты.
    let uv = (vec2<f32>(c) * p.projection.w + 0.5) / p.size.xy;
    return vec4<f32>((p.corner.xyz + p.across.xyz * uv.x + p.down.xyz * uv.y) * d, d);
}

// Статика переносится прошлой камерой. Для машины под камерой следования
// дополнительно проверяем ту же точку экрана. Возвращаем сумму и вес.
fn reproject(px: vec2<i32>, c: vec4<f32>) -> vec2<f32> {
    if (p.projection.z == 0.0) { return vec2<f32>(0.0); }
    let q = p.previous * vec4<f32>(c.xyz, 1.0);
    if (q.w <= 0.0) { return vec2<f32>(0.0); }
    let f = ((q.xy / q.w * vec2<f32>(0.5, -0.5) + 0.5) * p.size.xy - 0.5) / p.projection.w;
    let size = vec2<i32>(textureDimensions(history));
    let t = fract(f);
    var acc = vec2<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let o = vec2<i32>(i & 1, i >> 1);
        let at = vec2<i32>(floor(f)) + o;
        if (all(at >= vec2<i32>(0)) && all(at < size)) {
            let s = textureLoad(history, at, 0);
            let b = mix(1.0 - t, t, vec2<f32>(o));
            let w = b.x * b.y * max(0.0, 1.0 - abs(s.g - q.w) / (0.015 * q.w + 0.03));
            acc += vec2<f32>(s.b, 1.0) * w;
        }
    }
    let here = textureLoad(history, px, 0);
    let w = max(0.0, 1.0 - abs(here.g - c.w) / (0.01 * c.w + 0.02));
    return acc + vec2<f32>(here.b, 1.0) * w * (1.0 - acc.y);
}

@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    let px = vec2<i32>(id.xy);
    if (any(px >= vec2<i32>(textureDimensions(out)))) {
        return;
    }
    let c = view_at(px);
    let depth = c.w;
    if (depth > FAR) {
        textureStore(out, px, vec4<f32>(1.0, depth, 0.0, 0.0));
        return;
    }
    // Нормаль — по соседям с меньшим перепадом глубины: на краю предмета дальний сосед дал бы нормаль вдоль взгляда.
    let l = view_at(px - vec2<i32>(1, 0)).xyz - c.xyz;
    let r = view_at(px + vec2<i32>(1, 0)).xyz - c.xyz;
    let u = view_at(px - vec2<i32>(0, 1)).xyz - c.xyz;
    let d = view_at(px + vec2<i32>(0, 1)).xyz - c.xyz;
    // На плоскости берём обе стороны, на силуэте подавляем дальнюю.
    let dx = r / max(dot(r, r), 1e-8) - l / max(dot(l, l), 1e-8);
    let dy = d / max(dot(d, d), 1e-8) - u / max(dot(u, u), 1e-8);
    let normal = cross(dx, dy);
    var n = normal * inverseSqrt(max(dot(normal, normal), 1e-30));
    if (dot(n, c.xyz) > 0.0) {
        n = -n;
    }
    // Радиус в точках карты на глубине точки.
    let rpx = clamp(RADIUS * p.size.w / depth, f32(STEPS), 128.0);
    // Четыре поворота в блоке 2×2. Симметричный фильтр [1,2,1] даёт
    // каждому повороту равную долю, не сдвигая тень в сторону.
    let cell = vec2<u32>(px) & vec2<u32>(1u);
    let phase = cell.x + 2u * cell.y;
    let jitter = array<f32, 4>(0.125, 0.625, 0.875, 0.375)[phase];
    let offset = array<f32, 4>(0.375, 0.875, 0.125, 0.625)[phase];
    var occl = 0.0;
    for (var k = 0u; k < DIRS; k = k + 1u) {
        let a = (f32(k) + jitter) * 6.2831853 / f32(DIRS);
        let dir = vec2<f32>(cos(a), sin(a));
        var h = 0.0;
        for (var s = 1u; s <= STEPS; s = s + 1u) {
            // Больше выборок у стыков, даже если машина близко к камере.
            let step = (f32(s) - 0.75 + 0.7 * offset) / f32(STEPS);
            let at = px + vec2<i32>(round(dir * max(1.0, rpx * step * step)));
            // За краем кадра ничего не известно: прижатая к краю выборка давала ложный горизонт полосой у края.
            if (any(at < vec2<i32>(0)) || any(at >= vec2<i32>(textureDimensions(lin)))) {
                continue;
            }
            let q = view_at(at);
            if (q.w >= SKY) {
                continue;
            }
            let v = q.xyz - c.xyz;
            let l2 = dot(v, v);
            if (l2 < 1.0e-6) {
                continue;
            }
            let falloff = max(0.0, 1.0 - l2 / (RADIUS * RADIUS)) / (1.0 + 2.0 * l2);
            h = max(h, (dot(v, n) * inverseSqrt(l2) - BIAS) * falloff);
        }
        occl = occl + h / (1.0 - BIAS);
    }
    let visibility = max(0.0, 1.0 - 1.18 * occl / f32(DIRS));
    textureStore(out, px, vec4<f32>(visibility, depth, reproject(px, c)));
}
"#;

// Третий проход: окно 3×3 (все повороты узора) с весом по совпадению глубины — край предмета не размывается на фон.
const BLUR_SHADER: &str = r#"
@group(0) @binding(0) var raw: texture_2d<f32>;
@group(0) @binding(1) var out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    let px = vec2<i32>(id.xy);
    let size = vec2<i32>(textureDimensions(out));
    if (any(px >= size)) {
        return;
    }
    let c = textureLoad(raw, px, 0);
    if (c.g > FAR) {
        textureStore(out, px, c);
        return;
    }
    let tol = c.g * 0.012 + 0.025;
    var sum = 0.0;
    var weight = 0.0;
    var square = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let s = textureLoad(raw, clamp(px + vec2<i32>(x, y), vec2<i32>(0), size - 1), 0);
            let spatial = f32((2 - abs(x)) * (2 - abs(y)));
            let w = spatial * max(0.0, 1.0 - abs(s.g - c.g) / tol);
            sum += s.r * w;
            square += s.r * s.r * w;
            weight += w;
        }
    }
    let mean = sum / weight;
    let sigma = sqrt(max(0.0, square / weight - mean * mean));
    // Ограничение следа на открывшейся поверхности и при движении колёс.
    let limit = min(0.12, sigma + 0.01);
    let delta = clamp(c.b / max(c.a, 1e-5) - mean, -limit, limit);
    // Только пара кадров. В b сохраняем свежую оценку до смешивания, без накопления.
    let visibility = mean + 0.5 * c.a * delta;
    textureStore(out, px, vec4<f32>(visibility, c.g, mean, 0.0));
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    projection: [f32; 4],
    previous: [[f32; 4]; 4],
    corner: [f32; 4],
    across: [f32; 4],
    down: [f32; 4],
    size: [f32; 4],
}

pub struct AoPass {
    /// Карта для группы 0 кадра (`globals.wgsl`, привязка 23); без затенения — 1×1.
    pub view: wgpu::TextureView,
    /// Глубина вдоль взгляда (первый проход) и карта до усреднения (второй).
    lin: wgpu::TextureView,
    raw: wgpu::TextureView,
    size: (u32, u32),
    /// Камера кадра, с которого снята карта: матрица и место. `None` — карты нет.
    pub camera: Option<(glam::Mat4, glam::Vec3)>,
    horizon_layout: wgpu::BindGroupLayout,
    capture: wgpu::ComputePipeline,
    capture_layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    blur: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Группы проходов и глубина сцены, по которой собраны: меняются со сменой размера или MSAA.
    bind: Option<(wgpu::TextureView, [wgpu::BindGroup; 3])>,
}

fn texture(device: &wgpu::Device, (width, height): (u32, u32), format: wgpu::TextureFormat) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("ao"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// Место карты в группе 0 кадра.
pub fn layout_entry() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: 23,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

fn entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty, count: None }
}

fn pipeline(device: &wgpu::Device, label: &str, source: String, layout: &wgpu::BindGroupLayout) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[layout], push_constant_ranges: &[] });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(label), layout: Some(&pl), module: &module, entry_point: Some("cs"), compilation_options: Default::default(), cache: None })
}

impl AoPass {
    /// `samples` — выборок у глубины сцены (опция «Сглаживание»): с MSAA она читается многовыборочной.
    pub fn new(device: &wgpu::Device, samples: u32) -> Self {
        let uniform = wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        let storage = |format| wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format, view_dimension: wgpu::TextureViewDimension::D2 };
        let scene_depth = wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: samples > 1 };
        let float_texture = wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false };
        let capture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ao model depth"),
            entries: &[entry(0, scene_depth), entry(1, storage(wgpu::TextureFormat::R32Float)), entry(2, uniform)],
        });
        let horizon_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ao horizons"),
            entries: &[entry(0, float_texture), entry(1, storage(FORMAT)), entry(2, uniform), entry(3, float_texture)],
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ao"),
            entries: &[
                entry(0, float_texture),
                entry(1, storage(FORMAT)),
                entry(2, uniform),
            ],
        });
        let consts = format!(
            "const SKY: f32 = {:.1};\nconst FAR: f32 = {FAR:.1};\nconst RADIUS: f32 = {RADIUS:.3};\nconst DIRS: u32 = {DIRS}u;\nconst STEPS: u32 = {STEPS}u;\nconst BIAS: f32 = {BIAS:.3};\n",
            super::ssr::SKY_DEPTH
        );
        let depth_type = if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        let capture = pipeline(device, "ao model depth", format!("{consts}{MODEL_DEPTH_SHADER}").replace("DEPTH_TYPE", depth_type), &capture_layout);
        let blur = pipeline(device, "ao blur", format!("{consts}{BLUR_SHADER}"), &layout);
        let pipeline = pipeline(device, "ao", format!("{consts}{SHADER}"), &horizon_layout);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ao"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = texture(device, (1, 1), FORMAT);
        let lin = texture(device, (1, 1), wgpu::TextureFormat::R32Float);
        let raw = texture(device, (1, 1), FORMAT);
        AoPass { view, lin, raw, size: (1, 1), camera: None, horizon_layout, capture, capture_layout, pipeline, blur, layout, params, bind: None }
    }

    /// Карта для кадра размером `frame` или 1×1 (`None` — без затенения). `true` — текстура новая:
    /// группу 0 кадра пересобрать.
    pub fn ensure(&mut self, device: &wgpu::Device, frame: Option<(u32, u32)>) -> bool {
        let size = frame.map_or((1, 1), |(w, h)| (w.div_ceil(scale(h)).max(1), h.div_ceil(scale(h)).max(1)));
        if frame.is_none() {
            self.camera = None;
        }
        if size == self.size {
            return false;
        }
        self.size = size;
        self.view = texture(device, size, FORMAT);
        self.lin = texture(device, size, wgpu::TextureFormat::R32Float);
        self.raw = texture(device, size, FORMAT);
        self.bind = None;
        self.camera = None;
        true
    }

    /// Сохраняет выборки глубины после моделей, пока их ещё можно отличить от грунта и травы.
    pub fn capture_models(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        if self.size == (1, 1) {
            return;
        }
        if self.bind.as_ref().is_none_or(|(d, _)| d != depth) {
            let group = |layout: &wgpu::BindGroupLayout, input: &wgpu::TextureView, output: &wgpu::TextureView, count: usize| {
                let entries = [
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(input) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(output) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.view) },
                ];
                device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("ao"), layout, entries: &entries[..count] })
            };
            let groups = [
                group(&self.capture_layout, depth, &self.lin, 3),
                group(&self.horizon_layout, &self.lin, &self.raw, 4),
                group(&self.layout, &self.raw, &self.view, 3),
            ];
            self.bind = Some((depth.clone(), groups));
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ao model depth"), timestamp_writes: None });
        pass.set_pipeline(&self.capture);
        pass.set_bind_group(0, &self.bind.as_ref().unwrap().1[0], &[]);
        pass.dispatch_workgroups(self.size.0.div_ceil(8), self.size.1.div_ceil(8), 1);
    }

    /// Параметры общей очередью до отправки команд, в том числе для capture_models.
    pub fn draw(&mut self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, camera: &crate::camera::Camera, frame: (u32, u32)) {
        let Some((_, [_, second, third])) = &self.bind else {
            return;
        };
        let aspect = frame.0 as f32 / frame.1 as f32;
        let projection = camera.projection(aspect);
        let view_proj = camera.view_proj(aspect);
        let forward = camera.forward();
        let camera = camera.pos;
        // Полуоси экрана на глубине 1. Без обращения матрицы с большим переносом.
        let rows = view_proj.transpose();
        let right = rows.x_axis.truncate() / projection.x_axis.x.powi(2);
        let up = rows.y_axis.truncate() / projection.y_axis.y.powi(2);
        let per_meter = frame.0 as f32 / (2.0 * scale(frame.1) as f32 * right.length());
        let previous = self.camera.map_or(glam::Mat4::ZERO, |(mut vp, pos)| {
            vp.w_axis = vp * (camera - pos).extend(0.0);
            vp
        });
        let params = Params {
            projection: [projection.z_axis.z, projection.w_axis.z, self.camera.is_some() as u8 as f32, scale(frame.1) as f32],
            previous: previous.to_cols_array_2d(),
            corner: (forward - right + up).extend(0.0).into(),
            across: (2.0 * right).extend(0.0).into(),
            down: (-2.0 * up).extend(0.0).into(),
            size: [frame.0 as f32, frame.1 as f32, self.size.0 as f32, per_meter],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let groups = (self.size.0.div_ceil(8), self.size.1.div_ceil(8));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ao"), timestamp_writes: None });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, second, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
        pass.set_pipeline(&self.blur);
        pass.set_bind_group(0, third, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
        drop(pass);
        self.camera = Some((view_proj, camera));
    }
}
