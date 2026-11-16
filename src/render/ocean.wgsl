// Волны воды «Ультра» спектром (№264, `ocean.rs`): три каскада 128², обратное БПФ в общей памяти группы, живая пена.
const N: u32 = 128u;
const STAGES: u32 = 7u;
const PI: f32 = 3.14159265;
const GRAVITY: f32 = 9.81;

struct Ocean {
    // x — время воды, с; y — шаг с прошлого кадра, с; z — ход гребней λ; w — уровень спектра B.
    time: vec4<f32>,
    // xy — куда дует ветер (x, z мира); z — волновое число пика; w — капиллярное (выше ряби нет).
    wind: vec4<f32>,
    // Стороны каскадов, м.
    sizes: vec4<f32>,
    // x, y — границы полос каскадов по волновому числу; z, w — полоса, где волна перестаёт двигать сетку.
    bands: vec4<f32>,
    // x — порог сжатия для пены, y — его разброс σ, z — время жизни пены, с.
    foam: vec4<f32>,
};
@group(0) @binding(0) var<uniform> o: Ocean;
// Спектр, затем поле: на точку два vec4 — четыре комплексных числа (пары вещественных полей).
@group(0) @binding(1) var<storage, read_write> spec: array<vec4<f32>>;
// Пена каскада 0 между кадрами.
@group(0) @binding(2) var<storage, read_write> foam: array<f32>;
// Итог (`ocean.rs`): ход (Dx, h, Dz), наклоны (hx, hz, hx², hz²), производные хода (Dxx, Dzz, Dxz, пена).
@group(0) @binding(3) var out_disp: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(4) var out_slope: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(5) var out_jac: texture_storage_2d_array<rgba16float, write>;
// Мипы наклонов и производных хода: уровень-источник и уровень-приёмник (ходу мипы не нужны — его берут с уровня 0).
@group(0) @binding(6) var down_slope: texture_2d_array<f32>;
@group(0) @binding(7) var up_slope: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(9) var down_jac: texture_2d_array<f32>;
@group(0) @binding(10) var up_jac: texture_storage_2d_array<rgba16float, write>;
// Начальные амплитуды h0(k), h0(−k): зависят только от ветра — считаются при его смене (`init`), не каждый кадр.
@group(0) @binding(8) var<storage, read_write> start: array<vec4<f32>>;

fn at(c: u32, y: u32, x: u32) -> u32 {
    return ((c * N + y) * N + x) * 2u;
}

