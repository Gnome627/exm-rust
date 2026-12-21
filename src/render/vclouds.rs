//! Объёмные облака (флажок «Графики» под «Тенями от облаков», №226, решение пользователя 10.11.2026; у оригинала
//! облака нарисованы на куполе — `sky.wgsl`).
//!
//! С флажком купол — ровный цвет неба, а облака перед ним — объём. Освещение берётся из цветов погоды
//! (`текстура × sky × 2`, как купол оригинала).
//!
//! * [`analyze`] делит текстуру на «чистое небо» и «облака» (два кластера цвета, небо — более синий) и строит карту
//!   [`MAP_SIDE`]²: `a` — покрытие облаками (сколько неба закрыто), `rgb` — цвет облака в этой точке (сама текстура;
//!   золотые облака заката — золотые, тучи — тёмные). Текстура без синего неба (пасмурно, дождь, гроза, туман) —
//!   сплошной слой. Цвет чистого неба ([`Sky::clear`]) — середина кластера неба; средняя облачность задаёт толщину
//!   слоя ([`Sky::thickness`]). Карта ложится на мир так же, как узор купола (`cloud_map_at` в `globals.wgsl`), и с
//!   флажком её же читают тени от облаков: тень там, где облако.
//! * В режиме «Случайно» (№380) карта строится из шума и параметров класса погоды. Цвет чистого неба и толщина
//!   слоя также задаются классом погоды. При переходе облака сгущаются на тех же местах и плывут с ветром.
//! * Слой облаков лежит на мировой высоте, заданной средней высотой рельефа и высотой купола погоды, к краю
//!   купола растворяется в тумане, как купол. Форма — покрытие карты, вырезанное запечённым объёмным шумом
//!   ([`noise`]: Перлин — Ворли и Ворли для краёв), шум плывёт вместе с картой (`m_cloudsOffset`).
//! * Проход [`VClouds::draw`] (вычислительный, до сцены) считает облака не в кадр, а в карту полусферы неба вокруг
//!   камеры ([`MAP_RES`]², точка — направление), как текстура купола у оригинала: купол читает её одной выборкой,
//!   поворот камеры ничего не стоит, цена не зависит от разрешения. Каждый кадр считается очередной кусок строк
//!   набираемой карты (вся — за [`CYCLE`] с, №309); пустая карта и скачок камеры — целиком сразу
//!   (мысль пользователя 10.11.2026: «облака только один раз отрисовываются, потом двигаются сами»). Луч идёт по
//!   [`STEPS`] оболочкам слоя — точки привязаны к высоте в слое, без накопления по кадрам. Свет — солнце погоды сквозь
//!   облако (несколько шагов к солнцу) с рассеянием вперёд и рассеянный свет неба. Пишет `rgb` — свет облаков, `a` —
//!   доля неба за ними.
//!
//! Кадры другой камеры (зеркало воды, куб окружения) карту не читают: у них облака плоские на куполе по той же карте
//! облаков (`vclouds.x` = 2). Ночью облака гаснут под слоем звёзд, как текстура оригинала (`fs_stars`). Без флажка всё
//! как раньше: карта — плотность теней (`cloudshadow.rs`), купол — текстура.

use std::hash::{BuildHasher, RandomState};

use crate::formats::dds;

/// Сторона карты облаков, точек.
pub const MAP_SIDE: u32 = 128;
/// Оболочек слоя на луч.
const STEPS: u32 = 48;
/// Сторона объёмного шума, точек (повторяется по всем осям).
const NOISE_SIDE: usize = 64;
/// Размер повтора шума формы и шума краёв, м.
const NOISE_SCALE: f32 = 300.0;
const DETAIL_SCALE: f32 = 70.0;
/// Ослабление света в облаке наибольшей плотности, на метр.
const EXTINCTION: f32 = 0.05;
/// Толщина слоя при сплошной облачности — доля высоты купола; при малой — [`THIN`] от неё.
const THICK: f32 = 0.6;
const THIN: f32 = 0.35;
/// Минимальное покрытие сплошного пасмурного слоя.
const OVERCAST_MIN: f32 = 0.7;
/// Формат кадра облаков: `rgb` — свет, `a` — доля неба.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Итог разбора текстуры неба.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sky {
    /// Цвет чистого неба текстуры (0…1): купол — он × цвет неба погоды × 2.
    pub clear: [f32; 3],
    /// Толщина слоя, доля высоты купола.
    pub thickness: f32,
    /// Насколько в текстуре видно чистое небо (0 — сплошной слой туч, 1 — облака на синем небе).
    pub seen: f32,
}

impl Sky {
    /// Без разбора (карта — плотность теней, объёмных облаков нет).
    pub const NONE: Sky = Sky { clear: [0.5; 3], thickness: THIN, seen: 1.0 };
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn blueness(c: [f32; 3]) -> f32 {
    c[2] - 0.5 * (c[0] + c[1])
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]) * (a[i] - b[i])).sum()
}

/// Середина цветов точек `cells`, у которых `pick`.
fn centroid(cells: &[[f32; 3]], pick: impl Fn(usize) -> bool) -> Option<[f32; 3]> {
    let (mut sum, mut n) = ([0.0f32; 3], 0usize);
    for (_, c) in cells.iter().enumerate().filter(|(i, _)| pick(*i)) {
        for k in 0..3 {
            sum[k] += c[k];
        }
        n += 1;
    }
    (n > 0).then(|| sum.map(|s| s / n as f32))
}

/// Размытие коробкой `2r+1` с повтором по краям (небо повторяется) — для каждого из `ch` каналов.
fn blur(src: &[f32], n: usize, ch: usize, r: i32) -> Vec<f32> {
    let wrap = |i: i32| i.rem_euclid(n as i32) as usize;
    let mut tmp = vec![0.0; src.len()];
    let mut out = vec![0.0; src.len()];
    let k = (2 * r + 1) as f32;
    for y in 0..n {
        for x in 0..n {
            for c in 0..ch {
                tmp[(y * n + x) * ch + c] = (-r..=r).map(|d| src[(y * n + wrap(x as i32 + d)) * ch + c]).sum::<f32>() / k;
            }
        }
    }
    for y in 0..n {
        for x in 0..n {
            for c in 0..ch {
                out[(y * n + x) * ch + c] = (-r..=r).map(|d| tmp[(wrap(y as i32 + d) * n + x) * ch + c]).sum::<f32>() / k;
            }
        }
    }
    out
}

