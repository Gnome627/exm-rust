// Вода: плоские квадраты по тайлам 32x32 на своём уровне. Пока без волн и отражений.
struct WaterParams { clock: vec4<f32>, heights: vec4<f32>, sizes: vec4<f32>, surf: vec4<f32> };
@group(1) @binding(0) var<uniform> w: WaterParams;
@group(1) @binding(1) var big_wave: texture_2d<f32>;
@group(1) @binding(2) var small_wave: texture_2d<f32>;
@group(1) @binding(3) var wave_sampler: sampler;
@group(1) @binding(4) var ground_height: texture_2d<f32>;
@group(1) @binding(5) var planar_reflection: texture_2d<f32>;

fn water_depth(world: vec3<f32>) -> f32 {
    let last = vec2<i32>(textureDimensions(ground_height)) - vec2<i32>(1);
    let uv = clamp(world.xz / 8.0, vec2<f32>(0.0), vec2<f32>(last));
    let cell = vec2<i32>(floor(uv));
    let f = fract(uv);
    let a = textureLoad(ground_height, cell, 0).r;
    let b = textureLoad(ground_height, min(cell + vec2<i32>(1, 0), last), 0).r;
    let c = textureLoad(ground_height, min(cell + vec2<i32>(0, 1), last), 0).r;
    let d = textureLoad(ground_height, min(cell + vec2<i32>(1, 1), last), 0).r;
    return max(0.0, world.y - mix(mix(a, b, f.x), mix(c, d, f.x), f.y));
}

