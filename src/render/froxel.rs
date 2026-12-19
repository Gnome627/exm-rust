//! Туман «Ультра» (опция «Качество тумана», №210, №211; решение пользователя 10.11.2026; у оригинала — только линейный туман по глубине).
//!
//! Сетка воздуха по пирамиде камеры (froxel): [`SIZE`] ячеек — по экрану и по глубине, слои глубины растут
//! показательно от [`NEAR`] до дальности отрисовки (`fog.w`). Вычислительные проходы идут после карт теней и до сцены.
//!
//! 1. **Набор** (`inject`) — средняя плотность обоих слоёв «Высокого» на отрезке ячейки (`fog_layers_mean`).
//!    Низовую дымку модулирует шум, который сносит ветер ([`NOISE_SCALE`], [`DRIFT`]). Свет — цвет тумана погоды
//!    и сияние к солнцу (`fog_color_dir`), которое гасят тени рельефа, каскадов и облаков. Пишет `rgb` — цвет воздуха,
//!    `a` — долю света, которую забирает слой. Ореолы источников хранятся отдельно.
//! 2. **Сложение** (`integrate`) — по каждому столбцу от камеры вглубь: в слое `i` — свет воздуха до дальнего края
//!    слоя (`rgb`) и доля, что доходит сквозь него (`a`). Шейдеры читают его одной выборкой (`fog_volume_at` в
//!    `globals.wgsl`, привязка 20 группы 0). Сетку используют модели, земля, вода, трава и частицы.
//! 3. **Источники света** (№407, №463) — отдельные слои. Красный канал держит свет фар до их дальности,
//!    остальные три — ореолы фонарей и штатных прожекторов до конца участка света. При выборке ореола
//!    оба слоя фильтра берутся перед поверхностью, чтобы свет за ней не попадал на передний план.
//!
//! Без шума и теней сложение даёт ровно туман «Объёмный» (тот же интеграл плотности, тот же цвет), поэтому сетка — не
//! другой туман, а тот же с тенью, клочьями и светом в нём. Накопления по кадрам нет (решение пользователя:
//! не переусложнять): шум и слои неподвижны в мире камеры, а резкие лучи между предметами — по-прежнему проход
//! сумеречных лучей (`godrays.rs`), он работает поверх любого тумана. Кадры с другой камерой (зеркало воды, куб
//! окружения, окна моделей) сетки не читают — у них `fog_opts.x` ≤ 1, туман по формуле.

/// Ячеек сетки: по ширине и высоте экрана и слоёв по глубине.
pub const SIZE: (u32, u32, u32) = (160, 90, 64);
/// Сетка ореолов, слои чаще у камеры. Совпадает с AIR_LIGHT_VOLUME_SIZE.
const AIR_LIGHT_SIZE: (u32, u32, u32) = (160, 90, 32);
/// Экранная часть сетки на «Ультра», совпадает с ULTRA_AIR_LIGHT_SIZE.
const ULTRA_AIR_LIGHT_SIZE: (u32, u32) = (96, 54);
const HEADLIGHT_LAYERS: u32 = 16;
/// На куполе нет геометрии, которая меняет длину луча. Для его мягких ореолов достаточно экранной карты.
const SKY_AIR_SIZE: (u32, u32) = (384, 216);
/// Ближний край сетки, м (как `FROXEL_NEAR` в `globals.wgsl`).
pub const NEAR: f32 = 0.5;
/// Размер клочьев шума, м, и сила шума (0 — ровный туман, 1 — от нуля до двойной плотности).
const NOISE_SCALE: f32 = 45.0;
const NOISE_AMOUNT: f32 = 0.7;
/// Снос шума ветром, м/с (по x и z мира).
const DRIFT: [f32; 2] = [1.2, 0.5];

const VOLUME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Данные проходов (`Froxel` в шейдерах).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
    /// x — ближний край, y — дальность отрисовки, z — слоёв, w — часы, с.
    volume: [f32; 4],
    /// xy — снос шума, м/с; z — размер шума, w — сила шума.
    drift: [f32; 4],
}

