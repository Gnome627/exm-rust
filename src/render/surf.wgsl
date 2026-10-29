// Полосы прибоя: ReBuildShoresVb, DrawShoresLayer и surf.fx оригинала.
struct WaterParams { clock: vec4<f32>, heights: vec4<f32>, sizes: vec4<f32>, surf: vec4<f32> };
@group(1) @binding(0) var<uniform> w: WaterParams;
@group(1) @binding(1) var foam_tex: texture_2d<f32>;
@group(1) @binding(2) var unused_tex: texture_2d<f32>;
@group(1) @binding(3) var foam_sampler: sampler;
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) edge: f32 };
@vertex fn vs(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) along: f32) -> VsOut {
    var o: VsOut;
    o.world = pos + vec3<f32>(0.0, 0.025, 0.0);
    o.clip = g.view_proj * vec4<f32>(o.world, 1.0);
    // Решение пользователя 29.10.2026: в улучшенном режиме пена вдвое мельче,
    // полоса вдвое уже. Сохраняем её береговой край и исходный режим retruxx.
    let edge = select(uv.y, (uv.y - 0.5) * 2.0, w.clock.y > 0.5);
    // Вдоль улучшенного берега повторяем только U явно; поперёк берега —
    // строго clamp, как в Landscape::Load, без возвращающихся копий волн.
    o.uv = vec2<f32>(select(uv.x, along / 6.0, w.clock.y > 0.5), w.surf.x * (edge + w.surf.y));
    o.edge = edge;
    return o;
}
@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
    if (in.edge < 0.0) { discard; }
    let uv = vec2<f32>(select(in.uv.x, 1.0 - abs(1.0 - (in.uv.x - 2.0 * floor(in.uv.x / 2.0))), w.clock.y > 0.5), in.uv.y);
    let tex = textureSample(foam_tex, foam_sampler, uv);
    let edge = select(in.edge, smoothstep(0.0, 0.8, in.edge), w.clock.y > 0.5);
    let light = min(vec3<f32>(1.0), g.ambient.rgb + g.diffuse.rgb * max(0.0, g.sun.y));
    return vec4<f32>(apply_fog(tex.rgb * light, in.world), tex.a * edge * w.surf.z);
}
