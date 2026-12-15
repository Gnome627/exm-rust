// Купол неба: параболоид вокруг камеры с облаками. Цвет — текстура * цвет неба * 2, к краю
// купол растворяется в цвете тумана, которым залит фон (как в WeatherManager оригинала).
@group(1) @binding(0) var clouds: texture_2d<f32>;
@group(1) @binding(1) var clouds_sampler: sampler;
// Прежние облака в плавной смене времени суток: смешиваются с новыми по доле `blend.x`.
@group(1) @binding(2) var clouds_prev: texture_2d<f32>;
// Объёмные облака (№226, `vclouds.rs`): кадр облаков в полкадра — rgb свет облаков, a — доля неба за ними.
@group(1) @binding(3) var clouds_vol: texture_2d_array<f32>;
@group(1) @binding(4) var sky_air: texture_2d<f32>;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
    // Направление от камеры на точку купола.
    @location(2) dir: vec3<f32>,
};

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) alpha: f32) -> VsOut {
    var out: VsOut;
    out.clip = project_relative(pos);
    // Небо всегда позади всего остального.
    out.clip.z = out.clip.w;
    // Облака плывут (`m_cloudsOffset` в первом наборе координат).
    out.uv = uv + vec2<f32>(g.weather.x);
    // С тенями от облаков (№170, решение пользователя 05.11.2026) узор купола привязан к миру, а не к камере, как у
    // оригинала: облако, закрывшее солнце на экране, — то, что даёт тень на точку под камерой (`cloud_light`).
    // Ненулевой `clouds.w` означает, что тени облаков включены.
    if (g.clouds.w > 0.0) {
        out.uv = out.uv + g.camera.xz * g.clouds.y;
    }
    out.alpha = alpha;
    out.dir = pos;
    return out;
}

fn dome_cloud_amount(tex: vec3<f32>) -> f32 {
    let hi = max(max(tex.r, tex.g), tex.b);
    let saturation = (hi - min(min(tex.r, tex.g), tex.b)) / max(hi, 0.001);
    // Ясное небо r1m1 — насыщенность около 0,55, дождевые тучи и белые облака — до 0,2.
    return 1.0 - smoothstep(0.2, 0.45, saturation);
}

fn sun_tint() -> vec3<f32> {
    return g.diffuse.rgb / max(max(g.diffuse.r, g.diffuse.g), max(g.diffuse.b, 0.001));
}

// Солнце (опция движка, у оригинала его нет): диск и ореол по направлению света погоды, цветом её солнечного
// света. Облака купола его закрывают по своей цветности: голубое небо насыщенное, облако — серое или белое
// (насыщенность мала); за облаком диск почти пропадает, ореол слабеет втрое — пятно света сквозь облако.
// Возвращает прибавку цвета и её непрозрачность (поверх края купола, растворённого в тумане).
fn sun(dir: vec3<f32>, tex: vec3<f32>) -> vec4<f32> {
    let s = normalize(g.sun.xyz);
    if (g.options.y <= 0.0 || s.y <= 0.0) {
        return vec4<f32>(0.0);
    }
    let c = max(dot(normalize(dir), s), 0.0);
    // У горизонта солнце гаснет: ночное «солнце» погоды лежит на горизонте, а в переходе к утру и к ночи диск встаёт
    // и садится (issue #72) — не проступает сквозь звёзды.
    let rise = smoothstep(0.0, 0.12, s.y);
    let disc = smoothstep(0.99975, 0.99988, c);
    let glow = pow(c, 900.0) * 0.8 + pow(c, 60.0) * 0.18;
    let cloud = dome_cloud_amount(tex);
    // Сила солнца от рендера: 1, в ненастье 0,35.
    let strength = (disc * (1.0 - cloud * 0.92) + glow * (1.0 - cloud * 0.7)) * g.options.y * rise;
    // Цвет света погоды, доведённый до яркости 1: на закате — тёплый, днём — почти белый.
    return vec4<f32>(mix(sun_tint(), vec3<f32>(1.0), disc * 0.6) * strength, clamp(strength, 0.0, 1.0));
}

