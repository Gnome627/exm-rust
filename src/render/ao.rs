//! SSAO (затенение углов в экранном пространстве) — опция графики «SSAO» (`graphics::Graphics::ao`, №143, просьба пользователя 04.11.2026).
//! У оригинала его нет: общий свет моделей у него одинаков в нише, под машиной и на открытом месте.
//!
//! Экранное (по глубине кадра), в половину кадра: из точки поверхности (место и нормаль — из глубины) [`SAMPLES`]
//! выборок в круге радиусом [`RADIUS`] м на экране отвечают, насколько соседняя поверхность нависает над точкой
//! (`max(n·v/|v| − порог, 0)`, со спадом к краю радиуса — дальняя стена за предметом стыка не даёт). Поворот круга —
//! по клетке 4×4 точек, размытие 4×4 по глубине его ровно усредняет; каждый кадр поворот сдвигается, и накопление
//! по кадрам (№158, [`TEMPORAL`]) собирает новые направления.
//!
//! Гасится только **общий** свет: у моделей свет — `ambient + diffuse·(n·солнце)·тень` (`model.wgsl`), и проход в
//! точке считает ту же долю общего света (нормаль из глубины, каскад солнечных теней), а освещённая солнцем грань
//! темнеет мало. Дальше [`FADE_START`]…[`FADE_END`] м и в тумане затенение сходит на нет: туман поверх уже положен.
//!
//! Полотно дорог (№150) глубину сцены не пишет (смешивается), и у колеса на дороге затенение находило землю на
//! 0,2–0,4 м ниже полотна — пятно ложилось «под дорогу». Полотно рисуется в свою половинную глубину ([`ROAD_DEPTH`]):
//! точка затенения — ближайшее из сцены и полотна (колесо затеняет полотно), а выборки соседей — только сцена, без
//! полотна (решение пользователя 04.11.2026: затенение от самих дорог — контур по краю полотна, его быть не должно).
//!
//! Проходы: глубина сцены сжимается в половинный кадр глубины вдоль взгляда (`R32Float`, одна выборка на точку —
//! выборки затенения из многовыборочной глубины 2K стоили 1,1 мс видеокарты), затенение по ней (место точки — луч
//! камеры × глубина, без матрицы), размытие 4×4, накопление по кадрам (история — два малых кадра попеременно,
//! перенос камерой прошлого кадра, проверка глубиной, зажим по соседям 5×5), сведение в полный кадр. На ходу
//! половинная глубина берёт то предмет, то фон за ним — без накопления затенение краёв мерцало.
//!
//! Рисуется посреди прохода сцены — после непрозрачного (модели, трава, земля, обрывы, дороги), до воды, трассеров,
//! частиц и обводки: их затенять нельзя, глубину они не пишут. Сведение — умножением цели (`цель·(1 − тьма)`); с MSAA
//! — в саму многовыборочную цель (проход сцены дальше пишет её, сведённый кадр перезаписался бы), со сведением в
//! `out`, чтобы преломление воды взяло дно уже с затенением.

/// Половинный кадр: r — тьма (доля общего света, которую гасит стык), g — глубина вдоль взгляда (небо — [`SKY_DEPTH`]).
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// Половинная глубина вдоль взгляда.
/// Половинная глубина вдоль взгляда: r — с полотном дорог (точка затенения), g — без него (выборки соседей).
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
/// Глубина полотна дорог в половину кадра (`fs_road_depth` в `model.wgsl`).
const ROAD_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SKY_DEPTH: f32 = 30000.0;
/// Радиус выборок, м: стыки стены с землёй, колёса и днище машины, ниши окон.
const RADIUS: f32 = 1.2;
/// Выборок на точку: клетка 4×4 поворотов даёт после размытия 128 на точку.
const SAMPLES: u32 = 8;
/// Затенение сходит на нет с глубины `FADE_START` до `FADE_END`, м: вдали радиус меньше точки, и точность глубины
/// даёт рябь вместо стыков.
const FADE_START: f32 = 120.0;
const FADE_END: f32 = 220.0;
/// Сколько общего света гасит стык при силе 1 (ползунок опции на 100%; доля тьмы больше 1 — глубокий стык гаснет
/// раньше, чем закроется весь круг выборок). 0,75 на снимках деревни и машины едва читалось.
const DARKEN: f32 = 1.5;

