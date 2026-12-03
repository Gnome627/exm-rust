@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depth: DEPTH_TYPE;
@group(0) @binding(2) var vehicles: texture_2d<f32>;
@group(0) @binding(3) var lin: sampler;

struct Params {
    travel: vec4<f32>,
    depth_scale: f32,
    max_radius: f32,
};
@group(0) @binding(4) var<uniform> p: Params;
override KEEP_MSAA: bool = false;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn view_depth(d: f32) -> f32 {
    // Camera::view_proj: ближняя плоскость в метре, clip.w — глубина вдоль взгляда.
    return 1.0 / (1.0 - d * p.depth_scale);
}

fn unchanged(px: vec2<i32>) -> vec4<f32> {
    if (KEEP_MSAA) {
        discard;
    }
    return textureLoad(scene, px, 0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(pos.xy);
    let d = textureLoad(depth, px, 0);
    if (d >= 1.0 || textureLoad(vehicles, px, 0).r > 0.0) {
        return unchanged(px);
    }
    let z = view_depth(d);
    let distance_fade = 1.0 - smoothstep(12.0, 48.0, z);
    if (distance_fade <= 0.0) {
        return unchanged(px);
    }
    let size = vec2<f32>(textureDimensions(scene));
    let uv = pos.xy / size;
    let ndc = (uv * 2.0 - 1.0) * vec2<f32>(1.0, -1.0);
    // Сдвигаем точку в clip-пространстве только на поступательное движение машины
    // за время выдержки. Матрица камеры одна и та же для обоих концов отрезка.
    let delta = (p.travel.xy - ndc * p.travel.w) / max(z + p.travel.w, 0.5);
    var offset = delta * vec2<f32>(0.5, -0.5) * size;
    offset *= min(1.0, p.max_radius / max(length(offset), 1e-4)) * distance_fade;
    if (dot(offset, offset) < 0.25) {
        return unchanged(px);
    }
    let center = textureLoad(scene, px, 0);
    var sum = center * 1.25;
    var weight = 1.25;
    for (var i = -3; i <= 3; i++) {
        if (i == 0) {
            continue;
        }
        let tap = pos.xy + offset * (f32(i) / 3.0);
        if (any(tap < vec2<f32>(0.5)) || any(tap > size - 0.5)) {
            continue;
        }
        let tap_uv = tap / size;
        // Проверяем все тексели билинейной выборки: даже край MSAA не должен
        // протянуть цвет кузова на дорогу.
        if (any(textureGather(0, vehicles, lin, tap_uv) > vec4<f32>(0.0))) {
            continue;
        }
        let tap_d = textureLoad(depth, vec2<i32>(tap), 0);
        if (tap_d >= 1.0 || abs(view_depth(tap_d) - z) > max(0.75, 0.12 * z)) {
            continue;
        }
        let w = 1.0 - 0.2 * f32(abs(i));
        sum += textureSampleLevel(scene, lin, tap_uv, 0.0) * w;
        weight += w;
    }
    return sum / weight;
}