/// Общее начало обоих шейдеров: данные и слои глубины.
const COMMON: &str = r#"
struct Froxel {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
    volume: vec4<f32>,
    drift: vec4<f32>,
};

// Глубина вдоль взгляда на границе `s` слоёв (дробно): показательно от ближнего края до дальнего.
fn slice_depth(s: f32) -> f32 {
    return fx.volume.x * pow(fx.volume.y / fx.volume.x, s / fx.volume.z);
}

fn cell_uv(xy: vec2<u32>, dims: vec2<u32>) -> vec2<f32> {
    return (vec2<f32>(xy) + 0.5) / vec2<f32>(dims);
}

// Направление из камеры на середину ячейки сетки.
fn cell_dir(uv: vec2<f32>) -> vec3<f32> {
    let p = fx.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.5, 1.0);
    return normalize(p.xyz / p.w - fx.camera.xyz);
}
"#;

const INJECT: &str = r#"
@group(1) @binding(0) var<uniform> fx: Froxel;
@group(1) @binding(1) var scatter_out: texture_storage_3d<rgba16float, write>;

fn hash3(p: vec3<f32>) -> f32 {
    let q = fract(p * 0.1031);
    let r = q + dot(q, q.yzx + 33.33);
    return fract((r.x + r.y) * r.z);
}

// Шум значений: 0…1, среднее 0,5.
fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(mix(hash3(i), hash3(i + vec3<f32>(1.0, 0.0, 0.0)), u.x), mix(hash3(i + vec3<f32>(0.0, 1.0, 0.0)), hash3(i + vec3<f32>(1.0, 1.0, 0.0)), u.x), u.y);
    let b = mix(mix(hash3(i + vec3<f32>(0.0, 0.0, 1.0)), hash3(i + vec3<f32>(1.0, 0.0, 1.0)), u.x), mix(hash3(i + vec3<f32>(0.0, 1.0, 1.0)), hash3(i + vec3<f32>(1.0, 1.0, 1.0)), u.x), u.y);
    return mix(a, b, u.z);
}

// Множитель плотности клочьев: среднее 1.
fn clumps(p: vec3<f32>) -> f32 {
    let t = fx.volume.w;
    let q = (p - vec3<f32>(fx.drift.x, 0.0, fx.drift.y) * t) / fx.drift.z;
    let n = noise3(q) * 0.65 + noise3(q * 2.7 + vec3<f32>(5.2, 1.3, 7.7) + vec3<f32>(0.0, t * 0.02, 0.0)) * 0.35;
    return max(mix(1.0, n * 2.0, fx.drift.w), 0.0);
}

// Солнце в точке воздуха — одна выборка каскада (сравнение и так берёт четыре текселя): воздух мягкий, девять выборок
// `sun_visibility` ему не нужны.
// Воздух в тени гребня (№233) солнцем не светится.
fn air_sun(p: vec3<f32>) -> f32 {
    return min(air_cascade(p), terrain_sun(p));
}

fn air_cascade(p: vec3<f32>) -> f32 {
    let depth = dot(p - g.camera.xyz, g.forward.xyz);
    let end = g.splits[1].z;
    if (depth >= end || g.weather.z < 0.5) {
        return 1.0;
    }
    let index = cascade_at(depth);
    let m = g.shadow_vp[index];
    let c = m * vec4<f32>(p, 1.0);
    let bias = SHADOW_BIAS_TEXELS * g.sun_texel[index / 4][index % 4] * length(vec3<f32>(m[0].z, m[1].z, m[2].z));
    let v = textureSampleCompareLevel(shadow_map, shadow_sampler, vec2<f32>(c.x * 0.5 + 0.5, 0.5 - c.y * 0.5), index, c.z - bias);
    return mix(v, 1.0, smoothstep(end * 0.8, end, depth));
}

