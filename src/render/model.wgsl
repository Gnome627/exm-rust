// Модели .gam в позе покоя, с инстансингом. Тем же шейдером рисуются дороги и трава:
// их геометрия красится лайтмапом ландшафта, а не солнцем.

// Alpha-to-coverage (опция «Сглаживание» с MSAA): альфа-тест отдаёт не «есть/нет», а долю выборок точки — край
// листвы и сеток сглаживается, как край треугольника. Ставит конвейер (`PipelineSpec::coverage`).
override A2C: bool = false;
// Конвейер непрозрачных моделей: ранняя глубина без discard и alpha-to-coverage.
override OPAQUE_MODEL: bool = false;
// Трава получает свой конвейер и только нужный ей путь шейдера.
override GRASS_ONLY: bool = false;
// Качающаяся листва с одним диффузом: свой путь без веток дорог, травы, бликов и отражений.
override FOLIAGE_ONLY: bool = false;

struct Material {
    diffuse: vec4<f32>,
    // x — альфа-тест, y — без освещения (деревья), z — качание (№171): 1 — дерево, 2 — трава,
    // w — цвет от земли (дороги, трава)
    flags: vec4<f32>,
    // x — дальность прорисовки (0 — без ограничения),
    // y — краска с деталями (машины): цвет = детали поверх краски, свет * затенение,
    // z — лайтмап по второму набору UV, w — деталь полотна дороги по второму набору UV: 1 — `road_detail.fx`, 2 — своя
    // для наборов `road.fx` (только яркость, вполсилы). У моделей w — перцептивная шероховатость, 0 — прежний материал.
    extra: vec4<f32>,
    // Свет шейдеров CR (`template.fx`, `diffuse()`): x — откуда блик (1 альфа диффуза, 2 альфа карты нормалей,
    // 3 R² карты параметров), y — откуда отражение (1 альфа карты нормалей, 2 G² карты параметров), z — откуда
    // затенение (1 R цвета вершины^1,25, 2 R лайтмапа^1,25, 3 B карты параметров), w — нормаль из карты нормалей.
    shade: vec4<f32>,
    // Свет материалов исходной игры (№305): x — формула блика (0 — `template.fx` CR, 1 — Фонг `bump.fx`, 2 — Блинн
    // `bump_vc.fx`, 3 — блик по взгляду `specular.fx`), y — вес отражения из альфы диффуза (`envalphagloss`),
    // z — деталь × 2 на диффуз (№320, `diffuse_detail`, `lightmap_detail`): 1 — по второму набору UV, 2 — по третьему;
    // w — свет × лайтмап × 2 по второму набору (`lightmap_detail`; лайтмап — в `surface`).
    light: vec4<f32>,
};
@group(1) @binding(0) var albedo: texture_2d<f32>;
@group(1) @binding(1) var albedo_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;
@group(1) @binding(3) var detail: texture_2d<f32>;
@group(1) @binding(4) var surface: texture_2d<f32>;
@group(1) @binding(5) var normal_map: texture_2d<f32>;
@group(1) @binding(6) var cube_map: texture_cube<f32>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(8) uv1: vec2<f32>,
    @location(9) uv2: vec2<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
};

struct VsOut {
    @builtin(position) @invariant clip: vec4<f32>,
    // Тонкая грань в MSAA может покрыть выборку без центра пикселя. Интерполируем внутри её покрытия:
    // экстраполяция за грань давала чёрные точки и полосы после сведения выборок.
    @location(0) @interpolate(perspective, centroid) world: vec3<f32>,
    @location(1) @interpolate(perspective, centroid) normal: vec3<f32>,
    @location(2) @interpolate(perspective, centroid) uv: vec2<f32>,
    @location(3) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(4) @interpolate(perspective, centroid) uv1: vec2<f32>,
    // Трава (№197, решение пользователя 09.11.2026): x — доля солнца (тень × облака), y — доля тумана, посчитанные по
    // вершине, а не в каждом пикселе каждого слоя травинок (2,1 мс в 2K). Другим материалам не нужны.
    // z — доля лужи под травой (`puddle_grass`, №319).
    @location(5) @interpolate(perspective, centroid) grass: vec3<f32>,
    // Трава: цвет тумана «Ультра» со светом источников. Листва: оттенок света от земли.
    @location(6) @interpolate(perspective, centroid) plant_tint: vec3<f32>,
    // Третий набор UV — деталь `lightmap_detail` (№320).
    @location(7) @interpolate(perspective, centroid) uv2: vec2<f32>,
    // Метровые координаты и направление взгляда в осях модели: кольцо едет вместе с кузовом.
    @location(8) @interpolate(perspective, centroid) rain_pos: vec3<f32>,
    @location(9) @interpolate(perspective, centroid) rain_view: vec3<f32>,
};

// Нормаль из карты нормалей (`bump()` шаблона CR: RGB*2−1 в осях касательная, бинормаль, нормаль). Касательные —
// по производным места и UV на экране: у вершин модели их нет.
fn perturb(n: vec3<f32>, p: vec3<f32>, uv: vec2<f32>, c: vec3<f32>, strength: f32) -> vec3<f32> {
    let dp1 = dpdx(p);
    let dp2 = dpdy(p);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let m = max(dot(t, t), dot(b, b));
    if (m < 1e-20) {
        return n;
    }
    let inv = inverseSqrt(m) * strength;
    let v = c * 2.0 - vec3<f32>(1.0);
    return normalize(t * inv * v.x + b * inv * v.y + n * v.z);
}

