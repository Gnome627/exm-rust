// Лужи в дождь (№319, решение пользователя 19.11.2026; у оригинала нет). Приклеено к `globals.wgsl`
// (`wgsl::GLOBALS`), зовут земля (`terrain.wgsl`: `ground_color`) и сплошное полотно дорог (`model.wgsl`, ветка
// `flags.w`). Мокрость `g.puddles.x` набирается под дождём и сохнет без него (`Weather::step_wet`). Шум, низины и грунт
// повторяет `src/puddles.rs` (брызги колёс в лужах) — менять вместе.
//
// - Земля между лужами не меняется (пользователь 19.11.2026: общее потемнение мокрой земли забраковано).
// - Лужа — в низине (`puddle_basin_map`: насколько рельеф ниже окрестности), шум только рвёт её край: порог глубины
//   опускается с мокростью, поэтому вода набирается от дна ям и так же уходит в него, высыхая. Только на ровном (по нормали поверхности) и на грунте, где вода стоит (`puddle_soil`: земля,
//   камень, бетон из `TilesProps.xml`; трава и песок её впитывают — `render::puddle_tiles`), и на полотне дорог.
// - Вода лужи — ровное зеркало по Френелю (Шлик, F0 воды 0,02): куб окружения или небо погоды (`puddle_env`).
// - Пока идёт дождь — рябь от капель: кольца по клеткам, у камеры (вдали узор мельче точки — мерцал бы).
// Ничего с производными: всё можно звать в неоднородном ветвлении; мягкость края — от расстояния, а не `fwidth`.

// Насколько темнее земля под водой лужи. Лужи почти прозрачные (пользователь 19.11.2026, после 0.0.14.5 — там 0,2 и
// отражение ×3 по Френелю давали заметные серебристые пятна): дно чуть темнее, отражение — честный Френель воды, так
// что вблизи видна земля, а вскользь лужа блестит.
// 0.0.14.11 (пользователь 20.11.2026: «с обычного угла камеры лужи совсем прозрачные») — 0,06 → 0,22: сверху
// Френель воды почти ноль, а грозовое небо в ней — того же серого, что земля: лужу видно только по мокрому, более
// тёмному дну (при 0,14 на снимке камеры за машиной — 3% яркости, не видно).
const PUDDLE_DARKEN: f32 = 0.22;
// Размер пятен шума края, м: крупные и мелкие (пользователь 19.11.2026: при 6 м — «засилие» маленьких, при 20 м —
// «слишком большие»).
const PUDDLE_SIZE: f32 = 10.0;
const PUDDLE_DETAIL: f32 = 3.5;
// Где лужа: низина + шум (сгущён у 0,5) с размахом `PUDDLE_NOISE` — выше порога. Порог — 1 у сухой земли (вода только
// на дне самых глубоких ям) и `PUDDLE_FULL` при полной мокрости. Ровное и склон (низина 0) — сухие при любой мокрости.
// До 0.0.14.13 решал шум, а низина лишь множила мокрость: в яме луж было столько же, сколько шум даст на ровном (15%),
// а на склоне (он совпадает со своей средней) — как на ровном (пользователь 20.11.2026: «вода на выпуклостях и склонах,
// а в низинах и ямах её почти нет»).
const PUDDLE_NOISE: f32 = 0.2;
// При 0,55 и низине с 5 см — 23% земли r1m1 в квадрате 500 м у (3357, 3300) под водой (до грунта и наклона), при 0,7 и 15 см — 11%.
const PUDDLE_FULL: f32 = 0.7;
// Ровное: косинус наклона, с которого лужи начинают держаться, и с которого — целиком.
const PUDDLE_FLAT_FROM: f32 = 0.965;
const PUDDLE_FLAT_TO: f32 = 0.995;
// Рябь: клетка капли, м; капель в клетке в секунду; ширина кольца в долях клетки; дальность у камеры, м.
// 0.0.14.11: клетка 0,6 → 0,9 м, ширина 0,06 → 0,1 — кольцо в 3,6 см с камеры за машиной уже точки (сплющено углом).
const RIPPLE_CELL: f32 = 0.9;
const RIPPLE_RATE: f32 = 1.2;
// 0.0.14.12: 0,1 → 0,07 — «жирноватые круги» (пользователь 20.11.2026).
const RIPPLE_WIDTH: f32 = 0.07;
const RIPPLE_NEAR: f32 = 12.0;
const RIPPLE_FAR: f32 = 30.0;
// Наклон поверхности на гребне кольца (тангенс): кольцо видно сменой угла отражения, а у почти прозрачной воды
// вблизи отражения мало — при 0,25 рябь не было видно («лужа не реагирует на погоду»).
const RIPPLE_TILT: f32 = 0.6;
// Светлый гребень кольца (пена и пузырьки от удара капли), доля яркости: сверху небо в ряби одно и то же, и кольца
// по одному углу отражения видны только вскользь (пользователь 20.11.2026).
const RIPPLE_SHINE: f32 = 0.15;
// Светотень колец: склон к камере светлее, от неё — темнее, доля на единицу наклона. Сверху отражение у ряби почти
// одинаковое — без этого кольца видны только вскользь.
const RIPPLE_SHADE: f32 = 1.4;

