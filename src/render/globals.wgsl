struct VehicleSkyProjection {
    bounds: vec4<f32>,
    origin: vec4<f32>,
    axis_height: vec4<f32>,
    samples: array<vec4<u32>, 256>,
};

struct TownFog {
    center: vec4<f32>,
    inverse_radii: vec4<f32>,
};

// Общие данные кадра. Вся арифметика цвета — в гамма-пространстве, как у оригинала:
// текстуры и лайтмапы рисовались под прямой вывод на экран.
struct Globals {
    view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>, // xyz — взгляд камеры, w — дальняя граница сетки фар, 0 без неё
    sun: vec4<f32>,
    ambient: vec4<f32>,
    diffuse: vec4<f32>,
    // rgb — цвет тумана погоды, w — дальность отрисовки с текущей камеры.
    fog: vec4<f32>,
    sky: vec4<f32>, // rgb — цвет неба, a — ShadowTransparency / 128 для контактного затенения.
    // x — сторона мира, y — шаг сетки грунта в метрах, z и w — начало и конец тумана
    params: vec4<f32>,
    // Дальние границы каскадов теней по глубине: [0] — каскады 0–3, [1] — x каскад 4, y — сколько каскадов, z — конец
    // теней, w — сторона карты теней (опция «Дальность детальных теней», `render::cascade_splits`).
    splits: array<vec4<f32>, 2>,
    shadow_vp: array<mat4x4<f32>, 5>,
    // Погода: x — сдвиг облаков, y — сила тени (`ShadowTransparency` / 128), z — тени есть (1)
    // или нет (0), w — окно с моделью интерфейса (1: альфа 1, `ModelWnd`).
    weather: vec4<f32>,
    // Опции графики (`graphics.rs`): x — улучшенное освещение (1), y — сила солнца на небе (0 — нет, в ненастье 0,35),
    // z — отражения (0 кубическая карта, 1 небо погоды, 2 SSR).
    options: vec4<f32>,
    // Цвет растений погоды (`CI_PLANT`): деревья и кусты без освещения — текстура × он (`tree_nolights.fx`).
    plant: vec4<f32>,
    // Цвет блика моделей (`LIGHT_SPECULAR`): цвет погоды `CI_SPECULAR`, в окне модели интерфейса — белый.
    specular: vec4<f32>,
    // Камера кадра в истории SSR (`ssr.rs`): матрица, место (w — история есть) и взгляд.
    prev_view_proj: mat4x4<f32>,
    prev_camera: vec4<f32>,
    prev_forward: vec4<f32>,
    // Источники света (`lights.rs`): x — сколько их, y — опция (1 «Оригинальные», 2 «Улучшенные»), z — конец затухания
    // от камеры (`FadeEnd`), w — сетка источников «Ультра».
    lights: vec4<f32>,
    // Сторона текселя каскадов солнечных теней, м: тени источников размываются так же (`light_visibility`).
    sun_texel: array<vec4<f32>, 2>,
    // Плавная смена времени суток (`weather.rs`, сеть): x — доля нового лайтмапа и облаков (1 — прежние не нужны),
    // y — доля ночи, z — насколько тени гасят солнце моделей (1 вне смены), w — число объёмов подсветки поселений.
    blend: vec4<f32>,
    // Туман: x — качество, y — средняя высота земли, z — сила рассеяния к солнцу, w — сила сумеречного слоя.
    fog_opts: vec4<f32>,
    // Тени от облаков (№170): x — максимальная доля снятого прямого света, y — повторов карты на метр,
    // z — высота купола над камерой, м, w — относительная сила на краю облака (0 — опция выключена).
    clouds: vec4<f32>,
    // Качание растений (№171, `render::wind_term`): x, y — изгиб деревьев на метр высоты (`m_treeBendTerm`), z — фаза
    // травы (2·t), w — дальность травы оригинала (`g_grassDrawDist`), от неё сила качания.
    wind: vec4<f32>,
    // Дальность травы, начало и конец перехода к разрежённому кусту.
    grass_quality: vec4<f32>,
    airflow: vec4<f32>,
    // Динамические отражения (№208, `envcube.rs`): xyz — середина кубической карты окружения (у машины игрока), w — её
    // радиус для поправки параллакса (0 — куба нет).
    probe: vec4<f32>,
    // Трассировка отражений (№209, `raytrace.rs`): x — дальность луча, м; y — свет фонарей в точке попадания (1);
    // z — отладка зеркал (`EXM_DEBUG_MIRROR=1`), w — высокое качество материалов.
    trace: vec4<f32>,
    // Объёмные облака (№226, `vclouds.rs`): x — 0 выкл, 1 — карта облаков прохода (основная камера), 2 — плоские облака
    // по карте покрытия (другая камера: зеркало воды, куб окружения); y — мировая высота середины слоя, м;
    // z — период карты по миру, м; w — радиус видимости облаков, м.
    vclouds: vec4<f32>,
    // Цвет чистого неба текстуры погоды (rgb, 0…1): купол с объёмными облаками — он × `sky` × 2; w — снос облаков, м.
    vsky: vec4<f32>,
    // Солнце карты (№233), под которое запечён лайтмап: xyz — направление на него (при переопределённом солнце
    // отличается от `sun`).
    map_sun: vec4<f32>,
    // Второй куб динамических отражений (№250, `env_cube_b`): xyz — его середина, w — его доля в отражении.
    probe_b: vec4<f32>,
    // Затенение окружения моделей (№307, `ao.rs`): камера, с которой снята карта (привязка 23), — матрица, место, взгляд;
    // `ao.x` — сила, степень видимости (0 — карты нет или проход с другой камерой), `ao.y` — отладка `EXM_DEBUG_AO`.
    ao_view_proj: mat4x4<f32>,
    ao_camera: vec4<f32>,
    ao_frame: vec4<f32>, // xy — размер кадра, z — шаг карты, w — обратный шаг
    ao: vec4<f32>, // x — сила AO, y — отладка моделей, z — дальность тени машин, w — качество теней (0…2)
    // Объёмные облака (№309): x — доля новой карты на куполе, y, z — слои прежней и новой (`vclouds.rs`).
    vblend: vec4<f32>,
    // Лужи (№319, `puddles.wgsl`): x — мокрость земли (0 — сухо), y — сила дождя, z — часы, с; w — угол точки экрана
    // (сторона точки на метр расстояния, №323: ширина колец ряби).
    puddles: vec4<f32>,
    // Виды тайлов, где стоит вода луж (бит на номер тайла, `render::puddle_tiles`).
    puddle_tiles: array<vec4<u32>, 2>,
    fog_grid: vec4<f32>,
    clip_origin: vec4<f32>,
    fog_layer_shape: vec4<f32>,
    fog_layer_eye: vec4<f32>,
    town_fog: array<TownFog, 16>,
    preview_rim: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

// В TILEMAP образцы в центрах клеток, в NMC — в узлах рельефа.
fn tile_position(xz: vec2<f32>) -> vec2<f32> {
    return xz / g.params.y - select(0.5, 0.0, g.params.y == TERRAIN_CELL);
}

// Сначала вычитаем позицию камеры. С матрицей полного вида clip.z и clip.w
// округлялись по отдельности на больших мировых координатах.
fn project_position(world: vec3<f32>) -> vec4<f32> {
    return project_relative(world - g.camera.xyz);
}

fn project_relative(offset: vec3<f32>) -> vec4<f32> {
    return g.view_proj * vec4<f32>(offset, 0.0) + g.clip_origin;
}
@group(0) @binding(1) var lightmap: texture_2d<f32>;
@group(0) @binding(2) var lightmap_sampler: sampler;
@group(0) @binding(3) var shadow_map: texture_depth_2d_array;
@group(0) @binding(4) var shadow_sampler: sampler_comparison;
// История SSR: rgb — прошлый кадр, a — его глубина вдоль взгляда (небо — 60000).
@group(0) @binding(5) var ssr_history: texture_2d<f32>;

// Источник света (`lights.rs`, `GpuLight`): место и радиус; цвет и вид (w: 0 — точечный, 1 — прожектор); луч прожектора
// и его сила; x — первый слой карты теней (−1 — без теней), y — слой текстуры прожектора; матрица прожектора.
struct Light {
    pos: vec4<f32>,
    color: vec4<f32>,
    dir: vec4<f32>,
    info: vec4<f32>,
    vp: mat4x4<f32>,
};
const LIGHT_GRID_SIDE: u32 = 32u;
const LIGHT_GRID_CELL: f32 = 20.0;
const AIR_GRID_SIDE: u32 = 8u;
struct LightFrame {
    sources: array<Light, 128>,
    grid: array<vec4<u32>, 1024>,
    air_grid: array<vec4<u32>, 384>,
    air_headlights: vec4<u32>,
};
@group(0) @binding(6) var<storage, read> light_frame: LightFrame;
@group(0) @binding(7) var<storage, read> light_faces: array<mat4x4<f32>>;
// Атлас карт теней источников: клетка = слой, по `LIGHT_TILES` в строке (`lights.rs`, `TILES_X`).
@group(0) @binding(8) var light_shadows: texture_depth_2d;
const LIGHT_TILES: i32 = 7;
@group(0) @binding(9) var projector_tex: texture_2d_array<f32>;
// Прежний лайтмап в плавной смене времени суток (без неё — тот же, что `lightmap`).
@group(0) @binding(10) var lightmap_prev: texture_2d<f32>;
// Плотность облаков для теней от облаков (`cloudshadow.rs`): нынешняя и прежняя в плавной смене; сэмплер с повтором.
@group(0) @binding(11) var cloud_map: texture_2d<f32>;
@group(0) @binding(12) var cloud_map_prev: texture_2d<f32>;
@group(0) @binding(13) var cloud_sampler: sampler;
// Кубическая карта окружения динамических отражений (`envcube.rs`); без них — пустая 1×1.
@group(0) @binding(14) var env_cube: texture_cube<f32>;
// Второй куб (№250): кубы снимаются по очереди, и отражение за круг съёмки переходит со старого на новый (`probe_b.w`).
@group(0) @binding(22) var env_cube_b: texture_cube<f32>;
// Первые слои — свет воздуха (rgb) и пропускание (a), последующие — свет фар (r).
// Размеры областей совпадают с SIZE, AIR_LIGHT_SIZE и HEADLIGHT_LAYERS в froxel.rs.
const FOG_VOLUME_SIZE: vec3<f32> = vec3<f32>(160.0, 90.0, 64.0);
const AIR_LIGHT_VOLUME_SIZE: vec3<f32> = vec3<f32>(160.0, 90.0, 32.0);
const ULTRA_AIR_LIGHT_SIZE: vec2<f32> = vec2<f32>(96.0, 54.0);
const HEADLIGHT_LAYERS: f32 = 16.0;
@group(0) @binding(20) var fog_volume: texture_3d<f32>;
// Горизонт рельефа к солнцу (№233, `terrainshadow.rs`): по вершине сетки высот r — тангенс угла горизонта, g —
// расстояние до гребня, давшего его, м, ba — x и z нормали земли. Без опции — 1×1, и её не читают.
@group(0) @binding(21) var terrain_horizon: texture_2d<f32>;
// Затенение окружения моделей (№307, `ao.rs`): r — видимость, g — глубина вдоль взгляда. Без него — 1×1.
@group(0) @binding(23) var ao_map: texture_2d<f32>;
// Лужи (№319, `puddle_basin_texture`): слой 0 — низина (r) и ровность (g) узлов сетки высот, слой 1 — лужицы полотна
// дорог по клеткам (`puddles::road_spot_cells`).
@group(0) @binding(24) var puddle_basin_map: texture_2d_array<f32>;

// Карта затенения в точке экрана `uv`, где ожидается глубина `want`: четыре соседних точки карты, каждая с весом
// близости и совпадения глубины. x — сумма видимостей с весами, y — сумма весов.
fn ao_taps(uv: vec2<f32>, want: f32, slope: f32) -> vec2<f32> {
    let size = vec2<i32>(textureDimensions(ao_map));
    // Точка карты i снята с точки кадра с индексом i × шаг карты.
    let f = (uv * g.ao_frame.xy - 0.5) * g.ao_frame.w;
    let base = vec2<i32>(floor(f));
    let t = f - floor(f);
    // Допуск глубины: перепад грани на две точки карты (соседняя точка карты и запас на сдвиг за кадр)
    // и 1% с 3 см на точность.
    let tol = want * 0.01 + 0.03 + slope * 2.0 * g.ao_frame.z;
    var acc = vec2<f32>(0.0);
    for (var i = 0; i < 4; i = i + 1) {
        let o = vec2<i32>(i & 1, i >> 1);
        let px = clamp(base + o, vec2<i32>(0), size - 1);
        let s = textureLoad(ao_map, px, 0);
        let bilinear = mix(1.0 - t.x, t.x, f32(o.x)) * mix(1.0 - t.y, t.y, f32(o.y));
        let w = bilinear * clamp(1.0 - abs(s.g - want) / tol, 0.0, 1.0);
        acc = acc + vec2<f32>(s.r * w, w);
    }
    return acc;
}

// Видимость неба точки модели `p` по карте прошлого кадра (`ao.rs`): 1 — без затенения. Карта снята прошлой камерой:
// точка, что едет вместе с камерой (машина под камерой следования), лежит на том же месте экрана с той же глубиной,
// неподвижная — на месте по камере карты. Смешиваем по уверенности без скачка при равных весах.
fn ambient_occlusion(p: vec3<f32>, slope: f32) -> f32 {
    if (g.ao.x <= 0.0 || dot(p - g.camera.xyz, g.forward.xyz) >= 80.0) {
        return 1.0;
    }
    let c = project_position(p);
    let here = ao_taps(c.xy / c.w * vec2<f32>(0.5, -0.5) + 0.5, dot(p - g.camera.xyz, g.forward.xyz), slope);
    let q = g.ao_view_proj * vec4<f32>(p - g.ao_camera.xyz, 0.0);
    var there = vec2<f32>(0.0);
    if (q.w > 0.0 && all(abs(q.xy) <= vec2<f32>(q.w))) {
        there = ao_taps(q.xy / q.w * vec2<f32>(0.5, -0.5) + 0.5, q.w, slope);
    }
    let acc = here * here.y + there * there.y;
    let confidence = smoothstep(0.0, 0.35, max(here.y, there.y));
    let fade = 1.0 - smoothstep(64.0, 80.0, c.w);
    let visibility = clamp(acc.x / max(acc.y, 1e-5), 0.0, 1.0);
    return mix(1.0, pow(visibility, g.ao.x), confidence * fade);
}

@group(0) @binding(27) var<uniform> vehicle_sky: array<VehicleSkyProjection, 3>;

fn vehicle_sky_sample(vehicle: u32, xy: vec2<i32>, receiver_y: f32, improved: bool) -> vec2<f32> {
    let index = u32(xy.y * 32 + xy.x);
    let sample = vehicle_sky[vehicle].samples[index / 4u][index % 4u];
    let distance = f32(sample >> 16u) * 0.001;
    let clearance = vehicle_sky[vehicle].axis_height.z + f32(sample & 65535u) * 0.001 - receiver_y;
    if (distance <= 0.0) {
        return vec2<f32>(0.0);
    }
    // Шина слегка пересекается с дорогой при ходе подвески.
    let above_ground = smoothstep(-0.20, 0.0, clearance);
    if (improved) {
        // Доля закрытого неба в приближении диском. С ростом просвета
        // диск виден под меньшим углом, а за границей силуэта тень исчезает.
        let height = max(clearance, 0.0) + 0.18;
        let occlusion = distance * distance / (distance * distance + height * height);
        return vec2<f32>(occlusion * smoothstep(0.0, 0.24, distance) * above_ground, 1.0);
    }
    // Широкий переход внутрь пятна сохраняет мягкость без выхода за контур.
    let shadow = smoothstep(0.0, 1.25, distance - max(clearance, 0.0)) * above_ground;
    return vec2<f32>(shadow, 1.0);
}

fn vehicle_sky_blocked(world: vec3<f32>, improved: bool) -> f32 {
    var blocked = 0.0;
    for (var i = 0u; i < 3u; i = i + 1u) {
        let bounds = vehicle_sky[i].bounds;
        let delta = world - vehicle_sky[i].origin.xyz;
        let axis = vehicle_sky[i].axis_height;
        if (bounds.z <= 0.0 || delta.y < axis.z - 4.0) {
            continue;
        }
        let local = vec2<f32>(dot(delta.xz, axis.xy), dot(delta.xz, vec2<f32>(-axis.y, axis.x)));
        let texel = (local - bounds.xy) / bounds.zw - 0.5;
        if (!all((texel >= vec2<f32>(0.0)) & (texel < vec2<f32>(31.0)))) {
            continue;
        }
        let p = vec2<i32>(floor(texel));
        let t = fract(texel);
        let a = mix(vehicle_sky_sample(i, p, delta.y, improved), vehicle_sky_sample(i, p + vec2<i32>(1, 0), delta.y, improved), t.x);
        let b = mix(vehicle_sky_sample(i, p + vec2<i32>(0, 1), delta.y, improved), vehicle_sky_sample(i, p + vec2<i32>(1, 1), delta.y, improved), t.x);
        let sample = mix(a, b, t.y);
        // Ближайшая ячейка весит не меньше 1/4. При пустой ближайшей
        // ячейке покрытие не больше 3/4 и тень остаётся внутри проекции.
        blocked = max(blocked, sample.x * smoothstep(select(0.75, 0.25, improved), 1.0, sample.y));
    }
    return blocked;
}

// Тень от неба по лайтмапу, до добавления прямого света фар и фонарей.
fn ground_sky_light(world: vec3<f32>, baked: vec3<f32>, lit: vec3<f32>) -> vec3<f32> {
    let improved = g.ao.w > 0.5;
    if (g.weather.w > 0.5 || g.ao.z <= 0.0
        || (!improved && (g.ao.x <= 0.0 || g.sky.a <= 0.0 || all(g.sky.rgb <= vec3<f32>(0.0))))) {
        return lit;
    }
    let delta = world - g.camera.xyz;
    let depth = select(dot(delta, g.forward.xyz), length(delta), improved);
    if (depth > g.ao.z) {
        return lit;
    }
    let blocked = vehicle_sky_blocked(world, improved);
    if (improved) {
        let fade = 1.0 - smoothstep(0.8 * g.ao.z, g.ao.z, depth);
        return lit * (1.0 - 0.55 * fade * blocked);
    }
    let raw_visibility = 1.0 - 0.32 * blocked;
    // Ориентир для контраста — дневной дождь Rustic (20/128). Выше этого значения
    // сила растёт медленнее, чтобы ясная погода давала такое же мягкое пятно.
    let rain_strength = 20.0 / 128.0;
    let strength = min(g.sky.a, rain_strength) + 0.15 * max(g.sky.a - rain_strength, 0.0);
    let visibility = pow(raw_visibility, g.ao.x * strength * 3.0);
    // Земля уже окрашена лайтмапом. Затемняем её без дополнительного цветного пятна от купола.
    return lit - min(baked, lit) * (1.0 - visibility);
}

// Лайтмап в точке без производных — с прежним по доле `blend.x` (условие одно на кадр).
fn lightmap_level(uv: vec2<f32>) -> vec3<f32> {
    let c = textureSampleLevel(lightmap, lightmap_sampler, uv, 0.0).rgb;
    if (g.blend.x >= 1.0) {
        return c;
    }
    return mix(textureSampleLevel(lightmap_prev, lightmap_sampler, uv, 0.0).rgb, c, g.blend.x);
}

// Ближе этого к камере истории луч не ведётся (за ней проекция теряет смысл), м.
const SSR_NEAR: f32 = 0.3;
// Шагов луча по клеткам пирамиды: проход пустого экрана — десяток, у предметов — спуск до точки; вдоль стены, видной
// вскользь (берег воды в тоннеле), луч идёт по точкам — 64 там не хватало.
const SSR_STEPS: i32 = 128;

// Точка мира на экране истории SSR: xy — точки нулевого уровня истории, z — глубина вдоль взгляда камеры истории
// (как в истории, `ssr.rs`). Звать только перед камерой (z > `SSR_NEAR`).
fn ssr_screen(q: vec3<f32>, size: vec2<f32>) -> vec3<f32> {
    let c = g.prev_view_proj * vec4<f32>(q, 1.0);
    let ndc = c.xy / c.w;
    return vec3<f32>((ndc.x * 0.5 + 0.5) * size.x, (0.5 - ndc.y * 0.5) * size.y, dot(q - g.prev_camera.xyz, g.prev_forward.xyz));
}

// Уверенность у края кадра: к краю на нет, чтобы граница отражения не резала воду.
fn ssr_edge(uv: vec2<f32>) -> f32 {
    return smoothstep(0.0, 0.06, min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y)));
}