// Дерево (`tree*.fx` CR, №171): вершина выше начала модели сдвигается по x, z на изгиб × высоту — в осях модели, до
// её матрицы, так что масштаб экземпляра растёт и изгиб. Нормали не трогаются, как у оригинала.
fn tree_bend(p: vec3<f32>) -> vec3<f32> {
    if (p.y >= 0.0) {
        return vec3<f32>(p.x + g.wind.x * p.y, p.y, p.z + g.wind.y * p.y);
    }
    return p;
}

// Трава (`grassTest_vs11.vs`, `RenderGrass`, №171): верх травинки (v ≤ 0,3) ходит по кругу `(sin, cos)(2t + x травинки)`
// на 0,2 её высоты, у камеры сильнее (`k = 1 − расстояние / дальность`), а дальше 3/4 дальности не качается вовсе —
// там у оригинала травинка тает, и качание выключается скачком (повторено). Сдвиг — в осях мира после поворота, до
// масштаба: × масштаб экземпляра (`m1` — ось Y травы, наклон склона её не тянет).
fn grass_sway(world: vec3<f32>, pos: vec3<f32>, uv: vec2<f32>, m1: vec3<f32>, at: vec3<f32>, pressed: f32) -> vec3<f32> {
    let draw = g.wind.w;
    let d = distance(at, g.camera.xyz);
    if (draw <= 0.0) {
        return world;
    }
    if (g.wind.z < 0.0) {
        let speed = length(g.airflow.xy);
        let direction = g.airflow.xy / max(speed, 0.001);
        let crosswind = vec2<f32>(-direction.y, direction.x);
        let p = at.xz - g.airflow.zw;
        // Те же две волны по координатам мира, что и у пыли (`Airflow::gust_at`).
        let gust = 0.5 + 0.30 * sin(dot(p, vec2<f32>(0.086, 0.061)))
                       + 0.20 * sin(dot(p, vec2<f32>(0.048, -0.095)) + 1.7);
        let flutter = sin(dot(at.xz, vec2<f32>(1.4, 0.76)) - g.wind.z * 1.3);
        let exposure = speed / (4.0 + speed);
        let tip = 1.0 - smoothstep(0.15, 0.91, uv.y);
        let bend = tip * (1.0 - pressed) * (1.0 - smoothstep(0.67 * draw, draw, d));
        let shift = (direction * (0.13 + 0.81 * gust) + crosswind * (0.09 * flutter))
            * exposure * bend;
        let height = max(pos.y, 0.0) * length(m1);
        return world + vec3<f32>(shift.x, -0.45 * dot(shift, shift), shift.y) * height;
    }
    if (uv.y > 0.3 || d > 0.75 * draw) {
        return world;
    }
    let k = 1.0 - min(d, draw) / draw;
    let phase = g.wind.z + at.x;
    let s = vec2<f32>(sin(phase), cos(phase)) * (0.2 * max(pos.y, 0.0) * k * length(m1) * (1.0 - pressed));
    return vec3<f32>(world.x + s.x, world.y, world.z + s.y);
}