const COMMON: &str = r#"
struct Ao {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
    // Луч камеры на глубину 1 вдоль взгляда: середина кадра + x·вправо + y·вверх (x, y — от −1 до 1); w середины —
    // радиус выборок, м, w правого и верхнего — ширина и высота кадра.
    center: vec4<f32>,
    rx: vec4<f32>,
    uy: vec4<f32>,
    // x — сила (`DARKEN` × ползунок), y и z — начало и конец спада по глубине, w — поворот выборок кадра (доля круга).
    amount: vec4<f32>,
    // Камера прошлого кадра (история, №158): w места — история есть.
    prev_view_proj: mat4x4<f32>,
    prev_camera: vec4<f32>,
    prev_forward: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Точка мира по доле экрана (верх — 0) и глубине буфера.
fn unproject(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let w = a.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return w.xyz / w.w;
}

// Допуск глубины растёт с ней: вдали соседние точки малого кадра расходятся на метры.
fn depth_weight(x: f32, y: f32) -> f32 {
    return exp(-abs(x - y) / (0.2 + y * 0.03));
}
"#;

/// Половинная глубина вдоль взгляда: точка полного кадра в левом верхнем углу клетки 2×2.
const DOWNSAMPLE: &str = r#"
@group(0) @binding(0) var depth: DEPTH_TYPE;
@group(0) @binding(1) var<uniform> a: Ao;
@group(0) @binding(2) var road: texture_depth_2d;

fn along(uv: vec2<f32>, d: f32) -> f32 {
    if (d >= 1.0) {
        return SKY;
    }
    return dot(unproject(uv, d) - a.camera.xyz, a.forward.xyz);
}

@fragment
fn fs_depth(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(pos.xy);
    let px = c * 2;
    let scene = along((vec2<f32>(px) + 0.5) / vec2<f32>(a.rx.w, a.uy.w), textureLoad(depth, px, 0));
    // Полотно не проверяется глубиной сцены: что перед ним (колесо, дом), то и ближе.
    let lane = along(pos.xy / vec2<f32>(textureDimensions(road)), textureLoad(road, c, 0));
    return vec4<f32>(min(scene, lane), scene, 0.0, 0.0);
}
"#;

/// Затенение: после `globals.wgsl` (группа 0 кадра) и [`COMMON`].
const MAIN: &str = r#"
@group(1) @binding(0) var lin: texture_2d<f32>;
@group(1) @binding(1) var<uniform> a: Ao;
@group(1) @binding(2) var heights: texture_2d<f32>;

// Высота нарисованного рельефа — как `ground_height` в `terrain.wgsl` (те же треугольники, что `terrain_mesh`).
fn ground_height(xz: vec2<f32>) -> f32 {
    let n = i32(textureDimensions(heights).x);
    let p = clamp(xz / 8.0, vec2<f32>(0.0), vec2<f32>(f32(n - 1)));
    let c = min(vec2<i32>(floor(p)), vec2<i32>(n - 2));
    let f = p - vec2<f32>(c);
    let h00 = textureLoad(heights, c, 0).r;
    let h10 = textureLoad(heights, c + vec2<i32>(1, 0), 0).r;
    let h01 = textureLoad(heights, c + vec2<i32>(0, 1), 0).r;
    let h11 = textureLoad(heights, c + vec2<i32>(1, 1), 0).r;
    if (f.x + f.y <= 1.0) {
        return h00 + (h10 - h00) * f.x + (h01 - h00) * f.y;
    }
    return h11 + (h01 - h11) * (1.0 - f.x) + (h10 - h11) * (1.0 - f.y);
}

// Точка лежит на рельефе (допуск растёт с глубиной `ld`: точность восстановленной точки падает вдали).
fn on_ground(p: vec3<f32>, ld: f32) -> bool {
    return abs(p.y - ground_height(p.xz)) < 0.1 + ld * 0.002;
}

// Точка мира половинного кадра (середина — точка полного кадра, с которой снята глубина).
// `ch` — 0: поверхность с полотном дорог, 1: без него.
fn world_at(c: vec2<i32>, ch: i32) -> vec3<f32> {
    let cc = clamp(c, vec2<i32>(0), vec2<i32>(textureDimensions(lin)) - 1);
    let ld = textureLoad(lin, cc, 0)[ch];
    let uv = (vec2<f32>(cc) * 2.0 + 0.5) / vec2<f32>(a.rx.w, a.uy.w);
    let ray = a.center.xyz + a.rx.xyz * (uv.x * 2.0 - 1.0) + a.uy.xyz * (1.0 - uv.y * 2.0);
    return a.camera.xyz + ray * ld;
}

// Перестановка клетки 4×4 (Байер): соседние точки берут далёкие повороты круга.
const BAYER = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(pos.xy);
    let ld = textureLoad(lin, c, 0).r;
    let fade = 1.0 - smoothstep(a.amount.y, a.amount.z, ld);
    if (ld >= SKY || fade <= 0.0) {
        return vec4<f32>(0.0, ld, 0.0, 0.0);
    }
    let p = world_at(c, 0);
    // Нормаль из глубины: с каждой оси — сосед с меньшим перепадом (на краю предмета не берётся фон за ним). Глубина —
    // без полотна дорог: оно лежит по рельефу, а ступенька его кромки наклоняла нормаль, и земля рядом «нависала».
    let q = world_at(c, 1);
    let l = world_at(c - vec2<i32>(1, 0), 1) - q;
    let r = world_at(c + vec2<i32>(1, 0), 1) - q;
    let u = world_at(c - vec2<i32>(0, 1), 1) - q;
    let dn = world_at(c + vec2<i32>(0, 1), 1) - q;
    let dx = select(-l, r, dot(r, r) < dot(l, l));
    let dy = select(-u, dn, dot(dn, dn) < dot(u, u));
    var n = normalize(cross(dx, dy));
    if (dot(n, a.camera.xyz - p) < 0.0) {
        n = -n;
    }
    // Радиус на экране, в точках половинного кадра (не больше 12% его высоты: у самой камеры круг иначе — на весь кадр).
    let radius = a.center.w;
    let half = vec2<f32>(textureDimensions(lin));
    let rp = min(radius / (ld * length(a.rx.xyz)) * half.x * 0.5, half.y * 0.12);
    if (rp < 1.0) {
        return vec4<f32>(0.0, ld, 0.0, 0.0);
    }
    let cell = vec2<u32>(pos.xy) % 4u;
    // Поворот клетки сдвигается каждый кадр (`amount.w`): накопление истории собирает новые направления.
    let k = fract(BAYER[cell.x + cell.y * 4u] / 16.0 + a.amount.w);
    let turn = k * 6.2831853;
    // Рельеф сам себя не затеняет (№157): изломы его треугольников (клетка 8 м) из глубины выглядят стыками, и
    // затенение рисовало по земле контуры сетки. Землю затеняют только предметы на ней.
    let ground = on_ground(p, ld);
    var occ = 0.0;
    for (var i = 0u; i < SAMPLES; i = i + 1u) {
        let t = (f32(i) + fract(k * 7.0 + 0.5)) / f32(SAMPLES);
        let angle = turn + f32(i) * 2.3999632;
        let off = vec2<f32>(cos(angle), sin(angle)) * max(rp * t, 1.0);
        // Соседи — без полотна дорог: оно само не затеняет (ступенька в 0,2–0,4 м над землёй давала контур дороги).
        let sc = c + vec2<i32>(round(off));
        let s = world_at(sc, 1);
        if (ground && on_ground(s, textureLoad(lin, clamp(sc, vec2<i32>(0), vec2<i32>(textureDimensions(lin)) - 1), 0).g)) {
            continue;
        }
        let v = s - p;
        let dist = length(v);
        let falloff = clamp(1.0 - dist * dist / (radius * radius), 0.0, 1.0);
        occ = occ + max(dot(n, v) / max(dist, 1e-3) - 0.15, 0.0) * falloff;
    }
    let ao = clamp(occ * 2.0 / f32(SAMPLES), 0.0, 1.0);
    // Доля общего света в точке — как у моделей: `ambient + diffuse·(n·солнце)·тень`.
    let lit = max(dot(n, normalize(g.sun.xyz)), 0.0) * sun_visibility(p + n * sun_texel_at(p));
    let w = vec3<f32>(0.3, 0.59, 0.11);
    let amb = dot(g.ambient.rgb, w);
    let share = amb / max(amb + dot(g.diffuse.rgb, w) * lit, 1e-3);
    return vec4<f32>(ao * share * fade * (1.0 - fog_amount(p)), ld, 0.0, 0.0);
}
"#;

