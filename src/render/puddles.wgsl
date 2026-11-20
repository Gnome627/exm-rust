// Лужи в дождь (№319, решение пользователя 19.11.2026; у оригинала нет). Приклеено к `globals.wgsl`
// (`wgsl::GLOBALS`), зовут земля (`terrain.wgsl`: `ground_color`) и сплошное полотно дорог (`model.wgsl`, ветка
// `flags.w`). Мокрость `g.puddles.x` набирается под дождём и сохнет без него (`Weather::step_wet`). Шум, низины и грунт
// повторяет `src/puddles.rs` (брызги колёс в лужах) — менять вместе.
//
// - Земля между лужами не меняется (пользователь 19.11.2026: общее потемнение мокрой земли забраковано).
// - Лужа — пятно плавного шума по миру: порог шума опускается с мокростью, поэтому лужи растут из середин и так же
//   стягиваются, высыхая. Только на ровном (по нормали поверхности) и на грунте, где вода стоит (`puddle_soil`: земля,
//   камень, бетон из `TilesProps.xml`; трава и песок её впитывают — `render::puddle_tiles`), и на полотне дорог.
// - Вода лужи — ровное зеркало по Френелю (Шлик, F0 воды 0,02): куб окружения или небо погоды (`puddle_env`).
// - Пока идёт дождь — рябь от капель: кольца по клеткам, у камеры (вдали узор мельче точки — мерцал бы).
// Ничего с производными: всё можно звать в неоднородном ветвлении; мягкость края — от расстояния, а не `fwidth`.

// Насколько темнее земля под водой лужи. Лужи почти прозрачные (пользователь 19.11.2026, после 0.0.14.5 — там 0,2 и
// отражение ×3 по Френелю давали заметные серебристые пятна): дно чуть темнее, отражение — честный Френель воды, так
// что вблизи видна земля, а вскользь лужа блестит.
const PUDDLE_DARKEN: f32 = 0.06;
// Размер пятен шума, м: крупные и мелкие (мелкая октава — в той же доле от крупной, распределение шума от масштаба не
// зависит). Мало крупных луж, а не россыпь мелких (пользователь 19.11.2026: при 6 м и 2,1 м — «засилие» маленьких,
// при 20 м и 7 м — «слишком большие»).
const PUDDLE_SIZE: f32 = 10.0;
const PUDDLE_DETAIL: f32 = 3.5;
// Доля ровной земли под лужами при полной мокрости; площадь луж растёт с мокростью линейно. Шум сгущён у середины, и
// порог для доли A взят по его распределению (квантили 2 млн точек этого шума: 2% — 0,812, 5% — 0,760, 10% — 0,709,
// 20% — 0,641, 25% — 0,614): `0,99 − 0,57·A^0,3`, ошибка меньше 0,005. Линейный порог от мокрости давал лужи только
// во второй половине намокания и прятал их на середине высыхания.
// Сама доля — `g.puddles.w` (`render::PUDDLE_AREA`).
// Ровное: косинус наклона, с которого лужи начинают держаться, и с которого — целиком.
const PUDDLE_FLAT_FROM: f32 = 0.965;
const PUDDLE_FLAT_TO: f32 = 0.995;
// Рябь: клетка капли, м; капель в клетке в секунду; ширина кольца в долях клетки; дальность у камеры, м.
const RIPPLE_CELL: f32 = 0.6;
const RIPPLE_RATE: f32 = 1.2;
const RIPPLE_WIDTH: f32 = 0.06;
const RIPPLE_NEAR: f32 = 12.0;
const RIPPLE_FAR: f32 = 30.0;
// Наклон поверхности на гребне кольца (тангенс): кольцо видно сменой угла отражения, а у почти прозрачной воды
// вблизи отражения мало — при 0,25 рябь не было видно («лужа не реагирует на погоду»).
const RIPPLE_TILT: f32 = 0.6;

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

// Держит ли воду грунт тайла с номером `layer` (маска `Globals::puddle_tiles`, бит на вид тайла).
fn puddle_tile(layer: i32) -> f32 {
    let i = u32(clamp(layer, 0, 255));
    let word = g.puddle_tiles[i / 128u][(i / 32u) % 4u];
    return f32((word >> (i % 32u)) & 1u);
}

// Доля лужи в точке 0…1 без учёта наклона: шум выше порога мокрости `wet` (с грунтом), край мягче с расстоянием до
// камеры. Дешёвая — её зовут первой, а нормаль поверхности (у земли — 16 выборок сетки высот) — только где она > 0.
fn puddle_area(world: vec3<f32>, wet_in: f32) -> f32 {
    // Низина (`puddle_basin_map`, узлы сетки высот через 8 м) — долей мокрости, как грунт: в ямке лужи во всю силу, на
    // ровном мелкие, на буграх их нет (0.0.14.8 клал их и на выпуклости).
    let basin_side = f32(textureDimensions(puddle_basin_map).x);
    let basin = textureSampleLevel(puddle_basin_map, lightmap_sampler, (world.xz / 8.0 + 0.5) / basin_side, 0.0).r;
    let wet = wet_in * basin;
    if (wet <= 0.0) {
        return 0.0;
    }
    let xz = world.xz;
    // Вторая октава повёрнута, чтобы клетки двух шумов не складывались в сетку.
    let q = mat2x2<f32>(0.8, -0.6, 0.6, 0.8) * xz;
    let n = 0.65 * puddle_value(xz / PUDDLE_SIZE) + 0.35 * puddle_value(q / PUDDLE_DETAIL + vec2<f32>(17.3, 5.1));
    let level = 0.99 - 0.57 * pow(g.puddles.w * min(wet, 1.0), 0.3);
    let soft = 0.015 + distance(world, g.camera.xyz) * 0.0004;
    return smoothstep(level, level + soft, n);
}

// Наклон воды от колец капель (dh/dx, dh/dz): три слоя клеток со сдвигом, в каждой клетке — одна капля за цикл.
fn puddle_ripples(xz: vec2<f32>, t: f32) -> vec2<f32> {
    var slope = vec2<f32>(0.0);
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
    }
    return slope * RIPPLE_TILT;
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
    let rain = g.puddles.y * (1.0 - smoothstep(RIPPLE_NEAR, RIPPLE_FAR, dist));
    if (rain > 0.0) {
        let s = puddle_ripples(world.xz, g.puddles.z) * rain;
        n = normalize(vec3<f32>(-s.x, 1.0, -s.y));
    }
    let r = reflect(-v, n);
    let f = puddle_fresnel(n, v);
    var water = mix(color * (1.0 - PUDDLE_DARKEN), puddle_env(world, r), f);
    // Блик солнца в воде (после дождя солнце выходит): узкий, в тени и ночью его нет.
    if (g.weather.z > 0.5 && g.sun.y > 0.0) {
        water = water + pow(max(dot(r, g.sun.xyz), 0.0), 400.0) * 4.0 * f * sunlit * g.specular.rgb * g.diffuse.rgb;
    }
    return mix(color, water, mask);
}
