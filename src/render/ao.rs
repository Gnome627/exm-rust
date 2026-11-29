//! Затенение окружения моделей (№307, пользователь 18.11.2026: объём машин до уровня retruxx — их GTAO, `r_ssgi`).
//! У оригинала его нет.
//!
//! После прохода сцены вычислительный проход по её глубине считает в половину кадра долю неба, видную точке: по
//! [`DIRS`] направлениям экрана ищется самый высокий горизонт в радиусе [`RADIUS`] (горизонты HBAO, синус угла над
//! касательной плоскостью, нормаль — из глубины соседей). Карта ([`FORMAT`]: r — видимость, g — глубина вдоль взгляда)
//! читается моделями в следующем кадре (`ambient_occlusion` в `globals.wgsl`, привязка 23) и гасит только общий свет,
//! как `ambient · a` у retruxx: прямое солнце остаётся солнцу и теням.
//!
//! Условия пользователя (SSAO №159 убран за них): нет мерцания — направления постоянные, без шума и без накопления по
//! кадрам, картинка от кадра к кадру зависит только от глубины; нет тёмных рёбер рельефа — рельеф, дороги и трава
//! карту не читают (рельеф только затеняет: днище и колёса у земли); почти бесплатно — половина кадра, дальше
//! [`FAR`] м проход выходит сразу.
//!
//! Карта снята прошлой камерой. Модель берёт из двух мест: то же место экрана (машина под камерой следования едет
//! вместе с камерой) и место по камере карты (неподвижный мир) — где глубина карты совпала с ожидаемой. Не совпало
//! нигде (открылось за краем, быстрый поворот) — точка без затенения.

/// Формат карты: глубине для сверки нужна точность больше восьми бит; `rgba16float` пишется из вычислительного шейдера.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Во сколько раз карта меньше кадра по стороне: затенение плавное, края держит выборка по глубине у модели.
const SCALE: u32 = 4;
/// Радиус, в котором ищется горизонт, м: щели и выступы машин, контакт колёс и днища с землёй.
const RADIUS: f32 = 1.0;
/// Направлений по экрану и шагов на каждом.
const DIRS: u32 = 6;
const STEPS: u32 = 3;
/// Дальше этого (глубина вдоль взгляда, м) затенения нет: машины там — десяток точек кадра.
pub const FAR: f32 = 80.0;
/// Синус угла над касательной плоскостью, ниже которого горизонт не затеняет: грани низкополигональных моделей,
/// глубина в половину кадра и точность нормали из глубины иначе затеняют саму плоскость.
const BIAS: f32 = 0.25;

// Первый проход: глубина сцены вдоль взгляда в половину кадра — одна выборка многовыборочной глубины на точку, дальше
// AO читает плотную текстуру (по глубине кадра вразброс проход стоил 2,3 мс в 2K).
const LINEAR_SHADER: &str = r#"
@group(0) @binding(0) var depth: DEPTH_TYPE;
@group(0) @binding(1) var lin: texture_storage_2d<r32float, write>;
struct Params {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
    // Луч камеры через левый верхний угол кадра и шаги до правого и нижнего края; луч растянут до глубины 1.
    corner: vec4<f32>,
    across: vec4<f32>,
    down: vec4<f32>,
    // xy — сторона кадра, z — ширина карты, w — точек карты на метр на глубине 1 (радиус в точках карты).
    size: vec4<f32>,
};
@group(0) @binding(2) var<uniform> p: Params;

@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    let dst = vec2<i32>(id.xy);
    if (any(dst >= vec2<i32>(textureDimensions(lin)))) {
        return;
    }
    let px = dst * SCALE;
    let d = textureLoad(depth, px, 0);
    if (d >= 1.0) {
        textureStore(lin, dst, vec4<f32>(SKY));
        return;
    }
    let uv = (vec2<f32>(px) + 0.5) / p.size.xy;
    let w = p.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    textureStore(lin, dst, vec4<f32>(dot(w.xyz / w.w - p.camera.xyz, p.forward.xyz)));
}
"#;

const SHADER: &str = r#"
@group(0) @binding(0) var lin: texture_2d<f32>;
@group(0) @binding(1) var out: texture_storage_2d<rgba16float, write>;
struct Params {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
    corner: vec4<f32>,
    across: vec4<f32>,
    down: vec4<f32>,
    size: vec4<f32>,
};
@group(0) @binding(2) var<uniform> p: Params;