// Рассеяние света внутри облака. Слагаемое пропорционально непрозрачности и видно даже при скрытом диске.
// Широкая подсветка с мягкой серединой сохраняет детали тучи, а её яркость ограничена цветом солнечного света.
fn cloud_sunlight(color: vec3<f32>, opacity: f32, dir: vec3<f32>) -> vec3<f32> {
    let sun_dir = normalize(g.sun.xyz);
    let daylight = smoothstep(0.0, 0.12, sun_dir.y) * (1.0 - g.blend.y);
    let c = max(dot(normalize(dir), sun_dir), 0.0);
    let clear_glow = 0.22 * pow(c, 24.0) + 0.10 * pow(c, 100.0);
    // В ненастье диск почти скрыт: более широкое светлое пятно отмечает направление на солнце.
    let storm_glow = 0.44 * pow(c, 16.0) + 0.16 * pow(c, 80.0);
    let glow = mix(clear_glow, storm_glow, g.puddles.y) * daylight;
    return max(sun_tint() * opacity - color, vec3<f32>(0.0)) * glow;
}

// Объёмные облака в точке купола: rgb — их свет, a — доля неба за ними. Пересечение луча с мировой серединой слоя
// определяет точку выборки в системе облаков (мир + снос ветром). Отражения берут покрытие на той же высоте.
fn vol_clouds(in: VsOut) -> vec4<f32> {
    let d = normalize(in.dir);
    let clear = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if (abs(d.y) < 1.0e-6) {
        return clear;
    }
    let t = (g.vclouds.y - g.camera.y) / d.y;
    let offset = d.xz * t;
    let r = length(offset);
    if (t <= 0.0 || r >= g.vclouds.w) {
        return clear;
    }
    let world = g.camera.xz + offset;
    var c: vec4<f32>;
    if (g.vclouds.x < 1.5) {
        // Прежняя и новая карты (№309): купол переходит с одной на другую за круг пересчёта — без полос и скачков.
        let uv = (world + vec2<f32>(g.vsky.w)) / g.vclouds.z;
        c = mix(textureSampleLevel(clouds_vol, clouds_sampler, uv, i32(g.vblend.y), 0.0), textureSampleLevel(clouds_vol, clouds_sampler, uv, i32(g.vblend.z), 0.0), g.vblend.x);
        // Карта — в долях цвета неба (№248): нынешний цвет со вспышкой молнии ложится на все облака разом.
        c = vec4<f32>(c.rgb * g.sky.rgb, c.a);
    } else {
        let m = cloud_map_at(world);
        c = vec4<f32>(m.rgb * g.sky.rgb * 2.0 * m.a, 1.0 - m.a);
    }
    // К краю круга облака тают в чистое небо, чтобы на горизонте не было шва.
    let k = 1.0 - smoothstep(0.45 * g.vclouds.w, g.vclouds.w, r);
    return mix(clear, c, k);
}

