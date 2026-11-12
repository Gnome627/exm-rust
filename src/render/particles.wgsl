// Частицы: `ps_light.fx` / `ps_dust.fx` и варианты без тумана. Цвет вершины — D3DCOLOR (байты B, G, R, A).
// Вид 4 — следы колёс (`WheelTraceMgr::Render`): текстура × цвет вершины × 2 (`TS_MODULATE2X`), прозрачность —
// произведение, туман (`PushFog`) — к цвету тумана.
// Вид 7 — декали на машинах (`decals.vs`/`decals.ps`): текстура как есть (цвет вершины белый), без света, туман — к цвету
// тумана.
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var tex_sampler: sampler;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) @interpolate(flat) kind: i32,
    // Радиус гашения у камеры, м (`particles::NEAR_FADE_STEP`, №249); 0 — не гаснет.
    @location(4) @interpolate(flat) near: f32,
};

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) bgra: vec4<f32>, @location(2) uv: vec2<f32>, @location(3) shader: f32) -> Out {
    var o: Out;
    o.pos = g.view_proj * vec4<f32>(pos, 1.0);
    o.uv = uv;
    o.world = pos;
    var c = bgra.zyxw;
    let packed = i32(shader + 0.5);
    let kind = packed % 8;
    o.kind = kind;
    o.near = f32(packed / 8) * 0.1;
    if (kind == 4) {
        c = vec4<f32>(c.rgb * 2.0, c.a);
    }
    // Пыль (0, 2): цвет × (рассеянный × освещённость сверху + окружение), прозрачность — своя.
    if (kind == 0 || kind == 2 || kind == 6) {
        let lit = g.diffuse.rgb * clamp(dot(vec3<f32>(0.0, 1.0, 0.0), g.sun.xyz), 0.0, 1.0) + g.ambient.rgb;
        c = vec4<f32>(c.rgb * lit, c.a);
    }
    // Туман (`VertexFog`): весь цвет к нулю от начала до конца тумана по глубине вдоль взгляда.
    if (kind == 0 || kind == 1 || kind == 5 || kind == 6) {
        let depth = dot(pos - g.camera.xyz, g.forward.xyz);
        var fog = clamp((g.params.w - depth) / max(g.params.w - g.params.z, 0.001), 0.0, 1.0);
        // Блик фары или фонаря (`particles::LENS_SHADER`, issue #16): туман мягче — дальняя фара видна ярко почти до
        // конца тумана и гаснет у края вместе с машиной.
        if (kind == 5) {
            fog = pow(fog, 0.3);
        }
        c = c * fog;
    }
    o.color = c;
    return o;
}

// Пятно на земле (`particles::LAND_SHADER`) вне своего квадрата текстуры — прозрачно.
fn outside_land(i: Out) -> bool {
    return i.kind == 6 && (any(i.uv < vec2<f32>(0.0)) || any(i.uv > vec2<f32>(1.0)));
}

// Гашение у камеры: от половины радиуса до нуля (`particles::NEAR_FADE_STEP`) — по точке, а не по вершине: лента
// длинная, и её край у камеры — посреди треугольника.
fn near_fade(i: Out) -> f32 {
    if (i.near <= 0.0) {
        return 1.0;
    }
    let half = i.near * 0.5;
    return clamp((distance(i.world, g.camera.xyz) - half) / half, 0.0, 1.0);
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    let c = textureSample(tex, tex_sampler, i.uv) * i.color;
    if (outside_land(i)) {
        return vec4<f32>(0.0);
    }
    return c * near_fade(i);
}

// `BM_ALPHA` с альфа-тестом `SetAlphaTest(1)`: `ALPHAREF` 1, `GREATEREQUAL` — не рисуется альфа, округлённая до 0 из 255.
@fragment
fn fs_alpha(i: Out) -> @location(0) vec4<f32> {
    var c = textureSample(tex, tex_sampler, i.uv) * i.color;
    c = vec4<f32>(c.rgb, c.a * near_fade(i));
    if (c.a < 0.5 / 255.0 || outside_land(i)) {
        discard;
    }
    if (i.kind == 4 || i.kind == 7) {
        c = vec4<f32>(apply_fog(c.rgb, i.world), c.a);
    }
    return c;
}
