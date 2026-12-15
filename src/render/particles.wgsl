// Частицы: `ps_light.fx` / `ps_dust.fx` и варианты без тумана. Цвет вершины — D3DCOLOR (байты B, G, R, A).
// Вид 4 — следы колёс (`WheelTraceMgr::Render`): текстура × цвет вершины × 2 (`TS_MODULATE2X`), прозрачность —
// произведение, туман (`PushFog`) — к цвету тумана.
// Вид 7 — декали на машинах (`decals.vs`/`decals.ps`): текстура как есть (цвет вершины белый), без света, туман — к цвету
// тумана.
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var tex_sampler: sampler;
@group(2) @binding(0) var scene_depth: GLOW_DEPTH_TYPE;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) @interpolate(flat) kind: i32,
    // Радиус гашения у камеры, м (`particles::NEAR_FADE_STEP`, №249); 0 — не гаснет.
    @location(4) @interpolate(flat) near: f32,
    // Туман частиц видов 0, 1, 5, 6 (№317): rgb — цвет тумана у вершины, a — доля тумана (`fog_mix_params`);
    // a < 0 — вид без тумана.
    @location(5) fog: vec4<f32>,
    // Гашение альфы туманом по оригиналу (`VertexFog`: линейно по глубине до конца тумана) — только смешиванию `Alpha`.
    @location(6) fog_alpha: f32,
    @location(7) @interpolate(flat) glow_depth: f32,
};

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) bgra: vec4<f32>, @location(2) uv: vec2<f32>, @location(3) shader: f32, @location(4) glow_depth: f32) -> Out {
    var o: Out;
    o.pos = project_position(pos);
    o.uv = uv;
    o.world = pos;
    o.glow_depth = glow_depth;
    var c = bgra.zyxw;
    let packed = i32(shader + 0.5);
    let kind = select(packed % 8, -1, shader < 0.0);
    o.kind = kind;
    o.near = f32(packed / 8) * 0.1;
    if (kind == 4) {
        c = vec4<f32>(c.rgb * 2.0, c.a);
    }
    // Пыль (0, 2): цвет × (рассеянный × освещённость сверху + окружение), прозрачность — своя. Прямое солнце — с тенью
    // каскадов, рельефа и облаков у вершины, как у моделей (№257, пользователь 20.11.2026: пыль в тени не темнела; у
    // оригинала `ps_dust.fx` теней не знает — графика лучше оригинала). По вершине: дым — много слоёв на экране.
    if (kind == 0 || kind == 2 || kind == 6) {
        let visibility = sun_visibility(pos) * cloud_light(pos);
        let sun = clamp(dot(vec3<f32>(0.0, 1.0, 0.0), g.sun.xyz), 0.0, 1.0) * mix(1.0, visibility, g.blend.z);
        let lit = g.diffuse.rgb * sun + g.ambient.rgb;
        c = vec4<f32>(c.rgb * lit, c.a);
    }
    if (kind == -1) {
        // Высота в атрибуте — поверхность под шлейфом. Берём тот же лайтмап и ту же тень,
        // что видны на грунте, включая запечённый свет, смену погоды, каскады и тень склона.
        let ground = vec3<f32>(pos.x, glow_depth, pos.z);
        let size = max(g.params.x, 1.0);
        let lm_uv = vec2<f32>(ground.x / size, 1.0 - ground.z / size);
        let baked = lightmap_level(lm_uv) * 2.0;
        let vis = ground_visibility(ground, ground, baked);
        let lit = ground_sky_light(ground, baked, baked * shade(vis));
        c = vec4<f32>(lit * 0.76, c.a);
        o.near = -shader - 1.0; // Индекс формы шлейфа.
    }
    // Туман. У оригинала (`VertexFog` в `ps_light.fx`/`ps_dust.fx`) весь цвет с альфой — к нулю от начала до конца
    // тумана по глубине. Свечению (сложение) это и есть туман, а дыму (смешивание `Alpha`) — «к чёрному»: тёмный
    // дым вдали темнее дымки, в которой стоит. №317 (пользователь 19.11.2026: «дым чёрный даже вдали»; у оригинала
    // похоже — графика лучше оригинала): доля тумана из `fog_mix_params` как у сцены (с туманом «Оригинальный» — ровно
    // `VertexFog`; с «Объёмным» и «Ультра» — их дымка), сложение гаснет на неё (`fs`), дым идёт к цвету тумана, а
    // альфа гаснет по оригиналу — к концу тумана, где кадр отсекает сцену (`fs_alpha`). Цвет и доля — по вершине,
    // как у травы: дым — много слоёв на экране.
    o.fog = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    o.fog_alpha = 1.0;
    if (kind == 0 || kind == 1 || kind == 5 || kind == 6 || kind == -1) {
        o.fog = fog_mix_params(pos);
        let depth = dot(pos - g.camera.xyz, g.forward.xyz);
        o.fog_alpha = clamp((g.params.w - depth) / max(g.params.w - g.params.z, 0.001), 0.0, 1.0);
    }
    o.color = c;
    return o;
}

// Сложение и прочие смешивания: свет частицы гаснет на долю тумана. Блик фары или фонаря (`particles::LENS_SHADER`,
// issue #16) — мягче: дальняя фара видна ярко почти до конца тумана и гаснет у края вместе с машиной.
fn fog_fade(i: Out) -> f32 {
    if (i.fog.a < 0.0) {
        return 1.0;
    }
    if (i.kind == 5) {
        return pow(1.0 - i.fog.a, 0.3);
    }
    return 1.0 - i.fog.a;
}