@compute @workgroup_size(4, 4, 4)
fn inject(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(scatter_out);
    if (any(id >= dims)) {
        return;
    }
    let dir = cell_dir(cell_uv(id.xy, dims.xy));
    let inv_cos = 1.0 / max(dot(dir, fx.forward.xyz), 0.05);
    let start = select(slice_depth(f32(id.z)), 0.0, id.z == 0u) * inv_cos;
    let end = slice_depth(f32(id.z + 1u)) * inv_cos;
    let p = fx.camera.xyz + dir * ((start + end) * 0.5);
    let eye = fx.camera.y - g.fog_opts.y;
    let a = eye + dir.y * start;
    let b = eye + dir.y * end;
    let at_a = exp(-max(vec2<f32>(a), FOG_FLOOR) * g.fog_layer_shape.zw);
    let layers = fog_layers_mean(a, b, at_a);
    let sigma = dot(layers * vec2<f32>(1.0, clumps(p)), g.fog_layer_eye.zw);
    let optical_depth = sigma * (end - start);
    // У ближайших тонких слоёв вычитание из 1 теряет точность. Храним непрозрачность,
    // чтобы округление fp16 сохраняло вклад каждого слоя.
    var opacity = optical_depth * (1.0 - 0.5 * optical_depth);
    if (optical_depth >= 0.001) {
        opacity = 1.0 - exp(-optical_depth);
    }
    // Свет тумана: его цвет и сияние к солнцу, которое гасят тени предметов и облаков.
    let glow = fog_color_ray(dir, 1.0) - g.fog.rgb;
    var lit = g.fog.rgb;
    if (any(glow != vec3<f32>(0.0))) {
        lit = lit + glow * air_sun(p) * cloud_light(p);
    }
    textureStore(scatter_out, id, vec4<f32>(lit, opacity));
}
"#;

const INTEGRATE: &str = r#"
@group(0) @binding(0) var scatter_in: texture_3d<f32>;
@group(0) @binding(1) var volume_out: texture_storage_3d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn integrate(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= vec2<u32>(FOG_WIDTH, FOG_HEIGHT))) {
        return;
    }
    var light = vec3<f32>(0.0);
    var through = 1.0;
    for (var z = 0u; z < FOG_LAYERS; z = z + 1u) {
        let v = textureLoad(scatter_in, vec3<u32>(id.xy, z), 0);
        let scattered = through * v.a;
        light = light + scattered * v.rgb;
        through = through - scattered;
        textureStore(volume_out, vec3<u32>(id.xy, z), vec4<f32>(light, through));
    }
}
"#;

const AIR_LIGHTS: &str = r#"
@group(1) @binding(0) var<uniform> fx: Froxel;
@group(1) @binding(1) var air_light_out: texture_storage_3d<rgba16float, write>;

@compute @workgroup_size(8, 4, 2)
fn air_lights(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(air_light_out);
    if (any(id >= dims)) {
        return;
    }
    let uv = cell_uv(id.xy, dims.xy);
    let dir = cell_dir(uv);
    let mask = air_light_mask(dir);
    var head = 0.0;
    if (f32(id.z) < HEADLIGHT_LAYERS && g.forward.w > 0.0) {
        let z = f32(id.z) / (HEADLIGHT_LAYERS - 1.0);
        head = air_glow_integral(dir, z * z * g.forward.w, mask & light_frame.air_headlights, uv).a;
    }
    var local = vec3<f32>(0.0);
    if (g.fog_grid.z > 0.5) {
        let z = f32(id.z) / f32(dims.z - 1u);
        local = air_glow_integral(dir, z * z * g.lights.z, mask & ~light_frame.air_headlights, uv).rgb;
    }
    textureStore(air_light_out, id, vec4<f32>(head, local));
}

// Столбцы хранят приращение света между соседними глубинами. У каждой нити
// свой столбец, а у нитей одной группы соседние адреса на одном слое.
var<workgroup> air_columns: array<array<vec4<f32>, 32>, 32>;

