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
// 0.0.14.16: 0,7 → 0,55 — ровность стала строже (`PUDDLE_SLOPE_*`), и вода расходится по ровному дну: в том квадрате с
// грунтом 1,5% под водой против 1,8% прежде, но склоны круче 9° сухие.
const PUDDLE_FULL: f32 = 0.55;
// Ровность рельефа под лужей по наклону (тангенсу) в точке — сплайном из наклона узлов (`puddles::slopes`): до
// `PUDDLE_SLOPE_FULL` (4,6°) вся, с `PUDDLE_SLOPE_NONE` (9°) нет. До 0.0.14.16 порог 0,965…0,995 по y нормали ставился в узлах,
// сплайн растягивал ровность дна на скат, и у подножий холмов лужи ложились на склон (пользователь 20.11.2026).
const PUDDLE_SLOPE_FULL: f32 = 0.08;
const PUDDLE_SLOPE_NONE: f32 = 0.16;
fn puddle_flat(slope: vec2<f32>) -> f32 {
    return 1.0 - smoothstep(PUDDLE_SLOPE_FULL, PUDDLE_SLOPE_NONE, length(slope));
}
// Рябь: клетка капли, м; капель в клетке в секунду; ширина кольца в долях клетки; дальность у камеры, м.
// 0.0.14.11: клетка 0,6 → 0,9 м, ширина 0,06 → 0,1 — кольцо в 3,6 см с камеры за машиной уже точки (сплющено углом).
const RIPPLE_CELL: f32 = 0.9;
const RIPPLE_RATE: f32 = 1.2;
// 0.0.14.12: 0,1 → 0,07 — «жирноватые круги» (пользователь 20.11.2026).
const RIPPLE_WIDTH: f32 = 0.07;
// №323 (пользователь 21.11.2026: «кольца видны только вблизи, с большой машины и за несколько метров их нет»): до
// того рябь гасла по метрам (12…30 м от камеры), а гребень в 6 см вскользь тоньше точки уже в 8–10 м и пропадал между
// выборками. Теперь мера — точка экрана на земле вдоль радиуса кольца (`g.puddles.w` — угол точки): гребень не уже
// точки (`puddle_ripples`), а гаснет рябь, когда точка — заметная доля клетки капли (с `RIPPLE_BLUR_FROM` до
// `RIPPLE_BLUR_TO` клетки): кольца там уже не различить, узор только мерцал бы.
const RIPPLE_BLUR_FROM: f32 = 0.1;
const RIPPLE_BLUR_TO: f32 = 0.2;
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
    let m = puddle_basin_raw(xz).rgb;
    return vec2<f32>(m.r, puddle_flat((m.gb - 0.5) / 2.0));
}

// Низина (r), наклон (gb, байтами `0,5 + 2·наклон`) и грунт узлов (a, `Field::soil_map`) в точке — сплайном.
fn puddle_basin_raw(xz: vec2<f32>) -> vec4<f32> {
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
    let s00 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p0.x, p0.y), 0, 0.0);
    let s10 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p1.x, p0.y), 0, 0.0);
    let s01 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p0.x, p1.y), 0, 0.0);
    let s11 = textureSampleLevel(puddle_basin_map, lightmap_sampler, vec2<f32>(p1.x, p1.y), 0, 0.0);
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