@vertex
fn vs(in: VsIn) -> VsOut {
    var out: VsOut;
    let is_grass = !FOLIAGE_ONLY && (GRASS_ONLY || material.flags.z > 1.5);
    var leaf_fade = 0.0;
    if (is_grass) {
        let d = distance(in.m3.xyz, g.camera.xyz);
        // Путь без сортировки травы отправляет на GPU целые клетки.
        if (d > g.grass_quality.x) {
            out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0);
            return out;
        }
        if (g.grass_quality.z > 0.0 && in.color.a < 0.5) {
            leaf_fade = smoothstep(g.grass_quality.y, g.grass_quality.z, d);
        }
    }
    let m = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var pos = in.pos;
    if (FOLIAGE_ONLY || (!GRASS_ONLY && material.flags.z > 0.5 && material.flags.z < 1.5)) {
        pos = tree_bend(pos);
    }
    var world = m * vec4<f32>(pos, 1.0);
    if (is_grass) {
        let pressure = grass_pressure_leaf(world.xyz - in.m1.xyz * in.pos.y, in.m0.xyz * in.uv1.x + in.m2.xyz * in.uv1.y, in.pos.y);
        let bent = grass_bend(world.xyz, in.pos.y, in.m0.xyz, in.m1.xyz, in.m2.xyz, pressure);
        world = vec4<f32>(grass_sway(bent, in.pos, in.uv, in.m1.xyz, in.m3.xyz, pressure.z), 1.0);
    }
    out.clip = project_position(world.xyz);
    out.world = world.xyz;
    out.normal = (m * vec4<f32>(in.normal, 0.0)).xyz;
    out.uv = in.uv;
    out.uv1 = in.uv1;
    out.uv2 = in.uv2;
    out.rain_pos = world.xyz;
    out.rain_view = g.camera.xyz - world.xyz;
    if (!GRASS_ONLY && !FOLIAGE_ONLY && g.puddles.y > 0.0 && g.weather.w < 0.5 && material.flags.w < 0.5 &&
        material.flags.x < 0.5 && material.flags.z < 0.5) {
        let scale = vec3<f32>(length(in.m0.xyz), length(in.m1.xyz), length(in.m2.xyz));
        let view = out.rain_view;
        out.rain_pos = pos * scale;
        out.rain_view = vec3<f32>(dot(view, in.m0.xyz), dot(view, in.m1.xyz), dot(view, in.m2.xyz)) /
            max(scale, vec3<f32>(1e-5));
    }
    out.color = in.color;
    if (is_grass) {
        out.color.a = leaf_fade;
    }
    out.grass = vec3<f32>(1.0, 0.0, 0.0);
    out.plant_tint = vec3<f32>(0.0);
    if (FOLIAGE_ONLY) {
        out.plant_tint = vec3<f32>(1.0);
        if (g.options.x > 0.0 && g.weather.w < 0.5) {
            // У этого конвейера видна лицевая сторона. Лайтмап окружения сглажен на
            // несколько метров, поэтому достаточно посчитать его у вершин листа.
            let n = select(out.normal, -out.normal, g.options.w > 0.0);
            out.plant_tint = ground_tint(world.xyz, n / max(length(n), 1.0e-6));
        }
    }
    if (!FOLIAGE_ONLY && (GRASS_ONLY || material.flags.z > 1.5) && g.weather.w < 0.5) {
        let p = world.xyz;
        var haze = 0.0;
        if (g.fog_opts.x >= 1.5) {
            let ray = p - g.camera.xyz;
            let depth = dot(ray, g.forward.xyz);
            let volume = fog_volume_at(ray, depth);
            let fog = fog_sample_at(p, ray, depth, volume, true);
            var glow = vec3<f32>(0.0);
            if (volume.a >= 0.0) {
                glow = air_glow(p);
            }
            haze = 1.0 - fog.a;
            out.plant_tint = (fog.rgb + glow) / max(haze, 1.0e-4);
        } else {
            haze = fog_analytic_amount(p, true);
        }
        let uv = vec2<f32>(p.x / g.params.x, 1.0 - p.z / g.params.x);
        var lit = textureSampleLevel(lightmap, lightmap_sampler, uv, 0.0).rgb;
        if (g.blend.x < 1.0) {
            lit = mix(textureSampleLevel(lightmap_prev, lightmap_sampler, uv, 0.0).rgb, lit, g.blend.x);
        }
        out.grass = vec3<f32>(ground_visibility(p, p, lit * 2.0), haze, puddle_grass(p));
    }
    return out;
}

// --- Трава (№227) ---
// Кустик — 30–40 скрещённых листов 8–10 м, непрозрачных на 12–30%: на экране трава лежит десятками слоёв, и почти
// каждая точка каждого слоя отбрасывается альфа-тестом. Поэтому у травы свой короткий путь: тест — первым делом и
// одной выборкой, всё остальное (лайтмап, источники, туман) — только выжившим точкам. Формулы — те же, что были у
// травы в `model_color` (материал `Shading::Ground`: флаги 1, 0, 2, 1, `shade` — нули); менять их только здесь.
// Пробовали и не взяли (замеры — AGENT_NOTES.md, «Трава на видеокарте»): предпроход глубины с цветом по `Equal`
// (растеризовать траву дважды дороже, чем осветить выживших), землю до травы, обрезку листов по альфе текстуры.

// Цвет кустика; альфа — вдвое плотнее текстуры, как у полотна дороги (`road.fx`: × альфа лайтмапа × 2).
fn grass_tex(in: VsOut) -> vec4<f32> {
    let tex = textureSample(albedo, albedo_sampler, in.uv);
    return vec4<f32>(tex.rgb, min(tex.a * 2.0, 1.0));
}

// Порог альфа-теста: к границе дальности кустики редеют, а не обрываются стеной.
fn grass_threshold(in: VsOut) -> f32 {
    let d = distance(in.world, g.camera.xyz) / g.grass_quality.x;
    return mix(0.39, 1.01, smoothstep(0.7, 1.0, d));
}

// Покрытие точки (см. `model_color`).
fn grass_cover(a: f32, threshold: f32) -> f32 {
    return clamp((a - threshold) / max(fwidth(a), 1e-4) + 0.5, 0.0, 1.0);
}

// Точка травы не прошла альфа-тест?
fn grass_cut(a: f32, threshold: f32, cover: f32) -> bool {
    if (A2C && g.weather.w < 0.5) {
        return cover <= 0.0;
    }
    return a < threshold;
}

fn grass_alpha(a: f32, cover: f32) -> f32 {
    if (A2C) {
        return select(1.0, cover, g.weather.w < 0.5);
    }
    return a;
}

// Свет точки травы: лайтмап земли (`ground` — `ground_light` точки) × тень и облака из вершины, источники, туман.
fn grass_lit(in: VsOut, front: bool, tex: vec4<f32>, ground: vec3<f32>, out_a: f32) -> vec4<f32> {
    var color = tex.rgb * (ground * shade(in.grass.x));
    if (g.weather.w < 0.5) {
        color = wet_grass(color, in.world, in.normal, in.grass.z);
    }
    if (g.weather.w > 0.5) {
        return vec4<f32>(color, 1.0);
    }
    var ls = vec3<f32>(0.0);
    if (g.lights.x > 0.5) {
        var n = normalize(in.normal);
        if (front == (g.options.w > 0.0)) {
            n = -n;
        }
        ls = light_sum(in.world, n);
    }
    // `fog_and_lights` с долей тумана из вершины.
    var fog = in.plant_tint;
    if (g.fog_opts.x < 1.5) {
        fog = fog_color_dir(in.world - g.camera.xyz);
    }
    if (g.lights.y > 1.5) {
        let glow = town_fog_glow(in.world - g.camera.xyz);
        return vec4<f32>(mix(color + tex.rgb * ls, fog, in.grass.y) + glow, out_a);
    }
    return vec4<f32>(mix(color, fog, in.grass.y) * (vec3<f32>(1.0) + ls), out_a);
}

