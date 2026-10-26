// Трассировка лучей (`rt.rs`, опция «Трассировка» — `g.options.w`): тени солнца и затенение окружением (AO).
// Сцена — две верхние структуры: статика карты и подвижные модели. Маски экземпляров: 1 — отбрасывает тень, 2 — затеняет.
@group(0) @binding(10) var rt_static: acceleration_structure;
@group(0) @binding(11) var rt_dynamic: acceleration_structure;
// Шары подвижных у камеры (`rt.rs`, `near`): середина и радиус; в `rt_near_list[0].x` — их число.
@group(0) @binding(12) var<storage, read> rt_near_list: array<vec4<f32>>;

// Тени лучом — не дальше этого по глубине (м): дальше их не разглядеть, а лучи стоят.
const RT_SHADOW_FAR: f32 = 900.0;
// Длина луча к солнцу (м): тень дальше этого от предмета не ложится и на низком солнце.
const RT_SHADOW_RAY: f32 = 400.0;
// AO: лучей на пиксель, их длина (м), до какой глубины (м) и сила.
const RT_AO_RAYS: i32 = 8;
const RT_AO_RADIUS: f32 = 1.6;
const RT_AO_FAR: f32 = 45.0;
const RT_AO_STRENGTH: f32 = 1.0;

fn rt_enabled() -> bool {
    // В окнах с моделью интерфейса (`weather.w`) сцены нет.
    return g.options.w > 0.5 && g.weather.w < 0.5;
}

fn rt_hit_static(o: vec3<f32>, d: vec3<f32>, t_max: f32, mask: u32) -> bool {
    var q: ray_query;
    rayQueryInitialize(&q, rt_static, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT | RAY_FLAG_FORCE_OPAQUE, mask, 0.0, t_max, o, d));
    rayQueryProceed(&q);
    return rayQueryGetCommittedIntersection(&q).kind != RAY_QUERY_INTERSECTION_NONE;
}

fn rt_hit_dynamic(o: vec3<f32>, d: vec3<f32>, t_max: f32, mask: u32) -> bool {
    var q: ray_query;
    rayQueryInitialize(&q, rt_dynamic, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT | RAY_FLAG_FORCE_OPAQUE, mask, 0.0, t_max, o, d));
    rayQueryProceed(&q);
    return rayQueryGetCommittedIntersection(&q).kind != RAY_QUERY_INTERSECTION_NONE;
}

// Доля солнца в точке лучом к солнцу: 1 — на солнце, 0 — в тени. Начало луча отодвинуто по нормали — поверхность
// не затеняет саму себя (с расстоянием точность места падает, отступ растёт).
fn rt_sun(world: vec3<f32>, n: vec3<f32>) -> f32 {
    if (!rt_enabled() || g.weather.z < 0.5) {
        return 1.0;
    }
    let depth = dot(world - g.camera.xyz, g.forward.xyz);
    if (depth > RT_SHADOW_FAR) {
        return 1.0;
    }
    let o = world + n * (0.03 + max(depth, 0.0) * 0.0004);
    if (rt_hit_dynamic(o, g.sun.xyz, RT_SHADOW_RAY, 1u) || rt_hit_static(o, g.sun.xyz, RT_SHADOW_RAY, 1u)) {
        return 0.0;
    }
    return 1.0;
}

// Ближайшее попадание короткого луча AO (без «первого попавшегося» — нужно расстояние); нет попадания — `t_max`.
fn rt_near(acc: acceleration_structure, o: vec3<f32>, d: vec3<f32>, t_max: f32) -> f32 {
    var q: ray_query;
    rayQueryInitialize(&q, acc, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT | RAY_FLAG_FORCE_OPAQUE, 2u, 0.08, t_max, o, d));
    rayQueryProceed(&q);
    let hit = rayQueryGetCommittedIntersection(&q);
    if (hit.kind == RAY_QUERY_INTERSECTION_NONE) {
        return t_max;
    }
    return hit.t;
}

// Затенение окружением: лучи по полусфере нормали (по косинусу) с постоянным набором направлений — без шума: без
// размытия по экрану шум по пикселю даёт сетку. Вклад луча — по расстоянию до попадания (вплотную — полный), так
// ступени между лучами сглаживаются. `statics` — бить ли и по статике: земле её тени уже запечены в лайтмап, ей —
// только подвижные.
fn rt_ao(world: vec3<f32>, n: vec3<f32>, pix: vec2<f32>, statics: bool) -> f32 {
    if (!rt_enabled()) {
        return 1.0;
    }
    let depth = dot(world - g.camera.xyz, g.forward.xyz);
    if (depth > RT_AO_FAR) {
        return 1.0;
    }
    var side = vec3<f32>(1.0, 0.0, 0.0);
    if (abs(n.x) > 0.9) {
        side = vec3<f32>(0.0, 0.0, 1.0);
    }
    let t = normalize(cross(side, n));
    let b = cross(n, t);
    // Лучи к подвижным — только рядом с их шарами; без них и без статики затенять нечем.
    var dynamics = false;
    let count = u32(rt_near_list[0].x);
    for (var j = 1u; j <= count; j = j + 1u) {
        let s = rt_near_list[j];
        if (distance(world, s.xyz) < s.w + RT_AO_RADIUS) {
            dynamics = true;
            break;
        }
    }
    if (!dynamics && !statics) {
        return 1.0;
    }
    let o = world + n * (0.03 + max(depth, 0.0) * 0.0004);
    var occluded = 0.0;
    for (var i = 0; i < RT_AO_RAYS; i = i + 1) {
        let u = (f32(i) + 0.5) / f32(RT_AO_RAYS);
        let a = f32(i) * 2.3999632;
        let r = sqrt(u);
        let d = t * (cos(a) * r) + b * (sin(a) * r) + n * sqrt(max(1.0 - u, 0.0));
        var near = RT_AO_RADIUS;
        if (dynamics) {
            near = rt_near(rt_dynamic, o, d, RT_AO_RADIUS);
        }
        if (statics) {
            near = min(near, rt_near(rt_static, o, d, near));
        }
        let k = 1.0 - near / RT_AO_RADIUS;
        occluded = occluded + k * k;
    }
    let ao = 1.0 - occluded / f32(RT_AO_RAYS) * RT_AO_STRENGTH;
    return mix(ao, 1.0, smoothstep(RT_AO_FAR * 0.7, RT_AO_FAR, depth));
}
