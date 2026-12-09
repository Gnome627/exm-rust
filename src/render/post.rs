//! Постэффекты кадра (`PostEffectManager::Render`) по снимку переменных `posteffects::Frame`: размытие движения,
//! блум, цветной лист, сепия; плёнка — свой модуль `film.rs`, после этого прохода. Сцена сводится в свою текстуру
//! (`scene`), отсюда кадр уходит в цель (плёнки, яркости или окна).
//!
//! Как у оригинала, по порядку:
//! - блум берёт кадр **до** размытия движения (`CopyRenderTargetToTexture(g_tex2)` в начале): уменьшенная копия
//!   (делитель 2, а при `g_postEffectBloom = 1` — 4; `StretchRect` с линейным фильтром — одна билинейная выборка),
//!   альфа — яркость за порогом `(dot(c, 0,3/0,59/0,11) + 0,15 − порог)·4` (`post_downsample_ps20`), потом четыре
//!   размытия крестом из четырёх выборок с шагом `(BloomWidth + 0,25 + проход) / размер экрана` туда-обратно
//!   (`post_blur_ps20`);
//! - размытие движения: прошлый кадр (уменьшенная копия, `g_tex1`) ложится на сцену с альфой `MotionBlurAlpha`.
//!   Решение пользователя 26.10.2026: у оригинала в историю копировался готовый кадр — с блумом и сепией, — и они
//!   шли по петле снова; с блумом погоды, где `Orig + Blur > 1` (восход r1m1), удар уводил кадр в белое, тем быстрее,
//!   чем чаще кадры. Здесь история — кадр после смешивания с прошлой, до блума, листа и сепии: они ложатся один раз, а
//!   след — просто плавный. Пишется история около 60 раз в секунду (`HISTORY_MS`): длина следа не зависит от частоты
//!   экрана;
//! - сведение блума `post_composite_ps20` (ps_1_1): `кадр·Orig + размытое·Blur + 2·Intensity·альфа размытого`, со срезом
//!   регистров ps_1_1 в −1…1;
//! - лист `Mask` — цвет с альфой поверх;
//! - сепия без плёнки (`post_bw_ps11`): `lrp(доля, яркость·цвет, кадр)`;
//! - копия кадра в историю размытия движения — у оригинала после сепии; здесь — тем же проходом в уменьшенную цель, но
//!   только смешивание с прошлой (место чисел 6, `step.z`).
//!
//! Между проходами оригинала кадр лежит в 8-битной цели — сведение прижимает цвет к 0…1 после каждого шага.

use crate::posteffects::Frame;
mod game_bloom;
use game_bloom::GameBloom;

const SHADER: &str = r#"
struct Ghost {
    // Положение RGB и масштаб изображения диафрагмы на сенсоре.
    projection: vec4<f32>,
    radiance: vec4<f32>,
    // Высота луча на отражающей границе в долях её свободного радиуса.
    barrel: vec4<f32>,
};

struct Params {
    // x — альфа размытия движения, y — доля встроенного блума, z — лист (0/1), w — сепия (0/1).
    on: vec4<f32>,
    // Блум: Orig, Blur, Intensity, порог.
    bloom: vec4<f32>,
    mask: vec4<f32>,
    // Цвет сепии и её доля.
    sepia: vec4<f32>,
    // Шаг размытия в долях текстуры (x, y).
    step: vec4<f32>,
    // UV солнца, сила гало, соотношение сторон.
    sun_flare: vec4<f32>,
    // x — масштаб проекции солнца, y — доля исходного кадра поверх игрового блума.
    sun_optics: vec4<f32>,
    ghosts: array<Ghost, 3>,
};

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var history: texture_2d<f32>;
@group(0) @binding(2) var bloom_tex: texture_2d<f32>;
@group(0) @binding(3) var lin: sampler;
@group(0) @binding(4) var<uniform> params: Params;
@group(0) @binding(5) var halo_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VsOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VsOut;
    out.clip = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(p.x, 1.0 - p.y);
    return out;
}

