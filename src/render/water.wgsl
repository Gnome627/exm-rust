// Вода: плоские квадраты по тайлам 32x32 на своём уровне. Пока без волн и отражений.
struct WaterParams { clock: vec4<f32>, heights: vec4<f32>, sizes: vec4<f32>, surf: vec4<f32>, ripple: vec4<f32>, motion: vec4<f32>, sea: vec4<f32>, cascades: vec4<f32>, prev_sizes: vec4<f32>, prev_heights: vec4<f32> };
@group(1) @binding(0) var<uniform> w: WaterParams;
@group(1) @binding(1) var big_wave: texture_2d<f32>;
@group(1) @binding(2) var small_wave: texture_2d<f32>;
@group(1) @binding(3) var wave_sampler: sampler;
@group(1) @binding(4) var ground_height: texture_2d<f32>;
@group(1) @binding(5) var planar_reflection: texture_2d<f32>;
// Кадр непрозрачной сцены и его глубина вдоль взгляда (`refraction.rs`) — улучшенный режим с преломлением (clock.y = 2).
@group(1) @binding(6) var refraction_color: texture_2d<f32>;
@group(1) @binding(7) var refraction_depth: texture_2d<f32>;
// Рябь от объектов (`ripples.rs`, №144): высота, dh/dx, dh/dz по сетке вокруг камеры; место — w.ripple.
@group(1) @binding(8) var ripple_map: texture_2d<f32>;

// Рябь в точке: высота и наклоны; вне сетки и у её края — ноль.
fn ripple_at(xz: vec2<f32>) -> vec3<f32> {
    if (w.ripple.w < 0.5) { return vec3<f32>(0.0); }
    let uv = (xz - w.ripple.xy) * w.ripple.z;
    let edge = smoothstep(0.0, 0.06, min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y)));
    if (edge <= 0.0) { return vec3<f32>(0.0); }
    // Наклоны — в 3 раза круче высот: волны 5 м/с длинные, и при честной высоте их наклон тонул в фоновой ряби.
    return textureSampleLevel(ripple_map, wave_sampler, uv, 0.0).rgb * vec3<f32>(1.0, 3.0, 3.0) * edge;
}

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

// Высота рельефа в точке — те же треугольники, что сетка земли и heightfield физики
// (диагональ (строка+1, столбец)–(строка, столбец+1), `Terrain::surface`): билинейная на склоне расходится на полметра.
fn ground_at(xz: vec2<f32>) -> f32 {
    let last = vec2<i32>(textureDimensions(ground_height)) - vec2<i32>(1);
    let uv = clamp(xz / 8.0, vec2<f32>(0.0), vec2<f32>(last));
    let cell = min(vec2<i32>(floor(uv)), max(last - vec2<i32>(1), vec2<i32>(0)));
    let f = uv - vec2<f32>(cell);
    let a = textureLoad(ground_height, cell, 0).r;
    let b = textureLoad(ground_height, min(cell + vec2<i32>(1, 0), last), 0).r;
    let c = textureLoad(ground_height, min(cell + vec2<i32>(0, 1), last), 0).r;
    let d = textureLoad(ground_height, min(cell + vec2<i32>(1, 1), last), 0).r;
    if (f.x + f.y <= 1.0) {
        return a + (b - a) * f.x + (c - a) * f.y;
    }
    return d + (c - d) * (1.0 - f.x) + (b - d) * (1.0 - f.y);
}

// Глубина сцены под точкой экрана, м вдоль взгляда; небо — очень далеко.
fn scene_depth(px: vec2<f32>) -> f32 {
    let last = vec2<i32>(textureDimensions(refraction_depth)) - vec2<i32>(1);
    return textureLoad(refraction_depth, clamp(vec2<i32>(px), vec2<i32>(0), last), 0).r;
}


// Поглощение света водой, 1/м по каналам: мутная озёрная вода — красный гаснет за ~2 м, зелёный и синий — за 5–6.
const WATER_ABSORB: vec3<f32> = vec3<f32>(0.55, 0.20, 0.16);

// Каустики: две бегущие навстречу выборки карты мелких волн; где их наклоны гасят друг друга, волны
// фокусируют солнце — светлые жилки. Плотность сетки — масштаб узора, не физика.
fn caustics(p: vec2<f32>, t: f32) -> f32 {
    let a = textureSample(small_wave, wave_sampler, p * 0.11 + vec2<f32>(t * 0.019, t * 0.011)).rg * 2.0 - 1.0;
    let b = textureSample(small_wave, wave_sampler, p.yx * 0.087 + vec2<f32>(-t * 0.014, t * 0.017)).rg * 2.0 - 1.0;
    return pow(clamp(1.0 - length(a + b) * 0.8, 0.0, 1.0), 4.0) * 2.0;
}