// Лайтмап — после отбрасывания, с производными, взятыми до него: мип тот же, что у
// `textureSample` (№197), а отброшенные точки (большинство) его не читают.
fn grass_color(in: VsOut, front: bool) -> vec4<f32> {
    let tex = grass_tex(in);
    let threshold = grass_threshold(in);
    let alpha = tex.a * (1.0 - in.color.a);
    let cover = grass_cover(alpha, threshold);
    let uv = vec2<f32>(in.world.x / g.params.x, 1.0 - in.world.z / g.params.x);
    let dx = dpdxCoarse(uv);
    let dy = dpdyCoarse(uv);
    if (grass_cut(alpha, threshold, cover)) {
        discard;
    }
    var ground = textureSampleGrad(lightmap, lightmap_sampler, uv, dx, dy).rgb;
    if (g.blend.x < 1.0) {
        ground = mix(textureSampleGrad(lightmap_prev, lightmap_sampler, uv, dx, dy).rgb, ground, g.blend.x);
    }
    return grass_lit(in, front, tex, ground * 2.0, grass_alpha(alpha, cover));
}

fn fresnel_grazing(cos_angle: f32) -> f32 {
    let x = 1.0 - clamp(cos_angle, 0.0, 1.0);
    let x2 = x * x;
    return x2 * x2 * x;
}

// Cook–Torrance: GGX, коррелированное затенение Смита и Френель Шлика.
// Результат калиброван под CI_SPECULAR и существующее гамма-пространство сцены.
fn ggx_highlight(n: vec3<f32>, v: vec3<f32>, roughness: f32, strength: f32) -> f32 {
    let l = g.sun.xyz;
    let nl = dot(n, l);
    let nv = dot(n, v);
    if (nl <= 0.0 || nv <= 0.0 || strength <= 0.0) {
        return 0.0;
    }
    let half_dir = l + v;
    let h = half_dir * inverseSqrt(max(dot(half_dir, half_dir), 1e-6));
    let nh = clamp(dot(n, h), 0.0, 1.0);
    let a = roughness * roughness;
    let a2 = a * a;
    let d = 1.0 - nh * nh * (1.0 - a2);
    let distribution = a2 / (3.14159265 * d * d);
    let gv = nl * sqrt(nv * nv * (1.0 - a2) + a2);
    let gl = nv * sqrt(nl * nl * (1.0 - a2) + a2);
    let fresnel = mix(0.22, 1.0, fresnel_grazing(dot(l, h)));
    let highlight = strength * distribution * nl * fresnel / max(gv + gl, 1e-4);
    // Мягкое сжатие пика в диапазоне старого освещения: блеск на краске не выбеливает текстуру.
    return highlight / (1.0 + 4.0 * highlight);
}

fn model_coverage(alpha: f32, cutout: bool) -> f32 {
    // Порог оригинала: 100 из 255. При MSAA растягиваем альфу за порогом
    // на ширину её перепада в один пиксель для маски покрытия.
    let threshold = 0.39;
    let cover = clamp((alpha - threshold) / max(fwidth(alpha), 1e-4) + 0.5, 0.0, 1.0);
    let soft = A2C && g.weather.w < 0.5 && cutout;
    if (cutout && select(alpha < threshold, cover <= 0.0, soft)) {
        discard;
    }
    return select(select(alpha, 1.0, A2C), cover, soft);
}

fn model_shadow_at(world: vec3<f32>, vn: vec3<f32>) -> vec3<f32> {
    // Сдвиг на полтекселя каскада, к скользящему солнцу — до двух (№142).
    let grazing = 1.0 - abs(dot(vn, g.sun.xyz));
    return world + vn * sun_texel_at(world) * (0.5 + 1.5 * grazing);
}

fn foliage_color(in: VsOut, front: bool) -> vec4<f32> {
    let tex = textureSample(albedo, albedo_sampler, in.uv);
    let out_a = model_coverage(tex.a, true);
    var vn = normalize(in.normal);
    if (front == (g.options.w > 0.0)) {
        vn = -vn;
    }
    let visibility = sun_visibility(model_shadow_at(in.world, vn)) * cloud_light(in.world);
    let world_pass = g.weather.w < 0.5;
    let t = in.plant_tint;
    var light: vec3<f32>;
    if (material.flags.y < 0.5) {
        let lum = max(dot(vn, g.sun.xyz), 0.0) * mix(1.0, visibility, g.blend.z);
        let ambient = g.ambient.rgb * mix(vec3<f32>(1.0), t, min(0.5 * g.options.x, 1.0));
        light = max(ambient + g.diffuse.rgb * lum, vec3<f32>(0.0));
    } else {
        light = shade(visibility);
        if (world_pass) {
            light *= g.plant.rgb;
        }
        light *= mix(vec3<f32>(1.0), t, 0.35 * g.options.x);
    }
    let color = tex.rgb * light;
    if (g.weather.w > 0.5) {
        return vec4<f32>(color, 1.0);
    }
    var ls = vec3<f32>(0.0);
    if (g.lights.x > 0.5) {
        ls = light_sum(in.world, vn);
    }
    return vec4<f32>(fog_and_lights(color, tex.rgb, ls, in.world), out_a);
}