const LUM = vec3<f32>(0.3, 0.59, 0.11);
// Угловой радиус яркого ядра диска из sky.wgsl.
const SUN_CORE_RADIUS = 0.016;
const MAX_PUPIL_BLUR = 0.36;

// `post_downsample_ps20`: уменьшенная копия и яркость за порогом в альфе.
@fragment
fn fs_down(in: VsOut) -> @location(0) vec4<f32> {
    let c = sat(textureSample(scene, lin, in.uv).rgb);
    let a = (dot(c, LUM) + 0.15 - params.bloom.w) * 4.0;
    return vec4<f32>(c, clamp(a, 0.0, 1.0));
}

fn scene_peak(uv: vec2<f32>) -> f32 {
    let c = textureSample(scene, lin, uv).rgb;
    return max(c.r, max(c.g, c.b));
}

// Один пиксель хранит видимость диска. Сравниваем его с фоном вокруг, чтобы светлое небо само не давало блики.
@fragment
fn fs_halo_visibility() -> @location(0) vec4<f32> {
    let uv = params.sun_flare.xy;
    let aspect = vec2<f32>(params.sun_flare.w, 1.0);
    let scale = params.sun_optics.x;
    let field = (uv - vec2<f32>(0.5)) * aspect / scale;
    let angular_scale = scale * (1.0 + dot(field, field));
    let background = clamp(0.10 * angular_scale, 0.055, 0.16);
    let dx = vec2<f32>(background / aspect.x, 0.0);
    let dy = vec2<f32>(0.0, background);
    let sky = 0.25 * (scene_peak(uv + dx) + scene_peak(uv - dx) + scene_peak(uv + dy) + scene_peak(uv - dy));
    let radius = SUN_CORE_RADIUS * 0.875 * angular_scale;
    var visible = 0.0;
    // Девять выборок по диску вместо проверки одной точки: облако или край рельефа гасят блики постепенно.
    for (var i = 0; i < 9; i++) {
        let angle = f32(i) * 0.785398;
        let offset = select(vec2<f32>(0.0), vec2<f32>(cos(angle), sin(angle)) * radius / aspect, i < 8);
        let disc = scene_peak(uv + offset);
        visible += smoothstep(0.76, 0.98, disc) * smoothstep(0.025, 0.13, disc - sky);
    }
    return vec4<f32>(visible / 9.0, 0.0, 0.0, 1.0);
}

// `post_blur_vs20`/`post_blur_ps20`: четыре соседа крестом поровну.
@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let s = params.step.xy;
    let c1 = mix(textureSample(scene, lin, in.uv + vec2<f32>(0.0, s.y)), textureSample(scene, lin, in.uv - vec2<f32>(0.0, s.y)), 0.5);
    let c2 = mix(textureSample(scene, lin, in.uv + vec2<f32>(s.x, 0.0)), textureSample(scene, lin, in.uv - vec2<f32>(s.x, 0.0)), 0.5);
    return mix(c1, c2, 0.5);
}

// По координате на сенсоре восстанавливаем луч на диафрагме и отражающей поверхности.
fn ghost_pupil(pupil: vec2<f32>, reflection: vec2<f32>, blur: f32) -> f32 {
    let radius = length(pupil);
    let diaphragm = 1.0 - smoothstep(1.0 - blur, 1.0 + blur, radius);
    let glass = 1.0 - smoothstep(0.86, 1.12, length(reflection));
    return diaphragm * glass * (1.0 - 0.25 * min(radius * radius, 1.0));
}