// Улучшенная вода с преломлением (решение пользователя 02.11.2026). Дно (всё непрозрачное под водой) берётся из кадра
// со смещением по наклону волн; свет гаснет по Беру — Ламберту отдельно по каналам на пути луча в воде и солнца до
// дна; погасшее заменяет цвет толщи. У кромки толща стремится к нулю — вода сходит на нет без шва.
// `wake` — рябь от объектов (`ripple_at`): высота и наклоны. `glow` — свет из толщи поверх (просвет гребней), `cap` —
// доля пены на поверхности (барашки); у высокой воды — нули (`water_ultra.wgsl`).
fn refracted(px: vec2<f32>, world: vec3<f32>, normal: vec3<f32>, fresnel: f32, deep: vec3<f32>, env: vec3<f32>, spec: vec3<f32>, t: f32, wake: vec3<f32>, glow: vec3<f32>, cap: f32) -> vec3<f32> {
    // Вода целиком в тумане — цвет тумана (дно под ней тоже в тумане). Куски за концом тумана кадр под воду не копирует
    // (`WaterPass::screen_rect`): там пусто — чёрный цвет и глубина 0, и далёкая вода за краем карты с высоты ложилась
    // чёрной полосой без тумана (№123).
    let fog = fog_mix_params(world);
    let haze = fog.a;
    if (haze >= 1.0) {
        return fog.rgb;
    }
    let size = vec2<f32>(textureDimensions(refraction_depth));
    let to = world - g.camera.xyz;
    let dist = max(length(to), 0.001);
    let dir = to / dist;
    let along = max(dot(dir, g.forward.xyz), 0.05);
    let surface = dot(to, g.forward.xyz);
    let base = max(0.0, (scene_depth(px) - surface) / along);
    // Смещение дна по наклону поверхности: растёт с толщей (у кромки дно на месте), до 4 м. Рябь от объектов
    // гнёт дно и на мелком: волны от колёс на броде видны сквозь тонкий слой.
    let bend = vec3<f32>(normal.x, 0.0, normal.z) * min(base, 4.0) * 0.5 - vec3<f32>(wake.y, 0.0, wake.z) * 0.6 * smoothstep(0.0, 0.15, base);
    let moved = g.view_proj * vec4<f32>(world + bend, 1.0);
    var at = (moved.xy / moved.w * vec2<f32>(0.5, -0.5) + 0.5) * size;
    var depth = scene_depth(at);
    // Смещение попало на то, что над водой (корпус, столб) — без смещения, иначе оно «затекает» в воду.
    if (depth < surface + 0.05) {
        at = px;
        depth = scene_depth(px);
    }
    var bottom = textureSampleLevel(refraction_color, wave_sampler, clamp(at / size, vec2<f32>(0.0005), vec2<f32>(0.9995)), 0.0).rgb;
    let thick = max(0.0, (depth - surface) / along);
    // Мокрое дно темнее сухого берега — кромка воды читается и без толщи.
    bottom = bottom * mix(1.0, 0.72, smoothstep(0.0, 0.1, thick));
    let floor_pos = g.camera.xyz + dir * (depth / along);
    let below = max(0.0, world.y - floor_pos.y);
    // Каустики — на мелком освещённом дне; ночью и без теней (пасмурно) их нет.
    let shallow = smoothstep(0.05, 0.4, below) * (1.0 - smoothstep(1.5, 6.0, below)) * max(0.0, g.sun.y) * g.weather.z;
    let focus = caustics(floor_pos.xz, t);
    if (shallow > 0.001) {
        bottom = bottom + bottom * g.diffuse.rgb * focus * shallow * sun_visibility(floor_pos) * cloud_light(floor_pos) * 0.5;
    }
    // Мутная озёрная вода: красный гаснет за ~2 м, зелёный и синий — за 5–6.
    // Взвесь у берега (решение пользователя 02.11.2026: мелководье было прозрачным до самой кромки): даже тонкий
    // слой немного мутный, поверхность с отражением держится до берега и гаснет только в последние сантиметры.
    let transmit = exp(-WATER_ABSORB * (thick + below)) * mix(1.0, 0.7, smoothstep(0.0, 0.25, thick));
    let edge = smoothstep(0.0, 0.06, thick);
    let f = fresnel * edge;
    let keep = transmit * (1.0 - f);
    // Дно в кадре уже в тумане своей глубины — туман поверхности ложится только на свою долю.
    let rest = deep * (1.0 - transmit) * (1.0 - f) + env * f + spec * edge + glow * (1.0 - f) * edge;
    var color = bottom * keep + rest * (1.0 - haze) + fog.rgb * haze * (1.0 - keep);
    // Пена у предметов в воде (машина, камни, опоры): толща мала, а под водой не рельеф.
    let object = smoothstep(0.35, 0.8, floor_pos.y - ground_at(floor_pos.xz));
    let ripple = textureSample(small_wave, wave_sampler, world.xz * 0.45 + vec2<f32>(t * 0.05, -t * 0.03)).rg;
    let foam = max(object * (1.0 - smoothstep(0.0, 0.7, thick)) * smoothstep(0.35, 0.75, ripple.x) * 0.6, cap * edge);
    let light = min(vec3<f32>(1.0), g.ambient.rgb + g.diffuse.rgb * max(0.0, g.sun.y));
    if (foam > 0.0) {
        color = mix(color, apply_fog(light * 0.92, world), foam);
    }
    return color;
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
// Отражение по нормали `normal`: небо погоды; с SSR (опция «Отражения») — зеркальная сцена (`planar.rs`) у водоёма на
// уровне `level` или берега, постройки и машины прошлого кадра поверх неба.
fn reflected(world: vec3<f32>, level: f32, view: vec3<f32>, normal: vec3<f32>, slope: vec2<f32>) -> vec3<f32> {
    let ray = reflect(-view, normal);
    // @RT_WATER_REFLECT
    var env = sky_env(ray, world);
    if (g.options.z > 1.5) {
        let planar = w.heights.z > 0.5 && abs(level - w.heights.w) < 0.65;
        if (planar) {
            let clip = g.view_proj * vec4<f32>(world, 1.0);
            let uv = vec2<f32>(clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
            // Плавное ограничение искажения у края: отражение сцены продолжается до рамки кадра.
            let edge = smoothstep(0.0, 0.04, min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y)));
            let distorted = clamp(uv + slope * 0.018 * edge, vec2<f32>(0.001), vec2<f32>(0.999));
            env = textureSampleLevel(planar_reflection, wave_sampler, distorted, 0.0).rgb;
        }
        if (!planar) {
            let s = water_reflection(world, view, slope);
            env = mix(env, s.rgb, s.a);
        }
    }
    return env;
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // Точка покоя (до волн): по ней «Ультра» считает волны в точке экрана и уровень водоёма.
    @location(1) base: vec3<f32>,
};

