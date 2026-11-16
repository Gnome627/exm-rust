// Вода «Ультра» (№263, решение пользователя 16.11.2026: красивая вода без оглядки на ванильный стиль). Склеивается
// с `water.wgsl` в одну программу (`WaterPass::pipelines`): берёт её привязки, `refracted` и `reflected`.
//
// Волны — спектром (№264, `ocean.rs`): три каскада по ветру погоды. Числа — от физики, не подбором:
// - уровень спектра — средний квадрат наклона по Коксу и Манку, ход гребней ≤ 1 (поверхность не перехлёстывается);
// - каскад со стороной L ведёт волны от L/4: на мели его волны гаснут как tanh(k·h) с k = 8π/L;
// - мипы каскадов хранят квадраты наклонов: размытая рябь (E[s²] − E[s]²) — шероховатость блика GGX, вдали дорожка
//   расплывается, а не мерцает;
// - пена: барашки живут секунды (порог — закон Монахэна, `Sea::new`), за машиной — где наклон её волн выше предела
//   Стокса. У берега — полосы прибоя оригинала (Beachsets): волны здесь на мели гаснут (tanh), а не растут, и критерий
//   обрушения по глубине (Маккоуэн) либо не срабатывает, либо заливает пеной всю мель брода.

const PI: f32 = 3.14159265;
// Рассеяние света в чистой озёрной воде, 1/м, и его вытянутость вперёд (Хеньи — Гринстейн).
const SEA_SCATTER: f32 = 0.2;
const SEA_FORWARD: f32 = 0.6;
// Предел крутизны волны Стокса: H/λ = 1/7, наибольший наклон π/7.
const STOKES_SLOPE: f32 = 0.45;

@group(1) @binding(9) var ocean_disp: texture_2d_array<f32>;
@group(1) @binding(10) var ocean_slope: texture_2d_array<f32>;
@group(1) @binding(11) var ocean_jac: texture_2d_array<f32>;
@group(1) @binding(12) var ocean_sampler: sampler;

// Мель для каскада `c`: его волны (от L/4) гаснут как tanh(k·h).
fn sea_shallow(c: i32, depth: f32) -> f32 {
    return tanh(8.0 * PI / w.cascades[c] * max(depth, 0.0));
}

// Смещение вершины сетки (`vs`): длинные волны каскада 0. `fade` — стык с прибоем и внешним морем, как у высокой воды.
fn sea_vertex(pos: vec3<f32>, fade: f32) -> vec3<f32> {
    let d = textureSampleLevel(ocean_disp, ocean_sampler, pos.xz / w.cascades.x, 0, 0.0).xyz;
    return d * sea_shallow(0, water_depth(pos)) * fade;
}

// Солнечный блик по GGX: `a2` — квадрат шероховатости, равный среднему квадрату не нарисованных наклонов.
fn sea_sun(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, a2: f32) -> f32 {
    let h = normalize(v + l);
    let nh = max(dot(n, h), 0.0);
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 0.001);
    let q = nh * nh * (a2 - 1.0) + 1.0;
    let d = a2 / (PI * q * q);
    let vis = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2) + 0.00001);
    let f = 0.02 + 0.98 * pow(1.0 - max(dot(v, h), 0.0), 5.0);
    return d * vis * f * nl;
}

