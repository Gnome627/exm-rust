// Ландшафт: серый тайл даёт рисунок, лайтмап — весь цвет (tile * lightmap * 2, как в
// landscapesp_ps11.ps). Соседние тайлы смешиваются билинейно по центрам ячеек.
@group(1) @binding(0) var tile_index: texture_2d<u32>;
@group(1) @binding(1) var tiles: texture_2d_array<f32>;
@group(1) @binding(2) var tile_sampler: sampler;
@group(1) @binding(3) var heights: texture_2d<f32>;

const TILE: f32 = 32.0;
// Шаг сетки высот (`level::CELL`).
const CELL: f32 = 8.0;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs(@location(0) pos: vec3<f32>) -> VsOut {
    var out: VsOut;
    out.clip = project_position(pos);
    out.world = pos;
    return out;
}

fn tile_quad(base: vec2<i32>) -> vec4<i32> {
    let side = i32(g.params.y);
    let c = clamp(base, vec2<i32>(0), vec2<i32>(side - 1));
    let quad = textureLoad(tile_index, c, 0);
    // Правый и дальний края упакованы с повтором. За нулевым краем
    // обе позиции оси должны читать нулевой тайл.
    let columns = select(quad, quad.rrbb, base.x < 0);
    return vec4<i32>(select(columns, columns.rgrg, base.y < 0));
}

// Рисунок тайлов в точке (серый: цвет даёт лайтмап).
// Четыре соседние клетки чаще всего одного тайла, а выборка с анизотропией дорогая (№197: при 8x — больше половины
// времени земли): слой, уже выбранный, не выбирается заново. Пропуск выборки — неоднородное ветвление, поэтому выборки
// с производными UV, взятыми до него. Производные — грубые (по четвёрке точек): с ними снимки попиксельно те же, что
// у `textureSample`, а с точными (`Fine`) мип и анизотропия у части точек другие.
fn tile_color(world: vec3<f32>) -> vec3<f32> {
    let p = world.xz / TILE - 0.5;
    let base = vec2<i32>(floor(p));
    let f = fract(p);
    let uv = world.xz / TILE;
    let dx = dpdxCoarse(uv);
    let dy = dpdyCoarse(uv);
    let q = tile_quad(base);
    let l00 = q.x;
    let l10 = q.y;
    let l01 = q.z;
    let l11 = q.w;
    let t00 = textureSampleGrad(tiles, tile_sampler, uv, l00, dx, dy).rgb;
    var t10 = t00;
    if (l10 != l00) {
        t10 = textureSampleGrad(tiles, tile_sampler, uv, l10, dx, dy).rgb;
    }
    var t01 = t00;
    if (l01 == l10) {
        t01 = t10;
    } else if (l01 != l00) {
        t01 = textureSampleGrad(tiles, tile_sampler, uv, l01, dx, dy).rgb;
    }
    var t11 = t00;
    if (l11 == l10) {
        t11 = t10;
    } else if (l11 == l01) {
        t11 = t01;
    } else if (l11 != l00) {
        t11 = textureSampleGrad(tiles, tile_sampler, uv, l11, dx, dy).rgb;
    }
    return mix(mix(t00, t10, f.x), mix(t01, t11, f.x), f.y);
}