// Отражение в экранном пространстве (опция «Отражения» — SSR): луч из `p` по `r` до конца тумана — отрезком на экране
// истории (обратная глубина вдоль него линейна) клетками пирамиды (Hi-Z, `ssr.rs`): клетку, где ближайшее дальше
// луча на всём её отрезке, проходит целиком и поднимается уровнем выше, иначе спускается; на нулевом уровне попадание —
// когда глубины луча в точке захватывают поверхность толщиной 0,6 м (дальше — 3% глубины) с запасом в ход луча по
// глубине на одну точку (щель в точку между частями модели — стык сегментов тоннеля — луч не пропускает). Так видная вскользь
// поверхность (потолок тоннеля над водой) не теряется, а тонкое (листва) не перескакивается. Прошёл за предметом
// глубже толщины — луч идёт дальше. Дошёл до конца, а в его направлении на экране небо — цвет неба кадра; неба
// нет — первое, за чем он прошёл.
// Возвращает цвет и уверенность 0…1 (к краям кадра — на нет); промах — 0, тогда остаётся кубическая карта.
// Только выборки без производных — можно звать в неоднородном ветвлении.
fn ssr_trace(p: vec3<f32>, r: vec3<f32>) -> vec4<f32> {
    if (g.prev_camera.w < 0.5) {
        return vec4<f32>(0.0);
    }
    let size = vec2<f32>(textureDimensions(ssr_history));
    let levels = i32(textureNumLevels(ssr_history));
    let q0 = p + r * 0.25;
    let z0 = dot(q0 - g.prev_camera.xyz, g.prev_forward.xyz);
    if (z0 < SSR_NEAR) {
        return vec4<f32>(0.0);
    }
    var len = max(g.params.w, 800.0);
    let rz = dot(r, g.prev_forward.xyz);
    if (rz < 0.0) {
        len = min(len, (z0 - SSR_NEAR) / -rz);
    }
    let a = ssr_screen(q0, size);
    if (any(a.xy < vec2<f32>(0.0)) || any(a.xy >= size)) {
        return vec4<f32>(0.0);
    }
    let b = ssr_screen(q0 + r * len, size);
    let k0 = 1.0 / a.z;
    let k1 = 1.0 / b.z;
    let d = b.xy - a.xy;
    // Отрезок обрезан краем экрана: дальше истории нет.
    var end = 1.0;
    if (d.x > 0.0) { end = min(end, (size.x - a.x) / d.x); }
    if (d.x < 0.0) { end = min(end, -a.x / d.x); }
    if (d.y > 0.0) { end = min(end, (size.y - a.y) / d.y); }
    if (d.y < 0.0) { end = min(end, -a.y / d.y); }
    let dd = select(d, vec2<f32>(1.0e-5), abs(d) < vec2<f32>(1.0e-5));
    let side = select(vec2<f32>(0.0), vec2<f32>(1.0), dd > vec2<f32>(0.0));
    // Сдвиг за границу клетки — сотая точки.
    let eps = 0.01 / max(max(abs(d.x), abs(d.y)), 1.0e-3);
    // Своя точка луча не проверяется: из неё он выходит.
    let c0 = floor(a.xy);
    var u = min(min(((c0.x + side.x) - a.x) / dd.x, ((c0.y + side.y) - a.y) / dd.y), end) + eps;
    var level = 0;
    var hit = -1.0;
    var behind = -1.0;
    for (var i = 0; i < SSR_STEPS; i = i + 1) {
        if (u >= end) {
            break;
        }
        let scale = exp2(f32(level));
        let cell = floor((a.xy + d * u) / scale);
        let exit = min(min(((cell.x + side.x) * scale - a.x) / dd.x, ((cell.y + side.y) * scale - a.y) / dd.y), end);
        let last = max(vec2<i32>(size) >> vec2<u32>(u32(level)), vec2<i32>(1)) - 1;
        let near = textureLoad(ssr_history, min(vec2<i32>(cell), last), level).a;
        let z_in = 1.0 / mix(k0, k1, u);
        let z_out = 1.0 / mix(k0, k1, exit);
        if (max(z_in, z_out) < near) {
            u = exit + eps;
            level = min(level + 1, levels - 1);
        } else if (level > 0) {
            level = level - 1;
        } else if (min(z_in, z_out) <= near + max(0.6, near * 0.03) + abs(z_out - z_in)) {
            // Точка, где луч входит в поверхность: обратная глубина линейна по отрезку.
            hit = u;
            if (abs(k1 - k0) > 1.0e-9) {
                hit = clamp((1.0 / near - k0) / (k1 - k0), u, exit);
            }
            break;
        } else {
            if (behind < 0.0) {
                behind = u;
            }
            u = exit + eps;
        }
    }
    if (hit < 0.0) {
        // Шаги кончились посреди пути — неизвестно, что там: промах.
        if (u < end) {
            return vec4<f32>(0.0);
        }
        // Луч прошёл весь путь: в его направлении на экране небо — небо кадра.
        let ci = g.prev_view_proj * vec4<f32>(r, 0.0);
        if (ci.w > 1.0e-4) {
            let uv = vec2<f32>(ci.x / ci.w * 0.5 + 0.5, 0.5 - ci.y / ci.w * 0.5);
            if (all(uv >= vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0)) && textureLoad(ssr_history, vec2<i32>(uv * size), 0).a > 30000.0) {
                return vec4<f32>(textureSampleLevel(ssr_history, lightmap_sampler, uv, 0.0).rgb, ssr_edge(uv));
            }
        }
        // Неба нет — первое, за чем луч прошёл (в замкнутом месте это стена за щелью кадра), иначе промах.
        if (behind < 0.0) {
            return vec4<f32>(0.0);
        }
        hit = behind;
    }
    let uv = (a.xy + d * hit) / size;
    return vec4<f32>(textureSampleLevel(ssr_history, lightmap_sampler, uv, 0.0).rgb, ssr_edge(uv));
}