@vertex
fn vs(@location(0) pos: vec3<f32>) -> VsOut {
    var out: VsOut;
    var world = pos;
    out.base = pos;
    if (w.clock.y > 0.5) {
        // На мелководье и на границе карты волна затухает: прибой и внешнее море остаются состыкованы.
        let edge = min(min(pos.x, pos.z), min(g.params.x - pos.x, g.params.x - pos.z));
        let fade = smoothstep(0.0, 16.0, edge) * smoothstep(0.0, 3.0, water_depth(pos));
        if (w.motion.z > 0.5) {
            world = pos + sea_vertex(pos, fade);
            out.clip = g.view_proj * vec4<f32>(world, 1.0);
            out.world = world;
            return out;
        }
        let t = w.motion.x;
        // Длинные независимые колебания меняют фазу гребней: регулярная решётка не проступает на расстоянии.
        let warp = 1.2 * sin(dot(pos.xz, vec2<f32>(0.025, -0.034)) + t * 0.17);
        let a = sin(dot(pos.xz, vec2<f32>(0.19, 0.11)) - t * 2.5 + warp);
        let b = sin(dot(pos.xz, vec2<f32>(-0.10, 0.23)) - t * 3.2 - warp * 0.6);
        let c = sin(dot(pos.xz, vec2<f32>(0.08, -0.14)) - t * 1.8 + 1.7);
        let d = sin(dot(pos.xz, vec2<f32>(-0.16, -0.07)) - t * 2.1 + 3.1);
        let strength = smoothstep(0.0, 0.8, w.motion.y);
        world.y += fade * strength * (0.27 * a + 0.14 * b + 0.16 * c + 0.10 * d);
    }
    out.clip = g.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    return out;
}