/// Карта облаков текстуры неба (`rgb` — цвет облака, `a` — покрытие) и цвет чистого неба с толщиной слоя.
pub fn analyze(sky: &dds::Texture) -> (dds::Texture, Sky) {
    let (w, h) = (sky.width.max(1) as usize, sky.height.max(1) as usize);
    let rgba = sky.decode_rgba();
    let n = MAP_SIDE as usize;
    // Цвет по клеткам карты.
    let cells: Vec<[f32; 3]> = (0..n * n)
        .map(|i| {
            let (cx, cy) = (i % n, i / n);
            let (x0, x1) = (cx * w / n, ((cx + 1) * w / n).max(cx * w / n + 1).min(w));
            let (y0, y1) = (cy * h / n, ((cy + 1) * h / n).max(cy * h / n + 1).min(h));
            let mut sum = [0.0f32; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = &rgba[(y * w + x) * 4..][..3];
                    for k in 0..3 {
                        sum[k] += p[k] as f32 / 255.0;
                    }
                }
            }
            sum.map(|s| s / ((x1 - x0) * (y1 - y0)) as f32)
        })
        .collect();
    // Два кластера цвета: начала — пятая часть самых синих точек и пятая часть наименее синих.
    let mut order: Vec<f32> = cells.iter().map(|&c| blueness(c)).collect();
    order.sort_by(f32::total_cmp);
    let (lo, hi) = (order[order.len() / 5], order[order.len() * 4 / 5]);
    let mut sky_c = centroid(&cells, |i| blueness(cells[i]) >= hi).unwrap_or([0.5; 3]);
    let mut cloud_c = centroid(&cells, |i| blueness(cells[i]) <= lo).unwrap_or([0.5; 3]);
    for _ in 0..10 {
        let near_sky: Vec<bool> = cells.iter().map(|&c| dist2(c, sky_c) <= dist2(c, cloud_c)).collect();
        sky_c = centroid(&cells, |i| near_sky[i]).unwrap_or(sky_c);
        cloud_c = centroid(&cells, |i| !near_sky[i]).unwrap_or(cloud_c);
    }
    if blueness(cloud_c) > blueness(sky_c) {
        std::mem::swap(&mut sky_c, &mut cloud_c);
    }
    // Насколько в текстуре видно чистое небо: кластер неба сам синий (почти ясное — оба кластера голубые) или синее
    // облаков (бирюза за золотыми облаками). Серые и закатные сплошь — нет.
    let sky_seen = smoothstep(0.06, 0.14, blueness(sky_c)).max(smoothstep(0.04, 0.12, blueness(sky_c) - blueness(cloud_c)));
    let axis = [cloud_c[0] - sky_c[0], cloud_c[1] - sky_c[1], cloud_c[2] - sky_c[2]];
    // Без порога близости облака к небу (решение пользователя 11.11.2026: облаков больше): цвет облака — из текстуры, и
    // бледное облако почти ясного неба почти цвета неба — контраст как у оригинала, сколько бы его ни было.
    let len2 = dist2(cloud_c, sky_c).max(f32::EPSILON);
    let luma = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let mut lumas: Vec<f32> = cells.iter().map(|&c| luma(c)).collect();
    lumas.sort_by(f32::total_cmp);
    let (l5, l95) = (lumas[lumas.len() / 20], lumas[lumas.len() * 19 / 20]);
    // Где точка между небом и облаком (0 — небо, 1 — облако).
    let between = |c: [f32; 3]| (((c[0] - sky_c[0]) * axis[0] + (c[1] - sky_c[1]) * axis[1] + (c[2] - sky_c[2]) * axis[2]) / len2).clamp(0.0, 1.0);
    // Цвет чистого неба — по точкам без облака (середина кластера неба захватывает и дымку у облаков, она бледнее).
    let mut ts: Vec<f32> = cells.iter().map(|&c| between(c)).collect();
    ts.sort_by(f32::total_cmp);
    let pure = ts[ts.len() / 4].max(0.0);
    let clear = centroid(&cells, |i| between(cells[i]) <= pure).unwrap_or(sky_c);
    let mut raw = Vec::with_capacity(n * n * 4);
    for &c in &cells {
        let t = between(c);
        let gaps = smoothstep(0.1, 0.8, t);
        // Сплошной слой: светлое — плотнее (вершины на свету), тёмное — тоньше; разрывы режет шум.
        let solid = OVERCAST_MIN + 0.3 * ((luma(c) - l5) / (l95 - l5).max(1.0e-3)).clamp(0.0, 1.0);
        let cover = solid + (gaps - solid) * sky_seen;
        // Цвет облака: у края облака — середина кластера облаков, а не голубой фон.
        let tint = smoothstep(0.3, 0.9, t);
        let edge = [0, 1, 2].map(|k| cloud_c[k] + (c[k] - cloud_c[k]) * tint);
        let color = [0, 1, 2].map(|k| c[k] + (edge[k] - c[k]) * sky_seen);
        raw.extend_from_slice(&[color[0], color[1], color[2], cover]);
    }
    let soft = blur(&raw, n, 4, 2);
    let cloudiness = soft.chunks(4).map(|p| p[3]).sum::<f32>() / (n * n) as f32;
    let bytes: Vec<u8> = soft.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    let stats = Sky { clear, thickness: THIN + (THICK - THIN) * cloudiness.clamp(0.0, 1.0), seen: sky_seen };
    (dds::Texture::from_rgba(MAP_SIDE, MAP_SIDE, bytes), stats)
}

// --- Объёмный шум ---

fn hash(x: u32) -> u32 {
    let mut h = x.wrapping_mul(0x9E37_79B1);
    h ^= h >> 15;
    h = h.wrapping_mul(0x85EB_CA77);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE3D);
    h ^ (h >> 16)
}