// Случайное 0…1 по точке (хэш Хоскинса, без синусов: не плывёт на больших координатах).
fn puddle_hash(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

// Плавный шум 0…1 по клеткам единичного размера.
fn puddle_value(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = puddle_hash(i);
    let b = puddle_hash(i + vec2<f32>(1.0, 0.0));
    let c = puddle_hash(i + vec2<f32>(0.0, 1.0));
    let d = puddle_hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Сдвиг точки чтения грунта, м: плавный шум ±`PUDDLE_SOIL_WARP` (повторяет `Field::soil` в `src/puddles.rs`).
const PUDDLE_SOIL_WARP: f32 = 10.0;
fn puddle_soil_warp(xz: vec2<f32>) -> vec2<f32> {
    let p = xz / 12.0;
    let w = vec2<f32>(puddle_value(p + vec2<f32>(31.7, 3.9)), puddle_value(p + vec2<f32>(5.3, 47.1)));
    return (w * 2.0 - 1.0) * PUDDLE_SOIL_WARP;
}

// Держит ли воду грунт тайла с номером `layer` (маска `Globals::puddle_tiles`, бит на вид тайла).
fn puddle_tile(layer: i32) -> f32 {
    let i = u32(clamp(layer, 0, 255));
    let word = g.puddle_tiles[i / 128u][(i / 32u) % 4u];
    return f32((word >> (i % 32u)) & 1u);
}

// Низина в точке (`puddle_basin_map`, узлы сетки высот через 8 м): кубический B-сплайн четырьмя выборками с фильтрацией.
// Билинейно порог вокруг узла шёл по клеткам сетки — лужи-ромбы и треугольники (пользователь 20.11.2026: «угловатые
// лужи»). Сплайн сглаживает, а не проходит через узлы: одиночный узел-ямка даёт 4/9 своей глубины.
fn puddle_basin(xz: vec2<f32>) -> vec2<f32> {
    let side = f32(textureDimensions(puddle_basin_map).x);
    let st = xz / 8.0;
    let i = floor(st);
    let f = st - i;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0;
    let w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0;
    let w2 = (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0;
    let w3 = f3 / 6.0;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    // Середины текселей: узел k — `(k + 0.5) / side`.
    let p0 = (i - 1.0 + w1 / g0 + 0.5) / side;
    let p1 = (i + 1.0 + w3 / g1 + 0.5) / side;
    let s00 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p0.x, p0.y), 0.0).rg;
    let s10 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p1.x, p0.y), 0.0).rg;
    let s01 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p0.x, p1.y), 0.0).rg;
    let s11 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p1.x, p1.y), 0.0).rg;
    return g0.y * (g0.x * s00 + g1.x * s10) + g1.y * (g0.x * s01 + g1.x * s11);
}

// Доля лужи в точке 0…1 без учёта наклона: низина с шумом выше порога мокрости `wet` (с грунтом), край мягче с
// расстоянием до камеры. Дешёвая — её зовут первой, а нормаль поверхности (у земли — 16 выборок сетки высот) — только
// где она > 0.
fn puddle_area(world: vec3<f32>, wet: f32) -> f32 {
    if (wet <= 0.0) {
        return 0.0;
    }
    // Низина (r: 0 — ровное, склон, бугор; 1 — дно ямы) и ровность (g: `puddles::flats`).
    let map = puddle_basin(world.xz);
    let basin = map.r;
    let level = 1.0 - (1.0 - PUDDLE_FULL) * min(wet, 1.0);
    if (basin + PUDDLE_NOISE <= level) {
        return 0.0;
    }
    let xz = world.xz;
    // Вторая октава повёрнута, чтобы клетки двух шумов не складывались в сетку.
    let q = mat2x2<f32>(0.8, -0.6, 0.6, 0.8) * xz;
    let n = 0.65 * puddle_value(xz / PUDDLE_SIZE) + 0.35 * puddle_value(q / PUDDLE_DETAIL + vec2<f32>(17.3, 5.1));
    let field = basin + PUDDLE_NOISE * (2.0 * n - 1.0);
    let soft = 0.03 + distance(world, g.camera.xyz) * 0.0008;
    return smoothstep(level, level + soft, field) * map.g;
}