// Лёгкие отражения (опция «Отражения» — небо): небо погоды над горизонтом, туман у него, земля под точкой снизу
// (лайтмап × 2 на среднюю яркость тайлов). Вместо неподвижной кубической карты — то, что вокруг сейчас: ночью
// темно, на закате тёпло. Одна выборка лайтмапа без производных.
fn sky_env(r: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    if (r.y >= 0.0) {
        return mix(g.fog.rgb, g.sky.rgb, smoothstep(0.0, 0.35, r.y));
    }
    let size = g.params.x;
    let ground = lightmap_level(vec2<f32>(world.x / size, 1.0 - world.z / size)) * 0.8;
    return mix(g.fog.rgb, ground, smoothstep(0.0, 0.25, -r.y));
}

// Динамические отражения (№208): куб окружения по лучу из `p` вдоль `r`. Куб снят из одной точки (`probe.xyz`), и
// направление для него берётся не по самому лучу, а к месту, где луч выходит из шара радиуса `probe.w` вокруг неё,
// — поправка параллакса: машина в метрах от середины видит постройки рядом там же, где они стоят, а не сдвинутыми.
// Без производных — можно звать в неоднородном ветвлении.
fn env_probe(p: vec3<f32>, r: vec3<f32>) -> vec3<f32> {
    let a = textureSampleLevel(env_cube, lightmap_sampler, env_probe_dir(p - g.probe.xyz, r), 0.0).rgb;
    let b = textureSampleLevel(env_cube_b, lightmap_sampler, env_probe_dir(p - g.probe_b.xyz, r), 0.0).rgb;
    return mix(a, b, g.probe_b.w);
}

// Направление выборки куба с поправкой параллакса: `d` — точка от середины куба, луч `r` до шара радиуса `probe.w`.
fn env_probe_dir(d: vec3<f32>, r: vec3<f32>) -> vec3<f32> {
    let b = dot(d, r);
    let c = dot(d, d) - g.probe.w * g.probe.w;
    let t = -b + sqrt(max(b * b - c, 0.0));
    // Точка вне шара (чужая машина вдалеке) — без поправки: куб для неё снят не оттуда, параллакс только навредит.
    return select(normalize(d + r * max(t, 0.0) + r * 1.0e-3), r, c > 0.0);
}

// Каскад солнечных теней на глубине вдоль взгляда: первый, чья дальняя граница не ближе точки.
fn cascade_at(depth: f32) -> i32 {
    let count = i32(g.splits[1].y);
    // До пяти каскадов, их четыре внутренние границы лежат в одном vec4.
    // Не читаем неактивные границы после смены дальности детальных теней.
    let crossed = vec4<f32>(depth) > g.splits[0];
    let candidates = select(vec4<i32>(0), vec4<i32>(1, 2, 3, 4), crossed);
    let valid = select(candidates, vec4<i32>(0), vec4<i32>(1, 2, 3, 4) >= vec4<i32>(count));
    return max(max(valid.x, valid.y), max(valid.z, valid.w));
}

// Сдвиг глубины при сравнении с картой теней — в текселях каскада (в метрах вдоль солнца), а не долей глубины каскада:
// прежние 0,0006 глубины — это 0,3 м в ближнем каскаде и около метра в дальнем, и стена у самого свеса крыши выходила
// из его тени (№142). От ряби на освещённых гранях — сдвиг точки по нормали (`model.wgsl`) и наклонный сдвиг прохода теней.
const SHADOW_BIAS_TEXELS: f32 = 0.5;

// Угловой радиус солнца, рад: самая узкая полутень тени рельефа.
const SUN_RADIUS: f32 = 0.0047;

// Тень рельефа под текущее солнце (№233): 1 — гребни солнце не закрывают. Высота солнца над горизонтом точки — каждый
// кадр, горизонт — по азимуту, под который он посчитан (`terrainshadow.rs`). Горизонт — у земли под точкой: модели на
// границе тени берут её по основанию (поднятая точка видит горизонт чуть ниже — высоты земли в текстуре нет).
fn terrain_sun(world: vec3<f32>) -> f32 {
    let n = textureDimensions(terrain_horizon).x;
    let s = g.sun.xyz;
    let across = length(s.xz);
    if (n < 2u || g.weather.z < 0.5 || across < 1.0e-4) {
        return 1.0;
    }
    let uv = world.xz / g.params.x + vec2<f32>(0.5 / f32(n));
    let h = textureSampleLevel(terrain_horizon, lightmap_sampler, uv, 0.0);
    let horizon = h.r;
    // Полутень — не уже текселя сетки высот на расстоянии до гребня: край тени точнее сетки не известен, а резкий
    // показывает её клетки. Дальше от гребня тень мягче, как и полутень солнца.
    let soft = max(SUN_RADIUS, g.params.x / f32(n) / max(h.g, 1.0));
    return smoothstep(-soft, soft, s.y / across - horizon);
}

// Доля солнечного света в точке: 1 — на солнце, 0 — в тени (каскады теней моделей и тень рельефа).
fn sun_visibility(world: vec3<f32>) -> f32 {
    let terrain = terrain_sun(world);
    if (terrain == 0.0) {
        return 0.0;
    }
    return min(cascade_visibility(world), terrain);
}

// Тень моделей по каскадам. Полоса смешивания учтена в матрицах и отсечении геометрии (render/mod.rs).
fn cascade_visibility(world: vec3<f32>) -> f32 {
    let depth = dot(world - g.camera.xyz, g.forward.xyz);
    let end = g.splits[1].z;
    if (depth >= end || g.weather.z < 0.5) {
        return 1.0;
    }
    let index = cascade_at(depth);
    var blend = 0.0;
    if (g.ao.w > 0.5 && index + 1 < i32(g.splits[1].y)) {
        let split = g.splits[index / 4][index % 4];
        blend = smoothstep(0.9 * split, split, depth);
    }
    var vis = 0.0;
    let count = select(1, 2, blend > 0.0);
    for (var layer = 0; layer < count; layer = layer + 1) {
        let weight = select(1.0 - blend, blend, layer == 1);
        vis = vis + weight * cascade_sample(world, index + layer);
    }
    return mix(vis, 1.0, smoothstep(end * 0.8, end, depth));
}