fn hash3(x: u32, y: u32, z: u32, seed: u32) -> u32 {
    hash(x ^ hash(y ^ hash(z ^ hash(seed))))
}

fn unit(h: u32) -> f32 {
    (h & 0xFF_FFFF) as f32 / 16_777_216.0
}

/// Ворли с повтором: `cells` ячеек на сторону, `p` — 0…1; 1 у точки ячейки, 0 — дальше ячейки.
fn worley(p: [f32; 3], cells: u32, seed: u32) -> f32 {
    let q = p.map(|v| v * cells as f32);
    let base = q.map(|v| v.floor() as i32);
    let mut best = f32::MAX;
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let c = [base[0] + dx, base[1] + dy, base[2] + dz];
                let w = c.map(|v| v.rem_euclid(cells as i32) as u32);
                let h = hash3(w[0], w[1], w[2], seed);
                let f = [c[0] as f32 + unit(h), c[1] as f32 + unit(hash(h ^ 0x68E3_1DA4)), c[2] as f32 + unit(hash(h ^ 0x1B56_C4E9))];
                best = best.min(dist2(q, f));
            }
        }
    }
    1.0 - best.sqrt().min(1.0)
}

/// Шум значений с повтором: `cells` ячеек на сторону.
fn value(p: [f32; 3], cells: u32, seed: u32) -> f32 {
    let q = p.map(|v| v * cells as f32);
    let i = q.map(|v| v.floor() as i32);
    let f = [0, 1, 2].map(|k| {
        let t = q[k] - i[k] as f32;
        t * t * (3.0 - 2.0 * t)
    });
    let at = |dx: i32, dy: i32, dz: i32| {
        let c = [i[0] + dx, i[1] + dy, i[2] + dz].map(|v| v.rem_euclid(cells as i32) as u32);
        unit(hash3(c[0], c[1], c[2], seed))
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let x00 = lerp(at(0, 0, 0), at(1, 0, 0), f[0]);
    let x10 = lerp(at(0, 1, 0), at(1, 1, 0), f[0]);
    let x01 = lerp(at(0, 0, 1), at(1, 0, 1), f[0]);
    let x11 = lerp(at(0, 1, 1), at(1, 1, 1), f[0]);
    lerp(lerp(x00, x10, f[1]), lerp(x01, x11, f[1]), f[2])
}

/// Приведение к равномерному 0…1 по рангу: тогда доля объёма с шумом выше `1 − c` — ровно `c`, и покрытие карты —
/// это доля неба, закрытая облаками.
fn equalize(v: &mut [f32]) {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    idx.sort_by(|&a, &b| v[a].total_cmp(&v[b]));
    let n = (v.len() - 1).max(1) as f32;
    for (rank, &i) in idx.iter().enumerate() {
        v[i] = rank as f32 / n;
    }
}

/// Параметры процедурного слоя для классов погоды из weather.xml.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CloudProfile {
    #[default]
    Fair,
    Fog,
    Rain,
    Storm,
}

impl CloudProfile {
    pub fn from_class(class: &str) -> Self {
        match class {
            "WeatherFoggy" => Self::Fog,
            "WeatherInclement" => Self::Rain,
            "WeatherThunderstorm" => Self::Storm,
            _ => Self::Fair,
        }
    }
}

/// Карта покрытия, облачный слой и цвет купола из профиля погоды и шума.
pub fn random_map(profile: CloudProfile) -> (dds::Texture, Sky) {
    // Один рисунок на запуск: переходы между погодами меняют покрытие, а не переносят облака в новые места.
    static FIELD: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    let field = FIELD.get_or_init(|| {
        let seed = RandomState::new().hash_one(0u32) as u32;
        let (medium, fine) = (hash(seed), hash(seed ^ 1));
        let mut field = Vec::with_capacity((MAP_SIDE * MAP_SIDE) as usize);
        for y in 0..MAP_SIDE {
            for x in 0..MAP_SIDE {
                let p = [(x as f32 + 0.5) / MAP_SIDE as f32, 0.0, (y as f32 + 0.5) / MAP_SIDE as f32];
                field.push(0.65 * value(p, 4, seed) + 0.25 * value(p, 8, medium) + 0.10 * value(p, 16, fine));
            }
        }
        equalize(&mut field);
        field
    });
    let (mean, base, color, clear) = match profile {
        CloudProfile::Fair => (0.30, 0.0, [211, 215, 222], [0.30, 0.49, 0.76]),
        CloudProfile::Fog => (0.73, 0.48, [158, 161, 166], [0.54, 0.57, 0.61]),
        CloudProfile::Rain => (0.86, 0.64, [133, 140, 150], [0.46, 0.50, 0.57]),
        CloudProfile::Storm => (0.93, 0.74, [96, 104, 117], [0.38, 0.43, 0.52]),
    };
    let sky = Sky { clear, thickness: THIN + (THICK - THIN) * mean, seen: 1.0 - base };
    let coverage = (mean - base) / (1.0 - base);
    let edge = 0.25 * coverage.min(1.0 - coverage);
    let mut bytes = Vec::with_capacity(field.len() * 4);
    for &n in field {
        let cloud = if edge > 0.0 { smoothstep(1.0 - coverage - edge, 1.0 - coverage + edge, n) } else { coverage };
        let cover = base + (1.0 - base) * cloud;
        bytes.extend_from_slice(&[color[0], color[1], color[2], (cover * 255.0).round() as u8]);
    }
    (dds::Texture::from_rgba(MAP_SIDE, MAP_SIDE, bytes), sky)
}

static NOISE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

/// Шум уже посчитан (иначе — `None`, не ждёт).
fn noise_ready() -> Option<&'static [u8]> {
    NOISE.get().map(Vec::as_slice)
}

/// Посчитать шум фоновым потоком (один раз за запуск): ~0,3 с процессора — окно облака покажет, когда он готов.
fn bake_noise_in_background() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("шум облаков".into()).spawn(|| {
            noise();
        });
    });
}

