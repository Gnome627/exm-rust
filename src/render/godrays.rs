//! Сумеречные лучи — опция графики «Сумеречные лучи» (`graphics::Graphics::god_rays`, решение пользователя 02.11.2026).
//! У оригинала их нет: воздух у него — только линейный туман по глубине.
//!
//! Воздух маршем луча по каскадам солнечных теней (`globals.wgsl`, привязки 3–4 группы 0): из каждой точки кадра луч
//! идёт от камеры вдоль взгляда до поверхности (у неба — на [`MARCH_LENGTH`]), и в [`STEPS`] точках каскад отвечает,
//! освещён ли там воздух. Рельеф каскадов не пишет (его тени — в лайтмапе); при переопределённом солнце тень рельефа
//! под него (№233) марш спрашивает у текстуры горизонта (`air_terrain`, №236): воздух за гребнем не светится и не
//! темнит, лучи дают предметы на солнце и сами гребни.
//!
//! Чистая прибавка рассеянного света (как у физической дымки) заливает кадр белёсой пеленой, а полос почти не видно:
//! на открытом месте весь воздух на солнце. Поэтому иначе: **затенённый воздух гасит то, что за ним** (за кроной, стеной,
//! машиной в воздухе — тёмная плита), а **освещённый у солнца слегка светится** его цветом. На открытом месте кадр как у
//! оригинала, в лесу и среди домов тёмные плиты теней чередуются с освещёнными просветами — это и есть лучи. Вес
//! воздуха — полоса `(1 − e^(−t/NEAR))·e^(−t/DECAY)`: камера, стоящая в тени, не темнит весь кадр своими ближними
//! метрами, а дальний воздух (там туман оригинала) почти не трогается.
//!
//! Отсечение (#102, всё плавно): лучи — только от того, что отбрасывает тень (предметы и гребни; открытый воздух без
//! тени на луче не светится), только в конусе вокруг солнца ([`CONE_FULL`]…[`CONE_EDGE`]; кадр целиком вне конуса — прохода нет), а тень
//! машины игрока в воздухе тает за полтора её радиуса (`own_shadow`) — иначе с камеры за машиной она шла через кадр.
//!
//! Марш — в половину кадра ([`FORMAT`]: r — затенённый воздух, g — освещённый, оба с фазовой функцией; b — глубина вдоль
//! взгляда для апскейла), с неподвижным дрожанием начала шага (шум градиента Хименеса). Сведение в полный кадр —
//! двусторонним фильтром 3×3 по глубине (шум сглаживается, край предмета не размывается на небо) и смешиванием
//! `rgb + цель·(1 − a)`: rgb — свечение, a — затемнение. Кадр сведение не читает — проход яркости ради лучей не нужен.
//! TAA не делать (решение пользователя 26.10.2026), поэтому дрожание от кадра к кадру не меняется. Ночью и без теней
//! погоды (каскады не рисуются) проход не идёт; без опции — текстура 1×1, память под кадр не держится.

/// Половинный кадр марша: r — затенённый воздух, g — освещённый, b — глубина вдоль взгляда (небо — [`SKY_DEPTH`]).
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Глубина неба в половинном кадре: дальше любого марша, `f16` её держит.
const SKY_DEPTH: f32 = 30000.0;
/// Длина марша, м: дальше воздух почти ничего не весит ([`DECAY`]).
const MARCH_LENGTH: f32 = 120.0;
/// Вес воздуха нарастает за `NEAR` м от камеры и спадает за `DECAY` м. Полоса видна, когда соседние точки экрана
/// получают разную долю света: длинный луч усредняет десятки просветов листвы, и соседи выходят одинаковыми.
const NEAR: f32 = 1.5;
const DECAY: f32 = 25.0;
/// Точек на луч.
const STEPS: u32 = 40;
/// Во сколько раз кадр марша меньше кадра по каждой стороне: лучи мягкие, а в половину кадра проход стоил 1,4 мс
/// видеокарты на 2K.
const DIV: u32 = 4;
/// Затемнение кадра за полностью затенённым воздухом в сторону солнца и свечение полностью освещённого — при силе 1 (ползунок опции на 100%).
const DARKEN: f32 = 0.8;
const GLOW: f32 = 1.0;
/// Конус лучей вокруг солнца, градусы (#102): ближе [`CONE_FULL`] к солнцу — в полную силу, дальше [`CONE_EDGE`] — нет,
/// между — плавно. Кадр, весь лежащий дальше `CONE_EDGE`, проход не рисует.
pub const CONE_FULL: f32 = 35.0;
pub const CONE_EDGE: f32 = 75.0;