fn cascade_sample(world: vec3<f32>, index: i32) -> f32 {
    let p = g.shadow_vp[index] * vec4<f32>(world, 1.0);
    let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    let texel = 1.0 / g.splits[1].w;
    // Строка глубины матрицы каскада — 1 / его глубину в метрах.
    let m = g.shadow_vp[index];
    let depth_per_texel = g.sun_texel[index / 4][index % 4] * length(vec3<f32>(m[0].z, m[1].z, m[2].z));
    let bias = SHADOW_BIAS_TEXELS * depth_per_texel;
    let z = p.z - bias;
    if (g.ao.w > 1.5 && index == 0) {
        return sun_penumbra(uv, z, depth_per_texel, 1.0 / texel);
    }
    // Девять билинейных выборок сравнения через тексель (3×3) — это ядро на 4×4 текселя с весами `(1 − f), 1, 1, f` по
    // каждой оси (`f` — доля точки между текселями). Те же веса дают две выборки на ось, поставленные внутрь пар
    // текселей так, чтобы билинейная доля повторила отношение весов пары (№292): 4 выборки вместо 9, ядро прежнее.
    let size = 1.0 / texel;
    let s = uv * size - vec2<f32>(0.5);
    let base = floor(s);
    let f = s - base;
    let wa = (vec2<f32>(2.0) - f) / 3.0;
    let wb = (vec2<f32>(1.0) + f) / 3.0;
    let pa = (base - vec2<f32>(0.5) + vec2<f32>(1.0) / (vec2<f32>(2.0) - f)) * texel;
    let pb = (base + vec2<f32>(1.5) + f / (vec2<f32>(1.0) + f)) * texel;
    let sum = wa.x * wa.y * textureSampleCompareLevel(shadow_map, shadow_sampler, pa, index, z)
        + wb.x * wa.y * textureSampleCompareLevel(shadow_map, shadow_sampler, vec2<f32>(pb.x, pa.y), index, z)
        + wa.x * wb.y * textureSampleCompareLevel(shadow_map, shadow_sampler, vec2<f32>(pa.x, pb.y), index, z)
        + wb.x * wb.y * textureSampleCompareLevel(shadow_map, shadow_sampler, pb, index, z);
    return sum;
}

// Две глубины оценивают просвет, при котором диск солнца даёт полутень
// шириной один или три текселя. Радиус плавно меняет ширину выборок сравнения.
fn sun_penumbra(uv: vec2<f32>, z: f32, depth_per_texel: f32, size: f32) -> f32 {
    let gap = depth_per_texel / SUN_RADIUS;
    let stride = 2.0 / size;
    let a = uv + vec2<f32>(stride, 0.0);
    let b = uv - vec2<f32>(stride, 0.0);
    let c = uv + vec2<f32>(0.0, stride);
    let d = uv - vec2<f32>(0.0, stride);
    let close = textureSampleCompareLevel(shadow_map, shadow_sampler, a, 0, z - gap)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, b, 0, z - gap)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, c, 0, z - gap)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, d, 0, z - gap);
    let far = textureSampleCompareLevel(shadow_map, shadow_sampler, a, 0, z - 3.0 * gap)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, b, 0, z - 3.0 * gap)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, c, 0, z - 3.0 * gap)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, d, 0, z - 3.0 * gap);
    let radius = (0.65 + 1.25 * clamp(2.0 - 0.5 * close, 0.0, 1.0) + 2.1 * clamp(2.0 - 0.5 * far, 0.0, 1.0)) / (size * sqrt(2.0));
    return 0.25 * (textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(radius, radius), 0, z)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-radius, radius), 0, z)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(radius, -radius), 0, z)
        + textureSampleCompareLevel(shadow_map, shadow_sampler, uv - vec2<f32>(radius, radius), 0, z));
}

// Радиус кривизны купола неба, м (`ATMO_RADIUS` в `render/mod.rs`): его высота над камерой — `clouds.z − r²/радиус`.
const SKY_ATMO_RADIUS: f32 = 20000.0;

// Доля прямого солнца после прохода через облака по карте покрытия. Для объёмного слоя луч к солнцу пересекает
// ту же мировую высоту, на которую `sky.wgsl` проецирует облака. Для текстурного неба — параболоид купола (№170).
fn cloud_light(world: vec3<f32>) -> f32 {
    if (g.clouds.x <= 0.0 || g.weather.w > 0.5) {
        return 1.0;
    }
    let s = normalize(g.sun.xyz);
    if (g.vclouds.x > 0.5) {
        let t = (g.vclouds.y - world.y) / max(s.y, 1.0e-3);
        if (t < 0.0) {
            return 1.0;
        }
        let d = cloud_map_at(world.xz + s.xz * t).a;
        return 1.0 - g.clouds.x * d * mix(g.clouds.w, 1.0, d);
    }
    // Точка луча `world + s·t` на куполе: s.y·t = h0 − |q + s.xz·t|²/R — квадратное уравнение по t.
    let q = world.xz - g.camera.xz;
    let h0 = g.camera.y + g.clouds.z - world.y;
    let a = dot(s.xz, s.xz) / SKY_ATMO_RADIUS;
    let b = s.y + 2.0 * dot(q, s.xz) / SKY_ATMO_RADIUS;
    let c = dot(q, q) / SKY_ATMO_RADIUS - h0;
    var t = -c / max(b, 1.0e-3);
    if (a > 1.0e-7) {
        t = (-b + sqrt(max(b * b - 4.0 * a * c, 0.0))) / (2.0 * a);
    }
    let d = cloud_map_at(world.xz + s.xz * max(t, 0.0)).r;
    // При полной плотности затенение достигает `clouds.x`. В «Слабых» остаётся прямой свет для теней объектов (№386).
    return 1.0 - g.clouds.x * d * mix(g.clouds.w, 1.0, d);
}

// Карта облаков в точке мира `xz` (с прежней в плавной смене): узор купола, привязанный к миру — точка купола со сдвигом
// `dx` от камеры — uv `dx·k + 2,5` (`sky_dome_mesh`), плюс камера·k. Без производных.
fn cloud_map_at(xz: vec2<f32>) -> vec4<f32> {
    let uv = xz * g.clouds.y + vec2<f32>(2.5 + g.weather.x);
    let m = textureSampleLevel(cloud_map, cloud_sampler, uv, 0.0);
    if (g.blend.x < 1.0) {
        return mix(textureSampleLevel(cloud_map_prev, cloud_sampler, uv, 0.0), m, g.blend.x);
    }
    return m;
}

// Доля солнца на земле, что красится лайтмапом (рельеф, полотно дорог, трава), для `shade`: тени каскадов в
// `shadow_at`, тень рельефа и облака — в точке земли `world`. В запечённых тенях лайтмапа (постройки, деревья) прямого
// солнца уже нет — облако их второй раз не темнит. Доля бывает меньше 0 и больше 1 — `shade` линейна. Переопределённое
// солнце — `ground_relit`.
fn ground_visibility(shadow_at: vec3<f32>, world: vec3<f32>, lit: vec3<f32>) -> f32 {
    if (textureDimensions(terrain_horizon).x >= 2u && g.weather.z > 0.5 && ground_shadow_strength() > 0.0) {
        return ground_relit(shadow_at, world, lit);
    }
    // Солнце «Из погоды» (или теней нет): лайтмап запечён под это же солнце — только каскады и облака.
    let c = cloud_light(world);
    var v = cascade_visibility(shadow_at);
    if (c < 1.0) {
        v = v * mix(1.0, c, smoothstep(0.65, 0.9, lightmap_ratio(world, lit)));
    }
    return v;
}

// Земля под переопределённым солнцем (№233, №308, правило пользователя 19.11.2026): затенение от текущего солнца, не
// темня то, что на лайтмапе уже темнее тени, с гладкими границами.
// - Свет текущего солнца `vis` — тень рельефа (гладкая, `terrain_sun_ground`) × наклон к солнцу (`N·L` текущего к `N·L`
//   солнца карты: лайтмап уже затенён по наклону под него) × тени каскадов × облака.
// - В тени точка темнеет до тени окрестности (средний лайтмап × `shade(0)`); что на лайтмапе темнее — как есть. Земля
//   не светлеет. У всех точек одна цель тени: доля от своей яркости и порог «запечённой тени» давали пятна на буграх.
// - Тень окрестности — в доле проявленных теней (`blend.z`, №237): иначе в конце смены на ночь склоны разом светлели.
fn ground_relit(shadow_at: vec3<f32>, world: vec3<f32>, lit: vec3<f32>) -> f32 {
    let k = ground_shadow_strength();
    let normal = terrain_normal_at(world.xz);
    let was = dot(normal, normalize(g.map_sun.xyz));
    let now = max(dot(normal, normalize(g.sun.xyz)), 0.0);
    let face = select(1.0, clamp(now / max(was, 1.0e-3), 0.0, 1.0), was > 0.0);
    let ratio = lightmap_ratio(world, lit);
    let low = mix(1.0, min(1.0, (1.0 - k) / max(ratio, 0.01)), g.blend.z);
    if (low == 1.0) {
        return 1.0;
    }
    let direct = terrain_sun_ground(world) * face;
    if (direct == 0.0) {
        return 1.0 - (1.0 - low) / k;
    }
    let vis = direct * cascade_visibility(shadow_at) * cloud_light(world);
    return 1.0 - (1.0 - mix(low, 1.0, vis)) / k;
}

// Тень рельефа на земле — средняя четырёх точек в полклетки сетки высот вокруг: горизонт в текстуре смешан по клеткам,
// и край тени шёл их ступенями; усреднение по клетке их сглаживает (как выборки 2×2 у каскадов).
fn terrain_sun_ground(world: vec3<f32>) -> f32 {
    let h = 0.5 * g.params.x / f32(textureDimensions(terrain_horizon).x);
    return 0.25 * (terrain_sun(world + vec3<f32>(-h, 0.0, -h)) + terrain_sun(world + vec3<f32>(h, 0.0, -h))
        + terrain_sun(world + vec3<f32>(-h, 0.0, h)) + terrain_sun(world + vec3<f32>(h, 0.0, h)));
}

// Нормаль земли в точке `xz` — из текстуры горизонта (слот нормалей, `terrainshadow.rs`).
fn terrain_normal_at(xz: vec2<f32>) -> vec3<f32> {
    let n = f32(textureDimensions(terrain_horizon).x);
    let uv = xz / g.params.x + vec2<f32>(0.5 / n);
    let h = textureSampleLevel(terrain_horizon, lightmap_sampler, uv, 0.0).ba;
    return vec3<f32>(h.x, sqrt(max(1.0 - dot(h, h), 0.0)), h.y);
}

// Яркость точки земли против окрестности: точка лайтмапа `lit` (× 2, как `ground_light`) к средней вокруг на ~100 м
// (мип лайтмапа). Заметно меньше 1 — точка в запечённой тени.
fn lightmap_ratio(world: vec3<f32>, lit: vec3<f32>) -> f32 {
    let size = g.params.x;
    let dim = f32(textureDimensions(lightmap).x);
    let level = clamp(log2(96.0 * dim / size), 0.0, f32(textureNumLevels(lightmap) - 1u));
    let uv = vec2<f32>(world.x / size, 1.0 - world.z / size);
    var around = textureSampleLevel(lightmap, lightmap_sampler, uv, level).rgb;
    if (g.blend.x < 1.0) {
        around = mix(textureSampleLevel(lightmap_prev, lightmap_sampler, uv, level).rgb, around, g.blend.x);
    }
    let luma = vec3<f32>(0.299, 0.587, 0.114);
    return dot(lit, luma) / max(dot(around, luma) * 2.0, 0.02);
}

