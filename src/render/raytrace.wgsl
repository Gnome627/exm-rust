// Трассировка отражений (№209, `raytrace.rs`): луч отражения по ускоряющей структуре сцены (ray query). Вставляется в
// вариант шейдера моделей только при включённой опции; привязки 15–17 группы 0 есть у устройства с лучами всегда.
@group(0) @binding(15) var rt_scene: acceleration_structure;
// Меш (запись `custom_index + geometry_index`): x — первый треугольник в `rt_tris`, y — вид (`RT_*`).
@group(0) @binding(16) var<storage, read> rt_records: array<vec4<u32>>;
// Треугольник: x — нормаль в осях модели (октаэдр, 2×16 бит), y — цвет текстуры у его середины (RGBA8).
@group(0) @binding(17) var<storage, read> rt_tris: array<vec2<u32>>;

// Земля для точки попадания — тайлы, как в кадре (`terrain.wgsl`: серый тайл × лайтмап × 2).
@group(0) @binding(18) var rt_tile_index: texture_2d<u32>;
@group(0) @binding(19) var rt_tiles: texture_2d_array<f32>;

const RT_PLANT: u32 = 1u;
const RT_TERRAIN: u32 = 2u;

fn rt_oct_decode(v: u32) -> vec3<f32> {
    let e = unpack2x16snorm(v);
    var n = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    if (n.z < 0.0) {
        let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
        n = vec3<f32>((1.0 - abs(n.yx)) * s, n.z);
    }
    return normalize(n);
}

// Есть ли преграда по пути к солнцу. Маска 1 оставляет только объекты, 0xFF включает и рельеф.
fn rt_blocked_masked(o: vec3<f32>, d: vec3<f32>, tmax: f32, mask: u32) -> bool {
    var rq: ray_query;
    rayQueryInitialize(&rq, rt_scene, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT | RAY_FLAG_FORCE_OPAQUE, mask, 0.0, tmax, o, d));
    rayQueryProceed(&rq);
    return rayQueryGetCommittedIntersection(&rq).kind != RAY_QUERY_INTERSECTION_NONE;
}

fn rt_blocked(o: vec3<f32>, d: vec3<f32>, tmax: f32) -> bool {
    return rt_blocked_masked(o, d, tmax, 0xFFu);
}

// Контактная тень поверх каскадов. Направления распределены по диску солнца и постоянны между кадрами.
fn rt_sun_contact(p: vec3<f32>, n: vec3<f32>, visibility: f32) -> f32 {
    let samples = u32(g.sun.w);
    let camera_distance = distance(p, g.camera.xyz);
    if (samples == 0u || camera_distance >= 45.0 || g.weather.z < 0.5 || g.weather.w > 0.5
        || g.sun.y <= 0.0 || visibility <= 0.0 || dot(n, g.sun.xyz) <= 0.0) {
        return visibility;
    }
    let sun = normalize(g.sun.xyz);
    let axis = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(sun.y) > 0.99);
    let u = normalize(cross(sun, axis));
    let v = cross(sun, u);
    let origin = p + n * 0.025 + sun * 0.01;
    var blocked = 0.0;
    for (var i = 0u; i < samples; i++) {
        let angle = 2.3999632 * f32(i);
        let r = select(0.0, 0.00465 * sqrt((f32(i) + 0.5) / f32(samples)), samples > 1u);
        let dir = normalize(sun + r * (cos(angle) * u + sin(angle) * v));
        blocked += select(0.0, 1.0, rt_blocked_masked(origin, dir, 12.0, 0x01u));
    }
    let weight = 1.0 - smoothstep(30.0, 45.0, camera_distance);
    return min(visibility, 1.0 - weight * blocked / f32(samples));
}

// Один луч из `p` вдоль `r`: цвет первого попадания —
// цвет текстуры треугольника, общий свет погоды и солнце с тенью вторым лучом, фонари, туман по длине пути; земля —
// лайтмап (в нём её свет и тени). Промах — небо погоды (`sky_env`). Без производных — можно в неоднородном ветвлении.
fn rt_reflect_sample(p: vec3<f32>, r: vec3<f32>, vn: vec3<f32>, water: bool, level: f32) -> vec3<f32> {
    // Начало чуть над поверхностью: иначе луч заденет свой же треугольник (гладкая нормаль круче граней).
    let o = p + vn * 0.04 + r * 0.02;
    var rq: ray_query;
    rayQueryInitialize(&rq, rt_scene, RayDesc(RAY_FLAG_FORCE_OPAQUE, 0xFFu, 0.0, g.trace.x, o, r));
    rayQueryProceed(&rq);
    let h = rayQueryGetCommittedIntersection(&rq);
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
    var color = unpack4x8unorm(tri.y).rgb;
    var lit = vec3<f32>(1.0);
    if ((rec.y & RT_TERRAIN) != 0u) {
        // Земля — как в кадре: тайл клетки (мип помельче — без ряби) × лайтмап × 2, тень солнца — вторым лучом (тени
        // машин и построек, которых в лайтмапе нет).
        let size = g.params.x;
        let side = i32(g.params.y);
        let cell = clamp(vec2<i32>(floor(at.xz / 32.0)), vec2<i32>(0), vec2<i32>(side - 1));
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
    return mix(color * lit, fog_color(fog_at), fog_amount(fog_at));
}

fn rt_reflected(p: vec3<f32>, ray: vec3<f32>, n: vec3<f32>, water: bool, level: f32) -> vec3<f32> {
    let samples = max(1u, u32(g.forward.w));
    if (samples == 1u) {
        return rt_reflect_sample(p, ray, n, water, level);
    }
    // Фиксированный диск вокруг зеркального направления, без шума от кадра к кадру.
    let axis = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(ray.y) > 0.99);
    let u = normalize(cross(ray, axis));
    let v = cross(ray, u);
    var color = vec3<f32>(0.0);
    for (var i = 0u; i < samples; i++) {
        let angle = 2.3999632 * f32(i);
        let radius = 0.006 * sqrt((f32(i) + 0.5) / f32(samples));
        let direction = normalize(ray + radius * (cos(angle) * u + sin(angle) * v));
        color += rt_reflect_sample(p, direction, n, water, level);
    }
    return color / f32(samples);
}

fn rt_reflect(p: vec3<f32>, r: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    return rt_reflected(p, r, n, false, 0.0);
}

fn rt_water_reflect(p: vec3<f32>, r: vec3<f32>, level: f32) -> vec3<f32> {
    // Волны меняют направление отражения. Начало луча остаётся чуть выше воды.
    return rt_reflected(p, r, vec3<f32>(0.0, 1.0, 0.0), true, min(p.y, level) - 0.08);
}