fn inject_air_light(lane: u32, i: u32, uv: vec2<f32>, dir: vec3<f32>, weight: f32, phase: f32) {
    let light = light_frame.sources[i];
    let span = air_light_span(light, dir);
    if (span.bounds.x >= span.bounds.y) {
        return;
    }
    let headlight = light.info.y < 0.0;
    let far = select(g.lights.z, g.forward.w, headlight);
    let last = select(AIR_LIGHT_VOLUME_SIZE.z, HEADLIGHT_LAYERS, headlight) - 1.0;
    let h = select(AIR_HALO_POINT, AIR_HALO_SPOT, light.color.w > 0.5);
    let scale = weight * AIR_LIGHT * h * h / span.width;
    let a0 = atan((span.bounds.x - span.center) / span.width);
    let a1 = atan((span.bounds.y - span.center) / span.width);
    let step = (a1 - a0) / f32(AIR_SAMPLES_LOCAL);
    let depth_scale = dot(dir, g.forward.xyz);
    var through = 1.0;
    if (!headlight) {
        let near = clamp(span.center, 0.0, span.bounds.y);
        through = fog_volume_sample(uv, near * depth_scale).a;
    }
    var start = span.bounds.x;
    for (var s = 0u; s < AIR_SAMPLES_LOCAL; s += 1u) {
        let angle = a0 + f32(s) * step;
        let t = span.center + span.width * tan(angle + step * phase);
        let end = select(span.center + span.width * tan(angle + step), span.bounds.y, s + 1u == AIR_SAMPLES_LOCAL);
        var light_at_sample = air_light_scatter(i, span, dir, t);
        if (any(light_at_sample > vec3<f32>(0.0)) && end > start) {
            if (headlight) {
                through = fog_volume_sample(uv, t * depth_scale).a;
            }
            light_at_sample *= scale * through;
            let value = select(vec4<f32>(0.0, light_at_sample), vec4<f32>(light_at_sample.r, 0.0, 0.0, 0.0), headlight);
            let first = min(u32(sqrt(start / far) * last) + 1u, u32(last));
            let final_layer = min(u32(ceil(sqrt(end / far) * last)), u32(last));
            var left = angle;
            for (var z = first; z <= final_layer; z += 1u) {
                let f = f32(z) / last;
                var right = angle + step;
                if (z < final_layer) {
                    right = clamp(atan((f * f * far - span.center) / span.width), left, right);
                }
                air_columns[z][lane] += value * (right - left);
                left = right;
            }
        }
        start = end;
    }
}

fn inject_air_ray(lane: u32, uv: vec2<f32>, sources: vec4<u32>, weight: f32, phase: f32) {
    let dir = cell_dir(uv);
    let mask = air_light_mask(dir) & sources;
    if (any(mask != vec4<u32>(0u))) {
        let words = (u32(g.lights.x) + 31u) / 32u;
        for (var word = 0u; word < words; word += 1u) {
            var bits = mask[word];
            while (bits != 0u) {
                let i = word * 32u + firstTrailingBit(bits);
                bits &= bits - 1u;
                inject_air_light(lane, i, uv, dir, weight, phase);
            }
        }
    }
}

