// Купол неба: параболоид вокруг камеры с облаками. Цвет — текстура * цвет неба * 2, к краю
// купол растворяется в цвете тумана, которым залит фон (как в WeatherManager оригинала).
@group(1) @binding(0) var clouds: texture_2d<f32>;
@group(1) @binding(1) var clouds_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
};

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) alpha: f32) -> VsOut {
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(pos + g.camera.xyz, 1.0);
    // Небо всегда позади всего остального.
    out.clip.z = out.clip.w;
    // Облака плывут (`m_cloudsOffset` в первом наборе координат).
    out.uv = uv + vec2<f32>(g.weather.x);
    out.alpha = alpha;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let tex = textureSample(clouds, clouds_sampler, in.uv).rgb;
    return vec4<f32>(tex * g.sky.rgb * 2.0, in.alpha);
}

// Звёзды ночью — поверх облаков, по неподвижным координатам, цвет текстуры как есть.
@vertex
fn vs_stars(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) alpha: f32) -> VsOut {
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(pos + g.camera.xyz, 1.0);
    out.clip.z = out.clip.w;
    out.uv = uv;
    out.alpha = alpha;
    return out;
}

@fragment
fn fs_stars(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSample(clouds, clouds_sampler, in.uv).rgb, in.alpha);
}