// Точка относительно камеры по точке карты; w — глубина вдоль взгляда (небо — SKY).
fn view_at(px: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(lin));
    let c = clamp(px, vec2<i32>(0), size - 1);
    let d = textureLoad(lin, c, 0).r;
    // Точка карты снята с точки кадра SCALE·c: её середина — c + 0,5/SCALE точки карты.
    let uv = (vec2<f32>(c) + 0.5 / f32(SCALE)) / vec2<f32>(size);
    return vec4<f32>((p.corner.xyz + p.across.xyz * uv.x + p.down.xyz * uv.y) * d, d);
}

@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    let px = vec2<i32>(id.xy);
    if (any(px >= vec2<i32>(textureDimensions(out)))) {
        return;
    }
    let c = view_at(px);
    if (c.w > FAR) {
        textureStore(out, px, vec4<f32>(1.0, c.w, 0.0, 1.0));
        return;
    }
    // Нормаль — по соседям с меньшим перепадом глубины: на краю предмета дальний сосед дал бы нормаль вдоль взгляда.
    let l = view_at(px - vec2<i32>(1, 0)).xyz - c.xyz;
    let r = view_at(px + vec2<i32>(1, 0)).xyz - c.xyz;
    let u = view_at(px - vec2<i32>(0, 1)).xyz - c.xyz;
    let d = view_at(px + vec2<i32>(0, 1)).xyz - c.xyz;
    let dx = select(-l, r, dot(r, r) < dot(l, l));
    let dy = select(-u, d, dot(d, d) < dot(u, u));
    var n = normalize(cross(dx, dy));
    if (dot(n, c.xyz) > 0.0) {
        n = -n;
    }
    // Радиус в точках карты на глубине точки.
    let rpx = clamp(RADIUS * p.size.w / c.w, f32(STEPS), 128.0);
    // Поворот направлений и сдвиг шагов — постоянный узор 4×4 по точке карты (матрица Байера), не по кадрам: второй
    // проход усредняет окно 4×4, и каждая точка собирает все 16 поворотов. При постоянных направлениях сдвиги,
    // округлённые до точек карты, ложились на гранях столбцами.
    let cell = vec2<u32>(px) & vec2<u32>(3u);
    let bayer = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
    let jitter = (bayer[cell.y * 4u + cell.x] + 0.5) / 16.0;
    var occl = 0.0;
    for (var k = 0u; k < DIRS; k = k + 1u) {
        let a = (f32(k) + jitter) * 6.2831853 / f32(DIRS);
        let dir = vec2<f32>(cos(a), sin(a));
        var h = 0.0;
        for (var s = 1u; s <= STEPS; s = s + 1u) {
            let at = px + vec2<i32>(round(dir * rpx * (f32(s) - 0.5 + fract(jitter * 7.0)) / f32(STEPS)));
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
            let falloff = clamp(1.0 - l2 / (RADIUS * RADIUS), 0.0, 1.0);
            h = max(h, (dot(v, n) * inverseSqrt(l2) - BIAS) * falloff);
        }
        occl = occl + h / (1.0 - BIAS);
    }
    textureStore(out, px, vec4<f32>(1.0 - occl / f32(DIRS), c.w, 0.0, 1.0));
}
"#;