@compute @workgroup_size(8, 4)
fn ultra_air_lights(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let size = vec2<u32>(ULTRA_AIR_LIGHT_SIZE);
    if (any(id.xy >= size)) {
        return;
    }
    let uv = cell_uv(id.xy, size);
    if (g.forward.w > 0.0) {
        inject_air_ray(lane, uv, light_frame.air_headlights, 1.0, 0.5);
    }
    if (g.fog_grid.z > 0.5) {
        // №500. Тень тонкого столба могла погасить целый столбец сетки 96×54.
        // По одной пробе в каждой восьмой доле ячейки по обеим осям.
        // Рисунок фиксирован, у каждого луча своя маска источников и глубина.
        for (var j = 0u; j < 8u; j += 1u) {
            let offset = (vec2<f32>(f32(j), f32((j * 3u + 1u) % 8u)) - 3.5) / 8.0;
            // Перестановка разрядов разносит соседние лучи по глубине внутри каждого из четырёх отрезков.
            let phase = (f32(reverseBits(j) >> 29u) + 0.5) / 8.0;
            inject_air_ray(lane, uv + offset / ULTRA_AIR_LIGHT_SIZE, ~light_frame.air_headlights, 0.125, phase);
        }
    }
    let layers = select(u32(HEADLIGHT_LAYERS), u32(AIR_LIGHT_VOLUME_SIZE.z), g.fog_grid.z > 0.5);
    var sum = vec4<f32>(0.0);
    for (var z = 0u; z < layers; z += 1u) {
        sum += air_columns[z][lane];
        textureStore(air_light_out, vec3<u32>(id.xy, z), sum);
    }
}
"#;

const SKY_AIR: &str = r#"
@group(1) @binding(0) var<uniform> fx: Froxel;
@group(1) @binding(1) var sky_air_out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn sky_air(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(sky_air_out);
    if (any(id.xy >= size)) {
        return;
    }
    let dir = cell_dir(cell_uv(id.xy, size));
    textureStore(sky_air_out, id.xy, vec4<f32>(air_glow_sky(dir), 0.0));
}
"#;

fn integrate_source() -> String {
    format!("const FOG_WIDTH = {}u; const FOG_HEIGHT = {}u; const FOG_LAYERS = {}u;\n{INTEGRATE}", SIZE.0, SIZE.1, SIZE.2)
}

fn volume_extent(size: (u32, u32, u32)) -> wgpu::Extent3d {
    wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: size.2 }
}

fn volume_texture(device: &wgpu::Device, label: &str, size: (u32, u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: volume_extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format,
            usage,
            view_formats: &[],
        })
}

fn params_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn storage_entry(binding: u32, view_dimension: wgpu::TextureViewDimension) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: VOLUME_FORMAT, view_dimension },
        count: None,
    }
}

/// Привязка 20 группы 0 — сетка для шейдеров (вершинный читает её у травы).
pub fn layout_entry() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: 20,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D3, multisampled: false },
        count: None,
    }
}

pub struct Froxel {
    /// Сетка сейчас в полный размер (опция включена), иначе 1×1×1 — память не держится.
    on: bool,
    scatter: wgpu::TextureView,
    volume: wgpu::Texture,
    volume_view: wgpu::TextureView,
    air_lights: Option<wgpu::Texture>,
    inject: wgpu::ComputePipeline,
    integrate: wgpu::ComputePipeline,
    inject_layout: wgpu::BindGroupLayout,
    integrate_layout: wgpu::BindGroupLayout,
    air_light_pass: wgpu::ComputePipeline,
    ultra_air_light_pass: wgpu::ComputePipeline,
    air_light_layout: wgpu::BindGroupLayout,
    sky_air: wgpu::TextureView,
    sky_air_pass: wgpu::ComputePipeline,
    sky_air_bind: wgpu::BindGroup,
    params: wgpu::Buffer,
    /// Группы проходов под нынешние текстуры.
    binds: Option<(wgpu::BindGroup, wgpu::BindGroup)>,
    air_light_bind: Option<wgpu::BindGroup>,
}