/// Накопление по кадрам (№158): точка малого кадра переносится камерой прошлого кадра в историю, история берётся там,
/// где глубина совпала (иначе — открывшееся место, только новый кадр), зажимается в пределы новых значений той же
/// поверхности в клетке 4×4 (след уехавшей машины не тянется) и смешивается с новым кадром долей `BLEND`.
const TEMPORAL: &str = r#"
@group(0) @binding(0) var raw: texture_2d<f32>;
@group(0) @binding(1) var history: texture_2d<f32>;
@group(0) @binding(2) var<uniform> a: Ao;

@fragment
fn fs_temporal(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(pos.xy);
    let last = vec2<i32>(textureDimensions(raw)) - 1;
    let cur = textureLoad(raw, c, 0).rg;
    let ld = cur.g;
    if (ld >= SKY || a.prev_camera.w < 0.5) {
        return vec4<f32>(cur, 0.0, 0.0);
    }
    var lo = cur.r;
    var hi = cur.r;
    for (var y = -2; y <= 2; y = y + 1) {
        for (var x = -2; x <= 2; x = x + 1) {
            let s = textureLoad(raw, clamp(c + vec2<i32>(x, y), vec2<i32>(0), last), 0).rg;
            if (depth_weight(s.g, ld) > 0.5) {
                lo = min(lo, s.r);
                hi = max(hi, s.r);
            }
        }
    }
    let full = vec2<f32>(a.rx.w, a.uy.w);
    let uv = (vec2<f32>(c) * 2.0 + 0.5) / full;
    let p = a.camera.xyz + (a.center.xyz + a.rx.xyz * (uv.x * 2.0 - 1.0) + a.uy.xyz * (1.0 - uv.y * 2.0)) * ld;
    let clip = a.prev_view_proj * vec4<f32>(p, 1.0);
    if (clip.w <= 1e-4) {
        return vec4<f32>(cur, 0.0, 0.0);
    }
    let puv = vec2<f32>(clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
    let expect = dot(p - a.prev_camera.xyz, a.prev_forward.xyz);
    // Точка малого кадра `c` — точка полного `2c` (её середина — `2c + 0,5`).
    let q = (puv * full - 0.5) / 2.0;
    let base = vec2<i32>(floor(q));
    let f = q - floor(q);
    var sum = 0.0;
    var weight = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        let o = vec2<i32>(i & 1, i >> 1u);
        let t = base + o;
        if (any(t < vec2<i32>(0)) || any(t > last)) {
            continue;
        }
        let h = textureLoad(history, t, 0).rg;
        let b = select(1.0 - f, f, vec2<bool>(o == vec2<i32>(1)));
        let dw = depth_weight(h.g, expect);
        let w = b.x * b.y * select(0.0, dw, dw > 0.3);
        sum = sum + h.r * w;
        weight = weight + w;
    }
    if (weight < 0.3) {
        return vec4<f32>(cur, 0.0, 0.0);
    }
    let old = clamp(sum / weight, lo - 0.03, hi + 0.03);
    return vec4<f32>(mix(old, cur.r, BLEND), ld, 0.0, 0.0);
}
"#;

