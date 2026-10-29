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
    o.uv = vec2<f32>(select(uv.x, along / 12.0, w.clock.y > 0.5), w.surf.x * (uv.y + w.surf.y));
    o.edge = uv.y;
    return o;
}
@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let tex = textureSample(foam_tex, foam_sampler, in.uv);
    let edge = select(in.edge, smoothstep(0.0, 0.8, in.edge) * (0.75 + 0.25 * sin(w.clock.x * 1.2 + in.uv.x)), w.clock.y > 0.5);
    let light = min(vec3<f32>(1.0), g.ambient.rgb + g.diffuse.rgb * max(0.0, g.sun.y));
    return vec4<f32>(apply_fog(tex.rgb * light, in.world), tex.a * edge * w.surf.z);
}