fn lens_flare(uv: vec2<f32>) -> vec3<f32> {
    let visible = textureLoad(halo_tex, vec2<i32>(0), 0).r;
    if (visible == 0.0) { return vec3<f32>(0.0); }
    let sensor = vec2<f32>(params.sun_flare.w, 1.0) / params.sun_optics.x;
    let p = (uv - vec2<f32>(0.5)) * sensor;
    let sun = (params.sun_flare.xy - vec2<f32>(0.5)) * sensor;
    // Срез краем линзы проявляется раньше, с сохранением обычного виньетирования у края кадра.
    // Поправка меняет только высоту луча для отсечения, центр и размер блика считаются по оптике.
    let field = length(sun);
    let clipping_field = mix(field, max(field, 0.80), 1.0 - exp(-16.0 * field));
    let clip_sun = sun * (clipping_field / max(field, 0.0001));
    var flux = vec3<f32>(0.0);
    for (var i = 0; i < 3; i++) {
        let ghost = params.ghosts[i];
        // За границами изображения диафрагмы выборки RGB дают ноль.
        let displacement = p - sun * ghost.projection.y;
        let dispersion = max(abs(ghost.projection.x - ghost.projection.y), abs(ghost.projection.z - ghost.projection.y));
        let extent = vec2<f32>((1.0 + MAX_PUPIL_BLUR) * abs(ghost.projection.w)) + abs(sun) * dispersion;
        if (any(abs(displacement) > extent)) { continue; }
        for (var ch = 0; ch < 3; ch++) {
            let pupil = (p - sun * ghost.projection[ch]) / ghost.projection.w;
            let reflection = pupil * ghost.barrel.x + clip_sun * ghost.barrel.y;
            // Конечный размер солнца размывает границу его изображения в каждом отражении.
            let blur = clamp(SUN_CORE_RADIUS * abs(ghost.projection[ch] / ghost.projection.w), 0.14, MAX_PUPIL_BLUR);
            flux[ch] += ghost_pupil(pupil, reflection, blur) * ghost.radiance[ch];
        }
    }
    return flux * visible * params.sun_flare.z;
}

