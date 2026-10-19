// Частицы: `ps_light.fx` / `ps_dust.fx` и варианты без тумана. Цвет вершины — D3DCOLOR (байты B, G, R, A).
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var tex_sampler: sampler;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) bgra: vec4<f32>, @location(2) uv: vec2<f32>, @location(3) shader: f32) -> Out {
    var o: Out;
    o.pos = g.view_proj * vec4<f32>(pos, 1.0);
    o.uv = uv;
    var c = bgra.zyxw;
    let kind = i32(shader + 0.5);
    // Пыль (0, 2): цвет × (рассеянный × освещённость сверху + окружение), прозрачность — своя.
    if (kind == 0 || kind == 2) {
        let lit = g.diffuse.rgb * clamp(dot(vec3<f32>(0.0, 1.0, 0.0), g.sun.xyz), 0.0, 1.0) + g.ambient.rgb;
        c = vec4<f32>(c.rgb * lit, c.a);
    }
    // Туман (`VertexFog`): весь цвет к нулю от начала до конца тумана по глубине вдоль взгляда.
    if (kind == 0 || kind == 1) {
        let depth = dot(pos - g.camera.xyz, g.forward.xyz);
        let fog = clamp((g.params.w - depth) / max(g.params.w - g.params.z, 0.001), 0.0, 1.0);
        c = c * fog;
    }
    o.color = c;
    return o;
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    return textureSample(tex, tex_sampler, i.uv) * i.color;
}

// `BM_ALPHA` с альфа-тестом `SetAlphaTest(1)`: `ALPHAREF` 1, `GREATEREQUAL` — не рисуется альфа, округлённая до 0 из 255.
@fragment
fn fs_alpha(i: Out) -> @location(0) vec4<f32> {
    let c = textureSample(tex, tex_sampler, i.uv) * i.color;
    if (c.a < 0.5 / 255.0) {
        discard;
    }
    return c;
}