fn model_color(in: VsOut, front: bool) -> vec4<f32> {
    if (!OPAQUE_MODEL && material.flags.z > 1.5) {
        return grass_color(in, front);
    }
    // Каждая выборка — только у материала, которому она нужна (флаги материала одни на весь вызов отрисовки, ветвление
    // однородное, выборки в нём допустимы): трава и листва раньше платили за деталь, параметры, нормали и кубическую
    // карту, которыми не пользуются, — при 2K это половина времени видеокарты на модели.
    var tex = textureSample(albedo, albedo_sampler, in.uv);
    var mask = vec4<f32>(1.0);
    if (material.extra.y > 0.5) {
        mask = textureSample(detail, albedo_sampler, in.uv);
    }
    var params = vec4<f32>(1.0);
    if (material.shade.x > 2.5 || material.shade.y > 1.5 || material.shade.z > 1.5) {
        var lm_uv = in.uv;
        if (material.extra.z > 0.5) {
            lm_uv = in.uv1;
        }
        params = textureSample(surface, albedo_sampler, lm_uv);
    }
    // Деталь и лайтмап исходных шейдеров (№320): `diffuse_detail(_vc)` — деталь по второму набору UV,
    // `lightmap_detail` — лайтмап по второму, деталь по третьему.
    var detail2 = vec4<f32>(0.5);
    if (material.light.z > 1.5) {
        detail2 = textureSample(detail, albedo_sampler, in.uv2);
    } else if (material.light.z > 0.5) {
        detail2 = textureSample(detail, albedo_sampler, in.uv1);
    }
    var model_lightmap = vec4<f32>(0.5, 0.5, 0.5, 1.0);
    if (material.light.w > 0.5) {
        model_lightmap = textureSample(surface, albedo_sampler, in.uv1);
    }
    var bump = vec4<f32>(0.5, 0.5, 1.0, 0.0);
    let bump_alpha = (material.shade.x > 1.5 && material.shade.x <= 2.5) || (material.shade.y > 0.5 && material.shade.y <= 1.5);
    if (material.shade.w > 0.5 || bump_alpha) {
        bump = textureSample(normal_map, albedo_sampler, in.uv);
    }
    // Деталь полотна повторяется (`DECLARE_DETAIL_SAMPLER` — Wrap), а сэмплер полотна прижат к краю: повтор — дробной
    // частью UV, мип — по производным самих UV, иначе на шве повтора выборка прыгнула бы на мелкий мип.
    var road_detail = vec4<f32>(0.5);
    var ground = vec3<f32>(1.0);
    if (material.flags.w > 0.5) {
        if (material.extra.w > 0.5) {
            road_detail = textureSampleGrad(detail, albedo_sampler, fract(in.uv1), dpdx(in.uv1), dpdy(in.uv1));
        }
        ground = ground_light(in.world);
    }
    let high_material = g.trace.w > 0.5 && material.flags.w < 0.5 && material.extra.w > 0.0;
    // Нормаль, отражение и выборка кубической карты — до отбрасывания пикселя: производные и выборки текстур идут в
    // общем для всех пикселей порядке.
    var vn = normalize(in.normal);
    if (front == (g.options.w > 0.0)) {
        vn = -vn;
    }
    var n = vn;
    if (material.shade.w > 0.5) {
        // В окнах машины и портреты видны крупным планом. Приглушаем мелкий рельеф,
        // чтобы поверхность читалась по форме модели даже в направленном свете.
        let scene_strength = select(1.0, 1.75, high_material);
        let normal_strength = select(scene_strength, 0.55, g.weather.w > 0.5);
        n = perturb(vn, in.world, in.uv, bump.rgb, normal_strength);
    }
    let to_view = normalize(g.camera.xyz - in.world);
    // Перепад глубины вдоль взгляда на точку кадра — допуск сверки с картой затенения (№307) на крутых гранях. До
    // отбрасывания пикселя: производные — в общем порядке.
    let depth_slope = fwidth(dot(in.world - g.camera.xyz, g.forward.xyz));
    var rain_plane = vec3<f32>(0.0, 1.0, 0.0);
    if (g.puddles.y > 0.0 && g.weather.w < 0.5 && material.flags.w < 0.5 &&
        material.flags.x < 0.5 && material.flags.z < 0.5) {
        // Плоскость треугольника в тех же осях, что и сетка капель. Нормали освещения сглажены.
        rain_plane = cross(dpdx(in.rain_pos), dpdy(in.rain_pos));
    }
    if (material.extra.y > 0.5) {
        // Шейдер Skinned: краска видна там, где её пускает альфа карты деталей.
        tex = vec4<f32>(mix(mask.rgb, tex.rgb, mask.a), 1.0);
    }
    if (material.light.z > 0.5) {
        tex = vec4<f32>(tex.rgb * detail2.rgb * 2.0, tex.a);
    }
    if (material.light.z > 1.5) {
        // `lightmap_detail.fx`: альфа — произведение альф всех трёх текстур.
        tex.a = tex.a * detail2.a;
    }
    if (material.light.w > 0.5) {
        tex.a = tex.a * model_lightmap.a;
    }
    if (material.flags.w > 0.5) {
        // Полотно дороги (`road.fx`: диффуз × лайтмап × 2; `road_detail.fx`: ещё × деталь × 2). Множится и альфа: у
        // лайтмапов карт она 255, поэтому полотно вдвое плотнее альфы своей текстуры, края остаются мягкими.
        tex.a = tex.a * 2.0;
        if (material.extra.w > 1.5) {
            // Своя деталь наборов `road.fx` (у оригинала её нет): только яркость, на 60% силы.
            let l = dot(road_detail.rgb, vec3<f32>(0.299, 0.587, 0.114)) * 2.0;
            tex = vec4<f32>(tex.rgb * mix(1.0, l, 0.6), tex.a);
        } else if (material.extra.w > 0.5) {
            tex = tex * road_detail * 2.0;
        }
        tex.a = min(tex.a, 1.0);
    }
    var specular = 0.0;
    if (material.shade.x > 2.5) {
        specular = params.r * params.r;
    } else if (material.shade.x > 1.5) {
        specular = bump.a;
    } else if (material.shade.x > 0.5) {
        specular = tex.a;
    }
    var roughness = 0.0;
    if (high_material) {
        // У проверенных Skinned половина значений R ниже 0,1. Возвращаем линейную маску
        // из R² и растягиваем диапазон. У bump маска уже линейная.
        if (material.shade.x > 2.5) {
            specular = min(sqrt(specular) * 3.0, 1.0);
        } else if (material.shade.x > 1.5) {
            specular = min(specular * 2.4, 1.0);
        }
        roughness = min(material.extra.w + 0.22 * (1.0 - sqrt(clamp(specular, 0.0, 1.0))), 0.95);
    }
    var cube = vec4<f32>(0.0);
    if (material.shade.y > 0.5) {
        let r = reflect(-to_view, n);
        if (g.weather.w > 0.5 && g.preview_rim.w > 0.5) {
            // №516. Обе полусферы отражают один фон без шва на силуэте.
            // У workshop_truckpanel оставляем только поле между заголовком и характеристиками.
            let panel = g.preview_rim.w < 1.5;
            let center = select(vec2<f32>(0.5), vec2<f32>(0.5, 0.43), panel);
            let extent = select(vec2<f32>(0.5), vec2<f32>(0.47, 0.25), panel);
            let uv = center + extent * vec2<f32>(r.x, -r.y);
            let bg = textureSampleBias(ssr_history, lightmap_sampler, uv, roughness * roughness * 3.0);
            cube = vec4<f32>(bg.rgb * g.prev_camera.rgb, 1.0);
        } else if (high_material) {
            let last_mip = f32(textureNumLevels(cube_map) - 1u);
            cube = textureSampleBias(cube_map, albedo_sampler, r, roughness * roughness * last_mip);
        } else {
            cube = textureSample(cube_map, albedo_sampler, r);
        }
    }
    // С MSAA у непрозрачной модели альфа целиком покрывает выборки.
    var out_a = select(tex.a, 1.0, A2C);
    if (!OPAQUE_MODEL) {
        out_a = model_coverage(tex.a, material.flags.x > 0.5);
    }
    // Точка выборки тени отодвинута по нормали, чтобы поверхность не затеняла саму себя: на полтекселя каскада, к
    // скользящему солнцу — до двух (№142: прежние постоянные 0,12 м вместе со сдвигом глубины съедали тень свеса крыши
    // на стене под ним). У полотна дороги и травы тень лежит на самой поверхности — и считается один раз (раньше —
    // дважды, 18 выборок карты теней на пиксель).
    var shadow_at = in.world;
    if (material.flags.w < 0.5) {
        shadow_at = model_shadow_at(in.world, vn);
    }
    // Тени от облаков (№170) и рельефа (№233): лежащее на земле (полотно) — с маской запечённых теней лайтмапа, как
    // сама земля.
    var visibility = 1.0;
    if (material.flags.w > 0.5) {
        visibility = ground_visibility(shadow_at, in.world, ground);
    } else {
        visibility = sun_visibility(shadow_at) * cloud_light(in.world);
    }
    var light = shade(visibility);
    var lum = 0.0;
    if (material.flags.w > 0.5) {
        // Тень лежит на самом полотне. Земля под ним перед этим перерисована подложкой
        // (terrain.wgsl, fs_road) с той же тенью, поэтому сквозь полотно второй тени не видно.
        light = ground_sky_light(in.world, ground, ground * light);
    } else if (material.flags.y < 0.5) {
        // В плавной смене времени суток тень на модели проявляется вместе с тенью земли (`blend.z`, №55).
        lum = max(dot(n, g.sun.xyz), 0.0) * mix(1.0, visibility, g.blend.z);
        var ambient_light = g.ambient.rgb;
        let sun_light = g.diffuse.rgb;
        if (g.options.x > 0.0 && g.weather.w < 0.5) {
            // Ground Ambient: общий свет — от земли вокруг (запечённые тени и цвет лайтмапа): на 100% (`options.x` —
            // сила опции) наполовину, на 200% — целиком, но не дальше цвета земли. Прямой солнечный свет землёй не
            // красится — он падает сверху, его тень даёт карта теней. До №126 солнце брало оттенок земли, а доля
            // общего света на 200% (1,4) уходила за цвет земли — модели желтели целиком, как под светофильтром.
            let t = ground_tint(in.world, vn);
            ambient_light = ambient_light * mix(vec3<f32>(1.0), t, min(0.5 * g.options.x, 1.0));
        }
        // Затенение окружения моделей (№307): гасит только общий свет, как `ambient · a` у retruxx.
        // Качающиеся модели его не читают: глубина листвы рябит от кадра к кадру.
        if (material.flags.z < 0.5) {
            let ao = ambient_occlusion(in.world, depth_slope);
            ambient_light = ambient_light * ao;
            // Отладка (`EXM_DEBUG_AO=1`): модель — сама видимость.
            if (g.ao.y > 0.5) {
                return vec4<f32>(vec3<f32>(ao), 1.0);
            }
        }
        // Без обрезки до 1 (№306, пользователь 18.11.2026): у исходной игры свет `(ambient + cosA·diffuse)·tex` не
        // обрезается (`bump.fx`, `bumpdiffuse_*.fx` — ps_2_0, `diffuse.fx`, `specular.fx`), как и у retruxx
        // (`SunLight`); `saturate` добавил `template.fx` CR. С ним днём (`Weather_Clear`: общий 0,74, солнце 0,73
        // по красному) свет упирался в 1 уже при `cosN > 0,36` — все грани к солнцу одной яркости, машины плоские.
        // Обрезает цель кадра — уже цвет, а не свет.
        light = max(ambient_light + sun_light * lum, vec3<f32>(0.0));
        if (g.weather.w > 0.5) {
            // Источник за моделью справа. Геометрическая нормаль даёт широкую полосу
            // по краю, без мелких бликов от карты нормалей на теневой стороне.
            let rim = max(dot(vn, normalize(vec3<f32>(0.82, 0.29, 0.49))), 0.0);
            light += g.preview_rim.rgb * rim * rim;
        }
    } else {
        // Деревья и кусты без освещения: текстура × цвет растений погоды (`tree_nolights.fx`: `LIGHT_PLANT`), ночью
        // темнеют вместе с миром; в окне модели интерфейса погоды нет.
        if (g.weather.w < 0.5) {
            light = light * g.plant.rgb;
        }
        if (g.options.x > 0.0 && g.weather.w < 0.5) {
            // Улучшенное освещение: ещё и землёй на 35% (при силе 100%).
            light = light * mix(vec3<f32>(1.0), ground_tint(in.world, vn), 0.35 * g.options.x);
        }
    }
    // `lightmap_detail.fx` (№320): свет солнца и общий × лайтмап × 2 (источники света его не берут — как у retruxx).
    if (material.light.w > 0.5) {
        light = light * model_lightmap.rgb * 2.0;
    }
    // `diffuse()` шаблона CR: цвет к отражению кубической карты, на свет, плюс блик, на затенение.
    var reflection = 0.0;
    if (material.shade.y > 1.5) {
        reflection = params.g * params.g;
    } else if (material.shade.y > 0.5) {
        reflection = bump.a;
    }
    // `bumpdiffuse_envalphagloss_spec` исходной игры: `lerp(…, tEM, texDiffuse.a)` — отражение по альфе диффуза (№305).
    if (material.light.y > 0.5) {
        reflection = tex.a;
    }
    if (high_material && reflection > 0.0) {
        // Френель усиливает только уже разрешённое материалом отражение.
        let grazing = fresnel_grazing(dot(n, to_view));
        let reflectance = mix(reflection, sqrt(reflection), select(0.32, 0.46, material.extra.y > 0.5));
        reflection = mix(reflectance * (1.0 - roughness * roughness), sqrt(reflectance), grazing);
    }
    // Отладка отражений (`EXM_DEBUG_MIRROR=1`, №208/№209): все модели — зеркала.
    if (g.trace.z > 0.5 && g.weather.w < 0.5) {
        reflection = 1.0;
    }
    var ambient = 1.0;
    if (material.shade.z > 2.5) {
        ambient = params.b;
    } else if (material.shade.z > 1.5) {
        ambient = pow(params.r, 1.25);
    } else if (material.shade.z > 0.5) {
        ambient = pow(in.color.r, 1.25);
    }
    // Отражение — по опции «Отражения» (`graphics.rs`). Кубическая карта светится светом точки, как у оригинала; небо
    // погоды и кадр SSR уже освещены, их свет точки не трогает. Промах SSR — кубическая карта.
    var env = cube.rgb * light;
    if (reflection > 0.0 && g.weather.w < 0.5 && g.options.z > 0.5) {
        let r = reflect(-to_view, n);
        if (g.options.z > 3.5) {
            // Трассировка отражений (№209): код вставляет `raytrace.rs` в свой вариант шейдера; без него — кубическая.
            // @RT_REFLECT
        } else if (g.options.z > 1.5) {
            // «Динамические» (№208): промах SSR — живой куб окружения вместо неподвижной карты уровня. Он уже освещён.
            if (g.options.z > 2.5 && g.probe.w > 0.0) {
                env = env_probe(in.world, r);
            }
            let s = ssr_trace(in.world, r);
            env = mix(env, s.rgb, s.a);
        } else {
            env = sky_env(r, in.world);
        }
        if (high_material && g.options.z > 1.5 && g.trace.z < 0.5) {
            // У SSR, динамического куба и лучей одна резкость. На шероховатых поверхностях часть отражения
            // даёт отфильтрованная карта уровня, чтобы мелкие детали окружения не выглядели зеркальными.
            env = mix(env, cube.rgb * light, roughness * roughness);
        }
    }
    var diffuse_color = tex.rgb * light;
    if (high_material) {
        // На глянцевом участке часть отклика забирает зеркальный слой. Матовые участки
        // с нулевой маской сохраняют диффузный цвет и получают рельеф от изменённой нормали.
        diffuse_color = diffuse_color * (1.0 - 0.36 * specular);
    }
    var color = mix(diffuse_color, env, reflection);
    // Лужи (№319) на полотне дорог — только лужицы ровной середины (`puddle_road_area`, №324: лужа низины рельефа мочила
    // и скаты у обочин и обрывалась краем модели). Лужа земли у дороги уходит под прозрачный край в подложке `fs_road`.
    // Наклон полотна не проверяется: нормали полотна грунтовок неровные, и лужа резалась прямыми краями его
    // треугольников; лужицы и так стоят в ровной середине.
    if (g.weather.w < 0.5) {
        let road = material.flags.w > 0.5;
        // Капли читаются на верхних гранях. Качающаяся листва и материалы с вырезами не держат сплошную плёнку.
        var impact = 0.0;
        if (g.puddles.y > 0.0 && (road || (material.flags.x < 0.5 && material.flags.z < 0.5))) {
            if (road) {
                impact = rain_impact(in.rain_pos.xz, in.rain_view, vn.y, true);
            } else {
                impact = model_rain_impact(in.rain_pos.xz, in.rain_view, vn.y, rain_plane);
            }
        }
        if (road && g.puddles.x > 0.0) {
            color = wet_ground(color, in.world, puddle_road_area(in.world, g.puddles.x), visibility, impact);
        } else {
            color *= 1.0 + impact;
        }
    }
    if (material.shade.x > 0.5) {
        // Блик (№305). `cosA` исходных шейдеров — `lum`: он уже с тенью солнца, у оригинала теней на моделях не было, а
        // блик — отражение солнца, в тени его нет (как у retruxx).
        var highlight = 0.0;
        if (high_material) {
            // Геометрическая нормаль отсекает свет с изнанки, высота солнца плавно гасит блик у горизонта.
            let lit_side = smoothstep(0.0, 0.15, dot(vn, g.sun.xyz));
            let sun_up = smoothstep(0.0, 0.035, g.sun.y);
            highlight = ggx_highlight(n, to_view, roughness, specular) * sun_up * lit_side * mix(1.0, visibility, g.blend.z);
        } else if (material.light.x > 2.5) {
            // `specular.fx`, `specular_vc.fx`: `pow(max(0, dot(reflect(V, N), -V)), 8)` — от солнца не зависит, это
            // `2·cos²(V, N) − 1`; маска — альфа диффуза. В тени гаснет с долей тени, как солнечный свет точки.
            let c = dot(to_view, n);
            highlight = pow(max(2.0 * c * c - 1.0, 0.0), 8.0) * specular * mix(1.0, visibility, g.blend.z);
        } else if (material.light.x > 1.5) {
            // `bump_vc.fx` (только ps_1_1): Блинн, `pow16(dot(Half, N)) · bump.a · cosA`.
            let h = normalize(g.sun.xyz + to_view);
            highlight = pow(max(dot(h, n), 0.0), 16.0) * specular * lum;
        } else if (material.light.x > 0.5) {
            // `bump.fx`, `bumpdiffuse_envalphagloss_spec.fx` (ps_2_0): Фонг, `pow(cosB, 4) · bump.a · cosA`, где
            // `cosB = saturate(dot(Eye, 2·cosA·N − L))`, `cosA = saturate(dot(N, L))`.
            let cos_a = max(dot(n, g.sun.xyz), 0.0);
            let cos_b = max(dot(to_view, 2.0 * cos_a * n - g.sun.xyz), 0.0);
            highlight = pow(cos_b, 4.0) * specular * lum;
        } else {
            // `diffuse()` шаблона CR: маска под степенью.
            let r_dot_v = max(dot(reflect(-g.sun.xyz, n), to_view), 0.0);
            highlight = pow(r_dot_v * lum * specular, 4.0) * 4.0;
        }
        color = color + highlight * g.specular.rgb;
    }
    color = color * ambient;
    // Окно с моделью интерфейса: непрозрачная поверх прозрачного фона текстуры.
    if (g.weather.w > 0.5) {
        return vec4<f32>(color, 1.0);
    }
    // Рассеянный свет поселения и направленный свет фонарей и фар ложатся на фактуру до тумана.
    var ls = town_surface_light(in.world, vn);
    if (g.lights.x > 0.5) {
        ls += light_sum(in.world, n);
    }
    return vec4<f32>(fog_and_lights(color, tex.rgb * ambient, ls, in.world), out_a);
}

@fragment
fn fs(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (FOLIAGE_ONLY) {
        return foliage_color(in, front);
    }
    if (GRASS_ONLY) {
        return grass_color(in, front);
    }
    return model_color(in, front);
}

// Модели в зеркальной сцене воды (`planar.rs`): подводное отсечено (`options.w`). Отдельная точка входа (№197), как у
// земли: `discard` отсечения в общем шейдере отключал ранний тест глубины и непрозрачным моделям основного кадра.
@fragment
fn fs_mirror(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let color = model_color(in, front);
    if (g.options.w > 0.0 && in.world.y < g.options.w) { discard; }
    return color;
}