fn ground_shadow_strength() -> f32 {
    if (g.ao.w <= 0.5) {
        return g.weather.y;
    }
    if (g.weather.z < 0.5) {
        return 0.0;
    }
    let luma = vec3<f32>(0.299, 0.587, 0.114);
    let sky = max(dot(g.ambient.rgb, luma), 0.001);
    let sun = max(dot(g.diffuse.rgb, luma), 0.0);
    let daylight = smoothstep(0.0, 0.18, g.sun.y);
    let direct = sun * mix(0.45, 1.0, daylight);
    return clamp(max(g.weather.y, 0.9 * direct / (sky + direct) * g.blend.z), 0.0, 0.85);
}

// На земле основа цвета запечена. При удалении прямого света смещаем
// оттенок оставшегося освещения к ambient, сохраняя яркость полутени.
fn shade(visibility: f32) -> vec3<f32> {
    let blocked = (1.0 - visibility) * ground_shadow_strength();
    let shade = 1.0 - blocked;
    if (g.ao.w <= 0.5 || blocked <= 0.0) {
        return vec3<f32>(shade);
    }
    let luma = vec3<f32>(0.299, 0.587, 0.114);
    let ambient = max(g.ambient.rgb, vec3<f32>(0.0));
    let open = ambient + max(g.diffuse.rgb, vec3<f32>(0.0));
    let tint = ambient / max(open, vec3<f32>(0.01));
    let brightness = dot(tint, luma);
    let chroma = clamp(tint - brightness, vec3<f32>(-0.24), vec3<f32>(0.24));
    return clamp(shade + 0.7 * blocked * chroma, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Оба качества делят два слоя: общую дымку и плотный приземный слой. Низкое солнце поднимает оба слоя;
// в котловинах рост плотности ограничен. Дальность погоды задаёт плотность воздуха в метре.
const FOG_FLOOR: vec2<f32> = vec2<f32>(-38.0, 0.0);
// Шаг сетки высот (`level::CELL`).
const TERRAIN_CELL: f32 = 8.0;

// Средняя плотность слоя вдоль луча. Участок ниже подошвы имеет постоянную плотность, выше — экспоненциальную.
fn fog_layers_mean(a: f32, b: f32, at_a: vec2<f32>) -> vec2<f32> {
    let inv_height = g.fog_layer_shape.zw;
    let delta = b - a;
    if (abs(delta) < 0.1) {
        return exp(-max(vec2<f32>((a + b) * 0.5), FOG_FLOOR) * inv_height);
    }
    let at_b = exp(-max(vec2<f32>(b), FOG_FLOOR) * inv_height);
    let below = min(vec2<f32>(b), FOG_FLOOR) - min(vec2<f32>(a), FOG_FLOOR);
    // Если часть отрезка ниже подошвы, плотность у его нижнего конца уже ограничена подошвой.
    let density_below = select(at_a, at_b, b < a);
    return (below * density_below + (at_a - at_b) * g.fog_layer_shape.xy) / delta;
}

fn fog_transmittance(world_y: f32, ray_length: f32) -> f32 {
    let a = g.camera.y - g.fog_opts.y;
    let b = world_y - g.fog_opts.y;
    let layers = fog_layers_mean(a, b, g.fog_layer_eye.xy);
    return exp(-ray_length * dot(layers, g.fog_layer_eye.zw));
}

fn fog_transmit(world: vec3<f32>) -> f32 {
    return fog_transmittance(world.y, length(world - g.camera.xyz));
}

// Первообразная кубического спада (1 − x²)³. У границы ореол плавно растворяется в небе.
fn town_fog_integral(x: f32) -> f32 {
    let x2 = x * x;
    return x * (1.0 - x2 * (1.0 - x2 * (0.6 - x2 / 7.0)));
}

fn town_fog_glow(ray: vec3<f32>) -> vec3<f32> {
    if (g.blend.w < 0.5) {
        return vec3<f32>(0.0);
    }
    let ray_length = length(ray);
    let dir = ray / max(ray_length, 1.0e-4);
    var light = 0.0;
    for (var i = 0u; i < u32(g.blend.w); i++) {
        let town = g.town_fog[i];
        let radii = town.inverse_radii.xyz;
        let to_town = (town.center.xyz - g.camera.xyz) * radii;
        let axis = dir * radii;
        let inv_axis2 = 1.0 / max(dot(axis, axis), 1.0e-20);
        let middle = dot(to_town, axis) * inv_axis2;
        let normal = to_town - axis * middle;
        let peak = 1.0 - dot(normal, normal);
        if (peak <= 0.0) {
            continue;
        }
        let half_width = sqrt(peak * inv_axis2);
        let start = max(middle - half_width, 0.0);
        let end = min(middle + half_width, ray_length);
        if (start >= end) {
            continue;
        }
        // Интегрируем только воздух перед поверхностью. Плотность берём в середине отрезка,
        // а дымка между ним и камерой ослабляет дошедший свет.
        let a = (start - middle) / half_width;
        let b = (end - middle) / half_width;
        let weighted_length = (town_fog_integral(b) - town_fog_integral(a)) * half_width * peak * peak * peak;
        let sample_at = (start + end) * 0.5;
        let y = g.camera.y + dir.y * sample_at;
        let local_density = dot(exp(-max(vec2<f32>(y - g.fog_opts.y), FOG_FLOOR) * g.fog_layer_shape.zw), g.fog_layer_eye.zw);
        // Воздух над крышами тоже рассеивает свет. Подсветка остаётся заметной у городов на возвышенности,
        // где оба слоя фонового тумана могут почти исчезнуть.
        let density = max(local_density, 0.78 * g.fog_layer_eye.z);
        // Усиливаем рассеяние в компактном объёме, сохраняя мягкий спад к его границе.
        light += (1.0 - exp(-1.65 * density * weighted_length)) * fog_transmittance(y, sample_at);
    }
    return vec3<f32>(1.12, 0.65, 0.25) * (0.44 * g.blend.y * light / (1.0 + 2.0 * light));
}

// Рассеянный свет поселения на моделях. Максимум у стен, ниже центра ореола в воздухе.
fn town_surface_light(world: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    if (g.blend.w < 0.5) {
        return vec3<f32>(0.0);
    }
    let eye_distance = distance(world, g.camera.xyz);
    var light = 0.0;
    for (var i = 0u; i < u32(g.blend.w); i++) {
        let town = g.town_fog[i];
        let inverse_radii = vec3<f32>(town.inverse_radii.w, town.center.w, town.inverse_radii.w);
        let offset = (world - town.center.xyz) * inverse_radii;
        let across = 1.0 - smoothstep(0.13, 0.81, dot(offset.xz, offset.xz));
        let height = 1.0 - smoothstep(0.42, 0.89, abs(offset.y + 0.22));
        let size = 1.0 - 68.0 * inverse_radii.x;
        // От стены виден слабый местный свет. У крупного города переход к дальнему виду растянут на большее расстояние.
        let near = max(0.32, 65.0 * inverse_radii.x);
        let far = max(2.4, 360.0 * inverse_radii.x);
        let distance_fade = mix(0.20, 1.0, smoothstep(near, far, eye_distance * inverse_radii.x));
        light = max(light, across * height * size * distance_fade);
    }
    let walls = 1.0 - 0.38 * abs(normal.y);
    return vec3<f32>(0.42, 0.27, 0.14) * (g.blend.y * light * walls);
}

// С высотой редеет приземный туман, но воздушная перспектива остаётся и над ним. Даль постепенно теряет контраст,
// а у границы сцены полностью растворяется в цвете горизонта, чтобы не было видно отсечения блоков.
fn fog_far_transmittance(world_xz: vec2<f32>, ray_length: f32, depth: f32, fade_map_edge: bool) -> f32 {
    if (g.fog.w <= 0.0) {
        return 1.0;
    }
    let fog_distance = ray_length / max(g.params.w, 1.0);
    let distance = max(fog_distance - 0.25, 0.0);
    let edge = smoothstep(g.fog.w * 0.78, g.fog.w, depth);
    if (distance == 0.0) {
        return 1.0 - edge;
    }
    let through = exp(-0.32 * distance * distance) * (1.0 - edge);
    // Рельеф и модели у среза сетки должны растворяться вместе. Снаружи сетки знак отступа сохраняет дымку.
    if (fade_map_edge && fog_distance > 0.4) {
        let map_edge = g.params.x - TERRAIN_CELL;
        let border = min(min(world_xz.x, world_xz.y), map_edge - max(world_xz.x, world_xz.y));
        if (border < 220.0) {
            let fade = smoothstep(0.4, 0.8, fog_distance) * (1.0 - smoothstep(0.0, 220.0, border));
            return through * (1.0 - fade);
        }
    }
    return through;
}

// Цвет тумана в направлении `dir` от камеры: у объёмного в сторону солнца он светлеет до цвета его света (рассеяние
// вперёд — широкое пятно и узкий ореол), как солнце сквозь дымку.
fn fog_color_dir(dir: vec3<f32>) -> vec3<f32> {
    return fog_color_ray(dir, length(dir));
}

fn fog_color_ray(dir: vec3<f32>, ray_length: f32) -> vec3<f32> {
    if (g.fog_opts.x < 0.5 || g.fog_opts.z <= 0.0) {
        return g.fog.rgb;
    }
    let c = max(dot(dir / max(ray_length, 1.0e-3), normalize(g.sun.xyz)), 0.0);
    let c2 = c * c;
    let c4 = c2 * c2;
    let c8 = c4 * c4;
    let c16 = c8 * c8;
    let c32 = c16 * c16;
    let broad = mix(0.24 * c8, 0.60 * c2 * c, g.fog_opts.w);
    let m = (broad + 0.17 * c32 * c4) * g.fog_opts.z;
    let tint = g.diffuse.rgb / max(max(g.diffuse.r, g.diffuse.g), max(g.diffuse.b, 0.001));
    return mix(g.fog.rgb, tint, m);
}

// rgb — накопленный свет, a — доля исходного света. Вне сетки и в «Высоком» работает интеграл по высоте.
fn fog_sample(world: vec3<f32>, fade_map_edge: bool) -> vec4<f32> {
    let ray = world - g.camera.xyz;
    let depth = dot(ray, g.forward.xyz);
    return fog_sample_at(world, ray, depth, fog_volume_at(ray, depth), fade_map_edge);
}

fn fog_sample_at(world: vec3<f32>, ray: vec3<f32>, depth: f32, volume: vec4<f32>, fade_map_edge: bool) -> vec4<f32> {
    let ray_length = length(ray);
    let far_through = fog_far_transmittance(world.xz, ray_length, depth, fade_map_edge);
    if (volume.a >= 0.0 && far_through == 1.0) {
        return volume;
    }
    let tint = fog_color_ray(ray, ray_length);
    if (volume.a >= 0.0) {
        return mix(vec4<f32>(tint, 0.0), volume, far_through);
    }
    let through = fog_transmittance(world.y, ray_length) * far_through;
    return vec4<f32>(tint * (1.0 - through), through);
}

// Доля аналитического тумана для вершин на «Оригинальном» и «Высоком».
fn fog_analytic_amount(world: vec3<f32>, fade_map_edge: bool) -> f32 {
    if (g.fog_opts.x < 0.5) {
        let depth = dot(world - g.camera.xyz, g.forward.xyz);
        return clamp((depth - g.params.z) / (g.params.w - g.params.z), 0.0, 1.0);
    }
    let ray = world - g.camera.xyz;
    let len = length(ray);
    let depth = dot(ray, g.forward.xyz);
    return 1.0 - fog_transmittance(world.y, len) * fog_far_transmittance(world.xz, len, depth, fade_map_edge);
}

// Цвет для смешивания и доля тумана из одной выборки.
fn fog_mix_params(world: vec3<f32>) -> vec4<f32> {
    if (g.fog_opts.x < 1.5 && g.blend.w < 0.5) {
        return vec4<f32>(fog_color_dir(world - g.camera.xyz), fog_analytic_amount(world, false));
    }
    let v = fog_sample(world, false);
    let haze = 1.0 - v.a;
    return vec4<f32>((v.rgb + fog_glow(world)) / max(haze, 1.0e-4), haze);
}

fn fog_glow(world: vec3<f32>) -> vec3<f32> {
    let town = town_fog_glow(world - g.camera.xyz);
    if (g.fog_opts.x < 1.5) {
        return town;
    }
    return town + air_glow(world);
}

fn apply_fog(color: vec3<f32>, world: vec3<f32>, fade_map_edge: bool) -> vec3<f32> {
    if (g.fog_opts.x < 0.5) {
        return mix(color, g.fog.rgb, fog_analytic_amount(world, fade_map_edge));
    }
    let v = fog_sample(world, fade_map_edge);
    return color * v.a + v.rgb + fog_glow(world);
}

// Ближний край сетки воздуха, м (`froxel::NEAR`).
const FROXEL_NEAR: f32 = 0.5;

// Рассеяние воздуха для света фонарей и фар, на метр, и ореол `h²/(d² + h²)` у источника, м: огни и фары (в конусе
// пятна). Ореол, а не освещённость поверхностей: та почти ровна по всему радиусу, и два красных огонька у ворот r1m4
// заливали красным весь склон за ними (№210).
const AIR_LIGHT: f32 = 0.03;
const AIR_HALO_POINT: f32 = 2.5;
const AIR_HALO_SPOT: f32 = 5.0;
const AIR_SAMPLES_LOCAL: u32 = 4u;
const AIR_SAMPLES_HEADLIGHT: u32 = 2u;

// Номер грани и её локальные оси совпадают с `air_light_grid`.
fn air_light_mask(ray: vec3<f32>) -> vec4<u32> {
    let a = abs(ray);
    var axis = 2u;
    var face_ray = ray.zxy;
    if (a.x >= a.y && a.x >= a.z) {
        axis = 0u;
        face_ray = ray.xyz;
    } else if (a.y >= a.z) {
        axis = 1u;
        face_ray = ray.yzx;
    }
    let face = axis * 2u + select(0u, 1u, face_ray.x < 0.0);
    let uv = face_ray.yz / abs(face_ray.x) * 0.5 + 0.5;
    let cell = min(vec2<u32>(uv * f32(AIR_GRID_SIDE)), vec2<u32>(AIR_GRID_SIDE - 1u));
    return light_frame.air_grid[(face * AIR_GRID_SIDE + cell.y) * AIR_GRID_SIDE + cell.x];
}

// Ореолы поверхностей берутся из сетки до глубины точки и добавляются поверх края тумана (№246, №463).
fn air_glow(world: vec3<f32>) -> vec3<f32> {
    if (g.lights.x < 0.5) {
        return vec3<f32>(0.0);
    }
    let ray = world - g.camera.xyz;
    let clip = g.view_proj * vec4<f32>(ray, 0.0);
    if (clip.w <= 1.0e-4) {
        return vec3<f32>(0.0);
    }
    let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
    if (!fog_uv_valid(uv)) {
        return vec3<f32>(0.0);
    }
    let len = length(ray);
    var light = vec3<f32>(0.0);
    if (g.forward.w > 0.0) {
        light = vec3<f32>(soft_light_limit(sample_air_headlights(uv, len), 0.08, 0.10));
    }
    if (g.fog_grid.z > 0.5) {
        let z = sqrt(len / g.lights.z) * (AIR_LIGHT_VOLUME_SIZE.z - 1.0);
        // Оба слоя фильтра лежат между камерой и поверхностью, иначе виден свет за ней (№230).
        // Ближайший к камере слой хранит ноль.
        let from_front = clamp(z - 1.0, 0.0, AIR_LIGHT_VOLUME_SIZE.z - 1.0);
        light = light + sample_air_volume(uv, from_front).gba;
    }
    return light;
}

// Точный интеграл нужен для карты ореолов купола. В шейдеры поверхностей он не входит.
fn air_glow_at(world: vec3<f32>) -> vec3<f32> {
    if (g.lights.x < 0.5) {
        return vec3<f32>(0.0);
    }
    let ray = world - g.camera.xyz;
    let len = length(ray);
    if (len < 1.0e-3) {
        return vec3<f32>(0.0);
    }
    let clip = g.view_proj * vec4<f32>(ray, 0.0);
    var uv = vec2<f32>(-2.0);
    if (clip.w > 1.0e-4) {
        uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
    }
    let in_view = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
    let use_headlight_grid = in_view && g.forward.w > 0.0;
    if (use_headlight_grid && g.fog_grid.z < 0.5) {
        // Если в кадре только фары, весь их свет уже в сетке.
        return vec3<f32>(soft_light_limit(sample_air_headlights(uv, len), 0.08, 0.10));
    }
    var mask = air_light_mask(ray);
    var cached = 0.0;
    if (use_headlight_grid && any((mask & light_frame.air_headlights) != vec4<u32>(0u))) {
        cached = sample_air_headlights(uv, len);
        mask = mask & ~light_frame.air_headlights;
    }
    let glow = air_glow_integral(ray / len, len, mask, uv);
    return glow.rgb + vec3<f32>(soft_light_limit(glow.a + cached, 0.08, 0.10));
}

fn sample_air_headlights(uv: vec2<f32>, len: f32) -> f32 {
    let z = sqrt(min(len / g.forward.w, 1.0)) * (HEADLIGHT_LAYERS - 1.0);
    return sample_air_volume(uv, z).r;
}

fn sample_air_volume(uv: vec2<f32>, z: f32) -> vec4<f32> {
    // По краям экрана берём центры крайних ячеек.
    let size = select(AIR_LIGHT_VOLUME_SIZE.xy, ULTRA_AIR_LIGHT_SIZE, g.lights.w > 0.5);
    let xy = clamp(uv * size, vec2<f32>(0.5), size - 0.5);
    let coords = vec3<f32>(xy, FOG_VOLUME_SIZE.z + z + 0.5);
    return textureSampleLevel(fog_volume, lightmap_sampler, coords / vec3<f32>(textureDimensions(fog_volume)), 0.0);
}

// Интеграл вдоль луча для сеток и купола. Фары складываются отдельно до общего ограничения пересвета.
fn air_glow_integral(dir: vec3<f32>, len: f32, mask: vec4<u32>, uv: vec2<f32>) -> vec4<f32> {
    if (all(mask == vec4<u32>(0u))) {
        return vec4<f32>(0.0);
    }
    let fade = g.lights.z;
    var sum = vec3<f32>(0.0);
    var headlights = 0.0;
    var bits = mask.x;
    let words = (u32(g.lights.x) + 31u) / 32u;
    for (var word = 0u; word < words;) {
        if (bits == 0u) {
            word = word + 1u;
            if (word < words) {
                bits = mask[word];
            }
            continue;
        }
        let i = word * 32u + firstTrailingBit(bits);
        bits = bits & (bits - 1u);
        let pos = light_frame.sources[i].pos;
        let r = pos.w;
        let rel = pos.xyz - g.camera.xyz;
        let t0 = dot(rel, dir);
        let b2 = max(dot(rel, rel) - t0 * t0, 0.0);
        // Луч не входит в радиус источника или источник целиком позади камеры либо за точкой.
        if (b2 >= r * r || t0 < -r || t0 > len + r) {
            continue;
        }
        let kind = light_frame.sources[i].color.w;
        let headlight = light_frame.sources[i].info.y < 0.0;
        // Где на луче выборка может дать свет (№292): внутри шара источника (`k < 1`), до точки, до конца затухания от
        // камеры (`ff > 0`), у фары — ещё и в её пирамиде (точка вне пятна — `continue` ниже). Отрезок пуст — ни одна
        // выборка света не даст, и атангенсы, туман и выборки не считаются: днём одна фара радиусом 80 м иначе стоила
        // этого почти каждой точке экрана, неба тоже.
        let chord = sqrt(r * r - b2);
        let end = select(fade, min(fade, len), headlight);
        var span = vec2<f32>(max(t0 - chord, 0.0), min(t0 + chord, end));
        if (span.x >= min(span.y, len)) {
            continue;
        }
        var eye = vec4<f32>(0.0);
        var along = vec4<f32>(0.0);
        if (kind > 0.5) {
            let m = light_frame.sources[i].vp;
            eye = m * vec4<f32>(-rel, 1.0);
            along = m * vec4<f32>(dir, 0.0);
            span = clip_span(span, eye.w + eye.x, along.w + along.x);
            span = clip_span(span, eye.w - eye.x, along.w - along.x);
            span = clip_span(span, eye.w + eye.y, along.w + along.y);
            span = clip_span(span, eye.w - eye.y, along.w - along.y);
            if (span.x >= min(span.y, len)) {
                continue;
            }
        }
        let h = select(AIR_HALO_POINT, AIR_HALO_SPOT, kind > 0.5);
        let samples = select(AIR_SAMPLES_LOCAL, AIR_SAMPLES_HEADLIGHT, headlight);
        let c = sqrt(b2 + h * h);
        // У фонарей и штатных прожекторов точки выборки задаёт весь освещённый отрезок.
        // Глубина поверхности обрезает только вес последней выборки, поэтому не переносит уже учтённый свет в тень.
        let a0 = atan((span.x - t0) / c);
        let a1 = atan((span.y - t0) / c);
        var limit = a1;
        if (len < span.y) {
            limit = atan((len - t0) / c);
        }
        // ∫ h²/((t − t0)² + c²) dt = h²/c · Δatan; на выборку — его доля.
        let scale = h * h / c;
        if (headlight && scale * (a1 - a0) < 0.002) {
            continue;
        }
        let step = (a1 - a0) / f32(samples);
        var light = vec3<f32>(0.0);
        for (var s = 0u; s < samples; s = s + 1u) {
            let start = a0 + f32(s) * step;
            let weight = min(step, limit - start);
            if (weight <= 0.0) {
                break;
            }
            let t = t0 + c * tan(start + step * 0.5);
            let p = g.camera.xyz + dir * t;
            let to = pos.xyz - p;
            let k = dot(to, to) / (r * r);
            if (k >= 1.0) {
                continue;
            }
            let ff = clamp(1.0 - (t - fade * 0.7) / (fade * 0.3), 0.0, 1.0);
            if (ff <= 0.0) {
                continue;
            }
            var color = light_frame.sources[i].color.rgb;
            var visibility = 1.0;
            let layer = i32(light_frame.sources[i].info.x);
            if (kind > 0.5) {
                // Луч уже преобразован в координаты прожектора при отсечении.
                let q = eye + along * t;
                if (q.w <= 0.0) {
                    continue;
                }
                let projected = q.xyz / q.w;
                let uv = vec2<f32>(projected.x * 0.5 + 0.5, 0.5 - projected.y * 0.5);
                if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
                    continue;
                }
                color = projector_color(i, uv);
                if (light_frame.sources[i].info.y < 0.0 && color.r <= 0.0) {
                    continue;
                }
                // У пятна и карты тени прожектора одна матрица.
                if (layer >= 0) {
                    visibility = air_shadow_at(layer, uv, projected.z);
                }
            } else if (layer >= 0) {
                visibility = air_point_shadow(layer, p, -to);
            }
            let win = 1.0 - k * k;
            light = light + color * (weight * win * win * ff * visibility);
        }
        // Ослабление туманом до ближайшей к источнику точки — только когда свет есть (выборка сетки воздуха).
        if (any(light > vec3<f32>(0.0))) {
            let near = clamp(t0, 0.0, select(span.y, len, headlight));
            let depth = dot(dir, g.forward.xyz) * near;
            var through = 1.0;
            if (near > 1.0e-4) {
                if (depth > 1.0e-4 && fog_uv_valid(uv)) {
                    // У всех точек одного луча одинаковые экранные координаты.
                    through = fog_volume_sample(uv, depth).a;
                } else {
                    through = fog_transmit(g.camera.xyz + dir * near);
                }
            }
            let scattered = light * (scale * through);
            if (headlight) {
                headlights = headlights + scattered.r;
            } else {
                sum = sum + scattered;
            }
        }
    }
    return vec4<f32>(sum, headlights) * AIR_LIGHT;
}

// Отрезок луча `span` (от камеры, м), где расстояние до плоскости `a + b·t` неотрицательно: Лианг — Барски.
fn clip_span(span: vec2<f32>, a: f32, b: f32) -> vec2<f32> {
    if (abs(b) < 1.0e-8) {
        return select(span, vec2<f32>(1.0, 0.0), a < 0.0);
    }
    let t = -a / b;
    if (b > 0.0) {
        return vec2<f32>(max(span.x, t), span.y);
    }
    return vec2<f32>(span.x, min(span.y, t));
}

// Пересечение луча камеры со светом одного источника. Матрица прожектора
// применяется к лучу один раз, затем координаты пятна получаются линейно.
struct AirLightSpan {
    bounds: vec2<f32>,
    center: f32,
    width: f32,
    eye: vec4<f32>,
    along: vec4<f32>,
}

fn air_light_span(light: Light, dir: vec3<f32>) -> AirLightSpan {
    let rel = light.pos.xyz - g.camera.xyz;
    let center = dot(rel, dir);
    let lateral2 = max(dot(rel, rel) - center * center, 0.0);
    let radius2 = light.pos.w * light.pos.w;
    if (lateral2 >= radius2) {
        return AirLightSpan(vec2<f32>(0.0), 0.0, 1.0, vec4<f32>(0.0), vec4<f32>(0.0));
    }
    let chord = sqrt(radius2 - lateral2);
    var bounds = vec2<f32>(max(center - chord, 0.0), min(center + chord, g.lights.z));
    var eye = vec4<f32>(0.0);
    var along = vec4<f32>(0.0);
    let spot = light.color.w > 0.5;
    if (spot && bounds.x < bounds.y) {
        eye = light.vp * vec4<f32>(-rel, 1.0);
        along = light.vp * vec4<f32>(dir, 0.0);
        bounds = clip_span(bounds, eye.w + eye.x, along.w + along.x);
        bounds = clip_span(bounds, eye.w - eye.x, along.w - along.x);
        bounds = clip_span(bounds, eye.w + eye.y, along.w + along.y);
        bounds = clip_span(bounds, eye.w - eye.y, along.w - along.y);
    }
    let halo = select(AIR_HALO_POINT, AIR_HALO_SPOT, spot);
    return AirLightSpan(bounds, center, sqrt(lateral2 + halo * halo), eye, along);
}

fn air_light_scatter(i: u32, span: AirLightSpan, dir: vec3<f32>, t: f32) -> vec3<f32> {
    let light = light_frame.sources[i];
    let p = g.camera.xyz + dir * t;
    let d = p - light.pos.xyz;
    let k = dot(d, d) / (light.pos.w * light.pos.w);
    let win = max(1.0 - k * k, 0.0);
    let fade = g.lights.z;
    let ff = clamp((fade - t) / (fade * 0.3), 0.0, 1.0);
    let layer = i32(light.info.x);
    var color = light.color.rgb;
    var visibility = 1.0;
    if (light.color.w > 0.5) {
        let q = span.eye + span.along * t;
        if (q.w <= 0.0) {
            return vec3<f32>(0.0);
        }
        let projected = q.xyz / q.w;
        let uv = projected.xy * vec2<f32>(0.5, -0.5) + 0.5;
        color = projector_color(i, uv);
        if (layer >= 0 && any(color > vec3<f32>(0.0))) {
            visibility = air_shadow_at(layer, uv, projected.z);
        }
    } else if (layer >= 0) {
        visibility = air_point_shadow(layer, p, d);
    }
    return color * (win * win * ff * visibility);
}

// Свет фонарей и фар в воздухе на фоне неба (№246): поверхности за куполом нет, луч — до конца затухания света
// (`g.lights.z`, дальше ореола нет). Только туман «Ультра» с источниками в кадре: иначе небо его не платит.
fn air_glow_sky(dir: vec3<f32>) -> vec3<f32> {
    if (g.fog_opts.x < 1.5 || g.lights.x < 0.5) {
        return vec3<f32>(0.0);
    }
    return air_glow_at(g.camera.xyz + normalize(dir) * g.lights.z);
}

fn air_point_shadow(base: i32, world: vec3<f32>, d: vec3<f32>) -> f32 {
    let a = abs(d);
    var layer = base + select(5, 4, d.z > 0.0);
    if (a.x >= a.y && a.x >= a.z) {
        layer = base + select(1, 0, d.x > 0.0);
    } else if (a.y >= a.z) {
        layer = base + select(3, 2, d.y > 0.0);
    }
    let c = light_faces[layer] * vec4<f32>(world, 1.0);
    if (c.w <= 0.0) {
        return 1.0;
    }
    let q = c.xyz / c.w;
    return air_shadow_at(layer, vec2<f32>(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5), q.z);
}

// Одно сравнение с картой теней даёт четыре текселя, как у солнца в воздухе (`air_sun`).
fn air_shadow_at(layer: i32, uv: vec2<f32>, z: f32) -> f32 {
    if (z <= 0.0 || z >= 1.0) {
        return 1.0;
    }
    let atlas = vec2<f32>(textureDimensions(light_shadows));
    let tile = atlas.x / f32(LIGHT_TILES);
    let corner = vec2<f32>(f32(layer % LIGHT_TILES), f32(layer / LIGHT_TILES));
    let edge = 1.5 / tile;
    let t = clamp(uv, vec2<f32>(edge), vec2<f32>(1.0 - edge));
    return textureSampleCompareLevel(light_shadows, shadow_sampler, (corner + t) * tile / atlas, z);
}

// Сетка воздуха в точке без света источников: rgb — свет воздуха до неё, a — доля, что доходит; нет опции или точка
// вне кадра — a < 0. Её читает и вершинный шейдер (трава).
fn fog_volume_at(ray: vec3<f32>, depth: f32) -> vec4<f32> {
    if (g.fog_opts.x < 1.5) {
        return vec4<f32>(-1.0);
    }
    let c = project_relative(ray);
    if (c.w <= 1.0e-4) {
        return vec4<f32>(-1.0);
    }
    let uv = vec2<f32>(c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5);
    if (!fog_uv_valid(uv)) {
        return vec4<f32>(-1.0);
    }
    return fog_volume_sample(uv, depth);
}

fn fog_uv_valid(uv: vec2<f32>) -> bool {
    return all(uv >= vec2<f32>(-0.02)) && all(uv <= vec2<f32>(1.02));
}

fn fog_volume_sample(uv: vec2<f32>, depth: f32) -> vec4<f32> {
    let n = FOG_VOLUME_SIZE.z;
    // Слой `i` хранит воздух до дальнего края: глубина на `s` слоёв — тексель `s − 1`.
    let s = log2(max(depth, FROXEL_NEAR) / FROXEL_NEAR) * g.fog_grid.x;
    // Ограничиваем выборку центрами крайних ячеек обычного тумана: дальше в текстуре лежит сетка фар.
    let xy = clamp(uv * FOG_VOLUME_SIZE.xy, vec2<f32>(0.5), FOG_VOLUME_SIZE.xy - 0.5);
    let z = clamp(s - 0.5, 0.5, n - 0.5);
    let value = textureSampleLevel(fog_volume, lightmap_sampler, vec3<f32>(xy, z) / vec3<f32>(textureDimensions(fog_volume)), 0.0);
    if (s < 1.0) {
        return mix(vec4<f32>(0.0, 0.0, 0.0, 1.0), value, clamp(depth * g.fog_grid.y, 0.0, 1.0));
    }
    return value;
}

// Свет от земли вокруг модели — улучшенное освещение (`graphics.rs`): лайтмап × 2, четыре выборки на 2,5 м
// вокруг точки, отодвинутой на 1,5 м по нормали (стена берёт землю перед собой, а не запечённую тень у своего
// подножия). Обращённое к небу земля красит слабее: крыша видит небо, а под ней в лайтмапе — тень самой постройки.
fn ground_tint(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let size = g.params.x;
    let c = world.xz + n.xz * 1.5;
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 4; i = i + 1) {
        let o = vec2<f32>(select(-2.5, 2.5, (i & 1) == 1), select(-2.5, 2.5, (i & 2) == 2));
        let p = c + o;
        sum = sum + lightmap_level(vec2<f32>(p.x / size, 1.0 - p.y / size));
    }
    let up = clamp(n.y, 0.0, 1.0);
    return mix(sum * 0.5, vec3<f32>(1.0), up * 0.65);
}

