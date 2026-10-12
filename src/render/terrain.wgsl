// Ландшафт: серый тайл даёт рисунок, лайтмап — весь цвет (tile * lightmap * 2, как в
// landscapesp_ps11.ps). Соседние тайлы смешиваются билинейно по центрам ячеек.
@group(1) @binding(0) var tile_index: texture_2d<u32>;
@group(1) @binding(1) var tiles: texture_2d_array<f32>;
@group(1) @binding(2) var tile_sampler: sampler;

const TILE: f32 = 32.0;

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

fn layer(cell: vec2<i32>) -> i32 {
    let side = i32(g.params.y);
    let c = clamp(cell, vec2<i32>(0), vec2<i32>(side - 1));
    return i32(textureLoad(tile_index, c, 0).r);
}

// Цвет земли без тени в точке мира.
fn ground_color(world: vec3<f32>) -> vec3<f32> {
    let p = world.xz / TILE - 0.5;
    let base = vec2<i32>(floor(p));
    let f = fract(p);
    let uv = world.xz / TILE;
    let t00 = textureSample(tiles, tile_sampler, uv, layer(base)).rgb;
    let t10 = textureSample(tiles, tile_sampler, uv, layer(base + vec2<i32>(1, 0))).rgb;
    let t01 = textureSample(tiles, tile_sampler, uv, layer(base + vec2<i32>(0, 1))).rgb;
    let t11 = textureSample(tiles, tile_sampler, uv, layer(base + vec2<i32>(1, 1))).rgb;
    let tile = mix(mix(t00, t10, f.x), mix(t01, t11, f.x), f.y);
    return tile * ground_light(world);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(apply_fog(ground_color(in.world) * shade(sun_visibility(in.world)), in.world), 1.0);
}

// Подложка дороги. Полотно полупрозрачное и приподнято над рельефом, и тень, упавшая на землю
// под ним, была бы видна сквозь него второй, сдвинутой. Поэтому перед полотном его же
// геометрией рисуется земля заново: цвет — той точки земли, которую пиксель закрывает (по лучу
// взгляда вниз на высоту подъёма из альфы цвета вершины), а тень — как на поверхности дороги.
struct RoadIn {
    @location(0) pos: vec3<f32>,
    @location(3) color: vec4<f32>,
};

struct RoadOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) lift: f32,
};

@vertex
fn vs_road(in: RoadIn) -> RoadOut {
    var out: RoadOut;
    out.clip = g.view_proj * vec4<f32>(in.pos, 1.0);
    out.world = in.pos;
    out.lift = in.color.a * 2.0;
    return out;
}

@fragment
fn fs_road(in: RoadOut) -> @location(0) vec4<f32> {
    let ray = normalize(in.world - g.camera.xyz);
    let under = in.world + ray * min(in.lift / max(-ray.y, 0.02), 12.0);
    return vec4<f32>(apply_fog(ground_color(under) * shade(sun_visibility(in.world)), in.world), 1.0);
}