/// Общее начало обоих шейдеров: полноэкранный треугольник и данные прохода.
const COMMON: &str = r#"
struct Rays {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
    // rgb — цвет света солнца, w — длина марша.
    color: vec4<f32>,
    // x — затемнение, y — свечение (с силой лучей кадра).
    amount: vec4<f32>,
    // Машина игрока (#102): середина и `IntersectionRadius` (w = 0 — нет).
    player: vec4<f32>,
    // Направление на солнце (`g.sun` кадра) — сведению, у которого группы кадра нет.
    sun: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Точка мира по доле экрана (верх — 0) и глубине буфера.
fn unproject(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let w = r.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return w.xyz / w.w;
}
"#;

/// Марш: после `globals.wgsl` (группа 0 кадра) и [`COMMON`].
const MARCH: &str = r#"
@group(1) @binding(0) var depth: DEPTH_TYPE;
@group(1) @binding(1) var<uniform> r: Rays;
// Сетка высот рельефа (`TerrainShadow::heights`): подъём точки воздуха над землёй.
@group(1) @binding(2) var heights: texture_2d<f32>;

// Высота земли — по тем же треугольникам, что рельеф отрисовки и физики (как `height_at` в `terrainshadow.rs`);
// `q` — в клетках сетки.
fn ground_at(q: vec2<f32>) -> f32 {
    let n = i32(textureDimensions(heights).x);
    let c = clamp(vec2<i32>(floor(q)), vec2<i32>(0), vec2<i32>(n - 2));
    let f = clamp(q - vec2<f32>(c), vec2<f32>(0.0), vec2<f32>(1.0));
    let h00 = textureLoad(heights, c, 0).r;
    let h10 = textureLoad(heights, c + vec2<i32>(1, 0), 0).r;
    let h01 = textureLoad(heights, c + vec2<i32>(0, 1), 0).r;
    if (f.x + f.y <= 1.0) {
        return h00 + f.x * (h10 - h00) + f.y * (h01 - h00);
    }
    let h11 = textureLoad(heights, c + vec2<i32>(1, 1), 0).r;
    return h11 + (1.0 - f.x) * (h01 - h11) + (1.0 - f.y) * (h10 - h11);
}

// Тень рельефа в точке воздуха (№236): `terrain_sun`, но горизонт — у точки, а не у земли под ней: гребень, давший
// горизонт, из точки на `подъём` выше виден ниже на `подъём / расстояние до гребня`. Без этого тень гребня в воздухе
// стояла бы столбами над своим краем на земле. Без тени рельефа (солнце «Из погоды») — 1.
fn air_terrain(p: vec3<f32>) -> f32 {
    let n = textureDimensions(terrain_horizon).x;
    let s = g.sun.xyz;
    let across = length(s.xz);
    if (n < 2u || across < 1.0e-4) {
        return 1.0;
    }
    let cell = g.params.x / f32(n);
    let h = textureSampleLevel(terrain_horizon, lightmap_sampler, p.xz / g.params.x + vec2<f32>(0.5 / f32(n)), 0.0);
    let lift = max(p.y - ground_at(p.xz / cell), 0.0);
    let reach = max(h.g, cell);
    let soft = max(SUN_RADIUS, cell / reach);
    return smoothstep(-soft, soft, s.y / across - (h.r - lift / reach));
}

// Насколько тень воздуха в `p` — хвост машины игрока, который надо погасить (#102): заслонитель — точка на луче к
// солнцу на расстоянии, которое даёт глубина каскада (`q.z` точки против глубины в карте; метры — через глубину на
// метр, строку z матрицы, как запас `SHADOW_BIAS_TEXELS`). Если он в шаре машины, тень тает от половины до полутора
// её радиусов позади неё: у камеры, стоящей за машиной, её тень иначе тянулась через весь кадр.
fn own_shadow(p: vec3<f32>, sun: vec3<f32>, q: vec4<f32>, uv: vec2<f32>, index: i32) -> f32 {
    let radius = r.player.w;
    let delta = r.player.xyz - p;
    let closest = delta - sun * max(dot(delta, sun), 0.0);
    let reach = radius * 1.25;
    // Если луч к солнцу проходит мимо шара машины, глубину заслонителя читать незачем.
    if (dot(closest, closest) >= reach * reach) {
        return 0.0;
    }
    let dims = vec2<i32>(textureDimensions(shadow_map));
    let texel = clamp(vec2<i32>(uv * vec2<f32>(dims)), vec2<i32>(0), dims - 1);
    let caster = textureLoad(shadow_map, texel, index, 0);
    let m = g.shadow_vp[index];
    let behind = max(q.z - caster, 0.0) / length(vec3<f32>(m[0].z, m[1].z, m[2].z));
    let at = p + sun * behind;
    let inside = 1.0 - smoothstep(radius, radius * 1.25, distance(at, r.player.xyz));
    return inside * smoothstep(radius * 0.5, radius * 1.5, behind);
}

// Хеньи — Гринстейн, доведённая до 1 в сторону солнца.
fn hg(c: f32, k: f32) -> f32 {
    return pow(1.0 - k, 3.0) / pow(1.0 + k * k - 2.0 * k * c, 1.5);
}

// Вес воздуха от камеры до `t` (интеграл полосы).
fn band(t: f32) -> f32 {
    let both = 1.0 / NEAR + 1.0 / DECAY;
    return DECAY * (1.0 - exp(-t / DECAY)) - (1.0 - exp(-t * both)) / both;
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(pos.xy) * DIV;
    let size = vec2<f32>(textureDimensions(depth));
    let uv = (vec2<f32>(px) + f32(DIV) * 0.5) / size;
    let d = textureLoad(depth, px, 0);
    let sky = d >= 1.0;
    let p = unproject(uv, select(d, 0.5, sky));
    let to = p - r.camera.xyz;
    let dir = normalize(to);
    let len = select(min(length(to), r.color.w), r.color.w, sky);
    let ld = select(dot(to, r.forward.xyz), SKY, sky);
    // Тень и свет — только в конусе вокруг солнца (#102): вне него итог марша — нули (№293: марш сорока шагов там не
    // считается; кадр целиком вне конуса проход и так не рисует).
    let sun = normalize(g.sun.xyz);
    let c = dot(dir, sun);
    let cone = smoothstep(CONE_EDGE_COS, CONE_FULL_COS, c);
    if (cone <= 0.0) {
        return vec4<f32>(0.0, 0.0, ld, 0.0);
    }
    // Шум градиента Хименеса: соседние точки начинают шаг со сдвигом, фильтр сведения их усредняет.
    let jitter = fract(52.9829189 * fract(dot(pos.xy, vec2<f32>(0.06711056, 0.00583715))));
    // Точки чаще у камеры (t = len·f²): ближние тени крупнее на экране.
    // Воздух в тени рельефа (№236) — ни освещённый, ни «тёмная плита»: поверхности за ним уже темнит тень рельефа
    // (`ground_visibility`, `sun_visibility`), и долина в тени горы иначе темнела бы второй раз. Он не светится и не
    // гасит — лучи от гребня дают освещённые просветы рядом с его тенью, а предметы в тени горы лучей не дают.
    var lit = 0.0;
    var dark = 0.0;
    var air = 0.0;
    // Точка луча в осях каскада линейна по `t`, а каскад вдоль луча только растёт (глубина — `t·dot(dir, forward)`):
    // матрица каскада и поиск его — при смене каскада, а не на каждом шаге (№197). Освещён ли воздух в точке — одна
    // выборка каскада (у `sun_visibility` — 3×3, марш сглаживает и так).
    let along = dot(dir, g.forward.xyz);
    let start = dot(r.camera.xyz - g.camera.xyz, g.forward.xyz);
    let end = g.splits[1].z;
    let count = i32(g.splits[1].y);
    var index = -1;
    var q0 = vec4<f32>(0.0);
    var qd = vec4<f32>(0.0);
    for (var i = 0u; i < STEPS; i = i + 1u) {
        let f = (f32(i) + jitter) / f32(STEPS);
        let t = len * f * f;
        let w = len * 2.0 * f / f32(STEPS) * (1.0 - exp(-t / NEAR)) * exp(-t / DECAY);
        air = air + w;
        let at = r.camera.xyz + dir * t;
        let sunny = air_terrain(at) * w;
        // В полной тени рельефа каскад предметов не влияет ни на свет, ни на затемнение луча.
        if (sunny <= 0.0) {
            continue;
        }
        let depth = start + t * along;
        var v = 1.0;
        if (depth < end) {
            var k = max(index, 0);
            for (; k < count - 1; k = k + 1) {
                if (depth <= g.splits[k / 4][k % 4]) {
                    break;
                }
            }
            if (k != index) {
                index = k;
                q0 = g.shadow_vp[k] * vec4<f32>(r.camera.xyz, 1.0);
                qd = g.shadow_vp[k] * vec4<f32>(dir, 0.0);
            }
            let q = q0 + qd * t;
            let uv = vec2<f32>(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5);
            v = textureSampleCompareLevel(shadow_map, shadow_sampler, uv, index, q.z - 0.0006);
            if (v < 1.0 && r.player.w > 0.0) {
                v = mix(v, 1.0, own_shadow(at, sun, q, uv, index));
            }
        }
        lit = lit + v * sunny;
        dark = dark + (1.0 - v) * sunny;
    }
    // Доли всего воздуха марша: перед близкой поверхностью воздуха мало, и затемнять почти нечем.
    let full = band(r.color.w);
    // К солнцу — сильнее. Свечение — там, где на луче свет
    // чередуется с тенью предметов или гребня (доля тени — от всего воздуха: воздух в тени рельефа — тоже тень, лучи от
    // гребней остаются, №236). Открытый воздух без тени на луче не светится (#102: нет заслонителя — нет лучей; ореол у
    // солнца рисует небо).
    let l = lit / max(air, 1e-4);
    let glow = lit / full * smoothstep(0.0, 0.3, 1.0 - l) * (0.3 + 0.7 * hg(c, 0.6)) * cone;
    let shadowed = dark / full * (0.35 + 0.65 * hg(c, 0.5)) * cone;
    return vec4<f32>(shadowed, glow, ld, 0.0);
}
"#;

/// Запас конуса у сведения, градусы (№293): точка кадра берёт соседние точки малого кадра и их размытие — до ~9 точек
/// кадра в сторону; 2° хватает до 0,2° на точку (обзор 120° на 640 точек).
const CONE_MARGIN: f32 = 2.0;

/// Размытие малого кадра (`fs_blur`: двусторонний 3×3 по глубине — шум дрожания) и сведение (`fs`: четыре соседние точки
/// малого кадра с билинейными весами и проверкой глубины; rgb — свечение, a — затемнение цели).
const COMPOSITE: &str = r#"
@group(0) @binding(0) var rays: texture_2d<f32>;
@group(0) @binding(1) var depth: DEPTH_TYPE;
@group(0) @binding(2) var<uniform> r: Rays;

// Допуск глубины растёт с ней: вдали соседние точки малого кадра расходятся на метры.
fn depth_weight(a: f32, b: f32) -> f32 {
    return exp(-abs(a - b) / (0.5 + b * 0.05));
}

@fragment
fn fs_blur(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(pos.xy);
    let last = vec2<i32>(textureDimensions(rays)) - 1;
    let ld = textureLoad(rays, c, 0).b;
    var sum = vec2<f32>(0.0);
    var weight = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let s = textureLoad(rays, clamp(c + vec2<i32>(x, y), vec2<i32>(0), last), 0).rgb;
            let w = depth_weight(s.b, ld) * select(1.0, 0.5, x != 0 || y != 0);
            sum = sum + s.rg * w;
            weight = weight + w;
        }
    }
    return vec4<f32>(sum / max(weight, 1e-4), ld, 0.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(pos.xy);
    let size = vec2<f32>(textureDimensions(depth));
    // Вне конуса вокруг солнца (с запасом на соседей) все точки малого кадра — нули, а нули смешивание оставляет целью
    // как есть (№293): точку не считать и не писать.
    let look = normalize(unproject((vec2<f32>(px) + 0.5) / size, 0.5) - r.camera.xyz);
    if (dot(look, r.sun.xyz) < CONE_OUTER_COS) {
        discard;
    }
    let d = textureLoad(depth, px, 0);
    var ld = SKY;
    if (d < 1.0) {
        ld = dot(unproject((vec2<f32>(px) + 0.5) / size, d) - r.camera.xyz, r.forward.xyz);
    }
    let last = vec2<i32>(textureDimensions(rays)) - 1;
    // Точка в осях малого кадра: середины его точек — на целых.
    let q = (vec2<f32>(px) + 0.5) / f32(DIV) - 0.5;
    let base = vec2<i32>(floor(q));
    let f = q - floor(q);
    var sum = vec2<f32>(0.0);
    var weight = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        let o = vec2<i32>(i & 1, i >> 1u);
        let s = textureLoad(rays, clamp(base + o, vec2<i32>(0), last), 0).rgb;
        let b = select(1.0 - f, f, vec2<bool>(o == vec2<i32>(1)));
        let w = b.x * b.y * depth_weight(s.b, ld) + 1e-5;
        sum = sum + s.rg * w;
        weight = weight + w;
    }
    let v = sum / weight;
    return vec4<f32>(r.color.rgb * v.y * r.amount.y, clamp(v.x * r.amount.x, 0.0, 1.0));
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
    color: [f32; 4],
    amount: [f32; 4],
    player: [f32; 4],
    sun: [f32; 4],
}