// Цвет земли в точке: лайтмап хранится севером вверх (v = -z). Всё, что лежит на земле —
// ландшафт, дороги, трава, — красится им с множителем 2.
fn ground_light(world: vec3<f32>) -> vec3<f32> {
    let size = g.params.x;
    let uv = vec2<f32>(world.x / size, 1.0 - world.z / size);
    let c = textureSample(lightmap, lightmap_sampler, uv).rgb;
    if (g.blend.x >= 1.0) {
        return c * 2.0;
    }
    return mix(textureSample(lightmap_prev, lightmap_sampler, uv).rgb, c, g.blend.x) * 2.0;
}

// Сторона текселя солнечной тени в точке, м: каскад — по глубине, как в `sun_visibility`.
fn sun_texel_at(world: vec3<f32>) -> f32 {
    let i = cascade_at(dot(world - g.camera.xyz, g.forward.xyz));
    return g.sun_texel[i / 4][i % 4];
}

// Профиль луча фары шире по горизонтали. Моды задают положение и направление точкой модели.
fn headlight_beam(uv: vec2<f32>) -> f32 {
    let p = uv * 2.0 - 1.0;
    return 1.0 - smoothstep(0.1, 1.0, dot(p, p));
}

fn projector_color(i: u32, uv: vec2<f32>) -> vec3<f32> {
    let layer = light_frame.sources[i].info.y;
    let strength = light_frame.sources[i].dir.w;
    if (layer < 0.0) {
        return vec3<f32>(headlight_beam(uv) * strength);
    }
    return textureSampleLevel(projector_tex, lightmap_sampler, uv, i32(layer), 0.0).rgb * strength;
}