// Наклон воды от колец капель (xy — dh/dx, dh/dz) и яркость гребней (z): три слоя клеток со сдвигом, в каждой клетке —
// одна капля за цикл.
fn puddle_ripples(xz: vec2<f32>, t: f32) -> vec3<f32> {
    var slope = vec2<f32>(0.0);
    var crest = 0.0;
    for (var layer = 0; layer < 3; layer = layer + 1) {
        let shift = f32(layer) * vec2<f32>(0.37, 0.71);
        let p = xz / RIPPLE_CELL + shift;
        let cell = floor(p);
        let h = puddle_hash(cell + f32(layer) * 31.7);
        let center = cell + 0.25 + 0.5 * vec2<f32>(h, puddle_hash(cell + vec2<f32>(7.1, f32(layer) * 13.3)));
        let life = fract(t * RIPPLE_RATE + h);
        let d = p - center;
        let r = length(d);
        // Кольцо расходится до полуклетки и гаснет.
        let x = (r - life * 0.5) / RIPPLE_WIDTH;
        let amp = (1.0 - life) * (1.0 - life);
        let dh = -2.0 * x * exp(-x * x) * amp;
        slope = slope + dh * d / max(r, 1.0e-4);
        crest = crest + exp(-x * x) * amp;
    }
    return vec3<f32>(slope * RIPPLE_TILT, crest);
}

// Отражение в воде лужи: куб окружения у машины игрока (отражения «Динамические» и выше), иначе небо погоды.
// Без SSR: луч из ровной лужи идёт по экрану вверх, и промахи (запасное «первое, за чем прошёл») ложились в лужах
// полосами по клеткам пирамиды — как у воды до зеркальной камеры (`planar.rs`). Кубическая карта уровня — у
// материала моделей, земле её нет.
// Куб — только внутри шара, для которого он снят (`probe.w`), к его краю — переходом к небу: дальше поправки
// параллакса нет, и лужа в 20 м от машины отражала бы то, что видно из машины (стену гаража рядом с ней).
// Прижато к 0…1 — каким небо видно на экране: в кубе оно ярче (до 2–3), и вскользь лужи на солнце белели бы, как снег.
fn puddle_env(world: vec3<f32>, r: vec3<f32>) -> vec3<f32> {
    let sky = min(sky_env(r, world), vec3<f32>(1.0));
    if (g.options.z > 2.5 && g.probe.w > 0.0 && g.weather.w < 0.5) {
        let inside = 1.0 - smoothstep(0.6 * g.probe.w, g.probe.w, length(world - g.probe.xyz));
        if (inside > 0.0) {
            return mix(sky, min(env_probe(world, r), vec3<f32>(1.0)), inside);
        }
    }
    return sky;
}

// Френель воды (Шлик, F0 = 0,02).
fn puddle_fresnel(n: vec3<f32>, v: vec3<f32>) -> f32 {
    let c = 1.0 - clamp(dot(n, v), 0.0, 1.0);
    let c2 = c * c;
    return 0.02 + 0.98 * c2 * c2 * c;
}

// Цвет земли (освещённый, до тумана и источников света) с лужей: `area` — `puddle_area` точки, `normal` — нормаль
// поверхности (лужи только на ровном), `sunlit` — доля прямого солнца в точке (тени), для блика солнца в воде.
fn wet_ground(color: vec3<f32>, world: vec3<f32>, area: f32, normal: vec3<f32>, sunlit: f32) -> vec3<f32> {
    let mask = area * smoothstep(PUDDLE_FLAT_FROM, PUDDLE_FLAT_TO, normal.y);
    if (mask <= 0.0) {
        return color;
    }
    let to_view = g.camera.xyz - world;
    let dist = length(to_view);
    let v = to_view / max(dist, 1.0e-3);
    // Вода лужи — ровная; рябь — пока идёт дождь, у камеры.
    var n = vec3<f32>(0.0, 1.0, 0.0);
    var crest = 0.0;
    var shade = 1.0;
    let rain = g.puddles.y * (1.0 - smoothstep(RIPPLE_NEAR, RIPPLE_FAR, dist));
    if (rain > 0.0) {
        let s = puddle_ripples(world.xz, g.puddles.z) * rain;
        n = normalize(vec3<f32>(-s.x, 1.0, -s.y));
        crest = min(s.z, 1.0);
        let toward = v.xz / max(length(v.xz), 1.0e-3);
        shade = clamp(1.0 - RIPPLE_SHADE * dot(s.xy, toward) + RIPPLE_SHINE * crest, 0.5, 1.5);
    }
    let r = reflect(-v, n);
    let f = puddle_fresnel(n, v);
    let env = puddle_env(world, r);
    var water = mix(color * (1.0 - PUDDLE_DARKEN), env, f);
    water = water * shade;
    // Блик солнца в воде (после дождя солнце выходит): узкий, в тени и ночью его нет.
    if (g.weather.z > 0.5 && g.sun.y > 0.0) {
        water = water + pow(max(dot(r, g.sun.xyz), 0.0), 400.0) * 4.0 * f * sunlit * g.specular.rgb * g.diffuse.rgb;
    }
    return mix(color, water, mask);
}