/// Объёмный шум [`NOISE_SIDE`]³ RGBA8 с повтором: `r` — форма (Перлин — Ворли, равномерный 0…1), `g` — края (Ворли
/// трёх частот). Считается один раз за запуск.
pub fn noise() -> &'static [u8] {
    NOISE.get_or_init(|| {
        let n = NOISE_SIDE;
        let mut shape = vec![0.0f32; n * n * n];
        let mut edge = vec![0.0f32; n * n * n];
        for z in 0..n {
            for y in 0..n {
                for x in 0..n {
                    let p = [(x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32, (z as f32 + 0.5) / n as f32];
                    let fbm = value(p, 4, 1) * 0.5 + value(p, 8, 2) * 0.25 + value(p, 16, 3) * 0.15 + value(p, 32, 4) * 0.1;
                    let cells = worley(p, 3, 5) * 0.625 + worley(p, 6, 6) * 0.25 + worley(p, 12, 7) * 0.125;
                    let i = (z * n + y) * n + x;
                    // Клубы: Ворли даёт округлые бока, Перлин — неровность крупных масс.
                    shape[i] = fbm * 0.45 + cells * 0.55;
                    edge[i] = worley(p, 8, 8) * 0.625 + worley(p, 16, 9) * 0.25 + worley(p, 32, 10) * 0.125;
                }
            }
        }
        equalize(&mut shape);
        let (lo, hi) = edge.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        let mut out = Vec::with_capacity(n * n * n * 4);
        for (s, e) in shape.iter().zip(&edge) {
            let e = (e - lo) / (hi - lo).max(1.0e-6);
            out.extend_from_slice(&[(s * 255.0).round() as u8, (e * 255.0).round() as u8, 0, 255]);
        }
        out
    })
}

// --- Проход ---

/// Данные прохода (`Vc` в шейдере).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    /// x — период карты по миру, м; y, z — первая строка этого кадра и строка за последней; w — мировая высота середины слоя.
    grid: [f32; 4],
    camera: [f32; 4],
    /// x, y — мировые высоты низа и верха слоя, м; z — радиус видимости облаков, м.
    slab: [f32; 4],
    /// x — сила солнца (0 — ночь, ненастье слабее), y — ослабление на метр при наибольшей плотности.
    light: [f32; 4],
    /// x, y — размер повтора шума формы и краёв, м; z, w — снос шума с картой, м.
    noise: [f32; 4],
    /// Цвет неба без вспышки молнии (№248): карта хранит свет облаков, делённый на него, купол умножает на нынешний.
    sky: [f32; 4],
    /// Цвет солнца без вспышки.
    diffuse: [f32; 4],
    /// Направление на солнце (№309: замороженное на круг пересчёта, как и всё здесь).
    sun: [f32; 4],
    /// x — масштаб узора купола (`clouds.y`), y — доля новых облаков в плавной смене (`blend.x`).
    cover: [f32; 4],
}

const MARCH: &str = r#"
struct Vc {
    grid: vec4<f32>,
    camera: vec4<f32>,
    slab: vec4<f32>,
    light: vec4<f32>,
    noise: vec4<f32>,
    sky: vec4<f32>,
    diffuse: vec4<f32>,
    sun: vec4<f32>,
    cover: vec4<f32>,
};
@group(1) @binding(0) var<uniform> vc: Vc;

// Покрытие облаков в точке мира `xz` — `cloud_map_at` с долей смены и сносом круга пересчёта (`vc`), а не кадра (№309):
// иначе строки одного круга, посчитанные в разные кадры, расходились бы.
fn cover_at(xz: vec2<f32>) -> vec4<f32> {
    let uv = (xz + vc.noise.zw) * vc.cover.x + vec2<f32>(2.5);
    let m = textureSampleLevel(cloud_map, cloud_sampler, uv, 0.0);
    if (vc.cover.y < 1.0) {
        return mix(textureSampleLevel(cloud_map_prev, cloud_sampler, uv, 0.0), m, vc.cover.y);
    }
    return m;
}
@group(1) @binding(1) var vol_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(2) var noise_tex: texture_3d<f32>;
@group(1) @binding(3) var noise_sampler: sampler;

// Плотность 0…1 в мировой точке `p` с покрытием карты `cover`; `detail` — с краями.
fn density(p: vec3<f32>, cover: f32, detail: bool) -> f32 {
    let hf = (p.y - vc.slab.x) / (vc.slab.y - vc.slab.x);
    if (hf <= 0.0 || hf >= 1.0 || cover <= 0.01) {
        return 0.0;
    }
    // Плоское дно и скруглённый верх; гуще покрытие — выше облако.
    let top = mix(0.5, 1.0, cover);
    let shape = cover * smoothstep(0.0, 0.08, hf) * (1.0 - smoothstep(top * 0.55, top, hf));
    if (shape <= 0.005) {
        return 0.0;
    }
    // На ровном слабом покрытии видны одни и те же вершины шума через каждые 300 м.
    // Плавно меняем срез объёма вдоль трёх разных направлений в системе ветра.
    // Длины волн в несколько периодов шума сохраняют форму отдельных клубов.
    let xz = p.xz + vc.noise.zw;
    let phase = mat2x3<f32>(vec3<f32>(0.73, 1.61, -1.32),
                           vec3<f32>(1.83, -0.92, -1.17)) * (xz / vc.noise.x);
    // Наклон куба шума относительно слоя убирает ряды одинаковых пиков у его основания.
    let tilt = mat3x3<f32>(vec3<f32>(0.8, 0.6, 0.0),
                          vec3<f32>(-0.54, 0.72, 0.43589),
                          vec3<f32>(0.261534, -0.348712, 0.9));
    let q = tilt * vec3<f32>(xz.x, p.y, xz.y) + (0.21 * vc.noise.x) * sin(phase);
    let n = textureSampleLevel(noise_tex, noise_sampler, q / vc.noise.x, 0.0).r;
    // Клубы при любом покрытии: шум равномерен, выше `1 − shape` — доля `shape` объёма. Форму облаков текстуры не
    // повторяем (решение пользователя 11.11.2026): прежняя полупрозрачная пелена слабого покрытия с цветом облака без
    // своего рассеяния солнца тонула в небе — на ясном небе облаков не было видно.
    var d = clamp((n - (1.0 - shape)) / shape, 0.0, 1.0);
    if (detail && d > 0.0) {
        let e = textureSampleLevel(noise_tex, noise_sampler, q / vc.noise.y, 0.0).g;
        d = clamp(d - (1.0 - e) * 0.35 * (1.0 - d), 0.0, 1.0);
    }
    return d;
}