// Лужицы на полотне дорог (пользователь 20.11.2026: «на дорогах иногда небольшие лужицы» — дорога лежит выше рельефа
// и редко попадает в низину; «чтобы не обрезались на краю дороги и не на изогнутых частях у обочины»). Места —
// `roads::road_spots` (эллипс целиком в ровной середине прямого куска), таблица — слой 1 `puddle_basin_map` по клеткам
// сетки высот (`puddles::road_spot_cells`): середина в клетке, рыск оси, полуоси. Лужица меньше клетки — хватает
// клеток 3×3. Край рвёт мелкий шум, но не дальше эллипса; с мокростью вода растёт от середины. Повторяет
// `puddles::road_spot`.
fn puddle_road_spot(world: vec3<f32>, wet: f32) -> f32 {
    let n = i32(textureDimensions(puddle_basin_map).x);
    let cell = vec2<i32>(floor(world.xz / 8.0));
    // Край — шум двух октав (иначе ровный эллипс — «люк») размахом ±0,25; порог не ниже 0,25, так что вода не выходит
    // за эллипс и из ровной середины полотна.
    let level = 1.0 - 0.75 * min(wet, 1.0);
    let soft = 0.06 + distance(world, g.camera.xyz) * 0.0015;
    let wobble = 0.6 * puddle_value(world.xz / 1.3 + vec2<f32>(7.7, 2.9)) + 0.4 * puddle_value(world.xz / 0.45 + vec2<f32>(3.3, 8.1));
    var best = 0.0;
    for (var dz = -1; dz <= 1; dz = dz + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let c = cell + vec2<i32>(dx, dz);
            if (any(c < vec2<i32>(0)) || any(c >= vec2<i32>(n))) {
                continue;
            }
            let t = textureLoad(puddle_basin_map, c, 1, 0);
            let b = u32(round(t.a * 255.0));
            if (b == 0u) {
                continue;
            }
            let center = (vec2<f32>(c) + round(t.rg * 255.0) / 255.0) * 8.0;
            let angle = round(t.b * 255.0) / 255.0 * 3.14159265;
            let along = 0.6 + 0.12 * f32(b >> 4u);
            let across = along * (f32(b & 15u) + 1.0) / 16.0;
            let d = world.xz - center;
            let uv = vec2<f32>(dot(d, vec2<f32>(cos(angle), sin(angle))) / along, dot(d, vec2<f32>(-sin(angle), cos(angle))) / across);
            let field = 1.0 - length(uv) + 0.5 * (wobble - 0.5);
            best = max(best, smoothstep(level, level + soft, field));
        }
    }
    return best;
}

// Доля лужи на полотне дорог: только лужицы полотна, и только на ровном. №324 (пользователь 21.11.2026: «договаривались,
// что на дорогах лужи будут заканчиваться до боковых склонов»): до того сюда шла и лужа низины рельефа — без грунта и по
// наклону рельефа, а не полотна, — и над низиной мокла вся ширина дороги со скатами, обрываясь краем модели там, где
// земля рядом (трава) сухая. Подложка под прозрачным краем — по правилу земли (`fs_road`).
fn puddle_road_area(world: vec3<f32>, wet: f32) -> f32 {
    if (wet <= 0.0) {
        return 0.0;
    }
    let spot = puddle_road_spot(world, wet);
    if (spot <= 0.0) {
        return 0.0;
    }
    return spot * puddle_basin(world.xz).g;
}

// Наклон воды от колец капель (xy — dh/dx, dh/dz) и яркость гребней (z): три слоя клеток со сдвигом, в каждой клетке —
// одна капля за цикл. `v` — на камеру, `px` — сторона точки экрана поперёк взгляда на этом расстоянии, м: вдоль
// взгляда земля сжата в `|v.y|` раз, и ширина гребня — не меньше точки вдоль радиуса кольца в этом месте.
fn puddle_ripples(xz: vec2<f32>, t: f32, v: vec3<f32>, px: f32) -> vec3<f32> {
    var slope = vec2<f32>(0.0);
    var crest = 0.0;
    let along = v.xz / max(length(v.xz), 1.0e-4);
    let squash = max(abs(v.y), 0.05);
    let cell_px = px / RIPPLE_CELL;
    for (var layer = 0; layer < 3; layer = layer + 1) {
        let shift = f32(layer) * vec2<f32>(0.37, 0.71);
        let p = xz / RIPPLE_CELL + shift;
        let cell = floor(p);
        let h = puddle_hash(cell + f32(layer) * 31.7);
        let center = cell + 0.25 + 0.5 * vec2<f32>(h, puddle_hash(cell + vec2<f32>(7.1, f32(layer) * 13.3)));
        let life = fract(t * RIPPLE_RATE + h);
        let d = p - center;
        let r = length(d);
        let u = d / max(r, 1.0e-4);
        // Точка экрана вдоль радиуса, в клетках: по взгляду — сжата наклоном, поперёк — как есть.
        let a = dot(u, along);
        let foot = cell_px / max(length(vec2<f32>(a * squash, u.x * along.y - u.y * along.x)), 0.05);
        let width = sqrt(RIPPLE_WIDTH * RIPPLE_WIDTH + foot * foot);
        // Кольцо расходится до полуклетки и гаснет.
        let x = (r - life * 0.5) / width;
        let amp = (1.0 - life) * (1.0 - life) * (1.0 - smoothstep(RIPPLE_BLUR_FROM, RIPPLE_BLUR_TO, foot));
        let dh = -2.0 * x * exp(-x * x) * amp;
        slope = slope + dh * u;
        crest = crest + exp(-x * x) * amp;
    }
    return vec3<f32>(slope * RIPPLE_TILT, crest);
}

