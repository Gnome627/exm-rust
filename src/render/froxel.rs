//! Туман «Ультра» (опция «Качество тумана», №210, №211; решение пользователя 10.11.2026; у оригинала — только линейный туман по глубине).
//!
//! Сетка воздуха по пирамиде камеры (froxel): [`SIZE`] ячеек — по экрану и по глубине, слои глубины растут
//! показательно от [`NEAR`] до конца тумана погоды (`params.w`), так что весь видимый кадр — внутри сетки, а отсечение
//! по концу тумана прежнее. Два вычислительных прохода каждый кадр, после теней (каскады солнца и атлас источников
//! света уже нарисованы) и до сцены:
//!
//! 1. **Набор** (`inject`) — в каждой ячейке воздух: плотность того же тумана, что «Объёмный» (`fog_amount`: гуще к
//!    средней высоте рельефа, `FOG_HEIGHT`/`FOG_DENSITY`), плюс низовая дымка в низинах ([`MIST_GAIN`]), обе с шумом,
//!    который сносит ветер ([`NOISE_SCALE`], [`DRIFT`]); свет — цвет тумана погоды и сияние к солнцу (`fog_color_dir`),
//!    сияние гасят тени каскадов и облаков (`sun_visibility`, `cloud_light`), — и свет фонарей и фар (`lights`, их
//!    тени — `light_visibility`, пятно фары — текстура прожектора) с коэффициентом рассеяния [`LIGHT_AIR`]: ночью видны
//!    конусы фар и ореолы фонарей. Пишет `rgb` — рассеяние × свет, `a` — ослабление на метр.
//! 2. **Сложение** (`integrate`) — по каждому столбцу от камеры вглубь: в слое `i` — свет воздуха до дальнего края
//!    слоя (`rgb`) и доля, что доходит сквозь него (`a`). Шейдеры читают его одной выборкой (`fog_froxel` в
//!    `globals.wgsl`, привязка 20 группы 0) — `fog_amount`, `fog_color`, `apply_fog` сами берут сетку, поэтому её
//!    видят модели, земля, вода, трава и частицы без своих правок.
//!
//! Без шума и теней сложение даёт ровно туман «Объёмный» (тот же интеграл плотности, тот же цвет), поэтому сетка — не
//! другой туман, а тот же с тенью, клочьями и светом в нём. Накопления по кадрам нет (решение пользователя:
//! не переусложнять): шум и слои неподвижны в мире камеры, а резкие лучи между предметами — по-прежнему проход
//! сумеречных лучей (`godrays.rs`), он работает поверх любого тумана. Кадры с другой камерой (зеркало воды, куб
//! окружения, окна моделей) сетки не читают — у них `fog_opts.x` ≤ 1, туман по формуле.

/// Ячеек сетки: по ширине и высоте экрана и слоёв по глубине.
pub const SIZE: (u32, u32, u32) = (160, 90, 64);
/// Ближний край сетки, м (как `FROXEL_NEAR` в `globals.wgsl`).
pub const NEAR: f32 = 0.5;
/// Низовая дымка: какая доля тумана погоды добавляется на средней высоте рельефа и ниже неё и за сколько метров выше
/// спадает в e раз — на горе её нет. Ниже средней высоты не растёт: озеро в котловине (r1m1) иначе тонуло в молоке.
const MIST_GAIN: f32 = 0.6;
const MIST_HEIGHT: f32 = 12.0;
/// Рассеяние воздуха для света фонарей и фар, на метр.
const LIGHT_AIR: f32 = 0.03;
/// Свет источника в воздухе — ореол `h²/(d² + h²)` у самого источника, а не освещённость поверхностей: та почти ровна
/// по всему радиусу (десятки метров), и два красных огонька у ворот r1m4 заливали красным весь склон за ними. `h`, м:
/// огни — [`HALO_POINT`], фары (в конусе пятна) — [`HALO_SPOT`], луч фары виден метров на десять.
const HALO_POINT: f32 = 2.5;
const HALO_SPOT: f32 = 5.0;
/// Размер клочьев шума, м, и сила шума (0 — ровный туман, 1 — от нуля до двойной плотности).
const NOISE_SCALE: f32 = 45.0;
const NOISE_AMOUNT: f32 = 0.7;
/// Снос шума ветром, м/с (по x и z мира).
const DRIFT: [f32; 2] = [1.2, 0.5];