fn sat(c: vec3<f32>) -> vec3<f32> {
    return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn r11(c: vec3<f32>) -> vec3<f32> {
    return clamp(c, vec3<f32>(-1.0), vec3<f32>(1.0));
}

// Размытие движения, сведение блума, лист, сепия — по порядку оригинала.
@fragment
fn fs_compose(in: VsOut) -> @location(0) vec4<f32> {
    var c = textureSample(scene, lin, in.uv).rgb;
    // Радиальный сдвиг растёт к углам. Центральная часть кадра остаётся резкой.
    if (params.step.w > 0.0 && params.step.z != 1.0) {
        let radial = in.uv - vec2<f32>(0.5);
        let shift = radial * dot(radial, radial) * 0.015;
        c.r = textureSample(scene, lin, in.uv + shift).r;
        c.b = textureSample(scene, lin, in.uv - shift).b;
    }
    // Сложение света в float может выйти за диапазон LDR, на который рассчитаны эти эффекты.
    c = sat(c);
    if (params.on.x > 0.0) {
        c = sat(mix(c, textureSample(history, lin, in.uv).rgb, params.on.x));
    }
    // Проход истории: без блума, листа и сепии — иначе они копятся по петле.
    if (params.step.z > 0.0) {
        return vec4<f32>(c, 1.0);
    }
    if (params.on.y > 0.0) {
        let b = textureSample(bloom_tex, lin, in.uv);
        var r = r11(b.rgb * params.bloom.y);
        r = r11(c * params.bloom.x + r);
        let glow = r11(vec3<f32>(2.0 * params.bloom.z * b.a));
        c = mix(c, sat(r + glow), params.on.y);
    }
    if (params.sun_optics.y > 0.0) {
        c = mix(c, textureSample(history, lin, in.uv).rgb, params.sun_optics.y);
    }
    if (params.sun_flare.z > 0.0) {
        let flux = lens_flare(in.uv);
        // Суммирование света с мягким ограничением светов в готовом кадре.
        let linear = c * c;
        let headroom = 1.0 - linear;
        c = sqrt(linear + headroom * flux / (headroom + flux + 0.12));
    }
    if (params.on.z > 0.0) {
        c = sat(mix(c, params.mask.rgb, params.mask.a));
    }
    if (params.on.w > 0.0) {
        let lum = dot(c, LUM);
        c = sat(mix(c, lum * params.sepia.rgb, params.sepia.a));
    }
    return vec4<f32>(c, 1.0);
}
"#;

/// Место чисел одного прохода в буфере (выравнивание смещений привязки `min_uniform_buffer_offset_alignment`).
const SLOT: u64 = 256;
type Params = [[[f32; 4]; 16]; 10];

/// Шаг записи истории размытия движения, мс: около 60 раз в секунду, как кадры оригинала.
const HISTORY_MS: u32 = 17;

fn texture(device: &wgpu::Device, label: &str, format: wgpu::TextureFormat, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// Уменьшенные цели: две для блума (`g_tex1`, `g_tex2`) и две истории размытия движения (прошлая и эта).
struct Small {
    div: u32,
    bloom: [wgpu::TextureView; 2],
    history: [wgpu::TextureView; 2],
}

impl Small {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, (width, height): (u32, u32), div: u32) -> Small {
        let t = |label| texture(device, label, format, width / div, height / div);
        Small { div, bloom: [t("post bloom 1"), t("post bloom 2")], history: [t("post history 1"), t("post history 2")] }
    }
}

pub struct PostPass {
    game_bloom: Option<GameBloom>,
    halo_visibility: wgpu::RenderPipeline,
    halo: wgpu::TextureView,
    down: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    compose: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    filter_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Числа проходов: места по `SLOT` байт, пишутся одной записью за кадр.
    params: wgpu::Buffer,
    uploaded: Option<Params>,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    /// Кадр сцены, сведённый из многовыборочного буфера.
    pub scene: wgpu::TextureView,
    small: Small,
    /// Какая из историй — прошлый кадр; `fresh` — была ли она записана прошлым кадром (иначе в ней старый кадр).
    current: usize,
    fresh: bool,
    /// Когда история записана последний раз (`Frame::now`, мс).
    written: Option<u32>,
    /// Группы привязок для блума, сведения, истории и гало. Меняются только с целями.
    binds: Vec<wgpu::BindGroup>,
}

impl PostPass {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32, game: &crate::game::Game) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("post"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let sampler_entry = wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };
        let params_entry = wgpu::BindGroupLayoutEntry { binding: 4, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post"),
            entries: &[tex(0), tex(1), tex(2), sampler_entry, params_entry, tex(5)],
        });
        let filter_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post filter"),
            entries: &[tex(0), sampler_entry, params_entry],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("post"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let filter_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("post filter"), bind_group_layouts: &[&filter_layout], push_constant_ranges: &[] });
        let pipeline = |entry: &str, pipeline_layout: &wgpu::PipelineLayout| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(pipeline_layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(entry), targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })], compilation_options: Default::default() }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("post"), size: SLOT * 10, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        PostPass {
            game_bloom: GameBloom::load(device, game, format, (width, height)),
            halo_visibility: pipeline("fs_halo_visibility", &filter_pipeline_layout),
            halo: texture(device, "post sun visibility", format, 1, 1),
            down: pipeline("fs_down", &filter_pipeline_layout),
            blur: pipeline("fs_blur", &filter_pipeline_layout),
            compose: pipeline("fs_compose", &pipeline_layout),
            layout,
            filter_layout,
            sampler,
            params,
            uploaded: None,
            format,
            size: (width, height),
            scene: texture(device, "post scene", format, width, height),
            small: Small::new(device, format, (width, height), 2),
            current: 0,
            fresh: false,
            written: None,
            binds: Vec::new(),
        }
        .rebound(device)
    }

    /// Группы привязок заново — после смены целей.
    fn rebound(mut self, device: &wgpu::Device) -> Self {
        self.rebind(device);
        self
    }

    fn rebind(&mut self, device: &wgpu::Device) {
        let s = &self.small;
        let mut binds = vec![self.bind_filter(device, &self.scene, 1)];
        for pass in 0..4 {
            binds.push(self.bind_filter(device, &s.bloom[pass % 2], 2 + pass as u64));
        }
        for h in 0..2 {
            binds.push(self.bind(device, &self.halo, &s.history[h], &s.bloom[0], 0));
        }
        for h in 0..2 {
            binds.push(self.bind(device, &self.scene, &s.history[h], &s.bloom[0], 6));
        }
        binds.push(self.bind_filter(device, &self.scene, 7));
        if let Some(game_bloom) = &self.game_bloom {
            for history in &s.history {
                binds.push(self.bind(device, &self.halo, history, &s.bloom[0], 8));
            }
            for original in [&self.scene, &game_bloom.input] {
                binds.push(self.bind_scene(device, &game_bloom.output, &self.halo, original, &s.bloom[0], 0));
            }
        }
        if let Some(game_bloom) = &mut self.game_bloom {
            game_bloom.rebind(device, &self.scene, &s.bloom[0], &self.sampler, &self.params);
        }
        self.binds = binds;
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.size = (width, height);
        self.scene = texture(device, "post scene", self.format, width, height);
        self.small = Small::new(device, self.format, self.size, self.small.div);
        if let Some(game_bloom) = &mut self.game_bloom {
            game_bloom.resize(device, self.format, self.size);
        }
        self.fresh = false;
        self.rebind(device);
    }

    fn bind(&self, device: &wgpu::Device, halo: &wgpu::TextureView, history: &wgpu::TextureView, bloom: &wgpu::TextureView, slot: u64) -> wgpu::BindGroup {
        self.bind_scene(device, &self.scene, halo, history, bloom, slot)
    }

    // Малые проходы читают по одной текстуре. Остальные привязки заставляли wgpu
    // отслеживать лишние ресурсы и менять состояние целей между проходами.
    fn bind_filter(&self, device: &wgpu::Device, input: &wgpu::TextureView, slot: u64) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post filter"),
            layout: &self.filter_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(input) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: self.params_at(slot) },
            ],
        })
    }

    fn params_at(&self, slot: u64) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.params, offset: slot * SLOT, size: wgpu::BufferSize::new(SLOT) })
    }

    fn bind_scene(&self, device: &wgpu::Device, scene: &wgpu::TextureView, halo: &wgpu::TextureView, history: &wgpu::TextureView, bloom: &wgpu::TextureView, slot: u64) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(scene) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(history) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(bloom) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: self.params_at(slot) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(halo) },
            ],
        })
    }

    fn quad(encoder: &mut wgpu::CommandEncoder, label: &str, target: &wgpu::TextureView, pipeline: &wgpu::RenderPipeline, bind: &wgpu::BindGroup) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Кадр из `scene` с графическими и сценарными постэффектами в `target`.
    /// Без размытия движения история не пишется — в следующий раз её альфа не берётся.
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, frame: &Frame, graphics: &crate::graphics::Graphics, sun_flare: [f32; 4], sensor_scale: f32) {
        let div = if graphics.bloom == 1 { 4 } else { 2 };
        if div != self.small.div {
            self.small = Small::new(device, self.format, self.size, div);
            self.fresh = false;
            self.rebind(device);
        }
        let blur_alpha = if self.fresh { frame.blur_alpha } else { 0.0 };
        let (bloom_on, b) = match frame.bloom {
            Some(b) => (b.weight, [b.orig, b.blur, b.intensity, b.threshold]),
            None => (0.0, [0.0; 4]),
        };
        let mask = frame.mask.unwrap_or_default();
        let (sepia_on, sepia) = match frame.sepia {
            Some((c, a)) => (1.0, [c[0], c[1], c[2], a]),
            None => (0.0, [0.0; 4]),
        };
        let on = [blur_alpha, bloom_on, frame.mask.is_some() as u8 as f32, sepia_on];
        // Места: 0 — сведение, 1 — выборка ярких, 2…5 — размытия со своим шагом (`(BloomWidth + 0,25 + проход) / экран`),
        // 6 — история, 7 — оценка видимости солнца.
        let mut slots = Params::default();
        let width = frame.bloom.map_or(0.0, |bl| bl.width);
        for (i, slot) in slots.iter_mut().enumerate() {
            let w = width + 0.25 + i.saturating_sub(2) as f32;
            let step = match i {
                2..=5 => [w / self.size.0 as f32, w / self.size.1 as f32, 0.0, 0.0],
                6 => [0.0, 0.0, 1.0, 0.0],
                8 => [0.0, 0.0, 2.0, graphics.chromatic_aberration as u8 as f32],
                _ => [0.0, 0.0, 0.0, graphics.chromatic_aberration as u8 as f32],
            };
            slot[..7].copy_from_slice(&[on, b, mask, sepia, step, sun_flare, [sensor_scale, 0.0, 0.0, 0.0]]);
        }
        let game_bloom = self.game_bloom.as_ref().filter(|_| frame.bloom.is_some());
        if let Some(shader) = game_bloom {
            slots[0][0][0] = 0.0;
            slots[0][0][1] = 0.0;
            slots[0][4][3] = 0.0;
            slots[0][6][1] = 1.0 - bloom_on;
            shader.constants([b[0], b[1], b[2], 0.0], &mut slots[9]);
        }
        if sun_flare[2] > 0.0 {
            slots[0][7..].copy_from_slice(super::lens::ghosts().as_flattened());
        }
        let bytes = bytemuck::bytes_of(&slots);
        if self.uploaded.as_ref().map(bytemuck::bytes_of) != Some(bytes) {
            queue.write_buffer(&self.params, 0, bytes);
            self.uploaded = Some(slots);
        }
        let (prev, next) = (self.current, 1 - self.current);
        if frame.bloom.is_some() {
            Self::quad(encoder, "post bloom down", &self.small.bloom[0], &self.down, &self.binds[0]);
            // Четыре размытия: 1 → 2, 2 → 1, 1 → 2, 2 → 1; итог — в первой.
            for pass in 0..4 {
                Self::quad(encoder, "post bloom blur", &self.small.bloom[1 - pass % 2], &self.blur, &self.binds[1 + pass]);
            }
        }
        if sun_flare[2] > 0.0 {
            Self::quad(encoder, "post sun visibility", &self.halo, &self.halo_visibility, &self.binds[9]);
        }
        // Без дополнительных эффектов остаток сведения — ограничение RGB. При выводе без FXAA
        // его уже делает grade после точечной выборки, поэтому игровое свечение можно писать сразу туда.
        let direct_bloom = bloom_on == 1.0 && frame.mask.is_none() && frame.sepia.is_none()
            && sun_flare[2] <= 0.0 && frame.film.is_none() && !graphics.fxaa();
        if let Some(game_bloom) = game_bloom {
            let precompose = blur_alpha > 0.0 || graphics.chromatic_aberration;
            if precompose {
                Self::quad(encoder, "post precompose", &game_bloom.input, &self.compose, &self.binds[10 + prev]);
            }
            let bloom_target = if direct_bloom { target } else { &game_bloom.output };
            game_bloom.draw(encoder, precompose, bloom_target);
            if !direct_bloom {
                Self::quad(encoder, "post compose", target, &self.compose, &self.binds[12 + precompose as usize]);
            }
        } else {
            Self::quad(encoder, "post compose", target, &self.compose, &self.binds[5 + prev]);
        }
        // История — 60 раз в секунду (`HISTORY_MS`); первая запись — сразу. Пока альфа 0, история не нужна и не пишется:
        // первый кадр удара её запишет (у оригинала копия каждый кадр — разница в один кадр с альфой у нуля).
        let wanted = frame.motion_blur && frame.blur_alpha > 0.0;
        let due = !self.fresh || self.written.is_none_or(|w| frame.now.wrapping_sub(w) >= HISTORY_MS);
        if wanted && due {
            Self::quad(encoder, "post history", &self.small.history[next], &self.compose, &self.binds[7 + prev]);
            self.current = next;
            self.written = Some(match self.written {
                // Шаг ровно по `HISTORY_MS` без накопления опоздания, но и без догонялок после долгой паузы.
                Some(w) if self.fresh && frame.now.wrapping_sub(w) < 2 * HISTORY_MS => w.wrapping_add(HISTORY_MS),
                _ => frame.now,
            });
        }
        self.fresh = wanted;
    }
}
