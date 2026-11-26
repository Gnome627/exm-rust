// Трассировка отражений (№209, `raytrace.rs`): свойства треугольников меша для точки попадания луча — нормаль грани и
// цвет текстуры у середины треугольника. Для альфа-теста сохраняем UV вершин, чтобы луч мог прочитать текстуру в точке попадания.
struct Params {
    // Треугольников; вершина — сколько f32; начало uv в вершине (`NO_UV` — нет); первый треугольник в `tris`;
    // индексы 32-битные (1) или 16-битные (0); начало UV (NO_UV — нет); мип выборки цвета; шейдер Skinned
    // (1): краска диффуза под картой деталей `detail`, как в `model.wgsl` (№229).
    count: u32,
    stride: u32,
    uv: u32,
    base: u32,
    index32: u32,
    cutout_base: u32,
    lod: f32,
    skinned: u32,
};
const NO_UV: u32 = 0xFFFFFFFFu;

struct TriangleUv {
    a: vec2<f32>,
    b: vec2<f32>,
    c: vec2<f32>,
};

@group(0) @binding(0) var<storage, read> vertices: array<f32>;
@group(0) @binding(1) var<storage, read> indices: array<u32>;
@group(0) @binding(2) var tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var<storage, read_write> tris: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> cutout_uvs: array<TriangleUv>;
@group(0) @binding(6) var<uniform> params: Params;
@group(0) @binding(7) var detail: texture_2d<f32>;

fn index_at(i: u32) -> u32 {
    if (params.index32 != 0u) {
        return indices[i];
    }
    let w = indices[i >> 1u];
    return select(w & 0xFFFFu, w >> 16u, (i & 1u) == 1u);
}

fn pos(v: u32) -> vec3<f32> {
    let o = v * params.stride;
    return vec3<f32>(vertices[o], vertices[o + 1u], vertices[o + 2u]);
}

fn uv(v: u32) -> vec2<f32> {
    let o = v * params.stride + params.uv;
    return vec2<f32>(vertices[o], vertices[o + 1u]);
}

fn oct_encode(n: vec3<f32>) -> u32 {
    var p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    if (n.z < 0.0) {
        let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
        p = (1.0 - abs(p.yx)) * s;
    }
    return pack2x16snorm(p);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let t = id.x + id.y * 65535u * 64u;
    if (t >= params.count) {
        return;
    }
    let ia = index_at(t * 3u);
    let ib = index_at(t * 3u + 1u);
    let ic = index_at(t * 3u + 2u);
    let a = pos(ia);
    let b = pos(ib);
    let c = pos(ic);
    let cr = cross(b - a, c - a);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), normalize(cr), dot(cr, cr) > 1.0e-20);
    var color = vec4<f32>(0.6, 0.6, 0.6, 1.0);
    if (params.uv != NO_UV) {
        let m = (uv(ia) + uv(ib) + uv(ic)) / 3.0;
        color = textureSampleLevel(tex, samp, m, params.lod);
        if (params.skinned != 0u) {
            let mask = textureSampleLevel(detail, samp, m, params.lod);
            color = vec4<f32>(mix(mask.rgb, color.rgb, mask.a), 1.0);
        }
    }
    tris[params.base + t] = vec2<u32>(oct_encode(n), pack4x8unorm(color));
    if (params.cutout_base != NO_UV) {
        cutout_uvs[params.cutout_base + t] = TriangleUv(uv(ia), uv(ib), uv(ic));
    }
}

@group(0) @binding(8) var<storage, read_write> cutouts: array<u32>;

@compute @workgroup_size(8, 8)
fn copy_cutout(@builtin(global_invocation_id) id: vec3<u32>) {
    // Этот проход получает номер копии в count и её размер в lod.
    let tile = u32(params.lod) + 2u;
    if (any(id.xy >= vec2<u32>(tile))) {
        return;
    }
    // Рамка шириной в тексель сохраняет фильтрацию у края исходной текстуры, включая повтор UV.
    let uv = (vec2<f32>(id.xy) - 0.5) / params.lod;
    let dim = vec2<f32>(textureDimensions(tex));
    let lod = max(0.0, log2(max(dim.x, dim.y) / params.lod));
    let index = params.count * tile * tile + id.y * tile + id.x;
    cutouts[index] = pack4x8unorm(textureSampleLevel(tex, samp, uv, lod));
}