// Держит ли грунт воду луж (№319) — по видам четырёх соседних клеток тайлов с теми же весами, что их рисунок
// (`tile_color`): у границы травы и земли лужа уходит плавно, а не ступенью клетки. Точка сдвинута плавным шумом
// (`puddle_soil_warp`): граница смеси клеток 32 м — клин с прямыми сторонами, и лужа на ней выходила треугольником
// (пользователь 20.11.2026: «угловатые лужи»).
fn puddle_soil(world: vec3<f32>) -> f32 {
    let p = (world.xz + puddle_soil_warp(world.xz)) / TILE - 0.5;
    let base = vec2<i32>(floor(p));
    let f = fract(p);
    let q = tile_quad(base);
    let a = puddle_tile(q.x);
    let b = puddle_tile(q.y);
    let c = puddle_tile(q.z);
    let d = puddle_tile(q.w);
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

// Нормаль рельефа в точке — по сетке высот (разность через 2 м).
fn terrain_normal(xz: vec2<f32>) -> vec3<f32> {
    let e = 2.0;
    let hx = ground_height(xz + vec2<f32>(e, 0.0)) - ground_height(xz - vec2<f32>(e, 0.0));
    let hz = ground_height(xz + vec2<f32>(0.0, e)) - ground_height(xz - vec2<f32>(0.0, e));
    return normalize(vec3<f32>(-hx, 2.0 * e, -hz));
}

// Земля под светом источников (`lslight.fx` оригинала — по ячейкам ландшафта): `world` — точка земли, `lit` — точка, по
// которой туман (у подложки дороги — само полотно). Цвет поверхности для «улучшенных» — рисунок тайла с оттенком
// лайтмапа без его яркости: ночной лайтмап тёмный, а свет фонаря показывает землю как есть.
fn ground_with_lights(color: vec3<f32>, tile: vec3<f32>, world: vec3<f32>, lit: vec3<f32>) -> vec3<f32> {
    if (g.lights.x < 0.5) {
        return apply_fog(color, lit);
    }
    let lm = ground_light(world);
    let hue = clamp(lm / max(dot(lm, vec3<f32>(0.299, 0.587, 0.114)), 0.05), vec3<f32>(0.0), vec3<f32>(2.0));
    let albedo = tile * (vec3<f32>(0.6) + hue * 0.4);
    return fog_and_lights(color, albedo, light_sum(world, terrain_normal(world.xz)), lit);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(ground_color(in), 1.0);
}

// Земля в зеркальной сцене воды (`planar.rs`): подводное отсечено (`options.w` — уровень отсечения). Отдельная точка
// входа (№197): `discard` в шейдере с записью глубины отключает ранний тест глубины, и основной кадр платил за землю,
// закрытую моделями и травой.
@fragment
fn fs_mirror(in: VsOut) -> @location(0) vec4<f32> {
    let color = ground_color(in);
    if (g.options.w > 0.0 && in.world.y < g.options.w) { discard; }
    return vec4<f32>(color, 1.0);
}

fn ground_color(in: VsOut) -> vec3<f32> {
    let tile = tile_color(in.world);
    if (g.editor_brush.w > 0.5) {
        return editor_ground_color(in.world, tile);
    }
    // Лайтмап — не ближе полутора текселей к краю (#71): крайний тексель в данных тёмный, у края карты сквозь воду шла
    // тёмная нить, а склон дна за горой у края (`water::seabed_beyond`) выходил чёрной каймой. За краем с удалением —
    // размытый мип: иначе цвет каждого столбца края тянется наружу полосой.
    let edge = g.params.x - CELL;
    let inset = 1.5 * g.params.x / f32(textureDimensions(lightmap).x);
    let inner = clamp(in.world.xz, vec2<f32>(inset), vec2<f32>(edge - inset));
    var light = ground_light(vec3<f32>(inner.x, in.world.y, inner.y));
    let away = length(max(max(-in.world.xz, in.world.xz - vec2<f32>(edge)), vec2<f32>(0.0)));
    if (away > 0.0) {
        light = mix(light, ground_light_level(inner, 5.0), smoothstep(0.0, 96.0, away));
    }
    let vis = ground_visibility(in.world, in.world, light);
    let color = tile * ground_sky_light(in.world, light, light * shade(vis));
    // Лужи (№319) — только когда земля мокрая (условие одно на кадр). Грунт — долей мокрости: у границы с травой
    // лужи мельчают, а не бледнеют.
    var impact = 0.0;
    if (g.puddles.y > 0.0) {
        let face = cross(dpdx(in.world), dpdy(in.world));
        let up = abs(face.y) / max(length(face), 1e-8);
        impact = rain_impact(in.world.xz, g.camera.xyz - in.world, up, false, false);
    }
    var area = 0.0;
    if (g.puddles.x > 0.0) {
        area = puddle_area(in.world, g.puddles.x * puddle_soil(in.world));
    }
    let wet = wet_ground(color, in.world, area, vis, impact);
    let lit = ground_with_lights(wet, tile, in.world, in.world);
    if (g.fog_opts.x < 0.5 || away > 0.0) {
        return lit;
    }
    // За границей карты вершины сетки кончаются. На дальнем краю прячем её срез, особенно заметный с высокой камеры.
    let border = min(min(in.world.x, in.world.z), edge - max(in.world.x, in.world.z));
    if (border >= 220.0) {
        return lit;
    }
    let ray = in.world - g.camera.xyz;
    let far = smoothstep(0.4, 0.8, length(ray) / max(g.params.w, 1.0));
    let fade = far * (1.0 - smoothstep(0.0, 220.0, border));
    return mix(lit, fog_color_dir(ray) + fog_glow(in.world), fade);
}

// `ground_light` с выбранным мипом лайтмапа.
fn ground_light_level(xz: vec2<f32>, level: f32) -> vec3<f32> {
    let uv = vec2<f32>(xz.x / g.params.x, 1.0 - xz.y / g.params.x);
    let c = textureSampleLevel(lightmap, lightmap_sampler, uv, level).rgb;
    if (g.blend.x >= 1.0) {
        return c * 2.0;
    }
    return mix(textureSampleLevel(lightmap_prev, lightmap_sampler, uv, level).rgb, c, g.blend.x) * 2.0;
}

// Высота нарисованного рельефа в точке — по тем же треугольникам, что и сетка ландшафта (`terrain_mesh`:
// диагональ ячейки — из её восточного угла в северный).
fn ground_height(xz: vec2<f32>) -> f32 {
    let n = i32(textureDimensions(heights).x);
    let p = clamp(xz / CELL, vec2<f32>(0.0), vec2<f32>(f32(n - 1)));
    let c = min(vec2<i32>(floor(p)), vec2<i32>(n - 2));
    let f = p - vec2<f32>(c);
    let a = textureLoad(heights, c, 0).r;
    let b = textureLoad(heights, c + vec2<i32>(1, 0), 0).r;
    let d = textureLoad(heights, c + vec2<i32>(0, 1), 0).r;
    let e = textureLoad(heights, c + vec2<i32>(1, 1), 0).r;
    if (f.x + f.y <= 1.0) {
        return a + (b - a) * f.x + (d - a) * f.y;
    }
    return e + (d - e) * (1.0 - f.x) + (b - e) * (1.0 - f.y);
}

// Подложка дороги. Полотно полупрозрачное и приподнято над рельефом, и тень, упавшая на землю
// под ним, была бы видна сквозь него второй, сдвинутой. Поэтому перед полотном его же
// геометрией рисуется земля заново: цвет — той точки земли, которую пиксель закрывает (где луч
// взгляда за полотном входит в рельеф), а тень — как на поверхности дороги.
//
// Точку ищет шаг вдоль луча и уточнение половинным делением. Раньше земля считалась плоской на
// глубине подъёма вершины: у склона луч входит в землю много ближе, и сквозь полупрозрачный край
// полотна была видна земля в метрах дальше — «преломление» с зубцами по треугольникам рельефа.
//
// Где полотно непрозрачно (альфа 1), подложку оно закрывает целиком (смешивание `One, OneMinusSrcAlpha`): там она не
// считается (№298). Альфа — как у полотна в `model.wgsl` (`model_color`, ветка `flags.w`): та же текстура и сэмплер
// материала дороги (группа 2), те же координаты и порядок действий — выборка до ветвлений, производные те же.
struct RoadMaterial {
    diffuse: vec4<f32>,
    flags: vec4<f32>,
    extra: vec4<f32>,
    shade: vec4<f32>,
};
@group(2) @binding(0) var road_albedo: texture_2d<f32>;
@group(2) @binding(1) var road_sampler: sampler;
@group(2) @binding(2) var<uniform> road_material: RoadMaterial;
@group(2) @binding(3) var road_detail: texture_2d<f32>;

struct RoadIn {
    @location(0) pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(8) uv1: vec2<f32>,
};

struct RoadOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) lift: f32,
    @location(2) uv: vec2<f32>,
    @location(4) uv1: vec2<f32>,
};

