// Трассировка отражений (№209, `raytrace.rs`): луч отражения по ускоряющей структуре сцены (ray query). Вставляется в
// вариант шейдеров моделей и воды. Привязки группы 0 есть у устройства с лучами всегда.
@group(0) @binding(15) var rt_scene: acceleration_structure;
// Запись меша: первый треугольник, флаги, первый набор UV, индекс ячейки текстуры.
@group(0) @binding(16) var<storage, read> rt_records: array<vec4<u32>>;
// Треугольник: x — нормаль в осях модели (октаэдр, 2×16 бит), y — цвет текстуры у его середины (RGBA8).
@group(0) @binding(17) var<storage, read> rt_tris: array<vec2<u32>>;

// Земля для точки попадания — тайлы, как в кадре (`terrain.wgsl`: серый тайл × лайтмап × 2).
@group(0) @binding(18) var rt_tile_index: texture_2d<u32>;
@group(0) @binding(19) var rt_tiles: texture_2d_array<f32>;
@group(0) @binding(25) var<storage, read> rt_cutout_uvs: array<RtTriangleUv>;
@group(0) @binding(26) var<storage, read> rt_cutout_texels: array<u32>;

const RT_PLANT: u32 = 1u;
const RT_TERRAIN: u32 = 2u;
const RT_CUTOUT: u32 = 4u;
const RT_CLAMP_UV: u32 = 8u;
const RT_CUTOUT_SIZE: u32 = 256u;

struct RtTriangleUv {
    a: vec2<f32>,
    b: vec2<f32>,
    c: vec2<f32>,
};

fn rt_cutout_color(rec: vec4<u32>, h: RayIntersection) -> vec4<f32> {
    if (rec.z == 0xFFFFFFFFu) {
        return unpack4x8unorm(rt_tris[rec.x + h.primitive_index].y);
    }
    let tri = rt_cutout_uvs[rec.z + h.primitive_index];
    let bary = h.barycentrics;
    let uv = tri.a + bary.x * (tri.b - tri.a) + bary.y * (tri.c - tri.a);
    let local = select(fract(uv), clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), (rec.y & RT_CLAMP_UV) != 0u);
    let stride = RT_CUTOUT_SIZE + 2u;
    let texel = local * f32(RT_CUTOUT_SIZE) + 0.5;
    let cell = vec2<u32>(texel);
    let blend = fract(texel);
    let i = rec.w * stride * stride + cell.y * stride + cell.x;
    let top = mix(unpack4x8unorm(rt_cutout_texels[i]), unpack4x8unorm(rt_cutout_texels[i + 1u]), blend.x);
    let bottom = mix(unpack4x8unorm(rt_cutout_texels[i + stride]), unpack4x8unorm(rt_cutout_texels[i + stride + 1u]), blend.x);
    return mix(top, bottom, blend.y);
}

struct RtHit {
    hit: RayIntersection,
    color: vec3<f32>,
};

fn rt_first_hit(o: vec3<f32>, d: vec3<f32>, tmax: f32, shadow: bool) -> RtHit {
    var tmin = 0.0;
    var rq: ray_query;
    loop {
        // В naga 24 нельзя подтвердить кандидат вручную. Продолжаем тот же луч за прозрачным попаданием.
        rayQueryInitialize(&rq, rt_scene, RayDesc(RAY_FLAG_FORCE_OPAQUE, 0xFFu, tmin, tmax, o, d));
        rayQueryProceed(&rq);
        let h = rayQueryGetCommittedIntersection(&rq);
        if (h.kind == RAY_QUERY_INTERSECTION_NONE) {
            return RtHit(h, vec3<f32>(0.0));
        }
        let rec = rt_records[h.instance_custom_index + h.geometry_index];
        if ((rec.y & RT_CUTOUT) == 0u) {
            if (shadow) {
                return RtHit(h, vec3<f32>(0.0));
            }
            return RtHit(h, unpack4x8unorm(rt_tris[rec.x + h.primitive_index].y).rgb);
        }
        let color = rt_cutout_color(rec, h);
        // Тот же порог, что в model_color (AlphaRef оригинала).
        if (color.a >= 0.39) {
            return RtHit(h, color.rgb);
        }
        tmin = max(h.t, tmin) + max(h.t * 1e-6, 1e-5);
        if (tmin >= tmax) {
            var miss = h;
            miss.kind = RAY_QUERY_INTERSECTION_NONE;
            return RtHit(miss, vec3<f32>(0.0));
        }
    }
    // Naga требует явный результат и после цикла.
    return RtHit(rayQueryGetCommittedIntersection(&rq), vec3<f32>(0.0));
}

fn rt_oct_decode(v: u32) -> vec3<f32> {
    let e = unpack2x16snorm(v);
    var n = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    if (n.z < 0.0) {
        let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
        n = vec3<f32>((1.0 - abs(n.yx)) * s, n.z);
    }
    return normalize(n);
}