fn sea_fs(px: vec2<f32>, world: vec3<f32>, base: vec3<f32>) -> vec3<f32> {
    let view = normalize(g.camera.xyz - world);
    let outside = any(base.xz < vec2<f32>(0.0)) || any(base.xz > vec2<f32>(g.params.x));
    let depth = select(water_depth(base), max(water_depth(base), 5.0), outside);
    // Сумма каскадов: наклоны, производные хода и размытая мипами рябь.
    var hx = 0.0;
    var hz = 0.0;
    var dxx = 0.0;
    var dzz = 0.0;
    var dxz = 0.0;
    var blur = 0.0;
    for (var c = 0; c < 3; c = c + 1) {
        let a = sea_shallow(c, depth);
        let uv = base.xz / w.cascades[c];
        let s = textureSample(ocean_slope, ocean_sampler, uv, c);
        let j = textureSample(ocean_jac, ocean_sampler, uv, c);
        hx += s.x * a;
        hz += s.y * a;
        blur += max(s.z - s.x * s.x + s.w - s.y * s.y, 0.0) * a * a;
        dxx += j.x * a;
        dzz += j.y * a;
        dxz += j.z * a;
    }
    let a0 = sea_shallow(0, depth);
    let uv0 = base.xz / w.cascades.x;
    let crest = textureSample(ocean_disp, ocean_sampler, uv0, 0).y * a0;
    let whitecap = textureSample(ocean_jac, ocean_sampler, uv0, 0).w * a0;
    // Нормаль поверхности с ходом гребней: векторное произведение касательных (1 + Dxx, hx, Dxz) и (Dxz, hz, 1 + Dzz).
    let jacobian = (1.0 + dxx) * (1.0 + dzz) - dxz * dxz;
    let up = max(jacobian, 0.05);
    let wake = ripple_at(world.xz);
    let slope = vec2<f32>(-hx * (1.0 + dzz) + hz * dxz, -hz * (1.0 + dxx) + hx * dxz) / up - wake.yz;
    let normal = normalize(vec3<f32>(slope.x, 1.0, slope.y));
    let fresnel = 0.02 + 0.98 * pow(1.0 - clamp(dot(view, normal), 0.0, 1.0), 5.0);
    let deep = vec3<f32>(0.10, 0.20, 0.22) * min(vec3<f32>(1.0), g.ambient.rgb + g.diffuse.rgb);
    let env = reflected(world, base.y, view, normal, slope);
    // Свет солнца: освещённость π·diffuse (белая поверхность по Ламберту даёт diffuse, как у моделей). Без теней
    // погоды (пасмурно) солнца нет — нет ни блика, ни просвета гребней.
    let l = normalize(g.sun.xyz);
    let sun = PI * g.diffuse.rgb * select(0.0, 1.0, g.weather.z > 0.5 && l.y > 0.0);
    let a2 = clamp(w.sea.x + blur, 0.0004, 1.0);
    var spec = sun * sea_sun(normal, view, l, a2);
    // Просвет гребня: солнце за волной проходит толщу над средним уровнем (туда и обратно) и рассеивается к глазу.
    let path = max(crest, 0.0) * 2.0;
    let mu = dot(view, -l);
    let hg = (1.0 - SEA_FORWARD * SEA_FORWARD) / (4.0 * PI * pow(1.0 + SEA_FORWARD * SEA_FORWARD - 2.0 * SEA_FORWARD * mu, 1.5));
    var glow = sun * SEA_SCATTER * path * hg * exp(-WATER_ABSORB * path) * smoothstep(0.0, 0.1, l.y);
    // Тень и облака гасят солнце — выборки теней только там, где его свет заметен (как у высокой воды).
    if (max(max(spec.r + glow.r, spec.g + glow.g), spec.b + glow.b) > 0.002) {
        let lit = sun_visibility(world) * cloud_light(world);
        spec *= lit;
        glow *= lit;
    }
    // Пена: живые барашки (`ocean.wgsl`); за машиной — круче предела Стокса (наклоны ряби в `ripple_at` утроены).
    let trail = smoothstep(0.6, 1.0, length(wake.yz) / 3.0 / STOKES_SLOPE);
    let t = w.clock.x * 0.25;
    let cap = foam_lace(base.xz, max(whitecap, trail), t);
    return refracted(px, world, normal, fresnel, deep, env, spec, t, wake, glow, cap);
}

// Сеть пены: пузырьковые плёнки вдоль границ ячеек (шум Уорли, F2 − F1 — у границы 0). Количество пены `amount` — доля
// покрытия: густая заполняет ячейки, тающая остаётся нитками по границам. Край порога — не уже изменения узора за точку
// экрана, а где ячейки мельче точки, остаётся их среднее — сама доля (как рябь в блике): не мерцает.
fn foam_lace(xz: vec2<f32>, amount: f32, t: f32) -> f32 {
    let wobble = textureSample(small_wave, wave_sampler, xz * 0.09 + vec2<f32>(t * 0.02, -t * 0.015)).rg - 0.5;
    let p = xz / 1.2 + wobble * 1.2;
    let cell = floor(p);
    let f = p - cell;
    var d1 = 8.0;
    var d2 = 8.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let o = vec2<f32>(f32(x), f32(y));
            let q = vec2<u32>(vec2<i32>(cell + o) + vec2<i32>(65536));
            let hsh = pcg(q.x * 1973u + pcg(q.y));
            let r = o + vec2<f32>(f32(hsh & 0xffffu), f32(hsh >> 16u)) / 65535.0 - f;
            let d = dot(r, r);
            d2 = select(min(d2, d), d1, d < d1);
            d1 = min(d1, d);
        }
    }
    let e = sqrt(d2) - sqrt(d1);
    let fw = fwidth(e);
    // Плёнка к краю ячейки истончается: край мягкий.
    let edge = max(fw, 0.08);
    let lacy = (1.0 - smoothstep(amount * 0.8 - edge, amount * 0.8 + edge, e)) * smoothstep(0.0, 0.05, amount);
    return mix(lacy, amount, smoothstep(0.3, 0.8, fw)) * (0.5 + 0.5 * amount);
}

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}