/// Размытие 4×4 по глубине (`fs_blur`: ровно клетка поворотов) и сведение в полный кадр (`fs`: четыре соседние точки
/// малого кадра с билинейными весами и проверкой глубины) умножением цели.
const COMPOSITE: &str = r#"
@group(0) @binding(0) var dark: texture_2d<f32>;
@group(0) @binding(1) var depth: DEPTH_TYPE;
@group(0) @binding(2) var<uniform> a: Ao;

@fragment
fn fs_blur(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(pos.xy);
    let last = vec2<i32>(textureDimensions(dark)) - 1;
    let ld = textureLoad(dark, c, 0).g;
    var sum = 0.0;
    var weight = 0.0;
    for (var y = -2; y <= 1; y = y + 1) {
        for (var x = -2; x <= 1; x = x + 1) {
            let s = textureLoad(dark, clamp(c + vec2<i32>(x, y), vec2<i32>(0), last), 0).rg;
            let w = depth_weight(s.g, ld);
            sum = sum + s.r * w;
            weight = weight + w;
        }
    }
    return vec4<f32>(sum / max(weight, 1e-4), ld, 0.0, 0.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(pos.xy);
    let size = vec2<f32>(textureDimensions(depth));
    let d = textureLoad(depth, px, 0);
    if (d >= 1.0) {
        discard;
    }
    let ld = dot(unproject((vec2<f32>(px) + 0.5) / size, d) - a.camera.xyz, a.forward.xyz);
    let last = vec2<i32>(textureDimensions(dark)) - 1;
    let q = (vec2<f32>(px) + 0.5) / 2.0 - 0.5;
    let base = vec2<i32>(floor(q));
    let f = q - floor(q);
    var sum = 0.0;
    var weight = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        let o = vec2<i32>(i & 1, i >> 1u);
        let s = textureLoad(dark, clamp(base + o, vec2<i32>(0), last), 0).rg;
        let b = select(1.0 - f, f, vec2<bool>(o == vec2<i32>(1)));
        let w = b.x * b.y * depth_weight(s.g, ld) + 1e-5;
        sum = sum + s.r * w;
        weight = weight + w;
    }
    // Без тьмы точка не пишется: смешивание всех выборок MSAA на 2K — главная цена сведения, а тьма есть у малой
    // доли кадра (стыки).
    let dark = clamp(sum / weight * a.amount.x, 0.0, 0.9);
    if (dark < 0.002) {
        discard;
    }
    return vec4<f32>(vec3<f32>(1.0 - dark), 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    forward: [f32; 4],
    center: [f32; 4],
    rx: [f32; 4],
    uy: [f32; 4],
    amount: [f32; 4],
    prev_view_proj: [[f32; 4]; 4],
    prev_camera: [f32; 4],
    prev_forward: [f32; 4],
}

/// Доля нового кадра в накоплении (№158): ~0,15 — история примерно за 6–7 кадров, на 60 к/с — десятые доли секунды.
const BLEND: f32 = 0.15;
/// Сдвиг поворота выборок за кадр, доля круга (золотое сечение: кадры подряд не повторяют направлений).
const JITTER: f32 = 0.381_966;

pub struct AoPass {
    /// Половинная глубина, малый кадр и он же размытый (без опции — 1×1).
    depth: wgpu::TextureView,
    /// Глубина полотна дорог в половину кадра.
    road: wgpu::TextureView,
    view: wgpu::TextureView,
    blurred: wgpu::TextureView,
    /// История накопления (№158): два кадра попеременно, `current` — куда пишет этот кадр.
    history: [wgpu::TextureView; 2],
    current: usize,
    /// Камера прошлого кадра с затенением (`None` — истории нет: первый кадр, смена размера, опция была выключена).
    prev: Option<(glam::Mat4, glam::Vec3, glam::Vec3)>,
    /// Кадров с начала истории — сдвиг поворота выборок.
    frame: u32,
    temporal: wgpu::RenderPipeline,
    temporal_layout: wgpu::BindGroupLayout,
    size: (u32, u32),
    downsample: wgpu::RenderPipeline,
    main: wgpu::RenderPipeline,
    main_layout: wgpu::BindGroupLayout,
    blur: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    /// Глубина сцены и данные (у сжатия глубины — то же, что у сведения, с малым кадром на месте 0).
    composite_layout: wgpu::BindGroupLayout,
    downsample_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
}

fn small_texture(device: &wgpu::Device, (width, height): (u32, u32), format: wgpu::TextureFormat) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("ao"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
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

fn float_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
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

impl AoPass {
    /// `format` — цель сцены, `samples` — выборок у цели и глубины сцены (опция «Сглаживание»): сведение пишет прямо
    /// в многовыборочную цель. Группа 0 затенения — данные кадра (`globals_layout`).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, globals_layout: &wgpu::BindGroupLayout, samples: u32) -> Self {
        let depth_type = if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        let consts = format!("const SKY: f32 = {SKY_DEPTH:.1};\nconst SAMPLES: u32 = {SAMPLES}u;\nconst BLEND: f32 = {BLEND};\n");
        let temporal_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("ao temporal"), entries: &[float_entry(0), float_entry(1), params_entry(2)] });
        let downsample_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("ao depth"), entries: &[depth_entry(0, samples), params_entry(1), depth_entry(2, 1)] });
        let main_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("ao"), entries: &[float_entry(0), params_entry(1), float_entry(2)] });
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("ao composite"), entries: &[float_entry(0), depth_entry(1, samples), params_entry(2)] });
        let module = |label, source: String| device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
        let downsample_module = module("ao depth", format!("{consts}{}{COMMON}", DOWNSAMPLE.replace("DEPTH_TYPE", depth_type)));
        let main_module = module("ao", format!("{}\n{consts}{MAIN}{COMMON}", include_str!("globals.wgsl")));
        let composite_module = module("ao composite", format!("{consts}{}{COMMON}", COMPOSITE.replace("DEPTH_TYPE", depth_type)));
        let pipeline = |label, module: &wgpu::ShaderModule, entry: &str, layouts: &[&wgpu::BindGroupLayout], target: wgpu::ColorTargetState, count: u32| {
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: layouts, push_constant_ranges: &[] });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module, entry_point: Some(entry), targets: &[Some(target)], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState { count, ..Default::default() },
                multiview: None,
                cache: None,
            })
        };
        let small = wgpu::ColorTargetState { format: FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL };
        let downsample = pipeline("ao depth", &downsample_module, "fs_depth", &[&downsample_layout], wgpu::ColorTargetState { format: DEPTH, blend: None, write_mask: wgpu::ColorWrites::ALL }, 1);
        let main = pipeline("ao", &main_module, "fs", &[globals_layout, &main_layout], small.clone(), 1);
        let temporal_module = module("ao temporal", format!("{consts}{TEMPORAL}{COMMON}"));
        let temporal = pipeline("ao temporal", &temporal_module, "fs_temporal", &[&temporal_layout], small.clone(), 1);
        let blur = pipeline("ao blur", &composite_module, "fs_blur", &[&composite_layout], small, 1);
        // `цель · затенение`; альфа цели не трогается.
        let color = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
        let composite = pipeline(
            "ao composite",
            &composite_module,
            "fs",
            &[&composite_layout],
            wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color, alpha: wgpu::BlendComponent::OVER }), write_mask: wgpu::ColorWrites::COLOR },
            samples,
        );
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ao"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let one = (1, 1);
        AoPass {
            depth: small_texture(device, one, DEPTH),
            road: small_texture(device, one, ROAD_DEPTH),
            view: small_texture(device, one, FORMAT),
            blurred: small_texture(device, one, FORMAT),
            history: [small_texture(device, one, FORMAT), small_texture(device, one, FORMAT)],
            current: 0,
            prev: None,
            frame: 0,
            temporal,
            temporal_layout,
            size: one,
            downsample,
            main,
            main_layout,
            blur,
            composite,
            composite_layout,
            downsample_layout,
            params,
        }
    }

    /// Малый кадр для кадра размером `frame` или 1×1 (`None` — затенения нет).
    pub fn ensure(&mut self, device: &wgpu::Device, frame: Option<(u32, u32)>) {
        let size = frame.map_or((1, 1), |(w, h)| ((w / 2).max(1), (h / 2).max(1)));
        if size != self.size {
            self.size = size;
            self.depth = small_texture(device, size, DEPTH);
            self.road = small_texture(device, size, ROAD_DEPTH);
            (self.view, self.blurred) = (small_texture(device, size, FORMAT), small_texture(device, size, FORMAT));
            self.history = [small_texture(device, size, FORMAT), small_texture(device, size, FORMAT)];
            (self.prev, self.frame) = (None, 0);
        }
        if frame.is_none() {
            // Кадр без затенения рвёт историю: включённая снова опция начнёт с нового кадра.
            (self.prev, self.frame) = (None, 0);
        }
    }

    /// Затенение кадра — в `target` (цель сцены; с MSAA — многовыборочная, `resolve` — куда её свести). `depth` —
    /// глубина сцены, `globals` — группа 0 кадра, `frame` — размер кадра, `strength` — сила (1 — ползунок на 100%).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        depth: &wgpu::TextureView,
        globals: &wgpu::BindGroup,
        (road_pipeline, roads, identity): (&wgpu::RenderPipeline, &[super::BatchGpu], &wgpu::Buffer),
        heights: &wgpu::TextureView,
        inv_view_proj: glam::Mat4,
        camera: glam::Vec3,
        forward: glam::Vec3,
        frame: (u32, u32),
        strength: f32,
    ) {
        // Луч камеры на глубину 1 вдоль взгляда в точку кадра `(x, y)` от −1 до 1.
        let ray = |x: f32, y: f32| {
            let w = inv_view_proj * glam::Vec4::new(x, y, 0.5, 1.0);
            let v = w.truncate() / w.w - camera;
            v / v.dot(forward)
        };
        let center = ray(0.0, 0.0);
        let (rx, uy) = (ray(1.0, 0.0) - center, ray(0.0, 1.0) - center);
        let params = Params {
            inv_view_proj: inv_view_proj.to_cols_array_2d(),
            camera: camera.extend(1.0).into(),
            forward: forward.extend(0.0).into(),
            center: center.extend(RADIUS).into(),
            rx: rx.extend(frame.0 as f32).into(),
            uy: uy.extend(frame.1 as f32).into(),
            amount: [DARKEN * strength, FADE_START, FADE_END, (self.frame as f32 * JITTER).fract()],
            prev_view_proj: self.prev.map_or(glam::Mat4::IDENTITY, |p| p.0).to_cols_array_2d(),
            prev_camera: self.prev.map_or([0.0; 4], |p| p.1.extend(1.0).into()),
            prev_forward: self.prev.map_or([0.0; 4], |p| p.2.extend(0.0).into()),
        };
        let (last, current) = (&self.history[1 - self.current], &self.history[self.current]);
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        fn entry<'a>(binding: u32, resource: wgpu::BindingResource<'a>) -> wgpu::BindGroupEntry<'a> {
            wgpu::BindGroupEntry { binding, resource }
        }

        let downsample_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ao depth"),
            layout: &self.downsample_layout,
            entries: &[entry(0, wgpu::BindingResource::TextureView(depth)), entry(1, self.params.as_entire_binding()), entry(2, wgpu::BindingResource::TextureView(&self.road))],
        });
        let main_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ao"),
            layout: &self.main_layout,
            entries: &[entry(0, wgpu::BindingResource::TextureView(&self.depth)), entry(1, self.params.as_entire_binding()), entry(2, wgpu::BindingResource::TextureView(heights))],
        });
        let bind = |label, dark: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.composite_layout,
                entries: &[entry(0, wgpu::BindingResource::TextureView(dark)), entry(1, wgpu::BindingResource::TextureView(depth)), entry(2, self.params.as_entire_binding())],
            })
        };
        let (blur_bind, composite_bind) = (bind("ao blur", &self.view), bind("ao composite", current));
        let temporal_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ao temporal"),
            layout: &self.temporal_layout,
            entries: &[entry(0, wgpu::BindingResource::TextureView(&self.blurred)), entry(1, wgpu::BindingResource::TextureView(last)), entry(2, self.params.as_entire_binding())],
        });
        {
            // Полотно дорог — в свою глубину (те же конвейер дорог и экземпляры, что в сцене).
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ao roads"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.road,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(road_pipeline);
            pass.set_bind_group(0, globals, &[]);
            pass.set_vertex_buffer(1, identity.slice(..));
            for batch in roads {
                pass.set_bind_group(1, &batch.bind_group.group, &[]);
                pass.set_vertex_buffer(0, batch.vertices.slice(..));
                pass.set_index_buffer(batch.indices.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..batch.index_count, 0, 0..1);
            }
        }
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        for (label, target, resolve_target, load, pipeline, binds) in [
            ("ao depth", &self.depth, None, clear, &self.downsample, &[&downsample_bind][..]),
            ("ao", &self.view, None, clear, &self.main, &[globals, &main_bind][..]),
            ("ao blur", &self.blurred, None, clear, &self.blur, &[&blur_bind][..]),
            ("ao temporal", current, None, clear, &self.temporal, &[&temporal_bind][..]),
            ("ao composite", target, resolve, wgpu::LoadOp::Load, &self.composite, &[&composite_bind][..]),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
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
        self.prev = Some((inv_view_proj.inverse(), camera, forward));
        self.current = 1 - self.current;
        self.frame = self.frame.wrapping_add(1);
    }
}