@vertex
fn vs_road(in: RoadIn) -> RoadOut {
    var out: RoadOut;
    out.clip = project_position(in.pos);
    out.world = in.pos;
    out.lift = in.color.a * 2.0;
    out.uv = in.uv;
    out.uv1 = in.uv1;
    return out;
}

// Альфа полотна дороги в точке — как `model_color` (`tex.a * 2`, у `road_detail.fx` ещё × деталь × 2, не больше 1).
fn road_alpha(in: RoadOut) -> f32 {
    let tex = textureSample(road_albedo, road_sampler, in.uv);
    var a = tex.a * 2.0;
    if (road_material.extra.w > 0.5 && road_material.extra.w <= 1.5) {
        let detail = textureSampleGrad(road_detail, road_sampler, fract(in.uv1), dpdx(in.uv1), dpdy(in.uv1));
        a = a * detail.a * 2.0;
    }
    return min(a, 1.0);
}

// Дальше этого луч за полотном не ищет землю (м): подъём полотна — до 2 м, а земля за ним видна
// только у края, где полотно почти прозрачно.
const ROAD_SEEK: f32 = 48.0;
const ROAD_STEPS: i32 = 24;
const ROAD_REFINE: i32 = 6;

@fragment
fn fs_road(in: RoadOut) -> @location(0) vec4<f32> {
    let alpha = road_alpha(in);
    if (alpha >= 1.0) {
        discard;
    }
    let ray = normalize(in.world - g.camera.xyz);
    var under = in.world;
    // Полотно не над землёй (край ушёл в склон) — земля здесь же.
    if (in.world.y > ground_height(in.world.xz)) {
        var near = 0.0;
        var far = ROAD_SEEK;
        var found = false;
        let step = ROAD_SEEK / f32(ROAD_STEPS);
        for (var i = 1; i <= ROAD_STEPS; i = i + 1) {
            let t = step * f32(i);
            let p = in.world + ray * t;
            if (p.y <= ground_height(p.xz)) {
                far = t;
                near = t - step;
                found = true;
                break;
            }
        }
        if (found) {
            for (var i = 0; i < ROAD_REFINE; i = i + 1) {
                let mid = (near + far) * 0.5;
                let p = in.world + ray * mid;
                if (p.y <= ground_height(p.xz)) {
                    far = mid;
                } else {
                    near = mid;
                }
            }
            under = in.world + ray * far;
        } else {
            // Луч уходит над землёй (обрыв за насыпью): как прежде — вниз на высоту подъёма.
            under = in.world + ray * min(in.lift / max(-ray.y, 0.02), 12.0);
        }
    }
    let tile = tile_color(under);
    let lit = ground_light(under);
    let vis = ground_visibility(in.world, under, lit);
    // Лужи под полотном (№319): без них лужа низины, через которую идёт грунтовка
    // (полотно почти всё полупрозрачное), обрезалась прямыми краями полотна — «угловатые лужи» (пользователь
    // 20.11.2026). В 0.0.14.10–0.0.14.13 их не было: тогда лужи клал шум и на выпуклые края дорог, теперь — низина.
    // Маска лужи — в точке полотна, как у самого полотна (`model.wgsl`): земля, найденная лучом, дальше по взгляду, и
    // лужа подложки, видная сквозь прозрачный край, обрывалась прямой там, где полотно становится сплошным.
    // №324 (пользователь 21.11.2026: лужи «на дорогах скраю рисуются и резко обрезаются на границе дороги»): правило —
    // земли (низина × грунт), а не полотна: у внешней кромки (альфа 0) подложка — та же земля, что рядом, и лужа идёт
    // без шва, а где земля рядом сухая (трава), сухо и под краем. Под дорогу вода уходит с плотностью полотна (× 1 − альфа):
    // на скатах у обочины её нет, лужицы самого полотна — только в ровной середине (`puddle_road_area`).
    let color = tile * ground_sky_light(in.world, lit, lit * shade(vis));
    var impact = 0.0;
    if (g.puddles.y > 0.0) {
        impact = rain_impact(under.xz, g.camera.xyz - under, terrain_normal(under.xz).y, false, false) * (1.0 - alpha);
    }
    var area = 0.0;
    if (g.puddles.x > 0.0) {
        area = puddle_area(in.world, g.puddles.x * puddle_soil(in.world)) * (1.0 - alpha);
    }
    let wet = wet_ground(color, under, area, vis, impact);
    return vec4<f32>(ground_with_lights(wet, tile, under, in.world), 1.0);
}