pub struct GodRays {
    /// Малый кадр марша и он же размытый (без опции — 1×1).
    view: wgpu::TextureView,
    blurred: wgpu::TextureView,
    size: (u32, u32),
    march: wgpu::RenderPipeline,
    march_layout: wgpu::BindGroupLayout,
    blur: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    composite_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Группы марша, размытия и сведения и виды глубины и малого кадра, по которым они собраны (№197: группа стоит
    /// процессору 10–25 мкс, а виды меняются только со сменой размера или MSAA).
    binds: std::cell::RefCell<Option<(wgpu::TextureView, wgpu::TextureView, wgpu::TextureView, [wgpu::BindGroup; 3])>>,
}

fn rays_texture(device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("god rays"),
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

fn depth_entry(binding: u32, samples: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: samples > 1 },
        count: None,
    }
}

fn params_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

impl GodRays {
    /// `format` — цель сцены, `samples` — выборок у глубины сцены (опция «Сглаживание»): с MSAA она читается
    /// многовыборочной, без — простой. Группа 0 марша — данные кадра (`globals_layout`).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, globals_layout: &wgpu::BindGroupLayout, samples: u32) -> Self {
        let depth_type = if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        let consts = format!("const SKY: f32 = {SKY_DEPTH:.1};\nconst STEPS: u32 = {STEPS}u;\nconst DIV: i32 = {DIV};\nconst NEAR: f32 = {NEAR:.1};\nconst DECAY: f32 = {DECAY:.1};\nconst CONE_FULL_COS: f32 = {:.6};\nconst CONE_EDGE_COS: f32 = {:.6};\nconst CONE_OUTER_COS: f32 = {:.6};\n", CONE_FULL.to_radians().cos(), CONE_EDGE.to_radians().cos(), (CONE_EDGE + CONE_MARGIN).to_radians().cos());
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("god rays march"), entries: &[
                depth_entry(0, samples),
                params_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
            ],
        });
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("god rays composite"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                depth_entry(1, samples),
                params_entry(2),
            ],
        });
        let march_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("god rays march"),
            source: wgpu::ShaderSource::Wgsl(format!("{}\n{consts}{COMMON}{}", crate::render::wgsl::GLOBALS, MARCH.replace("DEPTH_TYPE", depth_type)).into()),
        });
        let composite_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("god rays composite"),
            source: wgpu::ShaderSource::Wgsl(format!("{consts}{}{COMMON}", COMPOSITE.replace("DEPTH_TYPE", depth_type)).into()),
        });
        let pipeline = |label, module: &wgpu::ShaderModule, entry: &str, layouts: &[&wgpu::BindGroupLayout], target: wgpu::ColorTargetState| {
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: layouts, push_constant_ranges: &[] });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module, entry_point: Some(entry), targets: &[Some(target)], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let small = wgpu::ColorTargetState { format: FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL };
        let march = pipeline("god rays march", &march_module, "fs", &[globals_layout, &march_layout], small.clone());
        let blur = pipeline("god rays blur", &composite_module, "fs_blur", &[&composite_layout], small);
        // `свечение + цель·(1 − затемнение)`; альфа цели не трогается.
        let color = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let composite = pipeline(
            "god rays composite",
            &composite_module,
            "fs",
            &[&composite_layout],
            wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color, alpha: wgpu::BlendComponent::OVER }), write_mask: wgpu::ColorWrites::COLOR },
        );
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("god rays"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (view, blurred) = (rays_texture(device, (1, 1)), rays_texture(device, (1, 1)));
        GodRays { view, blurred, size: (1, 1), march, march_layout, blur, composite, composite_layout, params, binds: Default::default() }
    }

    /// Сохраняем малый кадр, пока солнце вне поля зрения. При повороте камеры текстуры уже готовы.
    pub fn ensure(&mut self, device: &wgpu::Device, (w, h): (u32, u32)) {
        let size = ((w / DIV).max(1), (h / DIV).max(1));
        if size != self.size {
            self.size = size;
            (self.view, self.blurred) = (rays_texture(device, size), rays_texture(device, size));
        }
    }

    /// Лучи кадра — в `target` (сведённая цель сцены, без выборок): свечение и затемнение. `depth` — глубина сцены (с
    /// выборками, как у `new`), `heights` — сетка высот рельефа (`TerrainShadow::heights`), `globals` — группа 0 кадра, `color` — цвет света солнца, `strength` — сила лучей кадра
    /// (1 — полная), `player` — середина и радиус машины игрока, чья тень в воздухе короткая (#102).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        heights: &wgpu::TextureView,
        globals: &wgpu::BindGroup,
        inv_view_proj: glam::Mat4,
        camera: glam::Vec3,
        forward: glam::Vec3,
        color: glam::Vec3,
        strength: f32,
        player: Option<(glam::Vec3, f32)>,
        sun: glam::Vec3,
    ) {
        let params = Params {
            inv_view_proj: inv_view_proj.to_cols_array_2d(),
            camera: camera.extend(1.0).into(),
            forward: forward.extend(0.0).into(),
            color: color.extend(MARCH_LENGTH).into(),
            amount: [DARKEN * strength, GLOW * strength, 0.0, 0.0],
            player: player.filter(|&(_, r)| r > 0.0).map_or([0.0; 4], |(c, r)| c.extend(r).into()),
            sun: sun.normalize_or_zero().extend(0.0).into(),
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let mut cached = self.binds.borrow_mut();
        if cached.as_ref().is_none_or(|(d, v, h, _)| d != depth || *v != self.view || h != heights) {
            let march_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("god rays march"),
                layout: &self.march_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) },
                    wgpu::BindGroupEntry { binding: 1, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(heights) },
                ],
            });
            let bind = |label, rays: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.composite_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(rays) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(depth) },
                        wgpu::BindGroupEntry { binding: 2, resource: self.params.as_entire_binding() },
                    ],
                })
            };
            *cached = Some((depth.clone(), self.view.clone(), heights.clone(), [march_bind, bind("god rays blur", &self.view), bind("god rays composite", &self.blurred)]));
        }
        let [march_bind, blur_bind, composite_bind] = cached.as_ref().map(|c| c.3.clone()).unwrap();
        drop(cached);
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        for (label, view, load, pipeline, binds) in [
            ("god rays march", &self.view, clear, &self.march, &[globals, &march_bind][..]),
            ("god rays blur", &self.blurred, clear, &self.blur, &[&blur_bind][..]),
            ("god rays composite", target, wgpu::LoadOp::Load, &self.composite, &[&composite_bind][..]),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipeline);
            for (i, b) in binds.iter().enumerate() {
                pass.set_bind_group(i as u32, *b, &[]);
            }
            pass.draw(0..3, 0..1);
        }
    }
}
