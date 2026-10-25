// Общие данные кадра. Вся арифметика цвета — в гамма-пространстве, как у оригинала:
// текстуры и лайтмапы рисовались под прямой вывод на экран.
struct Globals {
    view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    forward: vec4<f32>,
    sun: vec4<f32>,
    ambient: vec4<f32>,
    diffuse: vec4<f32>,
    fog: vec4<f32>,
    sky: vec4<f32>,
    // x — сторона мира, y — сторона сетки тайлов, z и w — начало и конец тумана
    params: vec4<f32>,
    // x, y, z — дальние границы каскадов теней по глубине, w — сторона карты теней
    splits: vec4<f32>,
    shadow_vp: array<mat4x4<f32>, 3>,
    // Погода: x — сдвиг облаков, y — сила тени (`ShadowTransparency` / 128), z — тени есть (1)
    // или нет (0), w — окно с моделью интерфейса (1: альфа 1, `ModelWnd`).
    weather: vec4<f32>,
    // Опции графики (`graphics.rs`): x — улучшенное освещение (1), y — сила солнца на небе (0 — нет, в ненастье 0,35).
    options: vec4<f32>,
    // Цвет растений погоды (`CI_PLANT`): деревья и кусты без освещения — текстура × он (`tree_nolights.fx`).
    plant: vec4<f32>,
    // Цвет блика моделей (`LIGHT_SPECULAR`): цвет погоды `CI_SPECULAR`, в окне модели интерфейса — белый.
    specular: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var lightmap: texture_2d<f32>;
@group(0) @binding(2) var lightmap_sampler: sampler;
@group(0) @binding(3) var shadow_map: texture_depth_2d_array;
@group(0) @binding(4) var shadow_sampler: sampler_comparison;

// Доля солнечного света в точке: 1 — на солнце, 0 — в тени. Каскад выбирается по глубине,
// край тени размывается выборкой 3x3.
fn sun_visibility(world: vec3<f32>) -> f32 {
    let depth = dot(world - g.camera.xyz, g.forward.xyz);
    if (depth >= g.splits.z || g.weather.z < 0.5) {
        return 1.0;
    }
    var index = 0;
    if (depth > g.splits.y) {
        index = 2;
    } else if (depth > g.splits.x) {
        index = 1;
    }
    let p = g.shadow_vp[index] * vec4<f32>(world, 1.0);
    let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    let texel = 1.0 / g.splits.w;
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            sum = sum + textureSampleCompareLevel(shadow_map, shadow_sampler, uv + offset, index, p.z - 0.0006);
        }
    }
    // К дальней границе тени плавно сходят на нет.
    return mix(sum / 9.0, 1.0, smoothstep(g.splits.z * 0.8, g.splits.z, depth));
}

// Во сколько раз тень темнее света — как тени на земле у оригинала (`lsdetailedshadows.fx`):
// `1 - тень * ShadowTransparency / 128` погоды и времени суток.
fn shade(visibility: f32) -> vec3<f32> {
    return vec3<f32>(1.0 - (1.0 - visibility) * g.weather.y);
}

// Туман линейный по глубине вдоль взгляда, как VertexFog оригинала.
fn apply_fog(color: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let depth = dot(world - g.camera.xyz, g.forward.xyz);
    let t = clamp((depth - g.params.z) / (g.params.w - g.params.z), 0.0, 1.0);
    return mix(color, g.fog.rgb, t);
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
        sum = sum + textureSampleLevel(lightmap, lightmap_sampler, vec2<f32>(p.x / size, 1.0 - p.y / size), 0.0).rgb;
    }
    let up = clamp(n.y, 0.0, 1.0);
    return mix(sum * 0.5, vec3<f32>(1.0), up * 0.65);
}

// Цвет земли в точке: лайтмап хранится севером вверх (v = -z). Всё, что лежит на земле —
// ландшафт, дороги, трава, — красится им с множителем 2.
fn ground_light(world: vec3<f32>) -> vec3<f32> {
    let size = g.params.x;
    return textureSample(lightmap, lightmap_sampler, vec2<f32>(world.x / size, 1.0 - world.z / size)).rgb * 2.0;
}