// Свет облака `lit` без пересвета (пользователь 11.11.2026: у солнца — белые пятна): до яркости облака оригинала `base`
// как есть, выше — доля сверх неё `x` сжимается в `x / (1 + x)` запаса до белого (по наибольшему каналу, оттенок тот же).
// Белым облако не становится, и подсветка солнцем остаётся градиентом: белые облака оригинала оставляют запаса на
// проценты, и сжатие по абсолютному избытку клало всю освещённую сторону в плоское белое.
fn no_glare(lit: vec3<f32>, base: vec3<f32>) -> vec3<f32> {
    let b = max(lit.r, max(lit.g, lit.b));
    let k = min(max(base.r, max(base.g, base.b)), 1.0);
    if (b <= k) {
        return lit;
    }
    let x = (b - k) / max(k, 1.0e-3);
    return lit * ((k + (1.0 - k) * x / (1.0 + x)) / b);
}

@compute @workgroup_size(8, 8, 1)
fn march(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(vol_out);
    // Строки карты этого кадра — от `grid.y` до `grid.z`.
    let texel = vec2<u32>(id.x, id.y + u32(vc.grid.y));
    if (texel.x >= dims.x || texel.y >= min(dims.y, u32(vc.grid.z))) {
        return;
    }
    // Точка карты — точка середины слоя в системе облаков (мир + снос ветром `noise.zw`, x, z с повтором через `grid.x`
    // м); из её повторов — ближайший к камере. Узор карты стоит и при езде, и при сносе (облака плывут ~90 м/с): строки,
    // посчитанные в разные кадры, не сдвинуты друг относительно друга.
    let world = (vec2<f32>(texel) + 0.5) / vec2<f32>(dims) * vc.grid.x - vc.noise.zw;
    let delta = world - vc.camera.xz - vc.grid.x * round((world - vc.camera.xz) / vc.grid.x);
    let r = length(delta);
    if (r > vc.slab.z || abs(vc.grid.w - vc.camera.y) < 1.0e-6) {
        textureStore(vol_out, texel, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        return;
    }
    // Луч из камеры через эту точку середины слоя. Ограничиваем его границами слоя и кругом карты.
    let dir = normalize(vec3<f32>(delta.x, vc.grid.w - vc.camera.y, delta.y));
    let vertical = sign(dir.y) * max(abs(dir.y), 1.0e-9);
    let t_bottom = (vc.slab.x - vc.camera.y) / vertical;
    let t_top = (vc.slab.y - vc.camera.y) / vertical;
    let t_in = max(min(t_bottom, t_top), 0.0);
    let t_out = min(max(t_bottom, t_top), vc.slab.z / max(length(dir.xz), 1.0e-6));
    var trans = 1.0;
    var light = vec3<f32>(0.0);
    if (t_out > t_in) {
        let sun = normalize(vc.sun.xyz);
        // Цвета — без вспышки молнии (№248): карта пересчитывается по 1/32 строк за кадр, и строки, посчитанные во
        // вспышке, ложились на купол светлыми полосами к точке схода (строки — линии мира). Вспышку даёт купол.
        let tint = vc.diffuse.rgb / max(max(vc.diffuse.r, vc.diffuse.g), max(vc.diffuse.b, 0.001));
        let sun_k = vc.light.x;
        var dists = array<f32, 3>(15.0, 55.0, 160.0);
        // Точки посередине отрезков (без случайного сдвига: он давал зерно, мерцавшее при езде).
        var t_prev = t_in;
        for (var i = 1; i <= STEPS + 1; i = i + 1) {
            let t_next = mix(t_in, t_out, min((f32(i) - 0.5) / f32(STEPS), 1.0));
            let t = 0.5 * (t_prev + t_next);
            let dt = t_next - t_prev;
            t_prev = t_next;
            let p = vc.camera.xyz + dir * t;
            let m = cover_at(p.xz);
            let d = density(p, m.a, true);
            if (d <= 0.0) {
                continue;
            }
            // Доля солнца, дошедшая до точки сквозь облако: несколько шагов к солнцу.
            var od = 0.0;
            var s_prev = 0.0;
            for (var j = 0; j < 3; j = j + 1) {
                let s = dists[j];
                let q = p + sun * (0.5 * (s_prev + s));
                od = od + density(q, cover_at(q.xz).a, false) * (s - s_prev);
                s_prev = s;
            }
            od = od * vc.light.y;
            // Многократное рассеяние — второй, пологий член ослабления.
            let ms = exp(-od) + 0.5 * exp(-od * 0.2);
            let hf = clamp((p.y - vc.slab.x) / (vc.slab.y - vc.slab.x), 0.0, 1.0);
            // Цвет облака оригинала (текстура × цвет неба × 2) — в среднем облако такое, как на куполе: рассеянный свет
            // снизу чуть темнее, сверху светлее; солнце высветляет освещённые бока. Рассеяние солнца — равномерное во все
            // стороны: лепесток вперёд (Хеньи — Гринстейн 0,6, у солнца ×5) давал облакам в стороне солнца пересвет
            // (пользователь 11.11.2026).
            let base = m.rgb * vc.sky.rgb * 2.0;
            let lit = no_glare(base * (mix(0.95, 1.25, hf) * (1.0 - 0.2 * sun_k) + tint * (sun_k * 0.5 * ms)), base);
            let a = exp(-d * vc.light.y * dt);
            light = light + trans * (1.0 - a) * lit;
            trans = trans * a;
            if (trans < 0.01) {
                break;
            }
        }
    }
    // Свет — в долях цвета неба: купол умножает на нынешний (`sky.wgsl`), со вспышкой — у всей карты разом.
    textureStore(vol_out, texel, vec4<f32>(light / max(vc.sky.rgb, vec3<f32>(1.0e-3)), trans));
}
"#;

/// Сторона карты облаков, точек.
pub const MAP_RES: u32 = 1024;
/// За сколько секунд набирается карта, с (№309): темп — по настоящему времени, а не по кадрам, — запаздывание неба
/// (до двух наборов) ограничено в секундах, а цена кадра падает с частотой кадров (на 144 Гц — ~14 строк за кадр против
/// прежних 32). Предел — [`MARGIN`]: за 2·`CYCLE` камера в системе облаков (снос ~45 м/с и езда до ~40 м/с) уходит не
/// дальше ~85 м.
const CYCLE: f32 = 0.5;
/// Наибольший шаг часов за кадр, с: после долгого кадра карта не досчитывается рывком.
const MAX_DT: f32 = 0.1;
/// Камера сдвинулась за кадр дальше этого (телепорт, переезд, смена камеры) — карта пересчитывается целиком сразу, м.
const JUMP: f32 = 40.0;
/// Запас периода карты сверх видимого круга, м: за два круга пересчёта (купол показывает карту, снятую до двух кругов
/// назад, №309) камера не уходит дальше — точка круга не попадёт на чужой повтор карты.
const MARGIN: f32 = 120.0;

/// Период карты по миру, м: видимый круг облаков (`fade_end` — где купол растворяется до конца) с запасом.
pub fn period(fade_end: f32) -> f32 {
    2.0 * (fade_end + MARGIN)
}

/// Мировые высоты низа и верха слоя: `ground` — средняя высота рельефа, `dome` — высота купола над землёй.
pub fn layer(ground: f32, dome: f32, thickness: f32) -> (f32, f32) {
    let depth = dome * thickness;
    let altitude = ground + dome;
    (altitude - depth * 0.35, altitude + depth * 0.65)
}

/// Проход объёмных облаков: карта облаков ([`MAP_RES`]², `rgb` — свет облаков, `a` — доля неба за ними), точка карты —
/// точка середины слоя в мире (x, z с повтором через [`period`]), значение — луч из камеры через неё. Как текстура
/// купола у оригинала: купол читает её одной выборкой, поворот камеры ничего не стоит; пересчёт — по строкам,
/// за [`CYCLE`] с, и при езде узор карты не сдвигается (привязан к миру).
///
/// Карт три — слои одной текстуры (№309): прежняя и новая готовые, купол плавно переходит с прежней на новую за круг
/// ([`VClouds::advance`]), а третья набирается по строкам — вся с одними данными (камера, снос, солнце, цвета,
/// покрытие), замороженными в начале круга. Раньше строки одной карты считались с данными своего кадра: при быстром
/// сносе и в смене времени суток соседние строки расходились — полосы и дрожь.
pub struct VClouds {
    /// Флажок включён: карты в полный размер, иначе 1×1.
    on: bool,
    texture: wgpu::Texture,
    /// Все три карты — купол читает прежнюю и новую по номерам слоёв (`Globals::vblend`).
    view: wgpu::TextureView,
    /// Каждая карта отдельно — цель записи прохода.
    layers: [wgpu::TextureView; 3],
    /// Объёмный шум ([`noise`]) — заводится при первом включении.
    noise: Option<wgpu::TextureView>,
    sampler: wgpu::Sampler,
    /// Конвейер — при первом включении.
    pipeline: Option<wgpu::ComputePipeline>,
    globals_layout: wgpu::BindGroupLayout,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Привязки прохода по цели записи.
    binds: [Option<wgpu::BindGroup>; 3],
    /// Слой прежней карты: новая — следующий, набираемая — за ним (по кругу).
    turn: usize,
    /// Очередная строка набираемой карты ([`MAP_RES`] — набрана, ждёт смены в [`VClouds::advance`]).
    row: u32,
    /// Строк, причитающихся по часам, но ещё не посчитанных (доли строки копятся).
    owed: f32,
    /// Часы прошлого кадра.
    clock: Option<std::time::Instant>,
    /// Доля новой карты на куполе: растёт с набором и не убывает до смены карт (после [`VClouds::restart`] стоит).
    shown: f32,
    /// Место камеры прошлого кадра (`None` — карты пусты, пересчёт целиком).
    last: Option<glam::Vec3>,
}

/// Карты полусферы (три слоя), заполненные «облаков нет» (свет 0, доля неба 1): до первого пересчёта (шум ещё
/// считается) небо чистое.
fn map_texture(device: &wgpu::Device, queue: &wgpu::Queue, side: u32) -> (wgpu::Texture, wgpu::TextureView, [wgpu::TextureView; 3]) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("объёмные облака"),
        size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 3 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    // Rgba16Float: 0, 0, 0 и 1,0 (0x3C00).
    let texel: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x00, 0x3C];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        &texel.repeat((side * side * 3) as usize),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 8), rows_per_image: Some(side) },
        wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 3 },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
    let layers = std::array::from_fn(|i| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: i as u32,
            array_layer_count: Some(1),
            ..Default::default()
        })
    });
    (texture, view, layers)
}