const SCATTER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const VOLUME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Данные проходов (`Froxel` в шейдерах).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
    /// x — ближний край, y — дальний (конец тумана), z — слоёв, w — часы, с.
    volume: [f32; 4],
    /// x — дымка, y — рассеяние света, z — размер шума, w — сила шума.
    air: [f32; 4],
    /// xy — снос шума, м/с; z, w — ореол огней и фар в воздухе, м.
    drift: [f32; 4],
}

/// Общее начало обоих шейдеров: данные и слои глубины.
const COMMON: &str = r#"
struct Froxel {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
    volume: vec4<f32>,
    air: vec4<f32>,
    drift: vec4<f32>,
};

// Глубина вдоль взгляда на границе `s` слоёв (дробно): показательно от ближнего края до дальнего.
fn slice_depth(s: f32) -> f32 {
    return fx.volume.x * pow(fx.volume.y / fx.volume.x, s / fx.volume.z);
}

// Направление из камеры на середину ячейки `xy` экрана сетки размером `dims`.
fn cell_dir(xy: vec2<u32>, dims: vec2<u32>) -> vec3<f32> {
    let uv = (vec2<f32>(xy) + 0.5) / vec2<f32>(dims);
    let p = fx.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.5, 1.0);
    return normalize(p.xyz / p.w - fx.camera.xyz);
}
"#;

const INJECT: &str = r#"
@group(1) @binding(0) var<uniform> fx: Froxel;
@group(1) @binding(1) var scatter_out: texture_storage_3d<rgba32float, write>;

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
    let q = (p - vec3<f32>(fx.drift.x, 0.0, fx.drift.y) * t) / fx.air.z;
    let n = noise3(q) * 0.65 + noise3(q * 2.7 + vec3<f32>(5.2, 1.3, 7.7) + vec3<f32>(0.0, t * 0.02, 0.0)) * 0.35;
    return max(mix(1.0, n * 2.0, fx.air.w), 0.0);
}

// Фонари и фары, достающие до группы ячеек (`inject`): список общий на группу 4×4×4 — иначе каждая из девятисот тысяч
// ячеек перебирала бы все 128 источников кадра.
var<workgroup> group_lights: array<u32, 128>;
var<workgroup> group_count: atomic<u32>;
var<workgroup> group_sphere: vec4<f32>;

// Угол группы ячеек: доля экрана `uv` и слой `s`.
fn corner(uv: vec2<f32>, s: f32) -> vec3<f32> {
    let c = fx.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.5, 1.0);
    let dir = normalize(c.xyz / c.w - fx.camera.xyz);
    return fx.camera.xyz + dir * (slice_depth(s) / max(dot(dir, fx.forward.xyz), 0.05));
}

// Солнце в точке воздуха — одна выборка каскада (сравнение и так берёт четыре текселя): воздух мягкий, девять выборок
// `sun_visibility` ему не нужны.
fn air_sun(p: vec3<f32>) -> f32 {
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

// Свет фонарей и фар группы в точке воздуха (без нормали: воздух светит во все стороны), с их тенями.
fn air_lights(p: vec3<f32>) -> vec3<f32> {
    let count = atomicLoad(&group_count);
    let fade = g.lights.z;
    let ff = clamp(1.0 - (distance(g.camera.xyz, p) - fade * 0.7) / (fade * 0.3), 0.0, 1.0);
    if (count == 0u || ff <= 0.0) {
        return vec3<f32>(0.0);
    }
    var sum = vec3<f32>(0.0);
    for (var j = 0u; j < count; j = j + 1u) {
        let i = group_lights[j];
        let pos = lights[i].pos;
        let to = pos.xyz - p;
        let dist2 = dot(to, to);
        let r = pos.w;
        if (dist2 >= r * r) {
            continue;
        }
        let kind = lights[i].color.w;
        var color = lights[i].color.rgb;
        if (kind > 0.5) {
            let c = lights[i].vp * vec4<f32>(p, 1.0);
            if (c.w <= 0.0) {
                continue;
            }
            let uv = vec2<f32>(c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5);
            if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
                continue;
            }
            color = textureSampleLevel(projector_tex, lightmap_sampler, uv, i32(lights[i].info.y), 0.0).rgb * lights[i].dir.w;
        }
        let k = dist2 / (r * r);
        let win = clamp(1.0 - k * k, 0.0, 1.0);
        let h = select(fx.drift.z, fx.drift.w, kind > 0.5);
        let e = win * win * h * h / (dist2 + h * h);
        if (e < 0.002) {
            continue;
        }
        sum = sum + color * e * light_visibility(i, p, to / max(sqrt(dist2), 0.001));
    }
    return sum * ff;
}

