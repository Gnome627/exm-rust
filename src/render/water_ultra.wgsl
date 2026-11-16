// Вода «Ультра» (№263, решение пользователя 16.11.2026: красивая вода без оглядки на ванильный стиль). Склеивается
// с `water.wgsl` в одну программу (`WaterPass::pipelines`): берёт её привязки, `refracted` и `reflected`.
//
// Поверхность — сумма волн Герстнера: точки ходят по кругу, гребни острее впадин. Числа — из физики, а не подбором:
// - ветер U = 10 м/с на единицу `waterSpeed` погоды (сглаженной, `w.motion.y`), курс — `waterCourseAngle`;
// - средний квадрат наклона всей ряби — по Коксу и Манку: 0,003 + 0,00512·U;
// - он делится поровну на логарифм длины волны от самой длинной (`SEA_LONGEST`) до капиллярной (1,7 см): волны с
//   шагом длины ×0,72 берут каждая свою долю, а что короче нарисованных — шероховатость блика (GGX);
// - скорость — дисперсия глубокой воды ω = √(g·k), на мели волна гаснет как tanh(k·h);
// - горизонтальный ход Q ≤ 1 / Σ наклонов: поверхность не перехлёстывается ни при каком ветре.
// Волна короче шести точек экрана сходит на нет, и её наклон переходит в шероховатость: вдали не мерцает, а блик
// расплывается солнечной дорожкой — по построению, без подстройки по расстоянию.

const SEA_WAVES: i32 = 16;
// Первые четыре (48…18 м) двигают сетку: её шаг 4 м (`water_mesh`) передаёт волну не короче 8 м с запасом вдвое.
const SEA_DISPLACED: i32 = 4;
const SEA_LONGEST: f32 = 48.0;
const SEA_RATIO: f32 = 0.72;
const SEA_CAPILLARY: f32 = 0.017;
const SEA_SPREAD: f32 = 0.9;
const GRAVITY: f32 = 9.81;
const PI: f32 = 3.14159265;
// Рассеяние света в чистой озёрной воде, 1/м, и его вытянутость вперёд (Хеньи — Гринстейн).
const SEA_SCATTER: f32 = 0.2;
const SEA_FORWARD: f32 = 0.6;

struct Sea {
    // Смещение точки поверхности от покоя.
    offset: vec3<f32>,
    // Наклон по осям x, z (как `slope` высокой воды: нормаль = (slope.x, 1 − pinch, slope.y)).
    slope: vec2<f32>,
    // Сжатие поверхности к гребню: 1 − pinch — якобиан горизонтального хода; у нуля волна рушится — барашек.
    pinch: f32,
    // Средний квадрат наклона волн, которые не нарисованы (короче точек экрана), — в шероховатость блика.
    hidden: f32,
    // Дисперсия сжатия всех волн (и не нарисованных): по ней порог барашков (`sea_caps`).
    chop: f32,
};

// Барашки: доля пены на море по ветру — закон Монахэна W = 3,84·10⁻⁶·U^3,41. Сжатие — сумма многих независимых волн,
// оно распределено почти нормально; пена — где сжатие выше квантиля 1 − W (Абрамовиц — Стегун 26.2.23). Так площадь
// пены следует за ветром сама: при 3 м/с её нет, при 12 м/с — около 2 %.
fn sea_caps(pinch: f32, chop: f32) -> f32 {
    let cover = clamp(3.84e-6 * pow(10.0 * w.motion.y, 3.41), 1.0e-6, 0.5);
    let r = sqrt(-2.0 * log(cover));
    let z = r - (2.515517 + 0.802853 * r + 0.010328 * r * r) / (1.0 + 1.432788 * r + 0.189269 * r * r + 0.001308 * r * r * r);
    let sigma = sqrt(chop);
    return smoothstep(z * sigma, (z + 1.0) * sigma, pinch);
}

// Средний квадрат наклона всей ряби по ветру погоды (Кокс — Манк).
fn sea_mss() -> f32 {
    return 0.003 + 0.00512 * 10.0 * w.motion.y;
}

// Сумма `count` первых волн в точке покоя `xz` при глубине `depth`; `foot` — метров на точку экрана (0 — все волны).
fn sea(xz: vec2<f32>, depth: f32, count: i32, foot: f32) -> Sea {
    let total = log(SEA_LONGEST / SEA_CAPILLARY);
    let share = log(1.0 / SEA_RATIO) / total;
    // Наклон одной волны: её средний квадрат s²/2 — своя доля.
    let s = sqrt(2.0 * sea_mss() * share);
    let q = min(1.0, 1.0 / (s * f32(SEA_WAVES)));
    // Курс волн — как ход большой карты нормалей оригинала (`big_uv` в `water.wgsl`).
    let wind = -vec2<f32>(w.sizes.w, w.sizes.z);
    let t = w.clock.x;
    var out: Sea;
    out.offset = vec3<f32>(0.0);
    out.slope = vec2<f32>(0.0);
    out.pinch = 0.0;
    out.hidden = 0.0;
    out.chop = 0.0;
    var lambda = SEA_LONGEST;
    for (var i = 0; i < count; i = i + 1) {
        let k = 2.0 * PI / lambda;
        // Направления и фазы — последовательности золотого сечения: без повторяющегося узора.
        let turn = SEA_SPREAD * (fract(f32(i) * 0.618034) * 2.0 - 1.0);
        let dir = vec2<f32>(wind.x * cos(turn) - wind.y * sin(turn), wind.x * sin(turn) + wind.y * cos(turn));
        let phase = k * dot(dir, xz) - sqrt(GRAVITY * k) * t + fract(f32(i) * 0.7548777) * 2.0 * PI;
        let shallow = tanh(k * max(depth, 0.0));
        let seen = select(1.0, smoothstep(2.0, 6.0, lambda / foot), foot > 0.0);
        let slope = s * shallow * seen;
        let amp = slope / k;
        let c = cos(phase);
        let n = sin(phase);
        out.offset += vec3<f32>(dir.x * q * amp * c, amp * n, dir.y * q * amp * c);
        out.slope -= dir * slope * c;
        out.pinch += q * slope * n;
        out.hidden += (1.0 - seen) * 0.5 * (s * shallow) * (s * shallow);
        out.chop += 0.5 * (q * s * shallow) * (q * s * shallow);
        lambda = lambda * SEA_RATIO;
    }
    return out;
}

