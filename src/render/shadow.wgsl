// Проход теней: глубина сцены со стороны солнца в один каскад. У вырезных материалов
// (листва, заборы) прозрачные точки тени не отбрасывают.
struct Cascade {
    view_proj: mat4x4<f32>,
    // Изгиб деревьев (№171, `Globals::wind`): x, y — на метр высоты, w — качать (1; у теней источников света 0 — их
    // кэш статики держал бы дерево в одном положении).
    wind: vec4<f32>,
};
@group(0) @binding(0) var<uniform> cascade: Cascade;

// У локального света вместо ветра передаётся начало координат карты тени.
fn shadow_clip(world: vec4<f32>) -> vec4<f32> {
    let origin = select(vec3<f32>(0.0), cascade.wind.xyz, cascade.wind.w < 0.0);
    return cascade.view_proj * vec4<f32>(world.xyz - origin, world.w);
}

struct Material {
    diffuse: vec4<f32>,
    flags: vec4<f32>,
    extra: vec4<f32>,
};
@group(1) @binding(0) var albedo: texture_2d<f32>;
@group(1) @binding(1) var albedo_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(in: VsIn) -> VsOut {
    let m = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var out: VsOut;
    out.clip = shadow_clip(m * vec4<f32>(in.pos, 1.0));
    out.uv = in.uv;
    return out;
}

// Конвейер с материалом: дерево (`flags.z` = 1) гнётся, как в `model.wgsl` (`tree_bend`), — тень идёт за кроной.
// Траву солнечные каскады не рисуют, а тени света не качаются (`cascade.wind.w`).
@vertex
fn vs_mat(in: VsIn, @location(8) span: vec2<f32>) -> VsOut {
    let m = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var p = in.pos;
    if (cascade.wind.w > 0.5 && material.flags.z > 0.5 && material.flags.z < 1.5 && p.y >= 0.0) {
        p = vec3<f32>(p.x + cascade.wind.x * p.y, p.y, p.z + cascade.wind.y * p.y);
    }
    var out: VsOut;
    var world = (m * vec4<f32>(p, 1.0)).xyz;
    if (material.flags.z > 1.5) {
        let pressure = grass_pressure_leaf(world - in.m1.xyz * p.y, in.m0.xyz * span.x + in.m2.xyz * span.y, p.y);
        world = grass_bend(world, p.y, in.m0.xyz, in.m1.xyz, in.m2.xyz, pressure);
    }
    out.clip = shadow_clip(vec4<f32>(world, 1.0));
    out.uv = in.uv;
    return out;
}

// Тексель карты в координатах отсечения (2 / размер карты) — ставит конвейер.
override TEXEL: f32 = 0.0;

struct VsThinIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
};

// Тонкая модель (провод) тоньше текселя: растеризация брала бы её пунктиром или теряла. Каждая вершина сдвигается в
// плоскости карты по своей нормали на полтекселя — тень не уже текселя при любой толщине и любом каскаде. Спрятанный
// экземпляр (масштаб 0) остаётся точкой: нормали у него нет.
@vertex
fn vs_thin(in: VsThinIn) -> VsOut {
    let m = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var out: VsOut;
    out.clip = shadow_clip(m * vec4<f32>(in.pos, 1.0));
    let n = (cascade.view_proj * (m * vec4<f32>(in.normal, 0.0))).xy;
    let len = length(n);
    if (len > 1e-6) {
        out.clip = vec4<f32>(out.clip.xy + n / len * (TEXEL * 0.5) * out.clip.w, out.clip.zw);
    }
    out.uv = in.uv;
    return out;
}

@fragment
fn fs(in: VsOut) {
    if (material.flags.x > 0.5 && textureSample(albedo, albedo_sampler, in.uv).a < 0.39) {
        discard;
    }
}