impl Froxel {
    /// `globals_layout` — группа 0 кадра (видна и вычислительным шейдерам).
    pub fn new(device: &wgpu::Device, globals_layout: &wgpu::BindGroupLayout) -> Self {
        let inject_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("froxel inject"),
            entries: &[params_entry(0), storage_entry(1, wgpu::TextureViewDimension::D3)],
        });
        let integrate_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("froxel integrate"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D3, multisampled: false },
                    count: None,
                },
                storage_entry(1, wgpu::TextureViewDimension::D3),
            ],
        });
        let pipeline = |label: &str, source: String, entry: &str, layouts: &[&wgpu::BindGroupLayout]| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: layouts, push_constant_ranges: &[] });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let inject = pipeline("froxel inject", format!("{}\n{INJECT}{COMMON}", crate::render::wgsl::GLOBALS), "inject", &[globals_layout, &inject_layout]);
        let integrate = pipeline("froxel integrate", integrate_source(), "integrate", &[&integrate_layout]);
        let air_light_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("air light volume output"),
            entries: &[params_entry(0), storage_entry(1, wgpu::TextureViewDimension::D3)],
        });
        let air_light_pass = pipeline("air light volume", format!("{}\n{AIR_LIGHTS}{COMMON}", crate::render::wgsl::GLOBALS),
            "air_lights", &[globals_layout, &air_light_layout]);
        let ultra_air_light_pass = pipeline("ultra air light volume", format!("{}\n{AIR_LIGHTS}{COMMON}", crate::render::wgsl::GLOBALS),
            "ultra_air_lights", &[globals_layout, &air_light_layout]);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("froxel"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sky_air = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sky air"),
            size: volume_extent((SKY_AIR_SIZE.0, SKY_AIR_SIZE.1, 1)),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: VOLUME_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }).create_view(&Default::default());
        let sky_air_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky air output"),
            entries: &[params_entry(0), storage_entry(1, wgpu::TextureViewDimension::D2)],
        });
        let sky_air_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky air output"),
            layout: &sky_air_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&sky_air) },
            ],
        });
        let sky_air_pass = pipeline("sky air", format!("{}\n{SKY_AIR}{COMMON}", crate::render::wgsl::GLOBALS),
            "sky_air", &[globals_layout, &sky_air_layout]);
        let (scatter, volume) = Self::textures(device, false);
        let volume_view = volume.create_view(&Default::default());
        Froxel { on: false, scatter, volume, volume_view, air_lights: None, inject, integrate, inject_layout, integrate_layout,
            air_light_pass, ultra_air_light_pass, air_light_layout, sky_air, sky_air_pass, sky_air_bind, params, binds: None, air_light_bind: None }
    }

    fn textures(device: &wgpu::Device, on: bool) -> (wgpu::TextureView, wgpu::Texture) {
        let size = if on { SIZE } else { (1, 1, 1) };
        let scatter = volume_texture(device, "froxel scatter", size, VOLUME_FORMAT, wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING);
        // Последние слои держат ореолы без дополнительной текстурной привязки группы 0.
        let (size, copy) = if on {
            ((SIZE.0, SIZE.1, SIZE.2 + AIR_LIGHT_SIZE.2), wgpu::TextureUsages::COPY_DST)
        } else {
            (size, wgpu::TextureUsages::empty())
        };
        let volume = volume_texture(device, "froxel volume", size, VOLUME_FORMAT, wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | copy);
        (scatter.create_view(&Default::default()), volume)
    }

    /// Сетка для привязки 20 группы 0.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.volume_view
    }

    pub(super) fn sky_air_view(&self) -> &wgpu::TextureView {
        &self.sky_air
    }

    /// Сетка в полный размер (`on`) или 1×1×1. Истина — текстура сменилась: группу 0 собрать заново.
    pub fn ensure(&mut self, device: &wgpu::Device, on: bool) -> bool {
        if on == self.on {
            return false;
        }
        self.on = on;
        (self.scatter, self.volume) = Self::textures(device, on);
        self.volume_view = self.volume.create_view(&Default::default());
        self.air_lights = on.then(|| volume_texture(device, "air light volume", AIR_LIGHT_SIZE, VOLUME_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC));
        self.binds = None;
        self.air_light_bind = None;
        true
    }

    /// Оба прохода кадра. `globals` — группа 0 кадра (данные уже записаны, тени нарисованы), `vp` — матрица камеры
    /// кадра (та же, что `Globals::view_proj`), `far` — конец тумана, `seconds` — часы погоды (в паузе стоят).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, globals: &wgpu::BindGroup, vp: glam::Mat4, camera: glam::Vec3, forward: glam::Vec3, far: f32, seconds: f32) {
        if !self.on {
            return;
        }
        let params = Params {
            inv_view_proj: vp.inverse().to_cols_array_2d(),
            camera: camera.extend(1.0).into(),
            forward: forward.extend(0.0).into(),
            volume: [NEAR, far.max(NEAR * 2.0), SIZE.2 as f32, seconds],
            drift: [DRIFT[0], DRIFT[1], NOISE_SCALE, NOISE_AMOUNT],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let (inject_bind, integrate_bind) = self.binds.get_or_insert_with(|| {
            let inject = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("froxel inject"),
                layout: &self.inject_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.scatter) },
                ],
            });
            let integrate = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("froxel integrate"),
                layout: &self.integrate_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&self.scatter) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.volume_view) },
                ],
            });
            (inject, integrate)
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("froxel"), timestamp_writes: None });
        pass.set_pipeline(&self.inject);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &*inject_bind, &[]);
        pass.dispatch_workgroups(SIZE.0.div_ceil(4), SIZE.1.div_ceil(4), SIZE.2.div_ceil(4));
        drop(pass);
        // Сложение — своим проходом: набор держит текстуру рассеяния на запись.
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("froxel integrate"), timestamp_writes: None });
        pass.set_pipeline(&self.integrate);
        pass.set_bind_group(0, &*integrate_bind, &[]);
        pass.dispatch_workgroups(SIZE.0.div_ceil(8), SIZE.1.div_ceil(8), 1);
    }

    pub(super) fn draw_air_lights(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, globals: &wgpu::BindGroup, local: bool, ultra: bool) {
        let Some(air_lights) = &self.air_lights else { return };
        let output = self.air_light_bind.get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("air light volume output"),
                layout: &self.air_light_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&air_lights.create_view(&Default::default())) },
                ],
            })
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("air light volume"), timestamp_writes: None });
        pass.set_pipeline(if ultra { &self.ultra_air_light_pass } else { &self.air_light_pass });
        pass.set_bind_group(0, &*globals, &[]);
        pass.set_bind_group(1, &*output, &[]);
        let layers = if local { AIR_LIGHT_SIZE.2 } else { HEADLIGHT_LAYERS };
        let (width, height) = if ultra { ULTRA_AIR_LIGHT_SIZE } else { (AIR_LIGHT_SIZE.0, AIR_LIGHT_SIZE.1) };
        pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(4), if ultra { 1 } else { layers.div_ceil(2) });
        drop(pass);
        let mut destination = self.volume.as_image_copy();
        destination.origin.z = SIZE.2;
        encoder.copy_texture_to_texture(air_lights.as_image_copy(), destination, volume_extent((width, height, layers)));
    }

    pub(super) fn draw_sky_air(&self, encoder: &mut wgpu::CommandEncoder, globals: &wgpu::BindGroup) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("sky air"), timestamp_writes: None });
        pass.set_pipeline(&self.sky_air_pass);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.sky_air_bind, &[]);
        pass.dispatch_workgroups(SKY_AIR_SIZE.0.div_ceil(8), SKY_AIR_SIZE.1.div_ceil(8), 1);
    }
}

#[cfg(test)]
mod tests {
    /// Шейдеры сетки разбираются и проверяются naga (как их соберёт wgpu).
    #[test]
    fn froxel_shaders_validate() {
        for source in [format!("{}{}{}", crate::render::wgsl::GLOBALS, super::INJECT, super::COMMON),
            super::integrate_source(),
            format!("{}{}{}", crate::render::wgsl::GLOBALS, super::AIR_LIGHTS, super::COMMON),
            format!("{}{}{}", crate::render::wgsl::GLOBALS, super::SKY_AIR, super::COMMON)] {
            let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all()).validate(&module).unwrap();
        }
    }
}