// Третий проход: окно 4×4 (все повороты узора) с весом по совпадению глубины — край предмета не размывается на фон.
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
    let tol = c.g * 0.05 + 0.05;
    var sum = 0.0;
    var weight = 0.0;
    for (var y = -1; y <= 2; y = y + 1) {
        for (var x = -1; x <= 2; x = x + 1) {
            let s = textureLoad(raw, clamp(px + vec2<i32>(x, y), vec2<i32>(0), size - 1), 0);
            let w = clamp(1.0 - abs(s.g - c.g) / tol, 0.0, 1.0);
            sum = sum + s.r * w;
            weight = weight + w;
        }
    }
    textureStore(out, px, vec4<f32>(sum / weight, c.g, 0.0, 1.0));
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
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
    /// Камера кадра, с которого снята карта: матрица, место, взгляд. `None` — карты нет.
    pub camera: Option<(glam::Mat4, glam::Vec3, glam::Vec3)>,
    linear: wgpu::ComputePipeline,
    linear_layout: wgpu::BindGroupLayout,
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
        let linear_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ao depth"),
            entries: &[
                entry(0, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: samples > 1 }),
                entry(1, storage(wgpu::TextureFormat::R32Float)),
                entry(2, uniform),
            ],
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ao"),
            entries: &[
                entry(0, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }),
                entry(1, storage(FORMAT)),
                entry(2, uniform),
            ],
        });
        let consts = format!(
            "const SCALE: i32 = {SCALE};\nconst SKY: f32 = {:.1};\nconst FAR: f32 = {FAR:.1};\nconst RADIUS: f32 = {RADIUS:.3};\nconst DIRS: u32 = {DIRS}u;\nconst STEPS: u32 = {STEPS}u;\nconst BIAS: f32 = {BIAS:.3};\n",
            super::ssr::SKY_DEPTH
        );
        let depth_type = if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        let linear = pipeline(device, "ao depth", format!("{consts}{LINEAR_SHADER}").replace("DEPTH_TYPE", depth_type), &linear_layout);
        let blur = pipeline(device, "ao blur", format!("{consts}{BLUR_SHADER}"), &layout);
        let pipeline = pipeline(device, "ao", format!("{consts}{SHADER}"), &layout);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ao"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = texture(device, (1, 1), FORMAT);
        let lin = texture(device, (1, 1), wgpu::TextureFormat::R32Float);
        let raw = texture(device, (1, 1), FORMAT);
        AoPass { view, lin, raw, size: (1, 1), camera: None, linear, linear_layout, pipeline, blur, layout, params, bind: None }
    }

    /// Карта для кадра размером `frame` (в половину его) или 1×1 (`None` — без затенения). `true` — текстура новая:
    /// группу 0 кадра пересобрать.
    pub fn ensure(&mut self, device: &wgpu::Device, frame: Option<(u32, u32)>) -> bool {
        let size = frame.map_or((1, 1), |(w, h)| ((w / SCALE).max(1), (h / SCALE).max(1)));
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

    /// Глубина сцены `depth` (с выборками, как у `new`) кадра размером `frame` с камерой `view_proj`, `camera`, `forward`
    /// — в карту.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView, view_proj: glam::Mat4, camera: glam::Vec3, forward: glam::Vec3, frame: (u32, u32)) {
        if self.size == (1, 1) {
            return;
        }
        let inv = view_proj.inverse();
        // Луч через точку экрана, растянутый до глубины 1 вдоль взгляда.
        let ray = |x: f32, y: f32| {
            let w = inv * glam::Vec4::new(x, y, 1.0, 1.0);
            let v = w.truncate() / w.w - camera;
            v / v.dot(forward)
        };
        let (corner, right, bottom) = (ray(-1.0, 1.0), ray(1.0, 1.0), ray(-1.0, -1.0));
        // Пикселей карты на метр на глубине 1: шаг луча по ширине карты.
        let per_meter = self.size.0 as f32 / (right - corner).length();
        let params = Params {
            inv_view_proj: inv.to_cols_array_2d(),
            camera: camera.extend(1.0).into(),
            forward: forward.extend(0.0).into(),
            corner: corner.extend(0.0).into(),
            across: (right - corner).extend(0.0).into(),
            down: (bottom - corner).extend(0.0).into(),
            size: [frame.0 as f32, frame.1 as f32, self.size.0 as f32, per_meter],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        if self.bind.as_ref().is_none_or(|(d, _)| d != depth) {
            let group = |layout: &wgpu::BindGroupLayout, input: &wgpu::TextureView, output: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ao"),
                    layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(input) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(output) },
                        wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
                    ],
                })
            };
            let groups = [group(&self.linear_layout, depth, &self.lin), group(&self.layout, &self.lin, &self.raw), group(&self.layout, &self.raw, &self.view)];
            self.bind = Some((depth.clone(), groups));
        }
        let [first, second, third] = &self.bind.as_ref().unwrap().1;
        let groups = (self.size.0.div_ceil(8), self.size.1.div_ceil(8));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ao"), timestamp_writes: None });
        pass.set_pipeline(&self.linear);
        pass.set_bind_group(0, first, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, second, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
        pass.set_pipeline(&self.blur);
        pass.set_bind_group(0, third, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
        drop(pass);
        self.camera = Some((view_proj, camera, forward));
    }
}