/// Исходник шейдера прохода (после `globals.wgsl`).
fn source() -> String {
    format!("{}\nconst STEPS: i32 = {STEPS};\n{MARCH}", crate::render::wgsl::GLOBALS)
}

impl VClouds {
    /// `globals_layout` — группа 0 кадра (видна и вычислительным шейдерам). Шум и конвейер — при первом включении:
    /// без флажка загрузка карты их не считает.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, globals_layout: &wgpu::BindGroupLayout) -> Self {
        let compute = wgpu::ShaderStages::COMPUTE;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vclouds"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: compute, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: compute, ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: FORMAT, view_dimension: wgpu::TextureViewDimension::D2 }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: compute, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D3, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 3, visibility: compute, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("vclouds"), size: std::mem::size_of::<Params>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("шум облаков"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (texture, view, layers) = map_texture(device, queue, 1);
        VClouds { on: false, texture, view, layers, noise: None, sampler, pipeline: None, globals_layout: globals_layout.clone(), layout, params, binds: [None, None, None], turn: 0, row: 0, owed: 0.0, clock: None, shown: 1.0, last: None }
    }

    /// Конвейер прохода.
    fn pipeline(device: &wgpu::Device, globals_layout: &wgpu::BindGroupLayout, layout: &wgpu::BindGroupLayout) -> wgpu::ComputePipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("vclouds"), source: wgpu::ShaderSource::Wgsl(source().into()) });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("vclouds"), bind_group_layouts: &[globals_layout, layout], push_constant_ranges: &[] });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vclouds"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("march"),
            compilation_options: Default::default(),
            cache: None,
        })
    }

    /// Объёмный шум на видеокарте.
    fn noise_texture(device: &wgpu::Device, queue: &wgpu::Queue, noise: &[u8]) -> wgpu::TextureView {
        let side = NOISE_SIDE as u32;
        let noise_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("шум облаков"),
            size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: side },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &noise_tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            noise,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: Some(side) },
            wgpu::Extent3d { width: side, height: side, depth_or_array_layers: side },
        );
        noise_tex.create_view(&Default::default())
    }

    /// Карты облаков (три слоя) для привязки 3 купола (`sky.wgsl`).
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Карта в полный размер (`on`) или 1×1. Истина — текстура сменилась: привязки купола собрать заново.
    pub fn ensure(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, on: bool) -> bool {
        if on == self.on {
            return false;
        }
        if on && self.pipeline.is_none() {
            self.pipeline = Some(Self::pipeline(device, &self.globals_layout, &self.layout));
            // Шум — фоновым потоком в окне (рывок ~0,3 с при включении), снимок ждёт его здесь.
            if super::loader::is_async() {
                bake_noise_in_background();
            } else {
                self.noise = Some(Self::noise_texture(device, queue, noise()));
            }
        }
        self.on = on;
        (self.texture, self.view, self.layers) = map_texture(device, queue, if on { MAP_RES } else { 1 });
        self.binds = [None, None, None];
        self.last = None;
        true
    }

    /// Начать набираемую карту заново (сменились карты покрытия: строки, уже посчитанные по прежним, разошлись бы с
    /// новыми). Купол тем временем доходит до новой готовой и стоит на ней.
    pub fn restart(&mut self) {
        self.row = 0;
    }

    /// Режим размещения сменился: в следующем кадре сразу показать новую карту и её тени.
    pub fn invalidate(&mut self) {
        self.last = None;
    }

    /// Ход кадра до записи данных кадра: набранная карта становится новой, новая — прежней. Возвращает `vblend` купола:
    /// x — доля новой карты, y, z — слои прежней и новой.
    pub fn advance(&mut self) -> [f32; 4] {
        if self.row >= MAP_RES {
            self.turn = (self.turn + 1) % 3;
            self.row = 0;
            self.shown = 0.0;
        }
        // Строки этого кадра — по часам; доля новой — сколько набрано с ними.
        let now = std::time::Instant::now();
        let dt = self.clock.map_or(0.0, |c| now.duration_since(c).as_secs_f32().min(MAX_DT));
        self.clock = Some(now);
        self.owed = (self.owed + MAP_RES as f32 * dt / CYCLE).min(MAP_RES as f32);
        self.shown = self.shown.max(((self.row as f32 + self.owed) / MAP_RES as f32).min(1.0));
        [self.shown, self.turn as f32, ((self.turn + 1) % 3) as f32, 0.0]
    }

    /// Очередные строки набираемой карты. `globals` — группа 0 кадра (данные записаны); `slab` — мировые высоты низа и верха слоя
    /// ([`layer`]), `range` — радиус видимости облаков; `sun` — сила солнца;
    /// `shift` — снос узора купола, м; `calm` — цвета неба и солнца без вспышки молнии; `sun_dir` — на солнце; `cover` —
    /// масштаб узора купола и доля новых облаков в плавной смене. Всё это берётся в начале круга и держится до конца.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, globals: &wgpu::BindGroup, camera: glam::Vec3, slab: (f32, f32), range: f32, sun: f32, shift: f32, calm: (glam::Vec3, glam::Vec3), sun_dir: glam::Vec3, cover: (f32, f32)) {
        if self.on && self.noise.is_none() {
            // Шум досчитан фоном — на видеокарту; до того облаков нет (карта пуста — небо чистое).
            let Some(ready) = noise_ready() else { return };
            self.noise = Some(Self::noise_texture(device, queue, ready));
        }
        let (true, Some(noise), Some(pipeline)) = (self.on, &self.noise, &self.pipeline) else { return };
        // Пустая карта или скачок камеры — все три целиком сейчас; иначе — очередная строка круга.
        let full = self.last.is_none_or(|l| l.distance(camera) > JUMP);
        self.last = Some(camera);
        // Строки этого кадра (сколько причитается по часам, [`VClouds::advance`]).
        let rows = if full { MAP_RES } else { (self.owed as u32).min(MAP_RES - self.row) };
        if rows == 0 {
            return;
        }
        if full || self.row == 0 {
            let params = Params {
                grid: [period(range), 0.0, 0.0, 0.5 * (slab.0 + slab.1)],
                camera: camera.extend(1.0).into(),
                slab: [slab.0, slab.1, range, 0.0],
                light: [sun, EXTINCTION, 0.0, 0.0],
                noise: [NOISE_SCALE, DETAIL_SCALE, shift, shift],
                sky: calm.0.extend(1.0).into(),
                diffuse: calm.1.extend(1.0).into(),
                sun: sun_dir.extend(0.0).into(),
                cover: [cover.0, cover.1, 0.0, 0.0],
            };
            queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        }
        // Строки — в данных прохода (остальное в них заморожено на набор).
        let first = if full { 0 } else { self.row };
        queue.write_buffer(&self.params, 4, bytemuck::cast_slice(&[first as f32, (first + rows) as f32]));
        let work = if full { self.turn } else { (self.turn + 2) % 3 };
        let bind = self.binds[work].get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("vclouds"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.layers[work]) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(noise) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            })
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("vclouds"), timestamp_writes: None });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, globals, &[]);
            pass.set_bind_group(1, &*bind, &[]);
            pass.dispatch_workgroups(MAP_RES.div_ceil(8), rows.div_ceil(8), 1);
        }
        if full {
            // Прежняя, новая и набираемая — одна и та же карта: купол стоит на ней, следующий круг набирается с нуля.
            for layer in 1..3 {
                let at = |z: usize| wgpu::TexelCopyTextureInfo { texture: &self.texture, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: ((self.turn + z) % 3) as u32 }, aspect: wgpu::TextureAspect::All };
                encoder.copy_texture_to_texture(at(0), at(layer), wgpu::Extent3d { width: MAP_RES, height: MAP_RES, depth_or_array_layers: 1 });
            }
            self.row = 0;
            self.owed = 0.0;
            self.shown = 1.0;
        } else {
            self.row += rows;
            self.owed -= rows as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Шейдер прохода разбирается и проверяется naga (как его соберёт wgpu).
    #[test]
    fn vclouds_shader_validates() {
        let source = source();
        let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all()).validate(&module).unwrap();
    }

    fn texture(f: impl Fn(usize, usize) -> [u8; 3]) -> dds::Texture {
        let n = 64;
        let mut rgba = Vec::with_capacity(n * n * 4);
        for y in 0..n {
            for x in 0..n {
                let c = f(x, y);
                rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        dds::Texture::from_rgba(n as u32, n as u32, rgba)
    }

    fn cover_at(map: &dds::Texture, x: usize, y: usize) -> f32 {
        map.decode_rgba()[(y * MAP_SIDE as usize + x) * 4 + 3] as f32 / 255.0
    }

    /// Голубое небо с белым пятном: под пятном — облако, на голубом — небо, цвет неба — голубой.
    #[test]
    fn blue_sky_with_white_patch() {
        let (map, sky) = analyze(&texture(|x, y| if (20..44).contains(&x) && (20..44).contains(&y) { [240, 240, 245] } else { [80, 130, 210] }));
        assert!(cover_at(&map, 64, 64) > 0.9, "пятно {}", cover_at(&map, 64, 64));
        assert!(cover_at(&map, 5, 5) < 0.1, "небо {}", cover_at(&map, 5, 5));
        assert!(sky.clear[2] > 0.75 && sky.clear[0] < 0.4, "{:?}", sky.clear);
    }

    #[test]
    fn random_cloud_profiles_share_a_field_and_grow_with_bad_weather() {
        let (fair, fair_sky) = random_map(CloudProfile::Fair);
        let clear = fair.decode_rgba();
        assert_eq!(clear, random_map(CloudProfile::Fair).0.decode_rgba());
        assert!(clear.chunks_exact(4).any(|p| p[3] == 0));
        assert!(clear.chunks_exact(4).any(|p| p[3] == 255));
        let mut previous = clear;
        let mut thickness = fair_sky.thickness;
        for profile in [CloudProfile::Fog, CloudProfile::Rain, CloudProfile::Storm] {
            let (map, sky) = random_map(profile);
            assert!(sky.thickness > thickness);
            let rgba = map.decode_rgba();
            for (cloud, before) in rgba.chunks_exact(4).zip(previous.chunks_exact(4)) {
                assert!(cloud[3] >= before[3]);
                assert!(cloud[0] < before[0]);
            }
            (previous, thickness) = (rgba, sky.thickness);
        }
    }

    /// Серая текстура без синего неба (пасмурно, дождь) — сплошной слой.
    #[test]
    fn grey_texture_is_overcast() {
        let (map, sky) = analyze(&texture(|x, y| {
            let v = 140 + ((x * 7 + y * 13) % 40) as u8;
            [v, v, v + 3]
        }));
        let rgba = map.decode_rgba();
        let least = rgba.chunks(4).map(|p| p[3]).min().unwrap() as f32 / 255.0;
        assert!(least >= 0.69, "наименьшее покрытие {least}");
        assert!(sky.thickness > 0.5);
    }

    /// Настоящие текстуры неба: почти ясное — мало облаков, пасмурное — сплошь, облачное — между.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn real_sky_textures() {
        let dir = crate::test_snapshot().join("data/weathertexs");
        let mean = |name: &str| dds::load(&dir.join(name)).ok().map(|t| {
            let (map, _) = analyze(&t);
            map.decode_rgba().chunks(4).map(|p| p[3] as f32).sum::<f32>() / (MAP_SIDE * MAP_SIDE) as f32 / 255.0
        });
        // Сводка по всем текстурам (`--nocapture`): покрытие, цвет неба, толщина.
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if let Ok(t) = dds::load(&e.path()) {
                let (map, sky) = analyze(&t);
                let cover = map.decode_rgba().chunks(4).map(|p| p[3] as f32).sum::<f32>() / (MAP_SIDE * MAP_SIDE) as f32 / 255.0;
                eprintln!("{:22} покрытие {cover:.2} небо {:.2?} толщина {:.2}", e.file_name().to_string_lossy(), sky.clear, sky.thickness);
            }
        }
        let (Some(clear), Some(cloudy), Some(overcast)) = (mean("skyclear3.dds"), mean("skycloudy.dds"), mean("skyovercast.dds")) else { panic!("нет текстур неба в снимке") };
        assert!(clear < 0.1, "skyclear3 {clear}");
        assert!(overcast > 0.7, "skyovercast {overcast}");
        assert!(cloudy > clear && cloudy < overcast, "skycloudy {cloudy}");
    }

    /// Шум формы равномерен: доля выше `1 − c` — около `c`.
    #[test]
    fn shape_noise_is_uniform() {
        let n = noise();
        let above = n.chunks(4).filter(|p| p[0] as f32 / 255.0 > 0.7).count() as f32 / (n.len() / 4) as f32;
        assert!((above - 0.3).abs() < 0.02, "{above}");
    }
}
