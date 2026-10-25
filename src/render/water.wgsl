// Вода: плоские квадраты по тайлам 32x32 на своём уровне. Пока без волн и отражений.
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs(@location(0) pos: vec3<f32>) -> VsOut {
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(pos, 1.0);
    out.world = pos;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let view = normalize(g.camera.xyz - in.world);
    // Чем положе взгляд, тем сильнее вода отражает небо.
    let fresnel = pow(1.0 - clamp(view.y, 0.0, 1.0), 3.0);
    let deep = vec3<f32>(0.10, 0.20, 0.22);
    // Отражение — небо погоды; с SSR (опция «Отражения») — берега, постройки и машины прошлого кадра поверх него.
    var env = g.sky.rgb;
    if (g.options.z > 1.5) {
        let s = ssr_trace(in.world, reflect(-view, vec3<f32>(0.0, 1.0, 0.0)));
        env = mix(env, s.rgb, s.a);
    }
    let color = mix(deep, env, fresnel);
    return vec4<f32>(apply_fog(color, in.world), mix(0.65, 0.95, fresnel));
}