fn cmul(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

// Умножение на i.
fn mul_i(a: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(-a.y, a.x);
}

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

// Начальная амплитуда волны с номером `n` каскада `c` (Тессендорф): гауссово комплексное число × √(Ψ)·Δk/2.
// Ψ(k) = B·k⁻⁴·e^(−1,25·(kp/k)²)·D(θ), D = (2/π)·cos² по ветру — у каждой полосы свои волновые числа.
fn amplitude(n: vec2<i32>, c: u32) -> vec2<f32> {
    let dk = 2.0 * PI / o.sizes[c];
    let k = vec2<f32>(n) * dk;
    let kl = length(k);
    let lo = select(select(o.bands.y, o.bands.x, c == 1u), 0.0, c == 0u);
    let hi = select(select(o.wind.w, o.bands.y, c == 1u), o.bands.x, c == 0u);
    let along = dot(k, o.wind.xy) / max(kl, 1.0e-6);
    if (kl < lo || kl >= hi || kl <= 0.0 || along <= 0.0) {
        return vec2<f32>(0.0);
    }
    let psi = o.time.w * pow(kl, -4.0) * exp(-1.25 * (o.wind.z / kl) * (o.wind.z / kl)) * (2.0 / PI) * along * along;
    // Бокс — Мюллер по хешу номера: одна и та же волна в каждом кадре.
    let seed = pcg(u32(n.x + 512) + pcg(u32(n.y + 512) + pcg(c)));
    let u1 = max(f32(pcg(seed) & 0xffffffu) / 16777216.0, 1.0e-7);
    let u2 = f32(pcg(seed + 1u) & 0xffffffu) / 16777216.0;
    let g = sqrt(-2.0 * log(u1)) * vec2<f32>(cos(2.0 * PI * u2), sin(2.0 * PI * u2));
    return g * sqrt(psi) * dk * 0.5;
}

@compute @workgroup_size(16, 16, 1)
fn init(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = vec2<i32>(id.xy) - vec2<i32>(i32(N / 2u));
    let minus = amplitude(-n, id.z);
    start[at(id.z, id.y, id.x) / 2u] = vec4<f32>(amplitude(n, id.z), minus.x, -minus.y);
}

@compute @workgroup_size(16, 16, 1)
fn spectrum(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = id.z;
    let n = vec2<i32>(id.xy) - vec2<i32>(i32(N / 2u));
    let k = vec2<f32>(n) * 2.0 * PI / o.sizes[c];
    let kl = max(length(k), 1.0e-6);
    let w = sqrt(GRAVITY * kl) * o.time.x;
    let e = vec2<f32>(cos(w), sin(w));
    let a = start[at(c, id.y, id.x) / 2u];
    let h = cmul(a.xy, e) + cmul(a.zw, vec2<f32>(e.x, -e.y));
    let l = o.time.z;
    // Ход к гребню (+i·k̂·h): гребни сжаты, впадины растянуты; производные хода — для нормали и пены.
    let dx = mul_i(h) * (k.x / kl) * l;
    let dz = mul_i(h) * (k.y / kl) * l;
    let hx = mul_i(h) * k.x;
    let hz = mul_i(h) * k.y;
    let dxx = -h * (k.x * k.x / kl) * l;
    let dzz = -h * (k.y * k.y / kl) * l;
    let dxz = -h * (k.x * k.y / kl) * l;
    // Сетку воды (шаг 4 м) двигают только волны длиннее 16 м каскада 0.
    let geo = select(0.0, 1.0 - smoothstep(o.bands.z, o.bands.w, kl), c == 0u);
    // Два вещественных поля a, b — одно комплексное a + i·b.
    let i = at(c, id.y, id.x);
    spec[i] = vec4<f32>(dx * geo + mul_i(h * geo), dz * geo + mul_i(hx));
    spec[i + 1u] = vec4<f32>(hz + mul_i(dxx), dzz + mul_i(dxz));
}

var<workgroup> line: array<vec4<f32>, 256>;

fn cmul4(w: vec2<f32>, v: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(cmul(w, v.xy), cmul(w, v.zw));
}

// Обратное БПФ строки или столбца из 128 точек по месту: поток `t` — одна бабочка ступени (пары не пересекаются,
// барьер — один на ступень). Вход уже переставлен по обращённым битам.
fn fft(t: u32) {
    for (var s = 1u; s <= STAGES; s = s + 1u) {
        let half = 1u << (s - 1u);
        let j = t & (half - 1u);
        let even = (t >> (s - 1u)) * (half * 2u) + j;
        let odd = even + half;
        let a = PI * f32(j) / f32(half);
        let w = vec2<f32>(cos(a), sin(a));
        let e0 = line[even * 2u];
        let e1 = line[even * 2u + 1u];
        let o0 = cmul4(w, line[odd * 2u]);
        let o1 = cmul4(w, line[odd * 2u + 1u]);
        line[even * 2u] = e0 + o0;
        line[even * 2u + 1u] = e1 + o1;
        line[odd * 2u] = e0 - o0;
        line[odd * 2u + 1u] = e1 - o1;
        workgroupBarrier();
    }
}

fn reversed(x: u32) -> u32 {
    return reverseBits(x) >> (32u - STAGES);
}

// Строки: группа (строка, каскад); столбцы — то же по столбцу. Поток грузит и пишет по две точки.
@compute @workgroup_size(64, 1, 1)
fn rows(@builtin(local_invocation_id) l: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    for (var k = 0u; k < 2u; k = k + 1u) {
        let x = l.x + k * 64u;
        let src_i = at(g.y, g.x, reversed(x));
        line[x * 2u] = spec[src_i];
        line[x * 2u + 1u] = spec[src_i + 1u];
    }
    workgroupBarrier();
    fft(l.x);
    for (var k = 0u; k < 2u; k = k + 1u) {
        let x = l.x + k * 64u;
        let to = at(g.y, g.x, x);
        spec[to] = line[x * 2u];
        spec[to + 1u] = line[x * 2u + 1u];
    }
}

@compute @workgroup_size(64, 1, 1)
fn cols(@builtin(local_invocation_id) l: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    for (var k = 0u; k < 2u; k = k + 1u) {
        let y = l.x + k * 64u;
        let src_i = at(g.y, reversed(y), g.x);
        line[y * 2u] = spec[src_i];
        line[y * 2u + 1u] = spec[src_i + 1u];
    }
    workgroupBarrier();
    fft(l.x);
    for (var k = 0u; k < 2u; k = k + 1u) {
        let y = l.x + k * 64u;
        let to = at(g.y, y, g.x);
        spec[to] = line[y * 2u];
        spec[to + 1u] = line[y * 2u + 1u];
    }
}

@compute @workgroup_size(16, 16, 1)
fn assemble(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = id.z;
    let i = at(c, id.y, id.x);
    // Номера волн шли от −N/2: множитель (−1)^(x+y) возвращает поле на место.
    let sign = select(1.0, -1.0, ((id.x + id.y) & 1u) == 1u);
    let p = spec[i] * sign;
    let q = spec[i + 1u] * sign;
    let dx = p.x;
    let h = p.y;
    let dz = p.z;
    let hx = p.w;
    let hz = q.x;
    let dxx = q.y;
    let dzz = q.z;
    let dxz = q.w;
    var f = 0.0;
    if (c == 0u) {
        // Пена живёт: рушащийся гребень (сжатие выше порога, `ocean.rs`) её подновляет, потом она гаснет.
        let at_foam = id.y * N + id.x;
        let fresh = smoothstep(o.foam.x, o.foam.x + o.foam.y, -(dxx + dzz));
        f = max(foam[at_foam] * exp(-o.time.y / o.foam.z), fresh);
        foam[at_foam] = f;
    }
    let cell = vec2<i32>(id.xy);
    textureStore(out_disp, cell, i32(c), vec4<f32>(dx, h, dz, 0.0));
    textureStore(out_slope, cell, i32(c), vec4<f32>(hx, hz, hx * hx, hz * hz));
    textureStore(out_jac, cell, i32(c), vec4<f32>(dxx, dzz, dxz, f));
}

// Мип: среднее четырёх. У наклонов среднее квадратов остаётся — из него шейдер воды берёт размытую рябь.
@compute @workgroup_size(8, 8, 1)
fn down(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(up_slope);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let p = vec2<i32>(id.xy) * 2;
    let c = i32(id.z);
    let s = textureLoad(down_slope, p, c, 0) + textureLoad(down_slope, p + vec2<i32>(1, 0), c, 0)
        + textureLoad(down_slope, p + vec2<i32>(0, 1), c, 0) + textureLoad(down_slope, p + vec2<i32>(1, 1), c, 0);
    let j = textureLoad(down_jac, p, c, 0) + textureLoad(down_jac, p + vec2<i32>(1, 0), c, 0)
        + textureLoad(down_jac, p + vec2<i32>(0, 1), c, 0) + textureLoad(down_jac, p + vec2<i32>(1, 1), c, 0);
    textureStore(up_slope, vec2<i32>(id.xy), c, s * 0.25);
    textureStore(up_jac, vec2<i32>(id.xy), c, j * 0.25);
}