// Вне луж (№392) у грунта и полотна по одному слою коротких колец.
fn rain_impact(xz: vec2<f32>, view: vec3<f32>, up: f32, road: bool) -> f32 {
    let facing_up = smoothstep(0.55, 0.94, up);
    if (g.puddles.y <= 0.0 || facing_up <= 0.0) {
        return 0.0;
    }
    let dist = length(view);
    let px = dist * g.puddles.w / RIPPLE_CELL;
    if (px >= 0.18) {
        return 0.0;
    }
    let v = view / max(dist, 1e-4);
    let p = xz / RIPPLE_CELL;
    let chance = select(0.80, 0.64, road) * g.puddles.y;
    let ring = rain_impact_ring(p, v, px, chance, road);
    let strength = select(0.22, 0.40, road);
    return strength * facing_up * sqrt(g.puddles.y) * ring;
}

fn rain_impact_ring(p: vec2<f32>, v: vec3<f32>, px: f32, chance: f32, road: bool) -> f32 {
    let cell = floor(p);
    let period = select(1.0, 1.4, road);
    let phase = g.puddles.z * RIPPLE_RATE / period + puddle_hash(cell);
    let event = cell + floor(phase) * vec2<f32>(3.7, 17.1);
    if (puddle_hash(event + 41.3) >= chance) {
        return 0.0;
    }
    var age = fract(phase) * period;
    if (road) {
        // Пауза и точка попадания меняются для каждой капли. В период целиком
        // помещается кольцо даже с максимальной задержкой.
        age -= (period - 1.0) * puddle_hash(event + vec2<f32>(61.9, 5.7));
        if (age < 0.0 || age >= 1.0) {
            return 0.0;
        }
    }
    // Размер выбирается при ударе и сохраняется, пока кольцо расходится.
    let size = mix(0.52, 1.20, puddle_hash(event + vec2<f32>(13.7, 53.1)));
    let origin = select(cell, event, road);
    let center = 0.5 + 0.28 * (vec2<f32>(puddle_hash(origin + 11.2), puddle_hash(origin + 29.7)) - 0.5);
    let delta = fract(p) - center;
    let edge = min(fract(p), 1.0 - fract(p));
    let inside = smoothstep(0.0, 0.08, min(edge.x, edge.y));
    return rain_impact_crest(vec3<f32>(delta.x, 0.0, delta.y), v, px, size, age) * inside;
}

// На модели центр каждого удара может попасть куда угодно внутри клетки. Кольцо радиусом
// до полуклетки видно и в соседней клетке, поэтому проверяем четыре клетки вокруг пикселя.
fn model_rain_layer(p: vec2<f32>, v: vec3<f32>, px: f32, chance: f32, slope: vec2<f32>) -> f32 {
    let first = floor(p - 0.5);
    var ring = 0.0;
    for (var i = 0u; i < 4u; i += 1u) {
        let cell = first + vec2<f32>(f32(i & 1u), f32(i >> 1u));
        let phase = g.puddles.z * RIPPLE_RATE + puddle_hash(cell);
        let event = cell + floor(phase) * vec2<f32>(3.7, 17.1);
        if (puddle_hash(event + 41.3) >= chance) {
            continue;
        }
        let center = cell + vec2<f32>(puddle_hash(event + 11.2), puddle_hash(event + 29.7));
        let delta = p - center;
        // Перепад высоты от центра кольца до пикселя по плоскости грани.
        let radial = vec3<f32>(delta.x, dot(slope, delta), delta.y);
        let radius = length(radial);
        if (radius < 0.5) {
            let size = mix(0.52, 1.20, puddle_hash(event + vec2<f32>(13.7, 53.1)));
            ring += (1.0 - smoothstep(0.41, 0.50, radius)) *
                rain_impact_crest(radial, v, px, size, fract(phase));
        }
    }
    return ring;
}

fn model_rain_impact(xz: vec2<f32>, view: vec3<f32>, up: f32, plane: vec3<f32>) -> f32 {
    let facing_up = smoothstep(0.55, 0.94, up);
    let dist = length(view);
    let px = dist * g.puddles.w / RIPPLE_CELL;
    if (facing_up <= 0.0 || px >= 0.18 || abs(plane.y) <= 1e-5 * length(plane)) {
        return 0.0;
    }
    let slope = -plane.xz / plane.y;
    let v = view / max(dist, 1e-4);
    let p = xz / RIPPLE_CELL;
    let chance = 0.80 * g.puddles.y;
    let ring = model_rain_layer(p, v, px, chance, slope) +
        model_rain_layer(p + vec2<f32>(19.39, 47.67), v, px, chance, slope);
    return 0.40 * facing_up * sqrt(g.puddles.y) * ring;
}