// Доля света источника `i` в точке по его карте теней (1 — освещена, без карты — 1): у фонаря грань кубической карты —
// по главной оси от него к точке (+X, −X, +Y, −Y, +Z, −Z, как `lights.rs`), у фары — её конус. Точка отодвинута по
// нормали на долю расстояния (тексель грани в 90° на 512 точек — ~0,4% расстояния). На «Ультра» одна
// выборка с аппаратной фильтрацией, на «Высоком» — девять через тексель солнечного каскада.
fn light_visibility(i: u32, world: vec3<f32>, n: vec3<f32>) -> f32 {
    let info = light_frame.sources[i].info;
    if (info.x < 0.0) {
        return 1.0;
    }
    var layer = i32(info.x);
    let d = world - light_frame.sources[i].pos.xyz;
    let p = select(world, d, light_frame.sources[i].color.w > 0.5) + n * (0.04 + length(d) * 0.008);
    if (light_frame.sources[i].color.w < 0.5) {
        let a = abs(d);
        if (a.x >= a.y && a.x >= a.z) {
            layer = layer + select(1, 0, d.x > 0.0);
        } else if (a.y >= a.z) {
            layer = layer + select(3, 2, d.y > 0.0);
        } else {
            layer = layer + select(5, 4, d.z > 0.0);
        }
    }
    let c = light_faces[layer] * vec4<f32>(p, 1.0);
    if (c.w <= 0.0) {
        return 1.0;
    }
    let q = c.xyz / c.w;
    if (q.z <= 0.0 || q.z >= 1.0) {
        return 1.0;
    }
    let uv = vec2<f32>(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5);
    if (g.lights.w > 0.5) {
        return air_shadow_at(layer, uv, q.z);
    }
    let atlas = vec2<f32>(textureDimensions(light_shadows));
    let tile = atlas.x / f32(LIGHT_TILES);
    let corner = vec2<f32>(f32(layer % LIGHT_TILES), f32(layer / LIGHT_TILES));
    // Выборки не выходят за клетку: край — на полтора текселя внутри.
    let edge = 1.5 / tile;
    // Тексель карты источника в метрах на глубине точки: грань куба — 90° (tg 45° = 1), фара — 60° (tg 30°).
    var depth = max(max(abs(d.x), abs(d.y)), abs(d.z));
    var half_tan = 1.0;
    if (light_frame.sources[i].color.w > 0.5) {
        depth = dot(d, light_frame.sources[i].dir.xyz);
        half_tan = 0.57735;
    }
    let light_texel = 2.0 * max(depth, 0.01) * half_tan / tile;
    let step = max(sun_texel_at(world) / light_texel, 1.0) / tile;
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let t = clamp(uv + vec2<f32>(f32(x), f32(y)) * step, vec2<f32>(edge), vec2<f32>(1.0 - edge));
            sum = sum + textureSampleCompareLevel(light_shadows, shadow_sampler, (corner + t) * tile / atlas, q.z);
        }
    }
    return sum / 9.0;
}

