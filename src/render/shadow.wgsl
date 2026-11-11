// Проход теней: глубина сцены со стороны солнца в один каскад. У вырезных материалов
// (листва, заборы) прозрачные точки тени не отбрасывают.
struct Cascade {
    view_proj: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> cascade: Cascade;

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
    let m = mat4x4<f32>(vec4<f32>(in.m0.xyz, 0.0), in.m1, in.m2, in.m3);
    var out: VsOut;
    out.clip = cascade.view_proj * (m * vec4<f32>(in.pos, 1.0));
    out.uv = in.uv;
    return out;
}

@fragment
fn fs(in: VsOut) {
    if (material.flags.x > 0.5 && textureSample(albedo, albedo_sampler, in.uv).a < 0.39) {
        discard;
    }
}