// Есть ли преграда от отражённой точки до солнца.
fn rt_blocked(o: vec3<f32>, d: vec3<f32>, tmax: f32) -> bool {
    return rt_first_hit(o, d, tmax, true).hit.kind != RAY_QUERY_INTERSECTION_NONE;
}

// Один луч из `p` вдоль `r`: цвет первого попадания —
// цвет текстуры, общий свет погоды и солнце с тенью вторым лучом, фонари, туман по длине пути; земля —
// лайтмап (в нём её свет и тени). Промах — небо погоды (`sky_env`). Без производных — можно в неоднородном ветвлении.
fn rt_reflect_sample(p: vec3<f32>, r: vec3<f32>, vn: vec3<f32>, water: bool, level: f32) -> vec3<f32> {
    // Начало чуть над поверхностью: иначе луч заденет свой же треугольник (гладкая нормаль круче граней).
    let o = p + vn * 0.04 + r * 0.02;
    let result = rt_first_hit(o, r, g.trace.x, false);
    let h = result.hit;
    if (h.kind == RAY_QUERY_INTERSECTION_NONE) {
        return sky_env(vec3<f32>(r.x, select(r.y, max(r.y, 0.0), water), r.z), p);
    }
    let at = o + r * h.t;
    if (water && at.y < level) {
        // У воды есть свой цвет дна в преломлении. Лучи под поверхностью отражают цвет горизонта.
        return g.fog.rgb;
    }
    let rec = rt_records[h.instance_custom_index + h.geometry_index];
    let tri = rt_tris[rec.x + h.primitive_index];
    var color = result.color;
    var lit = vec3<f32>(1.0);
    if ((rec.y & RT_TERRAIN) != 0u) {
        // Земля — как в кадре: тайл клетки (мип помельче — без ряби) × лайтмап × 2, тень солнца — вторым лучом (тени
        // машин и построек, которых в лайтмапе нет).
        let size = g.params.x;
        let side = i32(textureDimensions(rt_tile_index).x);
        let cell = clamp(vec2<i32>(floor(tile_position(at.xz) + 0.5)), vec2<i32>(0), vec2<i32>(side - 1));
        let tile = i32(textureLoad(rt_tile_index, cell, 0).r);
        color = textureSampleLevel(rt_tiles, cloud_sampler, at.xz / 32.0, tile, 2.0).rgb;
        var vis = 1.0;
        if (g.weather.z > 0.5 && dot(g.sun.xyz, vec3<f32>(0.0, 1.0, 0.0)) > 0.0 && rt_blocked(at + vec3<f32>(0.0, 0.05, 0.0), g.sun.xyz, 300.0)) {
            vis = 1.0 - g.blend.z;
        }
        lit = lightmap_level(vec2<f32>(at.x / size, 1.0 - at.z / size)) * 2.0 * shade(vis);
    } else {
        // Нормаль грани — к лучу: обход граней у моделей разный, и задняя сторона тоже видна.
        var n = normalize(h.object_to_world * vec4<f32>(rt_oct_decode(tri.x), 0.0));
        n = select(n, -n, dot(n, r) > 0.0);
        if ((rec.y & RT_PLANT) != 0u) {
            lit = g.plant.rgb;
        } else {
            // Как у моделей кадра: общий свет и солнце по углу; тень — вторым лучом, когда у погоды тени есть.
            var sun = max(dot(n, g.sun.xyz), 0.0);
            if (sun > 0.0 && g.weather.z > 0.5 && rt_blocked(at + n * 0.05, g.sun.xyz, 300.0)) {
                sun = sun * (1.0 - g.blend.z);
            }
            lit = clamp(g.ambient.rgb + g.diffuse.rgb * sun, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        if (g.trace.y > 0.5) {
            lit = lit + light_sum(at, n);
        }
    }
    // Туман — по всему пути света: от камеры до отражающей точки и дальше до попадания.
    // Шейдер воды сам добавляет туман перед поверхностью.
    let path = select(distance(g.camera.xyz, p), 0.0, water) + h.t;
    let fog_at = g.camera.xyz + normalize(at - g.camera.xyz) * path;
    let fog = fog_mix_params(fog_at);
    return mix(color * lit, fog.rgb, fog.a);
}

fn rt_reflect(p: vec3<f32>, r: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    return rt_reflect_sample(p, r, n, false, 0.0);
}

fn rt_water_reflect(p: vec3<f32>, r: vec3<f32>, level: f32) -> vec3<f32> {
    // Волны меняют направление отражения. Начало луча остаётся чуть выше воды.
    return rt_reflect_sample(p, r, vec3<f32>(0.0, 1.0, 0.0), true, min(p.y, level) - 0.08);
}