// Рассеяние перед куполом. Под его краем остаётся цвет горизонта, а выше туман редеет по тому же профилю, что на земле.
fn sky_fog(color: vec3<f32>, dir: vec3<f32>, visibility: f32) -> vec3<f32> {
    let ray = normalize(dir);
    let point = g.camera.xyz + ray * (g.params.w * 1.35);
    let through = fog_transmit(point);
    let town_ray = ray * (g.fog.w / max(dot(ray, g.forward.xyz), 0.05));
    let fogged = mix(fog_color_dir(ray), color, visibility * through) + town_fog_glow(town_ray);
    if (g.fog_opts.x >= 1.5 && g.lights.w > 0.5 && g.lights.x > 0.5) {
        let c = project_relative(ray);
        let uv = c.xy / c.w * vec2<f32>(0.5, -0.5) + 0.5;
        var head = 0.0;
        if (g.forward.w > 0.0) {
            head = soft_light_limit(sample_air_volume(uv, HEADLIGHT_LAYERS - 1.0).r, 0.08, 0.10);
        }
        // За куполом нет поверхности. Берём полную длину каждого из двух диапазонов.
        if (g.fog_grid.z > 0.5) {
            return fogged + vec3<f32>(head) + sample_air_volume(uv, AIR_LIGHT_VOLUME_SIZE.z - 1.0).gba;
        }
        return fogged + vec3<f32>(head);
    }
    if (g.fog_opts.x >= 1.5 && g.fog_grid.w > 0.5) {
        let c = project_relative(ray);
        let uv = c.xy / c.w * vec2<f32>(0.5, -0.5) + 0.5;
        let half_texel = 0.5 / vec2<f32>(textureDimensions(sky_air));
        return fogged + textureSampleLevel(sky_air, lightmap_sampler, clamp(uv, half_texel, 1.0 - half_texel), 0.0).rgb;
    }
    return fogged + air_glow_sky(ray);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    if (g.vclouds.x > 0.5) {
        // Купол — ровный цвет чистого неба текстуры погоды, облака — перед ним; солнце — за облаками.
        let c = vol_clouds(in);
        let s = sun(in.dir, vec3<f32>(0.0, 0.0, 1.0));
        let color = (g.vsky.rgb * g.sky.rgb * 2.0 + s.rgb) * c.a + c.rgb + cloud_sunlight(c.rgb, 1.0 - c.a, in.dir);
        let a = max(in.alpha, s.a * c.a);
        if (g.fog_opts.x > 0.5) {
            return vec4<f32>(sky_fog(color, in.dir, a), 1.0);
        }
        return vec4<f32>(color, a);
    }
    let tex =mix(textureSample(clouds_prev, clouds_sampler, in.uv).rgb, textureSample(clouds, clouds_sampler, in.uv).rgb, g.blend.x);
    let s = sun(in.dir, tex);
    let a = max(in.alpha, s.a);
    let base = tex * g.sky.rgb * 2.0;
    let cloud = dome_cloud_amount(tex);
    let color = base + cloud_sunlight(base * cloud, cloud, in.dir) + s.rgb;
    if (g.fog_opts.x > 0.5) {
        return vec4<f32>(sky_fog(color, in.dir, a), 1.0);
    }
    return vec4<f32>(color, a);
}

// Звёзды ночью — поверх облаков, по неподвижным координатам, цвет текстуры как есть; в плавной смене времени
// суток проявляются и гаснут (`blend.y`).
@vertex
fn vs_stars(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) alpha: f32) -> VsOut {
    var out: VsOut;
    out.clip = project_relative(pos);
    out.clip.z = out.clip.w;
    out.uv = uv;
    out.alpha = alpha;
    out.dir = pos;
    return out;
}

@fragment
fn fs_stars(in: VsOut) -> @location(0) vec4<f32> {
    // Звёзды — за солнцем: диск и ореол их закрывают (облака купола здесь не известны — как в ясном небе).
    let s = sun(in.dir, vec3<f32>(0.0, 0.0, 1.0));
    // С объёмными облаками — так же поверх купола: ночью слой звёзд оригинала закрывает облачную текстуру почти целиком,
    // и объёмные облака под ним проступают ровно так же (пользователь 10.11.2026: «текстура облаков ночью практически
    // прозрачной становится»).
    var alpha = in.alpha * g.blend.y * (1.0 - s.a);
    if (g.fog_opts.x > 0.5) {
        alpha = alpha * fog_transmit(g.camera.xyz + normalize(in.dir) * (g.params.w * 1.35));
    }
    return vec4<f32>(textureSample(clouds, clouds_sampler, in.uv).rgb, alpha);
}