// SSR воды: только подтверждённое пересечение над поверхностью. В общем ssr_trace есть запасной
// цвет за препятствием — на воде он даёт рваные полосы. Здесь промах всегда уходит в небо.
fn water_reflection(p: vec3<f32>, view: vec3<f32>, slope: vec2<f32>) -> vec4<f32> {
    if (g.prev_camera.w < 0.5) { return vec4<f32>(0.0); }
    // Крупное отражение устойчиво; мелкая рябь искажает его UV, а не прыгает между разными объектами.
    let r = reflect(-view, vec3<f32>(0.0, 1.0, 0.0));
    if (r.y <= 0.005) { return vec4<f32>(0.0); }
    let size = vec2<f32>(textureDimensions(ssr_history));
    let reach = min(g.params.w, 1400.0);
    var previous_t = 0.3;
    var previous_gap = -100000.0;
    for (var i = 1; i <= 64; i = i + 1) {
        let u = f32(i) / 64.0;
        let t = 0.3 + reach * u * u;
        let q = p + r * t;
        let screen = ssr_screen(q, size);
        let uv = screen.xy / size;
        if (screen.z <= SSR_NEAR || any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) { break; }
        let depth = textureLoad(ssr_history, vec2<i32>(screen.xy), 0).a;
        let gap = screen.z - depth;
        if (gap >= 0.0 && previous_gap < 0.0 && depth < 30000.0) {
            var lo = previous_t;
            var hi = t;
            for (var j = 0; j < 7; j = j + 1) {
                let mid = (lo + hi) * 0.5;
                let test = ssr_screen(p + r * mid, size);
                let cell = clamp(vec2<i32>(test.xy), vec2<i32>(0), vec2<i32>(size) - vec2<i32>(1));
                let d = textureLoad(ssr_history, cell, 0).a;
                if (test.z >= d) { hi = mid; } else { lo = mid; }
            }
            let hit = p + r * hi;
            let h = ssr_screen(hit, size);
            let hit_uv = h.xy / size;
            let cell = clamp(vec2<i32>(h.xy), vec2<i32>(0), vec2<i32>(size) - vec2<i32>(1));
            let scene_depth = textureLoad(ssr_history, cell, 0).a;
            let error = abs(h.z - scene_depth);
            let thickness = max(0.4, scene_depth * 0.0015);
            if (error < thickness && hit.y > p.y + 0.08) {
                let confidence = ssr_edge(hit_uv) * (1.0 - smoothstep(thickness * 0.25, thickness, error)) * (1.0 - smoothstep(reach * 0.6, reach, hi));
                let distorted = clamp(hit_uv + slope * 0.008, vec2<f32>(0.002), vec2<f32>(0.998));
                let color = textureSampleLevel(ssr_history, lightmap_sampler, distorted, 1.3).rgb;
                return vec4<f32>(color, confidence);
            }
            // Пересечение силуэта без толщины — не отражение.
            return vec4<f32>(0.0);
        }
        previous_gap = gap;
        previous_t = t;
    }
    return vec4<f32>(0.0);
}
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
    // Ход двух карт нормалей — waterTest_ps20.vs/.ps оригинала.
    let t = w.clock.x * 0.25;
    let small_uv = w.sizes.x * (in.world.zx / 50.0 + vec2<f32>(sin(t), -cos(t)) * 0.1);
    let big_uv = w.sizes.y * (in.world.zx / 50.0 + t * w.sizes.zw);
    let ns = textureSample(small_wave, wave_sampler, small_uv).rg * 2.0 - 1.0;
    let nb = textureSample(big_wave, wave_sampler, big_uv).rg * 2.0 - 1.0;
    let depth = water_depth(in.world);
    let close = 1.0 - smoothstep(40.0, 160.0, distance(g.camera.xyz, in.world));
    let detail = textureSample(small_wave, wave_sampler, small_uv * 3.7 + vec2<f32>(t * 0.07, -t * 0.04)).rg * 2.0 - 1.0;
    let original_slope = (ns * w.heights.x - nb * w.heights.y) * 0.25;
    // На мелководье затухают крупные волны; близкая рябь мельче, вдали не мерцает.
    let improved_slope = (original_slope * 0.65 + detail * w.heights.x * 0.035 * close) * smoothstep(0.0, 1.5, depth);
    let slope = select(original_slope, improved_slope, w.clock.y > 0.5);
    let normal = normalize(vec3<f32>(slope.x, 1.0, slope.y));
    let fresnel = 0.02 + 0.98 * pow(1.0 - clamp(dot(view, normal), 0.0, 1.0), 5.0);
    let deep = vec3<f32>(0.10, 0.20, 0.22) * min(vec3<f32>(1.0), g.ambient.rgb + g.diffuse.rgb);
    // Отражение — небо погоды; с SSR (опция «Отражения») — берега, постройки и машины прошлого кадра поверх него.
    let ray = reflect(-view, normal);
    var env = sky_env(ray, in.world);
    if (g.options.z > 1.5) {
        let planar = w.heights.z > 0.5 && abs(in.world.y - w.heights.w) < 0.12;
        if (planar) {
            let clip = g.view_proj * vec4<f32>(in.world, 1.0);
            let uv = vec2<f32>(clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
            // Плавное ограничение искажения у края: отражение сцены продолжается до рамки кадра.
            let edge = smoothstep(0.0, 0.04, min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y)));
            let distorted = clamp(uv + slope * 0.018 * edge, vec2<f32>(0.001), vec2<f32>(0.999));
            env = textureSampleLevel(planar_reflection, wave_sampler, distorted, 0.0).rgb;
        }
        if (!planar) {
            let s = water_reflection(in.world, view, slope);
            env = mix(env, s.rgb, s.a);
        }
    }
    let broadening = select(1.0, 1.0 + distance(g.camera.xyz, in.world) * 0.005, w.clock.y > 0.5);
    let power = max(1.0, w.clock.w / broadening);
    let sun = max(dot(reflect(-normalize(g.sun.xyz), normal), view), 0.0);
    let spec = g.specular.rgb * g.diffuse.rgb * w.clock.z * pow(sun, power);
    let color = mix(deep, env, fresnel) + spec;
    // Улучшенный режим (решение пользователя 29.10.2026): поглощение света толщей воды.
    // Ближнее дно видно сквозь воду, глубокие участки становятся непрозрачными; под косым углом — отражение.
    let path = depth / max(0.15, view.y);
    let absorption = 1.0 - exp(-path * 0.16);
    let alpha = select(mix(0.65, 0.98, fresnel), mix(absorption, 1.0, fresnel) * smoothstep(0.0, 0.12, depth), w.clock.y > 0.5);
    return vec4<f32>(apply_fog(color, in.world), alpha);
}