// Свет источников в точке с нормалью `n` (опция «Источники света»). «Оригинальные» — множитель кадра сверх единицы, как
// оверлей оригинала (`DESTCOLOR, ONE`): точечный — `lslight.fx`/`objectlight.fx` (`df` от половины радиуса, `pow(dp, 0,3)`),
// прожектор — `objectprojector.fx` (текстура пятна × то же × `Intensity`), оба гаснут к концу затухания от камеры.
// «Улучшенные» — освещённость: окно по радиусу × обратный квадрат × косинус × тень; шейдер множит её на цвет
// поверхности и прибавляет до тумана. Только выборки без производных: ветвление неоднородное.
fn light_sum(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let count = u32(g.lights.x);
    if (count == 0u || g.weather.w > 0.5) {
        return vec3<f32>(0.0);
    }
    let fade = g.lights.z;
    let ff = clamp(1.0 - (distance(g.camera.xyz, world) - fade * 0.7) / (fade * 0.3), 0.0, 1.0);
    if (ff <= 0.0) {
        return vec3<f32>(0.0);
    }
    let improved = g.lights.y > 1.5;
    if (g.lights.w < 0.5) {
        var sum = vec3<f32>(0.0);
        for (var i = 0u; i < count; i = i + 1u) {
            sum = sum + surface_light(i, world, n, ff, improved);
        }
        return sum;
    }
    let cell = min(vec2<u32>((world.xz - g.camera.xz + fade) / LIGHT_GRID_CELL), vec2<u32>(LIGHT_GRID_SIDE - 1u));
    let mask = light_frame.grid[cell.y * LIGHT_GRID_SIDE + cell.x];
    var sum = vec3<f32>(0.0);
    var headlights = 0.0;
    for (var word = 0u; word < (count + 31u) / 32u; word = word + 1u) {
        var bits = mask[word];
        while (bits != 0u) {
            let i = word * 32u + firstTrailingBit(bits);
            bits = bits & (bits - 1u);
            if (light_frame.sources[i].info.y < 0.0) {
                headlights += headlight_surface(i, world, n);
            } else {
                sum += surface_light(i, world, n, ff, true);
            }
        }
    }
    return sum + vec3<f32>(soft_light_limit(headlights * ff, 0.7, 0.8));
}

// Слабые пятна складываются как прежде. У ярких сохраняется рисунок перекрывающихся теней.
fn soft_light_limit(value: f32, knee: f32, excess: f32) -> f32 {
    let over = max(value - knee, 0.0);
    return min(value, knee) + over / (1.0 + over / excess);
}

// Фара даёт эллиптический луч. За его границей и с обратной стороны поверхности
// достаточно скалярных произведений, поэтому тень проверяется только внутри пятна.
fn headlight_surface(i: u32, world: vec3<f32>, n: vec3<f32>) -> f32 {
    let light = light_frame.sources[i];
    let to = light.pos.xyz - world;
    let dist2 = dot(to, to);
    let radius2 = light.pos.w * light.pos.w;
    let facing = dot(n, to);
    if (facing <= 0.0 || dist2 >= radius2 || dot(light.dir.xyz, to) >= 0.0) {
        return 0.0;
    }
    let c = light.vp * vec4<f32>(-to, 1.0);
    let beam2 = dot(c.xy, c.xy);
    let depth2 = c.w * c.w;
    if (c.w <= 0.0 || beam2 >= depth2) {
        return 0.0;
    }
    let k = dist2 / radius2;
    let win = 1.0 - k * k;
    let power = min(0.012 * radius2 * win * win / (dist2 + 1.0), 4.0);
    let energy = light.dir.w * power * facing * inverseSqrt(max(dist2, 1.0e-6)) * (1.0 - smoothstep(0.1, 1.0, beam2 / depth2));
    let layer = i32(light.info.x);
    if (layer < 0) {
        return energy;
    }
    // Пятно и тень используют одну проекцию. Для смещения вдоль нормали
    // к уже вычисленной позиции достаточно прибавить проекцию вектора.
    let bias = 0.012 + sqrt(dist2) * 0.002;
    let q = c + (light.vp * vec4<f32>(n, 0.0)) * bias;
    if (q.w <= 0.0) {
        return energy;
    }
    return energy * air_shadow_at(layer, q.xy / q.w * vec2<f32>(0.5, -0.5) + 0.5, q.z / q.w);
}

fn surface_light(i: u32, world: vec3<f32>, n: vec3<f32>, ff: f32, improved: bool) -> vec3<f32> {
    let pos = light_frame.sources[i].pos;
    let to = pos.xyz - world;
    let dist2 = dot(to, to);
    let r = pos.w;
    if (dist2 >= r * r) {
        return vec3<f32>(0.0);
    }
    let dist = sqrt(dist2);
    let kind = light_frame.sources[i].color.w;
    var color = light_frame.sources[i].color.rgb;
    var dp = 0.0;
    if (kind > 0.5) {
        let c = light_frame.sources[i].vp * vec4<f32>(-to, 1.0);
        if (c.w <= 0.0) {
            return vec3<f32>(0.0);
        }
        let uv = vec2<f32>(c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5);
        if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
            return vec3<f32>(0.0);
        }
        let dir = light_frame.sources[i].dir;
        color = projector_color(i, uv);
        dp = dot(n, -dir.xyz);
    } else {
        dp = dot(n, to / max(dist, 0.001));
    }
    if (dp <= 0.0) {
        return vec3<f32>(0.0);
    }
    if (improved) {
        let k = dist2 / (r * r);
        let win = clamp(1.0 - k * k, 0.0, 1.0);
        let power = select(0.18, 0.03, kind > 0.5) * r * r;
        let e = min(power * win * win / (dist2 + 1.0), 4.0) * dp;
        var lit = color * e;
        // Высокий пик одного фонаря выбеливает фактуру. Сжимаем его, сохраняя цвет и рисунок полутени.
        let peak = max(lit.r, max(lit.g, lit.b));
        if (peak > 0.30) {
            lit = lit * (soft_light_limit(peak, 0.30, 0.35) / peak);
        }
        return lit * ff * light_visibility(i, world, n);
    }
    let df = clamp(1.0 - (dist - r * 0.5) / (r * 0.5), 0.0, 1.0);
    return color * clamp(ff * df * pow(dp, 0.3), 0.0, 1.0);
}

// Цвет с туманом и светом источников: «улучшенные» — `albedo × свет` до тумана, «оригинальные» — кадр × (1 + свет).
fn fog_and_lights(color: vec3<f32>, albedo: vec3<f32>, ls: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let improved = g.lights.y > 1.5;
    let lit = color + select(vec3<f32>(0.0), albedo * ls, improved);
    let fogged = apply_fog(lit, world, true);
    return fogged * (vec3<f32>(1.0) + select(ls, vec3<f32>(0.0), improved));
}
