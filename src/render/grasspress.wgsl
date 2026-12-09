// №173: поле следа общее для материалов сцены и прохода теней. Выборки — только у травы.
// №300: кольцевая текстура `PRESS_SIDE`² клеток по `PRESS_CELL` м (`grasspress.rs`): клетка мира — в тексель по
// остатку, метка в `a` — её квадрат; в текселе касание как есть, затухание по часам `rect.x` — здесь.
// `rect.y` — след есть (иначе не читать). Числа — как в `grasspress.rs`.
const PRESS_CELL: f32 = 0.5;
const PRESS_SIDE: i32 = 1024;
const PRESS_HOLD: f32 = 0.6;
const PRESS_RECOVER: f32 = 8.0;
struct GrassRect {
    rect: vec4<f32>,
    // Нижний и верхний углы следа в мировых XZ.
    bounds: vec4<f32>,
};
@group(1) @binding(7) var grass_press: texture_2d<u32>;
@group(1) @binding(8) var<uniform> grass_rect: GrassRect;
// Клетка следа: (направление × сила, сила, высота земли × сила), как прежнее поле до №300.
fn press_texel(c: vec2<i32>) -> vec4<f32> {
    let t = ((c % PRESS_SIDE) + PRESS_SIDE) % PRESS_SIDE;
    let q = (c - t) / PRESS_SIDE;
    let v = textureLoad(grass_press, t, 0);
    if (v.a != ((u32(q.x) & 0xFFFFu) | ((u32(q.y) & 0xFFFFu) << 16u))) { return vec4<f32>(0.0); }
    let k = clamp((grass_rect.rect.x - bitcast<f32>(v.g) - PRESS_HOLD) / PRESS_RECOVER, 0.0, 1.0);
    let fade = 1.0 - k * k * (3.0 - 2.0 * k);
    let direction = unpack2x16snorm(v.r);
    let a = length(direction) * fade;
    return vec4<f32>(direction * fade, a, bitcast<f32>(v.b) * a);
}
fn grass_pressure(root: vec3<f32>) -> vec4<f32> {
    let p = root.xz / PRESS_CELL - 0.5;
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let v = mix(mix(press_texel(i), press_texel(i + vec2<i32>(1, 0)), f.x),
                mix(press_texel(i + vec2<i32>(0, 1)), press_texel(i + vec2<i32>(1, 1)), f.x), f.y);
    // Не приминать траву под мостом, если машина едет выше неё.
    if (v.z < 0.001 || abs(root.y - v.w / max(v.z, 0.001)) > 1.5) { return vec4<f32>(0.0); }
    return v;
}
// №277: верхняя вершина листа берёт наибольшую примятость вдоль листа до его дальнего конца (`span` — смещение в
// мире, из `uv1` вершины, `grasspress::mark_leaves`), шагом не длиннее 0,4 м (клетка следа 0,5 м, край колеи — 0,5 м):
// колея через середину листа гнёт его целиком. Нижние вершины не гнутся — им хватает своей точки.
fn grass_pressure_leaf(root: vec3<f32>, span: vec3<f32>, height: f32) -> vec4<f32> {
    let end = root.xz + span.xz;
    if (grass_rect.rect.y == 0.0 ||
        any(max(root.xz, end) < grass_rect.bounds.xy) ||
        any(min(root.xz, end) > grass_rect.bounds.zw)) {
        return vec4<f32>(0.0);
    }
    var best = grass_pressure(root);
    let len = length(span.xz);
    if (height <= 0.0 || len < 0.01) { return best; }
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
