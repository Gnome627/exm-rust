// №173: поле следа общее для материалов сцены и прохода теней. Выборки — только у травы.
struct GrassRect { rect: vec4<f32> };
@group(1) @binding(7) var grass_press: texture_2d<f32>;
@group(1) @binding(8) var<uniform> grass_rect: GrassRect;
fn grass_pressure(root: vec3<f32>) -> vec4<f32> {
    let r = grass_rect.rect;
    let p = (root.xz - r.xy) * r.z - 0.5;
    if (r.z == 0.0 || any(p < vec2<f32>(1.0)) || any(p > vec2<f32>(r.w - 2.0))) { return vec4<f32>(0.0); }
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let v = mix(mix(textureLoad(grass_press, i, 0), textureLoad(grass_press, i + vec2<i32>(1, 0), 0), f.x),
                mix(textureLoad(grass_press, i + vec2<i32>(0, 1), 0), textureLoad(grass_press, i + vec2<i32>(1, 1), 0), f.x), f.y);
    // Не приминать траву под мостом, если машина едет выше неё.
    if (v.z < 0.001 || abs(root.y - v.w / max(v.z, 0.001)) > 1.5) { return vec4<f32>(0.0); }
    let edge = min(min(p.x, p.y), min(r.w - p.x, r.w - p.y));
    return v * smoothstep(1.0, 8.0, edge);
}
// №277: верхняя вершина листа берёт наибольшую примятость вдоль листа до его дальнего конца (`span` — смещение в
// мире, из `uv1` вершины, `grasspress::mark_leaves`), шагом не длиннее 0,4 м (клетка следа 0,5 м, край колеи — 0,5 м):
// колея через середину листа гнёт его целиком. Нижние вершины не гнутся — им хватает своей точки.
fn grass_pressure_leaf(root: vec3<f32>, span: vec3<f32>, height: f32) -> vec4<f32> {
    var best = grass_pressure(root);
    let len = length(span.xz);
    if (height <= 0.0 || grass_rect.rect.z == 0.0 || len < 0.01) { return best; }
    let n = min(i32(ceil(len / 0.4)), 16);
    for (var i = 1; i <= n; i++) {
        let s = grass_pressure(root + span * (f32(i) / f32(n)));
        if (s.z > best.z) { best = s; }
    }
    return best;
}
fn grass_bend(world: vec3<f32>, height: f32, x: vec3<f32>, y: vec3<f32>, z: vec3<f32>, pressure: vec4<f32>) -> vec3<f32> {
    let det = x.x * z.z - z.x * x.z;
    if (abs(det) < 0.000001) { return world; }
    let slope = vec2<f32>(x.y * z.z - z.y * x.z, z.y * x.x - x.y * z.x) / det;
    let h = max(height * y.y, 0.0);
    let bend = pressure.xy * (0.95 * h);
    return world + vec3<f32>(bend.x, dot(slope, bend) - 0.85 * h * pressure.z, bend.y);
}