// Смещение вершины сетки (`vs`): длинные волны. `fade` — стык с прибоем и внешним морем, как у высокой воды.
fn sea_vertex(pos: vec3<f32>, fade: f32) -> vec3<f32> {
    return sea(pos.xz, water_depth(pos), SEA_DISPLACED, 0.0).offset * fade;
}

// Солнечный блик по GGX: `a2` — квадрат шероховатости, равный среднему квадрату не нарисованных наклонов.
fn sea_sun(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, a2: f32) -> f32 {
    let h = normalize(v + l);
    let nh = max(dot(n, h), 0.0);
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 0.001);
    let d = a2 / (PI * (nh * nh * (a2 - 1.0) + 1.0) * (nh * nh * (a2 - 1.0) + 1.0));
    let vis = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2) + 0.00001);
    let f = 0.02 + 0.98 * pow(1.0 - max(dot(v, h), 0.0), 5.0);
    return d * vis * f * nl;
}

fn sea_fs(px: vec2<f32>, world: vec3<f32>, base: vec3<f32>) -> vec3<f32> {
    let view = normalize(g.camera.xyz - world);
    let outside = any(base.xz < vec2<f32>(0.0)) || any(base.xz > vec2<f32>(g.params.x));
    let depth = select(water_depth(base), max(water_depth(base), 5.0), outside);
    let foot = max(length(dpdx(base.xz)), length(dpdy(base.xz)));
    let field = sea(base.xz, depth, SEA_WAVES, foot);
    let wake = ripple_at(world.xz);
    let slope = field.slope - wake.yz;
    let normal = normalize(vec3<f32>(slope.x, max(1.0 - field.pinch, 0.05), slope.y));
    let fresnel = 0.02 + 0.98 * pow(1.0 - clamp(dot(view, normal), 0.0, 1.0), 5.0);
    let deep = vec3<f32>(0.10, 0.20, 0.22) * min(vec3<f32>(1.0), g.ambient.rgb + g.diffuse.rgb);
    let env = reflected(world, base.y, view, normal, slope);
    // Свет солнца: освещённость π·diffuse (белая поверхность по Ламберту даёт diffuse, как у моделей). Без теней
    // погоды (пасмурно) солнца нет — нет ни блика, ни просвета гребней.
    let l = normalize(g.sun.xyz);
    var sun = vec3<f32>(0.0);
    if (g.weather.z > 0.5 && l.y > 0.0) {
        sun = PI * g.diffuse.rgb * sun_visibility(world) * cloud_light(world);
    }
    // Шероховатость: капиллярная рябь короче нарисованных волн и то, что погасло по точкам экрана.
    let below = log(SEA_LONGEST * pow(SEA_RATIO, f32(SEA_WAVES)) / SEA_CAPILLARY) / log(SEA_LONGEST / SEA_CAPILLARY);
    let a2 = clamp(sea_mss() * below + field.hidden, 0.0004, 1.0);
    let spec = sun * sea_sun(normal, view, l, a2);
    // Просвет гребня: солнце за волной проходит толщу над средним уровнем (туда и обратно) и рассеивается к глазу.
    let path = max(field.offset.y, 0.0) * 2.0;
    let mu = dot(view, -l);
    let hg = (1.0 - SEA_FORWARD * SEA_FORWARD) / (4.0 * PI * pow(1.0 + SEA_FORWARD * SEA_FORWARD - 2.0 * SEA_FORWARD * mu, 1.5));
    let glow = sun * SEA_SCATTER * path * hg * exp(-WATER_ABSORB * path) * smoothstep(0.0, 0.1, l.y);
    // Барашки (`sea_caps`); рваный край — карта мелких волн, бегущая с ветром.
    let t = w.clock.x * 0.25;
    let speck = textureSample(small_wave, wave_sampler, base.xz * 0.21 + vec2<f32>(t * 0.031, -t * 0.023)).r;
    let cap = sea_caps(field.pinch, field.chop) * smoothstep(0.3, 0.6, speck);
    return refracted(px, world, normal, fresnel, deep, env, spec, t, wake, glow, cap);
}
