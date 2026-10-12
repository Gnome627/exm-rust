// Модели .gam в позе покоя, с инстансингом. Тем же шейдером рисуются дороги и трава:
// их геометрия красится лайтмапом ландшафта, а не солнцем.
struct Material {
    diffuse: vec4<f32>,
    // x — альфа-тест, y — без освещения (деревья), z — умножать на цвет вершины,
    // w — цвет от земли (дороги, трава)
    flags: vec4<f32>,
    // x — дальность прорисовки (0 — без ограничения),
    // y — краска с деталями (машины): цвет = детали поверх краски, свет * затенение
    extra: vec4<f32>,
};
@group(1) @binding(0) var albedo: texture_2d<f32>;
@group(1) @binding(1) var albedo_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;
@group(1) @binding(3) var detail: texture_2d<f32>;
@group(1) @binding(4) var surface: texture_2d<f32>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

@vertex
fn vs(in: VsIn) -> VsOut {
    let m = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let world = m * vec4<f32>(in.pos, 1.0);
    var out: VsOut;
    out.clip = g.view_proj * world;
    // Дальше своей дальности экземпляр целиком выбрасывается за экран.
    if (material.extra.x > 0.0 && distance(in.m3.xyz, g.camera.xyz) > material.extra.x) {
        out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    }
    out.world = world.xyz;
    out.normal = (m * vec4<f32>(in.normal, 0.0)).xyz;
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var tex = textureSample(albedo, albedo_sampler, in.uv);
    let mask = textureSample(detail, albedo_sampler, in.uv);
    let params = textureSample(surface, albedo_sampler, in.uv);
    let ground = ground_light(in.world);
    var occlusion = 1.0;
    if (material.extra.y > 0.5) {
        // Шейдер Skinned: краска видна там, где её пускает альфа карты деталей.
        tex = vec4<f32>(mix(mask.rgb, tex.rgb, mask.a), 1.0);
        occlusion = params.b;
    }
    // Порог альфа-теста оригинала: AlphaRef = 100 из 255.
    var threshold = 0.39;
    if (material.extra.x > 0.0) {
        // К границе дальности кустики редеют, а не обрываются стеной.
        let d = distance(in.world, g.camera.xyz) / material.extra.x;
        threshold = mix(0.39, 1.01, smoothstep(0.7, 1.0, d));
    }
    if (material.flags.x > 0.5 && tex.a < threshold) {
        discard;
    }
    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    // Точка выборки тени отодвинута по нормали, чтобы поверхность не затеняла саму себя.
    let visibility = sun_visibility(in.world + n * 0.12);
    var light = shade(visibility);
    if (material.flags.w > 0.5) {
        // Полотно полупрозрачное и приподнято над рельефом. Чтобы сквозь него не была видна
        // вторая, сдвинутая тень на земле, тень берётся в точке земли, которую этот пиксель
        // закрывает: по лучу взгляда вниз на высоту подъёма (она в альфе цвета вершины).
        let ray = normalize(in.world - g.camera.xyz);
        let under = in.world + ray * min(in.color.a * 2.0 / max(-ray.y, 0.02), 12.0);
        light = ground * shade(sun_visibility(under));
    } else if (material.flags.y < 0.5) {
        light = clamp(g.ambient.rgb + g.diffuse.rgb * max(dot(n, g.sun.xyz), 0.0) * visibility, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    var color = tex.rgb * light * occlusion;
    if (material.flags.z > 0.5) {
        color = color * in.color.rgb;
    }
    return vec4<f32>(apply_fog(color, in.world), tex.a);
}