@compute @workgroup_size(4, 4, 4)
fn inject(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let dims = textureDimensions(scatter_out);
    // Шар группы ячеек — по восьми углам; источники, достающие до него, — в общий список.
    if (li == 0u) {
        atomicStore(&group_count, 0u);
        let a = vec2<f32>(wg.xy * 4u) / vec2<f32>(dims.xy);
        let b = vec2<f32>(min(wg.xy * 4u + 4u, dims.xy)) / vec2<f32>(dims.xy);
        let s0 = f32(wg.z * 4u);
        let s1 = f32(min(wg.z * 4u + 4u, dims.z));
        var pts = array<vec3<f32>, 8>(corner(a, s0), corner(vec2<f32>(b.x, a.y), s0), corner(vec2<f32>(a.x, b.y), s0), corner(b, s0),
            corner(a, s1), corner(vec2<f32>(b.x, a.y), s1), corner(vec2<f32>(a.x, b.y), s1), corner(b, s1));
        var mid = vec3<f32>(0.0);
        for (var k = 0; k < 8; k = k + 1) {
            mid = mid + pts[k] * 0.125;
        }
        var rad = 0.0;
        for (var k = 0; k < 8; k = k + 1) {
            rad = max(rad, distance(mid, pts[k]));
        }
        group_sphere = vec4<f32>(mid, rad);
    }
    workgroupBarrier();
    let sphere = group_sphere;
    let total = u32(g.lights.x);
    // Группа целиком дальше конца затухания источников — свет в ней не нужен.
    if (distance(sphere.xyz, g.camera.xyz) - sphere.w < g.lights.z) {
        for (var i = li; i < total; i = i + 64u) {
            let pos = lights[i].pos;
            if (distance(pos.xyz, sphere.xyz) < pos.w + sphere.w) {
                group_lights[atomicAdd(&group_count, 1u)] = i;
            }
        }
    }
    workgroupBarrier();
    if (any(id >= dims)) {
        return;
    }
    let dir = cell_dir(id.xy, dims.xy);
    let cosf = max(dot(dir, fx.forward.xyz), 0.05);
    let p = fx.camera.xyz + dir * (slice_depth(f32(id.z) + 0.5) / cosf);
    // Плотность тумана погоды (как `fog_amount`) и низовая дымка.
    let base = FOG_DENSITY / max(fx.volume.y, 1.0);
    let h = max(p.y - g.fog_opts.y, -FOG_HEIGHT);
    let clump = clumps(p);
    let sigma = (base * exp(-h / FOG_HEIGHT) + base * fx.air.x * exp(-max(h, 0.0) / MIST_H)) * clump;
    // Свет тумана: его цвет и сияние к солнцу, которое гасят тени предметов и облаков.
    let glow = fog_color_dir(dir) - g.fog.rgb;
    var lit = g.fog.rgb;
    if (any(glow != vec3<f32>(0.0))) {
        lit = lit + glow * air_sun(p) * cloud_light(p);
    }
    let lamps = air_lights(p) * fx.air.y * clump;
    textureStore(scatter_out, id, vec4<f32>(lit * sigma + lamps, sigma));
}
"#;