// Пятно на земле (`particles::LAND_SHADER`) вне своего квадрата текстуры — прозрачно.
fn outside_land(i: Out) -> bool {
    return i.kind == 6 && (any(i.uv < vec2<f32>(0.0)) || any(i.uv > vec2<f32>(1.0)));
}

// Гашение у камеры: от половины радиуса до нуля (`particles::NEAR_FADE_STEP`) — по точке, а не по вершине: лента
// длинная, и её край у камеры — посреди треугольника.
fn near_fade(i: Out) -> f32 {
    if (i.near <= 0.0) {
        return 1.0;
    }
    let half = i.near * 0.5;
    return clamp((distance(i.world, g.camera.xyz) - half) / half, 0.0, 1.0);
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    return particle_color(i);
}

fn particle_color(i: Out) -> vec4<f32> {
    let c = textureSample(tex, tex_sampler, i.uv) * i.color;
    if (outside_land(i)) {
        return vec4<f32>(0.0);
    }
    return c * (near_fade(i) * fog_fade(i));
}

// `BM_ALPHA` с альфа-тестом `SetAlphaTest(1)`: `ALPHAREF` 1, `GREATEREQUAL` — не рисуется альфа, округлённая до 0 из 255.
@fragment
fn fs_alpha(i: Out) -> @location(0) vec4<f32> {
    return particle_alpha_color(i);
}

fn particle_alpha_color(i: Out) -> vec4<f32> {
    var c = textureSample(tex, tex_sampler, i.uv) * i.color;
    c = vec4<f32>(c.rgb, c.a * near_fade(i) * i.fog_alpha);
    if (c.a < 0.5 / 255.0 || outside_land(i)) {
        discard;
    }
    if (i.fog.a >= 0.0) {
        c = vec4<f32>(mix(c.rgb, i.fog.rgb, i.fog.a), c.a);
    }
    if (i.kind == 4 || i.kind == 7) {
        c = vec4<f32>(apply_fog(c.rgb, i.world, false), c.a);
    }
    return c;
}

fn dust_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let w = f * f * (3.0 - 2.0 * f);
    let h = fract(sin(dot(cell, vec2<f32>(127.1, 311.7)) + vec4<f32>(0.0, 127.1, 311.7, 438.8)) * 43758.5453);
    return mix(mix(h.x, h.y, w.x), mix(h.z, h.w, w.x), w.y);
}

fn wind_dust(i: Out, sample_index: i32) -> vec4<f32> {
    let depth = textureLoad(scene_depth, vec2<i32>(i.pos.xy), sample_index);
    if (depth <= i.pos.z) {
        discard;
    }
    // Мягкое пересечение шлейфа с землёй, техникой и постройками.
    let inv_gap = (depth - i.pos.z) / -g.clip_origin.z;
    let gap = inv_gap / max(i.pos.w * (i.pos.w - inv_gap), 1e-6);
    let soft = smoothstep(0.0, 0.85, gap);
    let p = i.uv * 2.0 - 1.0;
    let seed = vec2<f32>(12.13, 7.17) * i.near;
    let drift = vec2<f32>(g.wind.z * 0.09, g.wind.z * 0.065);
    let broad = dust_noise(p * vec2<f32>(3.4, 1.8) + seed + drift);
    let detail = dust_noise(p * vec2<f32>(7.1, 4.2) + seed - drift * 1.4);
    let body = vec2<f32>(p.x, p.y + 0.18 + 0.24 * (broad - 0.5));
    let edge = 1.0 - smoothstep(0.16, 0.98, length(body) + 0.22 * (detail - 0.5));
    let borders = smoothstep(0.0, 0.16, min(i.uv.y, 1.0 - i.uv.y));
    let alpha = i.color.a * edge * borders * soft * i.fog_alpha * (0.27 + 0.73 * broad) * (0.52 + 0.48 * detail);
    return vec4<f32>(mix(i.color.rgb, i.fog.rgb, i.fog.a), alpha);
}

// Для перспективной проекции глубина = A + B/z. Разность обратных глубин позволяет получить
// расстояние между ближайшей поверхностью и спрайтом в метрах, без обратной матрицы.
fn glow_visibility(i: Out, sample_index: i32) -> f32 {
    let depth = textureLoad(scene_depth, vec2<i32>(i.pos.xy), sample_index);
    let inv_delta = max(i.pos.z - depth, 0.0) / -g.clip_origin.z;
    let gap = inv_delta / (i.pos.w * (i.pos.w + inv_delta));
    return 1.0 - smoothstep(0.0, i.glow_depth, gap);
}

@fragment
fn fs_glow(i: Out GLOW_SAMPLE_ARG) -> @location(0) vec4<f32> {
    return particle_color(i) * glow_visibility(i, GLOW_SAMPLE_INDEX);
}

@fragment
fn fs_glow_alpha(i: Out GLOW_SAMPLE_ARG) -> @location(0) vec4<f32> {
    if (i.kind == -1) {
        return wind_dust(i, GLOW_SAMPLE_INDEX);
    }
    let c = particle_alpha_color(i);
    return vec4<f32>(c.rgb, c.a * glow_visibility(i, GLOW_SAMPLE_INDEX));
}