// Наклон двух карт нормалей погоды (`xy`, waterTest_ps20.vs/.ps оригинала) и близкой ряби (`zw`, уже с высотой малой
// волны): `sizes` — размеры и курс, `h` — высоты.
fn wave_slopes(world: vec3<f32>, t: f32, sizes: vec4<f32>, h: vec2<f32>) -> vec4<f32> {
    let small_uv = sizes.x * (world.zx / 50.0 + vec2<f32>(sin(t), -cos(t)) * 0.1);
    let big_uv = sizes.y * (world.zx / 50.0 + t * sizes.zw);
    let ns = textureSample(small_wave, wave_sampler, small_uv).rg * 2.0 - 1.0;
    let nb = textureSample(big_wave, wave_sampler, big_uv).rg * 2.0 - 1.0;
    let detail = textureSample(small_wave, wave_sampler, small_uv * 3.7 + vec2<f32>(t * 0.07, -t * 0.04)).rg * 2.0 - 1.0;
    return vec4<f32>((ns * h.x - nb * h.y) * 0.25, detail * h.x);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // «Ультра» (`water_ultra.wgsl`) — только с преломлением: без него воды в кадре нет.
    if (w.motion.z > 0.5 && w.clock.y > 1.5) {
        return vec4<f32>(sea_fs(in.clip.xy, in.world, in.base), 1.0);
    }
    let view = normalize(g.camera.xyz - in.world);
    // Ход двух карт нормалей — waterTest_ps20.vs/.ps оригинала.
    let t = w.clock.x * 0.25;
    var waves = wave_slopes(in.world, t, w.sizes, w.heights.xy);
    // Смена погоды (№330): и рисунок прежних волн, долей.
    if (w.prev_heights.z < 1.0) {
        waves = mix(wave_slopes(in.world, t, w.prev_sizes, w.prev_heights.xy), waves, w.prev_heights.z);
    }
    // За краем карты (#71) глубина — у крайнего ряда рельефа, но не мель: за горой у края дно уходит вниз
    // (`water::seabed_beyond`), вода не сходит на нет.
    let outside = any(in.world.xz < vec2<f32>(0.0)) || any(in.world.xz > vec2<f32>(g.params.x));
    let depth = select(water_depth(in.world), max(water_depth(in.world), 5.0), outside);
    let close = 1.0 - smoothstep(40.0, 160.0, distance(g.camera.xyz, in.world));
    let original_slope = waves.xy;
    // На мелководье затухают крупные волны; близкая рябь мельче, вдали не мерцает.
    let improved_slope = (original_slope * 0.65 + waves.zw * 0.035 * close) * smoothstep(0.0, 1.5, depth);
    // Наклон ряби от объектов — нормаль высот (−dh/dx, −dh/dz).
    let ripple = select(vec3<f32>(0.0), ripple_at(in.world.xz), w.clock.y > 0.5);
    // Наклон самой поверхности добавляется к нормалям ряби, чтобы освещение следовало геометрии.
    let geometric = cross(dpdx(in.world), dpdy(in.world));
    let geometric_slope = -geometric.xz / select(-max(abs(geometric.y), 0.0001), max(abs(geometric.y), 0.0001), geometric.y >= 0.0);
    let slope = select(original_slope, improved_slope + geometric_slope, w.clock.y > 0.5) - ripple.yz;
    let normal = normalize(vec3<f32>(slope.x, 1.0, slope.y));
    let fresnel = 0.02 + 0.98 * pow(1.0 - clamp(dot(view, normal), 0.0, 1.0), 5.0);
    let deep = vec3<f32>(0.10, 0.20, 0.22) * min(vec3<f32>(1.0), g.ambient.rgb + g.diffuse.rgb);
    let env = reflected(in.world, in.world.y, view, normal, slope);
    let broadening = select(1.0, 1.0 + distance(g.camera.xyz, in.world) * 0.005, w.clock.y > 0.5);
    let power = max(1.0, w.clock.w / broadening);
    let sun = max(dot(reflect(-normalize(g.sun.xyz), normal), view), 0.0);
    let spec = g.specular.rgb * g.diffuse.rgb * w.clock.z * pow(sun, power);
    if (w.clock.y > 1.5) {
        // Тень (дерево, мост, машина) гасит солнечный блик.
        var lit = spec;
        if (max(spec.r, max(spec.g, spec.b)) > 0.002 && g.weather.z > 0.5) {
            lit = spec * sun_visibility(in.world) * cloud_light(in.world);
        }
        return vec4<f32>(refracted(in.clip.xy, in.world, normal, fresnel, deep, env, lit, t, ripple, vec3<f32>(0.0), 0.0), 1.0);
    }
    let color = mix(deep, env, fresnel) + spec;
    // Улучшенный режим (решение пользователя 29.10.2026): поглощение света толщей воды.
    // Ближнее дно видно сквозь воду, глубокие участки становятся непрозрачными; под косым углом — отражение.
    let path = depth / max(0.15, view.y);
    let absorption = 1.0 - exp(-path * 0.16);
    let alpha = select(mix(0.65, 0.98, fresnel), mix(absorption, 1.0, fresnel) * smoothstep(0.0, 0.12, depth), w.clock.y > 0.5);
    return vec4<f32>(apply_fog(color, in.world), alpha);
}