const INTEGRATE: &str = r#"
@group(0) @binding(0) var<uniform> fx: Froxel;
@group(0) @binding(1) var scatter_in: texture_3d<f32>;
@group(0) @binding(2) var volume_out: texture_storage_3d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn integrate(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(volume_out);
    if (id.x >= dims.x || id.y >= dims.y) {
        return;
    }
    let cosf = max(dot(cell_dir(id.xy, dims.xy), fx.forward.xyz), 0.05);
    var light = vec3<f32>(0.0);
    var through = 1.0;
    var z0 = 0.0;
    for (var z = 0u; z < dims.z; z = z + 1u) {
        let z1 = slice_depth(f32(z + 1u));
        let dt = (z1 - z0) / cosf;
        z0 = z1;
        let v = textureLoad(scatter_in, vec3<u32>(id.xy, z), 0);
        // Слой с постоянным воздухом: свет `rgb/a·(1 − e^(−a·dt))`, при a → 0 — `rgb·dt`.
        let ext = exp(-v.a * dt);
        let gain = select((1.0 - ext) / v.a, dt, v.a < 1.0e-7);
        light = light + through * v.rgb * gain;
        through = through * ext;
        textureStore(volume_out, vec3<u32>(id.xy, z), vec4<f32>(light, through));
    }
}
"#;

fn volume_texture(device: &wgpu::Device, label: &str, size: (u32, u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: size.2 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format,
            usage,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn params_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn storage_entry(binding: u32, format: wgpu::TextureFormat) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format, view_dimension: wgpu::TextureViewDimension::D3 },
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
    volume: wgpu::TextureView,
    inject: wgpu::ComputePipeline,
    integrate: wgpu::ComputePipeline,
    inject_layout: wgpu::BindGroupLayout,
    integrate_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Группы проходов под нынешние текстуры.
    binds: Option<(wgpu::BindGroup, wgpu::BindGroup)>,
}

impl Froxel {
    /// `globals_layout` — группа 0 кадра (видна и вычислительным шейдерам).
    pub fn new(device: &wgpu::Device, globals_layout: &wgpu::BindGroupLayout) -> Self {
        let consts = format!("const MIST_H: f32 = {MIST_HEIGHT:.1};\n");
        let inject_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("froxel inject"),
            entries: &[params_entry(0), storage_entry(1, SCATTER_FORMAT)],
        });
        let integrate_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("froxel integrate"),
            entries: &[
                params_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D3, multisampled: false },
                    count: None,
                },
                storage_entry(2, VOLUME_FORMAT),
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
        let inject = pipeline("froxel inject", format!("{}\n{consts}{INJECT}{COMMON}", include_str!("globals.wgsl")), "inject", &[globals_layout, &inject_layout]);
        let integrate = pipeline("froxel integrate", format!("{INTEGRATE}{COMMON}"), "integrate", &[&integrate_layout]);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("froxel"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (scatter, volume) = Self::textures(device, (1, 1, 1));
        Froxel { on: false, scatter, volume, inject, integrate, inject_layout, integrate_layout, params, binds: None }
    }

    fn textures(device: &wgpu::Device, size: (u32, u32, u32)) -> (wgpu::TextureView, wgpu::TextureView) {
        let scatter = volume_texture(device, "froxel scatter", size, SCATTER_FORMAT, wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING);
        // Сетка без опции — 1×1×1 с «тумана нет» (свет 0, доля 1) не нужна: шейдеры её тогда не читают.
        let volume = volume_texture(device, "froxel volume", size, VOLUME_FORMAT, wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING);
        (scatter, volume)
    }

    /// Сетка для привязки 20 группы 0.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.volume
    }

    /// Сетка в полный размер (`on`) или 1×1×1. Истина — текстура сменилась: группу 0 собрать заново.
    pub fn ensure(&mut self, device: &wgpu::Device, on: bool) -> bool {
        if on == self.on {
            return false;
        }
        self.on = on;
        (self.scatter, self.volume) = Self::textures(device, if on { SIZE } else { (1, 1, 1) });
        self.binds = None;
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
            air: [MIST_GAIN, LIGHT_AIR, NOISE_SCALE, NOISE_AMOUNT],
            drift: [DRIFT[0], DRIFT[1], HALO_POINT, HALO_SPOT],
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
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.scatter) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.volume) },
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
}

#[cfg(test)]
mod tests {
    /// Оба шейдера сетки разбираются и проверяются naga (как их соберёт wgpu).
    #[test]
    fn froxel_shaders_validate() {
        for source in [format!("{}\nconst MIST_H: f32 = 12.0;\n{}{}", include_str!("globals.wgsl"), super::INJECT, super::COMMON), format!("{}{}", super::INTEGRATE, super::COMMON)] {
            let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all()).validate(&module).unwrap();
        }
    }
}