fn rain_impact_crest(delta: vec3<f32>, v: vec3<f32>, px: f32, size: f32, age: f32) -> f32 {
    let radius = length(delta);
    let dir = delta / max(radius, 1e-4);
    let across = length(cross(v, dir));
    let footprint = px / max(across, 0.05);
    let crest_width = 0.052 * mix(0.55, 1.0, size);
    let width = sqrt(crest_width * crest_width + footprint * footprint);
    let x = (radius - size * mix(0.035, 0.30, age)) / width;
    let ring = 1.0 - smoothstep(0.0, 1.5, abs(x));
    let fade = smoothstep(0.0, 0.10, age) * (1.0 - smoothstep(0.26, 1.0, age));
    let resolved = 1.0 - smoothstep(0.075, 0.18, footprint / min(size, 1.0));
    let rim = 0.55 + 0.45 * x * dot(dir, v);
    return fade * resolved * ring * rim;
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

// Цвет земли (освещённый, до тумана и источников света) с лужей: `mask` — доля лужи с учётом наклона,
// `sunlit` — доля прямого солнца в точке (тени), для блика солнца в воде.
fn wet_ground(color: vec3<f32>, world: vec3<f32>, mask: f32, sunlit: f32, impact: f32) -> vec3<f32> {
    let ground = color * (1.0 + impact);
    if (mask <= 0.0) {
        return ground;
    }
    let to_view = g.camera.xyz - world;
    let dist = length(to_view);
    let v = to_view / max(dist, 1.0e-3);
    // Вода лужи — ровная; рябь — пока идёт дождь, у камеры.
    var n = vec3<f32>(0.0, 1.0, 0.0);
    var crest = 0.0;
    var shade = 1.0;
    // Сторона точки экрана поперёк взгляда; дальше, чем она — `RIPPLE_BLUR_TO` клетки, колец нет и вдоль радиуса.
    let px = dist * g.puddles.w;
    let rain = g.puddles.y;
    if (rain > 0.0 && px < RIPPLE_BLUR_TO * RIPPLE_CELL) {
        let s = puddle_ripples(world.xz, g.puddles.z, v, px) * rain;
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
    return mix(ground, water, mask);
}

// Мокрая трава (пользователь 20.11.2026: «лужи в траве выглядят странно, надо делать траву мокрой», затем «должна
// только та, что в луже»): сухие светлые стебли стояли над тёмной водой. `wet` — доля лужи под травой
// (`puddle_grass`, по вершине): лист темнее и насыщеннее, вскользь — блеск цвета неба (плёнка воды, по Френелю от
// нормали листа). Без выборок: трава — десятки слоёв на экране.
const GRASS_WET_DARKEN: f32 = 0.3;
const GRASS_WET_SATURATE: f32 = 0.25;
const GRASS_WET_SHEEN: f32 = 0.18;
fn wet_grass(color: vec3<f32>, world: vec3<f32>, normal: vec3<f32>, wet: f32) -> vec3<f32> {
    if (wet <= 0.0) {
        return color;
    }
    let luma = dot(color, vec3<f32>(0.299, 0.587, 0.114));
    let c = mix(vec3<f32>(luma), color, 1.0 + GRASS_WET_SATURATE * wet) * (1.0 - GRASS_WET_DARKEN * wet);
    let v = normalize(g.camera.xyz - world);
    let edge = 1.0 - abs(dot(normalize(normal), v));
    return max(c, vec3<f32>(0.0)) + g.sky.rgb * (GRASS_WET_SHEEN * wet * edge * edge * edge);
}

// Доля лужи под травой в точке (вершина травы): как у земли (`puddle_area` с грунтом), но грунт — сплайном по узлам
// (`a` слоя 0): у шейдера моделей нет тайлов земли. Край на полметра-метр расходится с лужей земли — у травы не видно.
fn puddle_grass(world: vec3<f32>) -> f32 {
    if (g.puddles.x <= 0.0) {
        return 0.0;
    }
    let soil = puddle_basin_raw(world.xz).a;
    return puddle_area(world, g.puddles.x * soil);
}
