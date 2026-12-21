//! Вода и прибой (`Landscape::DrawWaterLayer`, `LoadShoreLine`, `ReBuildShoresVb`, `DrawShoresLayer`).
//! Текстуры, размеры волн и слои пены — из ресурсов игры. Физический уровень воды не меняется.
use super::*;
use crate::formats::{tagged::Tagged, xml};
use anyhow::{ensure, Result};

/// `Weather::DefaultInitialize` / `ReadFromXmlNode`: высоты, размеры, курс и блик воды.
#[derive(Clone, Copy, Debug)]
pub struct Waves {
    pub heights: [f32; 2],
    pub sizes: [f32; 2],
    pub course: f32,
    pub speed: f32,
    pub specular: [f32; 2],
}

impl Default for Waves {
    fn default() -> Self {
        Self {
            heights: [0.0; 2],
            sizes: [0.0; 2],
            course: 0.0,
            speed: 0.0,
            specular: [0.005, 200.0],
        }
    }
}

impl Waves {
    pub fn read(n: &xml::Element) -> Self {
        let d = Self::default();
        let f = |k: &str, default| n.attr_f32(k).filter(|v| v.is_finite()).unwrap_or(default);
        Self {
            heights: [f("waterWaveHSmall", 0.0), f("waterWaveHBig", 0.0)],
            sizes: [f("waterWaveSizeSmall", 0.0), f("waterWaveSizeBig", 0.0)],
            course: f("waterCourseAngle", 0.0),
            speed: f("waterSpeed", 0.0).clamp(0.0, 2.0),
            specular: [
                f("waterSpecularS", d.specular[0]),
                f("waterSpecularM", d.specular[1]),
            ],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    // секунды, улучшенный режим, сила блика, степень блика
    clock: [f32; 4],
    heights: [f32; 4],
    sizes: [f32; 4],
    // scale, shift, непрозрачность, запас
    surf: [f32; 4],
    // Рябь от объектов (`ripples.rs`): угол сетки (x, z), 1 / размер сетки, есть ли рябь.
    ripple: [f32; 4],
    // Накопленная фаза и сглаженная скорость волн погоды; z — «Ультра» (1, `water_ultra.wgsl`).
    motion: [f32; 4],
    // Море «Ультра» (`ocean::Sea`): x — шероховатость ряби мельче каскадов.
    sea: [f32; 4],
    // Стороны каскадов волн «Ультра», м (`ocean::CASCADES`).
    cascades: [f32; 4],
    // Смена погоды (№330): размеры и курс прежних волн (как `sizes`), их высоты и доля новых (`z`; 1 — смены нет).
    prev_sizes: [f32; 4],
    prev_heights: [f32; 4],
}

#[derive(Clone, Copy)]
struct Oscillation {
    constant: f32,
    level: f32,
    amplitude: f32,
    frequency: f32,
}
impl Oscillation {
    fn read(n: &xml::Element, prefix: &str, level: f32) -> Self {
        let f = |suffix: &str, d| {
            n.attr_f32(&format!("{prefix}{suffix}"))
                .filter(|v| v.is_finite())
                .unwrap_or(d)
        };
        Self {
            constant: f("comp", -1.0),
            level: f("level", level),
            amplitude: f("amplitude", 0.25),
            frequency: f("freq", 0.2),
        }
    }
    fn value(self, seconds: f32, phase: f32) -> f32 {
        if self.constant >= 0.0 {
            return self.constant;
        }
        // DrawShoresLayer считает период целым числом миллисекунд.
        let period = (1000.0 / self.frequency).trunc();
        let angle = if period.is_finite() && period > 0.0 {
            (seconds * 1000.0).rem_euclid(period) / period * std::f32::consts::TAU
        } else {
            0.0
        };
        (angle + phase).sin() * self.amplitude + self.level
    }
}

struct Layer {
    buffer: wgpu::Buffer,
    bind: wgpu::BindGroup,
    texture: wgpu::TextureView,
    shift: Oscillation,
    scale: Oscillation,
    phase: f32,
}

pub struct WaterPass {
    layout: wgpu::BindGroupLayout,
    surface_pipeline: wgpu::RenderPipeline,
    surf_pipeline: wgpu::RenderPipeline,
    surface: Option<super::WaterMesh>,
    /// Вода за краем карты (`beyond_edge`) — тем же конвейером, что поверхность.
    beyond: Option<(wgpu::Buffer, u32)>,
    shores: Option<(wgpu::Buffer, u32)>,
    buffer: wgpu::Buffer,
    bind: wgpu::BindGroup,
    layers: Vec<Layer>,
    waves: Waves,
    /// Смена погоды (№330): прежние волны и доля новых — вода смешивает оба рисунка.
    waves_from: Option<(Waves, f32)>,
    seconds: f32,
    wave_phase: f32,
    wave_speed: f32,
    cells: Vec<Vec3>,
    /// Середины и полуразмеры всех кусков воды (тайлы и продление за краем) — отбор камерой (`screen_rect`).
    tiles: Vec<(Vec3, glam::Vec2)>,
    // Для пересборки привязок при смене отражения или преломления (`rebind`).
    big: wgpu::TextureView,
    small: wgpu::TextureView,
    sampler: wgpu::Sampler,
    surf_sampler: wgpu::Sampler,
    heights: wgpu::TextureView,
    /// Рябь улучшенной воды от объектов (№144).
    pub ripples: super::ripples::RipplePass,
    /// Волны «Ультра» спектром (№264).
    pub ocean: super::ocean::Ocean,
}

const SURF_LAYOUT: wgpu::VertexBufferLayout = wgpu::VertexBufferLayout {
    array_stride: 24,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32],
};

impl WaterPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        globals: &wgpu::BindGroupLayout,
        (samples, rays): (u32, bool),
        game: &Game,
        level: &Level,
        reflection: &wgpu::TextureView,
        refraction: &super::refraction::Refraction,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("вода"),
            entries: &[
                uniform_entry(0),
                texture_entry(
                    1,
                    wgpu::TextureViewDimension::D2,
                    wgpu::TextureSampleType::Float { filterable: true },
                ),
                texture_entry(
                    2,
                    wgpu::TextureViewDimension::D2,
                    wgpu::TextureSampleType::Float { filterable: true },
                ),
                sampler_entry(3),
                texture_entry(
                    5,
                    wgpu::TextureViewDimension::D2,
                    wgpu::TextureSampleType::Float { filterable: true },
                ),
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ..texture_entry(4, wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Float { filterable: false })
                },
                texture_entry(
                    6,
                    wgpu::TextureViewDimension::D2,
                    wgpu::TextureSampleType::Float { filterable: true },
                ),
                texture_entry(
                    7,
                    wgpu::TextureViewDimension::D2,
                    wgpu::TextureSampleType::Float { filterable: false },
                ),
                texture_entry(
                    8,
                    wgpu::TextureViewDimension::D2,
                    wgpu::TextureSampleType::Float { filterable: true },
                ),
                // Волны «Ультра» (`ocean.rs`): ход двигает сетку — и в вершинах.
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ..texture_entry(9, wgpu::TextureViewDimension::D2Array, wgpu::TextureSampleType::Float { filterable: true })
                },
                texture_entry(10, wgpu::TextureViewDimension::D2Array, wgpu::TextureSampleType::Float { filterable: true }),
                texture_entry(11, wgpu::TextureViewDimension::D2Array, wgpu::TextureSampleType::Float { filterable: true }),
                wgpu::BindGroupLayoutEntry { visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ..sampler_entry(12) },
            ],
        });
        let (surface_pipeline, surf_pipeline) =
            Self::pipelines(device, format, globals, &layout, samples, rays);
        let key = |name: &str, default: &str| {
            level
                .keys
                .get(name)
                .cloned()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        let texture = |path: &Path, neutral: [u8; 4]| {
            let tex = dds::load(path).unwrap_or_else(|e| {
                eprintln!("вода: {e:#}");
                dds::Texture::from_rgba(1, 1, neutral.to_vec())
            });
            // Карты нормалей — линейные значения, а не цвет sRGB.
            let tex = dds::Texture::from_rgba(tex.width, tex.height, tex.decode_rgba());
            upload_texture(device, queue, &tex)
        };
        let big = texture(
            &game
                .root
                .join("data/weathertexs")
                .join(key("WATERBIGTEX", "Water.tga")),
            [128, 128, 255, 255],
        );
        let small = texture(
            &game
                .root
                .join("data/weathertexs")
                .join(key("WATERSMALLTEX", "WaterSm.tga")),
            [128, 128, 255, 255],
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("волны"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let surf_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("прибой"),
            // Landscape::Load: TM_WRAP_S/T = 3 (D3DTADDRESS_CLAMP).
            // Повтор по поперечной координате возвращает ушедшую на берег пену обратно.
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let buffer = params_buffer(device);
        let heights = super::height_texture(device, queue, level);
        let ripples = super::ripples::RipplePass::new(device, &level.water);
        let ocean = super::ocean::Ocean::new(device);
        let surface_bind = bind(
            device, &layout, &buffer, &big, &small, &sampler, &heights, reflection, refraction, &ripples.view, &ocean,
        );
        let beach = xml::load(&level.dir.join(key("BEACHSETS", "Beachsets.xml")))
            .or_else(|_| xml::load(&game.root.join("data/Beachsets.xml")));
        let mut layers = Vec::new();
        if let Ok(beach) = beach {
            for n in beach.children_named("Wave") {
                let Some(path) = n.attr("texture") else {
                    continue;
                };
                let tex = texture(&game.resolve(path), [0; 4]);
                let buffer = params_buffer(device);
                let bind = bind(
                    device,
                    &layout,
                    &buffer,
                    &tex,
                    &tex,
                    &surf_sampler,
                    &heights,
                    reflection,
                    refraction,
                    &ripples.view,
                    &ocean,
                );
                layers.push(Layer {
                    buffer,
                    bind,
                    texture: tex,
                    shift: Oscillation::read(n, "t", 0.1),
                    scale: Oscillation::read(n, "s", 2.0),
                    phase: n.attr_f32("tphase").unwrap_or(0.0),
                });
            }
        }
        let shoreline = level.dir.join(key("SHORELINE", "ShoreLine.bin"));
        let lines = std::fs::read(&shoreline)
            .map_err(anyhow::Error::from)
            .and_then(|b| read_shores(&b))
            .unwrap_or_else(|e| {
                eprintln!("прибой {}: {e:#}; строим по рельефу", shoreline.display());
                generate_shores(level)
            });
        let vertices = shore_vertices(level, &lines);
        println!(
            "прибой: {} линий, {} треугольников, {} слоёв",
            lines.len(),
            vertices.len() / 18,
            layers.len()
        );
        let shores = (!vertices.is_empty()).then(|| {
            (
                vertex_buffer(device, &vertices),
                (vertices.len() / 6) as u32,
            )
        });
        let beyond = beyond_edge(&level.water, |x, z| level.terrain.height(x, z));
        let beyond_vertices = beyond_mesh(&beyond, level.water.side as f32 * TILE);
        if !beyond.is_empty() {
            println!("вода за краем карты: {} кусков", beyond.len());
        }
        let waves = xml::load(&game.root.join("data/weather.xml"))
            .ok()
            .and_then(|r| {
                r.children_named("WeatherItem")
                    .find(|n| n.attr("name") == level.keys.get("WEATHERTYPE").map(String::as_str))
                    .map(Waves::read)
            })
            .unwrap_or_default();
        Self {
            layout,
            surface_pipeline,
            surf_pipeline,
            surface: super::water_mesh(device, level),
            beyond: (!beyond_vertices.is_empty())
                .then(|| (vertex_buffer(device, &beyond_vertices), (beyond_vertices.len() / 3) as u32)),
            shores,
            buffer,
            bind: surface_bind,
            layers,
            waves,
            waves_from: None,
            seconds: 0.0,
            wave_phase: 0.0,
            wave_speed: waves.speed,
            cells: level
                .water
                .levels
                .iter()
                .enumerate()
                .filter_map(|(i, &q)| {
                    let x = (i % level.water.side) as f32 * TILE + TILE * 0.5;
                    let z = (i / level.water.side) as f32 * TILE + TILE * 0.5;
                    let y = q as f32 * WATER_STEP;
                    (q > 0 && level.terrain.height(x, z) < y).then_some(Vec3::new(x, y, z))
                })
                .collect(),
            tiles: level
                .water
                .levels
                .iter()
                .enumerate()
                .filter(|(_, &q)| q > 0)
                .map(|(i, &q)| {
                    let x = (i % level.water.side) as f32 * TILE + TILE * 0.5;
                    let z = (i / level.water.side) as f32 * TILE + TILE * 0.5;
                    (Vec3::new(x, q as f32 * WATER_STEP, z), glam::Vec2::splat(TILE * 0.5))
                })
                .chain(beyond.iter().map(|&[x0, z0, x1, z1, y]| {
                    let half = glam::Vec2::new(x1 - x0, z1 - z0) * 0.5;
                    (Vec3::new(x0 + half.x, y, z0 + half.y), half)
                }))
                .collect(),
            big,
            small,
            sampler,
            surf_sampler,
            heights,
            ripples,
            ocean,
        }
    }

    /// Привязки заново: отражение (`planar.rs`) или преломление (`refraction.rs`) сменили текстуры.
    pub fn rebind(
        &mut self,
        device: &wgpu::Device,
        reflection: &wgpu::TextureView,
        refraction: &super::refraction::Refraction,
    ) {
        self.bind = bind(
            device, &self.layout, &self.buffer, &self.big, &self.small, &self.sampler, &self.heights,
            reflection, refraction, &self.ripples.view, &self.ocean,
        );
        for layer in &mut self.layers {
            layer.bind = bind(
                device, &self.layout, &layer.buffer, &layer.texture, &layer.texture, &self.surf_sampler,
                &self.heights, reflection, refraction, &self.ripples.view, &self.ocean,
            );
        }
    }

    /// Есть ли вода на карте вообще.
    pub fn has_surface(&self) -> bool {
        self.surface.is_some()
    }

    /// Прямоугольник кадра `size` (x, y, ширина, высота в точках), где видна вода: тайлы в пирамиде камеры `view_proj`
    /// не глубже `far` (как отбор клеток моделей). `None` — воды в кадре нет.
    pub fn screen_rect(&self, view_proj: Mat4, at: Vec3, forward: Vec3, far: f32, size: (u32, u32)) -> Option<[u32; 4]> {
        let planes = side_planes(view_proj);
        let (mut lo, mut hi) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
        let mut any = false;
        for &(c, half) in &self.tiles {
            // Полудиагональ куска плюс запас на волны (у «Ультра» гребни сходятся до ~2 м по высоте и вбок).
            let radius = half.length() * 1.06 + 2.0;
            if !planes.iter().all(|p| p.truncate().dot(c) + p.w >= -radius) || (c - at).dot(forward) - radius > far {
                continue;
            }
            any = true;
            for corner in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let p = view_proj * c.extend(1.0) + view_proj * Vec3::new(corner.0 * half.x, 0.0, corner.1 * half.y).extend(0.0);
                if p.w <= 0.1 {
                    // Тайл у камеры или за ней — весь кадр.
                    return Some([0, 0, size.0, size.1]);
                }
                let ndc = glam::Vec2::new(p.x, p.y) / p.w;
                lo = lo.min(ndc);
                hi = hi.max(ndc);
            }
        }
        if !any {
            return None;
        }
        // В точки кадра (y вниз) с запасом на смещение дна волнами.
        let (w, h) = (size.0 as f32, size.1 as f32);
        let x0 = ((lo.x * 0.5 + 0.5) * w - 64.0).clamp(0.0, w) as u32;
        let x1 = ((hi.x * 0.5 + 0.5) * w + 64.0).clamp(0.0, w) as u32;
        let y0 = ((0.5 - hi.y * 0.5) * h - 64.0).clamp(0.0, h) as u32;
        let y1 = ((0.5 - lo.y * 0.5) * h + 64.0).clamp(0.0, h) as u32;
        (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
    }

    fn pipelines(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        globals: &wgpu::BindGroupLayout,
        layout: &wgpu::BindGroupLayout,
        samples: u32,
        rays: bool,
    ) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
        let make = |label, source, buffers: &[wgpu::VertexBufferLayout]| {
            pipeline(
                device,
                format,
                samples,
                PipelineSpec {
                    label,
                    source,
                    layouts: &[globals, layout],
                    buffers,
                    cull: false,
                    blend: true,
                    bias: label == "прибой",
                    underlay: false,
                    coverage: None,
                    model_shader: ModelShader::General,
                },
            )
        };
        (
            make("вода", &water_source(rays), &[POSITION_LAYOUT]),
            make("прибой", crate::render::wgsl::SURF, &[SURF_LAYOUT]),
        )
    }

    pub fn set_samples(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        globals: &wgpu::BindGroupLayout,
        samples: u32,
        rays: bool,
    ) {
        (self.surface_pipeline, self.surf_pipeline) =
            Self::pipelines(device, format, globals, &self.layout, samples, rays);
    }

    pub fn weather(&mut self, waves: Waves, from: Option<(Waves, f32)>, seconds: f32) {
        let dt = (seconds - self.seconds).clamp(0.0, 1.0);
        // Накопленная фаза не скачет при смене погоды; сила меняется плавно.
        let speed = from.map_or(waves.speed, |(old, t)| old.speed + (waves.speed - old.speed) * t);
        self.wave_speed += (speed - self.wave_speed) * (1.0 - (-dt / 3.0).exp());
        self.wave_phase += dt * self.wave_speed;
        self.waves = waves;
        self.waves_from = from;
        self.seconds = seconds;
    }

    /// Шаги ряби от объектов (`ripples.rs`) по часам воды: `bodies` — показанные подвижные, `on` — улучшенная вода в
    /// кадре.
    pub fn ripple_frame(
        &mut self,
        queue: &wgpu::Queue,
        camera: &Camera,
        bodies: impl Iterator<Item = (usize, Mat4, [Vec3; 2])>,
        on: bool,
    ) {
        self.ripples.frame(queue, self.seconds, camera.pos, camera.forward(), bodies, on);
    }

    /// Для карт с разными уровнями воды отражается ближайший видимый водоём, остальные используют SSR/небо.
    /// Видимая клетка — в пирамиде кадра (`planes`) и не глубже конца тумана `far`, как отбор моделей в `visible_ranges`.
    /// №196: прежде годилась любая клетка впереди полупространством — на r1m1 вода «впереди» почти всегда, и зеркальный
    /// проход (вся сцена второй раз, 1,5 мс видеокарты в 2K) шёл в кадрах без воды.
    pub fn plane(&self, camera: &Camera, planes: &[glam::Vec4; 4], far: f32) -> Option<f32> {
        let forward = camera.forward();
        // Шар клетки: половина диагонали квадрата `TILE` и запас на волны.
        let radius = TILE * std::f32::consts::FRAC_1_SQRT_2 + 2.0;
        self.cells
            .iter()
            .filter(|p| camera.pos.y > p.y + 0.1 && (**p - camera.pos).dot(forward) - radius <= far
                && planes.iter().all(|pl| pl.truncate().dot(**p) + pl.w >= -radius))
            .min_by(|a, b| {
                a.distance_squared(camera.pos)
                    .total_cmp(&b.distance_squared(camera.pos))
            })
            .map(|p| p.y)
    }

    /// `refracted` — в этом кадре под воду снято преломление (`refraction.rs`): режим 2 шейдера вместо альфы.
    pub fn prepare(&mut self, queue: &wgpu::Queue, quality: crate::graphics::Water, plane: Option<f32>, refracted: bool) {
        let improved = quality != crate::graphics::Water::Original;
        let ultra = quality == crate::graphics::Water::Ultra;
        let mut w = self.waves;
        // Смена погоды (№330): блик и курс — долей новых (курс — кратчайшим поворотом; «Ультра» строит по нему
        // спектр), рисунки карт нормалей — оба (`prev_*`).
        let (old, share) = self.waves_from.unwrap_or((w, 1.0));
        for i in 0..2 {
            w.specular[i] = old.specular[i] + (w.specular[i] - old.specular[i]) * share;
        }
        let turn = (w.course - old.course + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let course = old.course + turn * share;
        let sea = super::ocean::Sea::new(self.wave_speed);
        if ultra && refracted {
            self.ocean.prepare(queue, self.seconds, &sea, course);
        }
        let mut p = Params {
            clock: [
                self.seconds,
                if improved && refracted { 2.0 } else { improved as u8 as f32 },
                w.specular[0],
                w.specular[1],
            ],
            heights: [
                w.heights[0],
                w.heights[1],
                plane.is_some() as u8 as f32,
                plane.unwrap_or(0.0),
            ],
            sizes: [w.sizes[0], w.sizes[1], w.course.cos(), w.course.sin()],
            surf: [1.0, 0.0, 192.0 / 255.0, 0.0],
            ripple: if improved { self.ripples.params() } else { [0.0; 4] },
            motion: [self.wave_phase, self.wave_speed, ultra as u8 as f32, 0.0],
            sea: [sea.micro, 0.0, 0.0, 0.0],
            cascades: [super::ocean::CASCADES[0], super::ocean::CASCADES[1], super::ocean::CASCADES[2], 0.0],
            prev_sizes: [old.sizes[0], old.sizes[1], old.course.cos(), old.course.sin()],
            prev_heights: [old.heights[0], old.heights[1], share, 0.0],
        };
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&p));
        // Решение пользователя 29.10.2026: улучшенный прибой спокойнее, в 2,5 раза медленнее.
        p.clock[0] = self.seconds * if improved { 0.4 } else { 1.0 };
        for layer in &self.layers {
            // В оригинале обе осцилляции используют tphase, хотя в XML есть и sphase.
            p.surf[0] = layer.scale.value(p.clock[0], layer.phase);
            p.surf[1] = layer.shift.value(p.clock[0], layer.phase);
            queue.write_buffer(&layer.buffer, 0, bytemuck::bytes_of(&p));
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some((vertices, indices, count)) = &self.surface {
            pass.set_pipeline(&self.surface_pipeline);
            pass.set_bind_group(1, &self.bind, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..*count, 0, 0..1);
        }
        if let Some((vertices, count)) = &self.beyond {
            pass.set_pipeline(&self.surface_pipeline);
            pass.set_bind_group(1, &self.bind, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..*count, 0..1);
        }
        if let Some((vertices, count)) = &self.shores {
            pass.set_pipeline(&self.surf_pipeline);
            pass.set_vertex_buffer(0, vertices.slice(..));
            for layer in &self.layers {
                pass.set_bind_group(1, &layer.bind, &[]);
                pass.draw(0..*count, 0..1);
            }
        }
    }
}

fn params_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("параметры воды"),
        size: std::mem::size_of::<Params>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// У всех уровней воды общий расчёт отражения, в том числе у модуля «Ультра».
fn water_source(rays: bool) -> std::borrow::Cow<'static, str> {
    const BASE: &str = concat!(include_str!("water.wgsl"), "\n", include_str!("water_ultra.wgsl"));
    if !rays {
        return BASE.into();
    }
    let source = BASE.replace("// @RT_WATER_REFLECT", r#"
    if (g.options.z > 3.5) {
        // Наклоны мелких волн сильно сдвигают отражение далёкого берега. С удалением
        // усредняем их влияние на отражение, сохраняя рябь в преломлении и блике.
        let close = 1.0 - smoothstep(12.0, 85.0, distance(g.camera.xyz, world));
        let tilt = slope * mix(0.12, 0.55, close);
        let filtered = normalize(vec3<f32>(tilt.x, 1.0, tilt.y));
        return rt_water_reflect(world, reflect(-view, filtered), level);
    }"#);
    format!("{}\n{source}", crate::render::wgsl::RAYTRACE).into()
}

fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
    big: &wgpu::TextureView,
    small: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    heights: &wgpu::TextureView,
    reflection: &wgpu::TextureView,
    refraction: &super::refraction::Refraction,
    ripples: &wgpu::TextureView,
    ocean: &super::ocean::Ocean,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("вода"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(big),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(small),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(heights),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(reflection),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&refraction.color),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&refraction.depth),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(ripples),
            },
            wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&ocean.disp) },
            wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&ocean.slope) },
            wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&ocean.jac) },
            wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::Sampler(&ocean.sampler) },
        ],
    })
}

/// `Landscape::LoadShoreLine`: SFF v1, чанк 1 = число линий, затем число точек и CVector каждой.
fn read_shores(bytes: &[u8]) -> Result<Vec<Vec<Vec3>>> {
    let file = Tagged::parse(bytes)?;
    ensure!(
        file.title() == "SFF" && file.version() == 1,
        "нужен SFF версии 1"
    );
    let mut r = file.require(1)?;
    let count = r.u32()? as usize;
    ensure!(count <= r.remaining() / 4, "число линий выходит за чанк");
    let mut lines = Vec::with_capacity(count);
    for _ in 0..count {
        let count = r.u32()? as usize;
        ensure!(count <= r.remaining() / 12, "число точек выходит за чанк");
        let mut line = Vec::with_capacity(count);
        for _ in 0..count {
            let p = Vec3::from_array(r.vec3()?);
            ensure!(p.is_finite(), "нечисловая точка берега");
            line.push(p);
        }
        lines.push(line);
    }
    Ok(lines)
}

/// Оба конца отрезка — в 12 м от одного края карты.
fn along_edge(a: Vec3, b: Vec3, size: f32) -> bool {
    const NEAR: f32 = 12.0;
    (a.x < NEAR && b.x < NEAR)
        || (a.z < NEAR && b.z < NEAR)
        || (a.x > size - NEAR && b.x > size - NEAR)
        || (a.z > size - NEAR && b.z > size - NEAR)
}

fn shore_vertices(level: &Level, lines: &[Vec<Vec3>]) -> Vec<f32> {
    let size = level.water.side as f32 * TILE;
    let mut out = Vec::new();
    for line in lines.iter().filter(|l| l.len() >= 2) {
        let closed = line[0].distance(*line.last().unwrap()) < 0.1;
        let mut pairs = Vec::new();
        let mut distance = 0.0;
        for (i, &p) in line.iter().enumerate() {
            if i > 0 {
                distance += p.distance(line[i - 1]);
            }
            let dir = if i + 1 < line.len() {
                line[i + 1] - p
            } else {
                p - line[i - 1]
            }
            .normalize_or_zero();
            let mut side = Vec3::new(dir.z, 0.0, -dir.x);
            if level.terrain.height(p.x + side.x * 7.0, p.z + side.z * 7.0) > p.y {
                side = -side;
            }
            let water = p + side * 7.0;
            let mut beach = p - side * 3.0;
            beach.y = (beach.y + 2.0).min(level.terrain.height(beach.x, beach.z));
            // Геометрия и поперечная UV оригинала; вдоль берега — непрерывная координата для улучшенного режима.
            pairs.push((
                [beach.x, beach.y, beach.z, (i & 1) as f32, 1.0, distance],
                [water.x, water.y, water.z, (i & 1) as f32, 0.0, distance],
            ));
        }
        if closed {
            let last = pairs.len() - 1;
            let u = pairs[last].0[3];
            let d = pairs[last].0[5];
            let mut pair = pairs[0];
            for v in [&mut pair.0, &mut pair.1] {
                v[3] = u;
                v[5] = d;
            }
            pairs[last] = pair;
        }
        for (k, p) in pairs.windows(2).enumerate() {
            // Берег вдоль самого края карты — кромка рельефа, срезанная при отрисовке (`drawn_heights`): за ней
            // море продолжается (#71), прибой там висел бы светлой нитью на горизонте.
            if along_edge(line[k], line[k + 1], size) {
                continue;
            }
            for v in [p[0].0, p[0].1, p[1].0, p[1].0, p[0].1, p[1].1] {
                out.extend_from_slice(&v);
            }
        }
    }
    out
}

/// Полоса подряд идущих клеток воды у края, с которой сторона — море, а не устье реки.
const SEA_RUN: usize = 16;
/// Ряды продления от края, м: мельче у карты, крупнее вдали. Последний — дальность камеры (`Camera::far`).
const REACH: [f32; 7] = [0.0, 256.0, 512.0, 1024.0, 2048.0, 4096.0, 8192.0];
/// Длина куска продления вдоль края, м.
const ALONG: f32 = 512.0;

/// Вода за краем карты (#71, у оригинала нет — море там обрывается в пустоту): прямоугольники
/// `[x0, z0, x1, z1, y]` на уровне моря. Сторона продлевается, если у неё есть морская полоса
/// (`SEA_RUN`), — целиком, вместе с сушей выше уровня воды: иначе за горой у края остаётся клин
/// пустоты над горизонтом. Не продлевается сухая низина ниже уровня — вода висела бы полкой над ней.
/// Угол за картой достаётся одной стороне, чтобы полупрозрачная вода не легла дважды.
pub(super) fn beyond_edge(water: &crate::level::Water, height: impl Fn(f32, f32) -> f32) -> Vec<[f32; 5]> {
    let n = water.side;
    if n == 0 {
        return Vec::new();
    }
    let size = n as f32 * TILE;
    let at = |row: usize, col: usize| water.levels[row * n + col];
    // Стороны: клетки края по возрастанию координаты вдоль, идёт ли край вдоль x, где он (0 или size), куда наружу.
    let sides: [(Vec<u16>, bool, f32, f32); 4] = [
        ((0..n).map(|c| at(0, c)).collect(), true, 0.0, -1.0),
        ((0..n).map(|c| at(n - 1, c)).collect(), true, size, 1.0),
        ((0..n).map(|r| at(r, 0)).collect(), false, 0.0, -1.0),
        ((0..n).map(|r| at(r, n - 1)).collect(), false, size, 1.0),
    ];
    // Уровень у карты один (`water.raw` всех карт игры); берём самый частый на краю.
    let mut counts = std::collections::BTreeMap::new();
    for q in sides.iter().flat_map(|s| s.0.iter()).filter(|&&q| q > 0) {
        *counts.entry(*q).or_insert(0usize) += 1;
    }
    let Some((&q, _)) = counts.iter().max_by_key(|(_, &c)| c) else {
        return Vec::new();
    };
    let y = q as f32 * WATER_STEP;
    let far = *REACH.last().unwrap();
    let edge = size - 0.01;
    // Углы за картой: (низ вдоль x, низ вдоль z) — занят ли.
    let mut corners = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (cells, along_x, line, out_sign) in &sides {
        let run = cells.split(|&c| c == 0).map(<[u16]>::len).max().unwrap_or(0);
        if run < SEA_RUN {
            continue;
        }
        let keep: Vec<bool> = (0..n)
            .map(|i| {
                if cells[i] > 0 {
                    return true;
                }
                let a = i as f32 * TILE;
                let mean = [0.0, 0.5, 1.0]
                    .iter()
                    .map(|t| {
                        let s = (a + t * TILE).min(edge);
                        let l = line.min(edge);
                        if *along_x { height(s, l) } else { height(l, s) }
                    })
                    .sum::<f32>()
                    / 3.0;
                mean >= y
            })
            .collect();
        // Отрезки вдоль края.
        let mut spans = Vec::new();
        let mut i = 0;
        while i < n {
            if !keep[i] {
                i += 1;
                continue;
            }
            let start = i;
            while i < n && keep[i] {
                i += 1;
            }
            let mut a = start as f32 * TILE;
            let mut b = i as f32 * TILE;
            // Угол — (у x = 0?, у z = 0?) по концу стороны и её краю.
            let corner = |low: bool| if *along_x { (low, *line == 0.0) } else { (*line == 0.0, low) };
            if start == 0 && corners.insert(corner(true)) {
                a = -far;
            }
            if i == n && corners.insert(corner(false)) {
                b = size + far;
            }
            spans.push((a, b));
        }
        for (a, b) in spans {
            let mut s = a;
            while s < b {
                // Кусок не переходит угол карты: прилегающие к ней режутся по тайлам (`beyond_mesh`).
                let mut e = (s + ALONG).min(b);
                for cut in [0.0, size] {
                    if s < cut && cut < e {
                        e = cut;
                    }
                }
                for r in REACH.windows(2) {
                    let (c0, c1) = (line + out_sign * r[0], line + out_sign * r[1]);
                    let (c0, c1) = (c0.min(c1), c0.max(c1));
                    out.push(if *along_x { [s, c0, e, c1, y] } else { [c0, s, c1, e, y] });
                }
                s = e;
            }
        }
    }
    out
}

/// Высоты сетки рельефа для отрисовки (`terrain_mesh`): крайняя вершина над водой, у которой соседняя вершина внутрь
/// карты под водой, опущена до соседней — кромка в клетку шириной торчала из моря полоской (r1m4 у выезда в r3m1,
/// r3m3, r2m2, r1m2; решение пользователя 02.11.2026, #71). Физика и высоты игры — по данным.
pub(super) fn drawn_heights(level: &Level) -> Vec<f32> {
    let terrain = &level.terrain;
    let n = terrain.n;
    let mut out = terrain.heights.clone();
    if n < 3 {
        return out;
    }
    let last = n - 1;
    let step = |v: usize| if v == 0 { 1 } else if v == last { last - 1 } else { v };
    for i in 0..n {
        for (col, row) in [(i, 0), (i, last), (0, i), (last, i)] {
            // Соседняя вершина на шаг внутрь карты (у угла — по диагонали).
            let (c, r) = (step(col), step(row));
            let inner = terrain.at(c, r);
            let water = level.water.level_at(c as f32 * crate::level::CELL, r as f32 * crate::level::CELL);
            if water > 0.0 && inner < water && terrain.at(col, row) > water {
                out[row * n + col] = inner;
            }
        }
    }
    out
}

/// Кольца дна за краем рельефа, м от него: у края — шагом сетки высот, дальше растут до конца воды за краем.
const SEABED_RINGS: [f32; 11] = [8.0, 16.0, 32.0, 64.0, 128.0, 256.0, 512.0, 1024.0, 2048.0, 4096.0, 8200.0];
/// На каком расстоянии от края суша за ним уходит под воду, м.
const SEABED_DROP: f32 = 96.0;

/// Дно под водой за краем карты (#71): без него сквозь полупрозрачную воду видно небо, а пологий взгляд у края
/// уходит за конец рельефа раньше дна — светлая полоса. Одна сетка вокруг рельефа: вдоль сторон вершины через
/// клетку высот, как крайний ряд `terrain_mesh` (без Т-стыков), наружу — кольца `SEABED_RINGS`. Высота — крайний ряд
/// рельефа; суша и мель уходят за `SEABED_DROP` вниз до обычной глубины моря у края, чтобы за горой у края не
/// тянулось плато. Клетка есть только под водой за краем (`beyond_edge`). Рисует шейдер земли: цвет — крайний ряд.
/// Вершины `[x, y, z]` и индексы треугольников с обходом `terrain_mesh`, номера — от `base`.
pub(super) fn seabed_beyond(level: &Level, heights: &[f32], pieces: &[[f32; 5]], base: u32) -> (Vec<f32>, Vec<u32>) {
    let terrain = &level.terrain;
    let at = |col: usize, row: usize| heights[row * terrain.n + col];
    let (Some(first), true) = (pieces.first(), terrain.n > 1) else {
        return (Vec::new(), Vec::new());
    };
    let water = first[4];
    let size = level.water.side as f32 * TILE;
    let end = (terrain.n - 1) as f32 * crate::level::CELL;
    // Обычная глубина моря у края — середина глубин крайних вершин под водой.
    let last = terrain.n - 1;
    let mut depths: Vec<f32> = (0..terrain.n)
        .flat_map(|i| [at(i, 0), at(i, last), at(0, i), at(last, i)])
        .filter(|&h| h < water)
        .map(|h| water - h)
        .collect();
    depths.sort_by(f32::total_cmp);
    let floor = water - depths.get(depths.len() / 2).copied().unwrap_or(10.0).max(2.0);
    let mut lines: Vec<f32> = SEABED_RINGS.iter().rev().map(|r| -r).collect();
    lines.extend((0..terrain.n).map(|i| i as f32 * crate::level::CELL));
    lines.extend(SEABED_RINGS.iter().map(|r| end + r));
    let k = lines.len();
    let height = |x: f32, z: f32| {
        let col = ((x.clamp(0.0, end) / crate::level::CELL).round() as usize).min(last);
        let row = ((z.clamp(0.0, end) / crate::level::CELL).round() as usize).min(last);
        let edge = at(col, row);
        let d = glam::Vec2::new((-x).max(x - end).max(0.0), (-z).max(z - end).max(0.0)).length();
        let t = (d / SEABED_DROP).clamp(0.0, 1.0);
        let t = t * t * (3.0 - 2.0 * t);
        edge + (edge.min(floor) - edge) * t
    };
    // Под водой за краем: точка, вынесенная за край воды карты, попадает в кусок воды за краем.
    let covered = |x: f32, z: f32| {
        let push = |v: f32| if v < 0.0 { v.min(-1.0) } else if v > end { v.max(size + 1.0) } else { v };
        let (x, z) = (push(x), push(z));
        pieces.iter().any(|p| x >= p[0] && x <= p[2] && z >= p[1] && z <= p[3])
    };
    let mut index = std::collections::HashMap::new();
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut vertex = |i: usize, j: usize, vertices: &mut Vec<f32>| -> u32 {
        *index.entry((i, j)).or_insert_with(|| {
            let (x, z) = (lines[i], lines[j]);
            vertices.extend_from_slice(&[x, height(x, z), z]);
            base + (vertices.len() / 3 - 1) as u32
        })
    };
    for j in 0..k - 1 {
        for i in 0..k - 1 {
            let (x0, x1, z0, z1) = (lines[i], lines[i + 1], lines[j], lines[j + 1]);
            let inside = x0 >= 0.0 && x1 <= end && z0 >= 0.0 && z1 <= end;
            if inside || !covered((x0 + x1) * 0.5, (z0 + z1) * 0.5) {
                continue;
            }
            let a = vertex(i, j, &mut vertices);
            let b = vertex(i + 1, j, &mut vertices);
            let c = vertex(i, j + 1, &mut vertices);
            let d = vertex(i + 1, j + 1, &mut vertices);
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    (vertices, indices)
}

/// Сетка воды за краем без щелей: одна решётка вокруг карты — вдоль сторон через тайл, как у тайлов воды карты,
/// наружу — ряды `REACH`; клетка — если её середина в куске воды за краем. Т-стык издали даёт щели в точку, а
/// перекрытие — двойную полупрозрачную воду.
fn beyond_mesh(pieces: &[[f32; 5]], size: f32) -> Vec<f32> {
    let Some(first) = pieces.first() else {
        return Vec::new();
    };
    let y = first[4];
    let mut lines: Vec<f32> = REACH[1..].iter().rev().map(|r| -r).collect();
    lines.extend((0..=(size / TILE) as usize).map(|i| i as f32 * TILE));
    lines.extend(REACH[1..].iter().map(|r| size + r));
    let mut out = Vec::new();
    for j in 0..lines.len() - 1 {
        for i in 0..lines.len() - 1 {
            let (x0, x1, z0, z1) = (lines[i], lines[i + 1], lines[j], lines[j + 1]);
            let (cx, cz) = ((x0 + x1) * 0.5, (z0 + z1) * 0.5);
            let inside = cx > 0.0 && cx < size && cz > 0.0 && cz < size;
            if inside || !pieces.iter().any(|p| cx >= p[0] && cx <= p[2] && cz >= p[1] && cz <= p[3]) {
                continue;
            }
            for (x, z) in [(x0, z0), (x0, z1), (x1, z0), (x1, z0), (x0, z1), (x1, z1)] {
                out.extend_from_slice(&[x, y, z]);
            }
        }
    }
    out
}

/// При отсутствии SFF — изолиния уровня воды по треугольникам рельефа, без записи в data.
fn generate_shores(level: &Level) -> Vec<Vec<Vec3>> {
    let mut lines = Vec::new();
    for z in 0..level.terrain.n - 1 {
        for x in 0..level.terrain.n - 1 {
            let x = x as f32 * crate::level::CELL;
            let z = z as f32 * crate::level::CELL;
            let y = level.water.level_at(x + 4.0, z + 4.0);
            if y <= 0.0 {
                continue;
            }
            let p = [(x, z), (x + 8.0, z), (x, z + 8.0), (x + 8.0, z + 8.0)]
                .map(|(x, z)| Vec3::new(x, level.terrain.height(x, z), z));
            for tri in [[p[0], p[1], p[2]], [p[1], p[3], p[2]]] {
                let mut hit = Vec::new();
                for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                    if (a.y < y) != (b.y < y) {
                        hit.push(a.lerp(b, (y - a.y) / (b.y - a.y)));
                    }
                }
                if hit.len() == 2 && hit[0].distance_squared(hit[1]) > 0.001 {
                    lines.push(hit);
                }
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    #[test]
    fn water_ray_shader_has_shared_reflection() {
        let source = format!("{}\n{}", crate::render::wgsl::GLOBALS, super::water_source(true));
        assert!(source.contains("return rt_water_reflect(world, reflect(-view, filtered), level);"));
        let module = wgpu::naga::front::wgsl::parse_str(&source).expect("шейдер воды с лучами");
        assert!(module.entry_points.iter().any(|entry| entry.name == "fs"));
    }
    use super::*;

    #[test]
    fn surf_constants_and_original_phase() {
        let n = xml::parse("<Wave tcomp=\"0.3\" slevel=\"2\" samplitude=\"0.9\" sfreq=\"0.2\"/>")
            .unwrap();
        let shift = Oscillation::read(&n, "t", 0.1);
        assert_eq!(shift.value(1.25, 0.8), 0.3);
        let scale = Oscillation::read(&n, "s", 2.0);
        assert!((scale.value(1.25, 0.0) - 2.9).abs() < 1e-5);
        assert!((scale.value(6.25, 0.0) - 2.9).abs() < 1e-5);
        assert!(scale.value(0.0, 0.8) > 2.6);
    }

    #[test]
    fn shore_files_are_checked_before_allocating() {
        assert!(read_shores(&[]).is_err());
        // SFF v1: каталог из трёх записей, одна линия из двух точек.
        let mut bytes = b"ecbnt,t\0".to_vec();
        for word in [3u32, 0xf001, 4, 60, 0, 0xf002, 4, 64, 0, 1, 32, 68, 0,
                     u32::from_le_bytes(*b"SFF\0"), 1, 1, 2] {
            bytes.extend(word.to_le_bytes());
        }
        for v in [1f32, 2., 3., 4., 5., 6.] {
            bytes.extend(v.to_le_bytes());
        }
        assert_eq!(read_shores(&bytes).unwrap(), [vec![Vec3::new(1., 2., 3.), Vec3::new(4., 5., 6.)]]);
        assert!(read_shores(&bytes[..99]).is_err());
        for (offset, value) in [(68, u32::MAX), (72, u32::MAX), (76, f32::NAN.to_bits())] {
            let mut broken = bytes.clone();
            broken[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(read_shores(&broken).is_err());
        }
    }

    /// Карта 64×64 тайла: на юге море (20 клеток подряд), за ним суша выше воды и сухая низина; на севере — устье реки.
    fn edge_map() -> (crate::level::Water, impl Fn(f32, f32) -> f32) {
        let side = 64;
        let mut levels = vec![0u16; side * side];
        for c in 10..30 {
            levels[c] = 100;
        }
        for c in 40..45 {
            levels[(side - 1) * side + c] = 100;
        }
        let y = 100.0 * WATER_STEP;
        // Суша выше воды везде, кроме сухой низины южного края x 1600..1760.
        let height = move |x: f32, z: f32| if z < 1.0 && (1600.0..1760.0).contains(&x) { y - 3.0 } else { y + 5.0 };
        (crate::level::Water { side, levels }, height)
    }

    #[test]
    fn sea_extends_whole_side_but_not_rivers_or_low_land() {
        let (water, height) = edge_map();
        let size = 64.0 * TILE;
        let pieces = beyond_edge(&water, height);
        assert!(!pieces.is_empty());
        let covered = |x: f32, z: f32| pieces.iter().any(|p| x >= p[0] && x <= p[2] && z >= p[1] && z <= p[3]);
        // Море на юге и суша за ним — до угла карты и дальше, без клина пустоты.
        assert!(covered(500.0, -100.0));
        assert!(covered(100.0, -100.0) && covered(-100.0, -100.0));
        assert!(covered(1900.0, -4000.0));
        // Сухая низина ниже уровня — без воды за ней; устье реки на севере не продлевается.
        assert!(!covered(1650.0, -100.0));
        assert!(!covered(1360.0, size + 100.0));
        // Только снаружи карты, и куски не перекрываются (полупрозрачная вода легла бы дважды).
        for (i, a) in pieces.iter().enumerate() {
            assert!(a[2] <= 0.0 || a[0] >= size || a[3] <= 0.0 || a[1] >= size, "кусок внутри карты: {a:?}");
            for b in &pieces[i + 1..] {
                let overlap = a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
                assert!(!overlap, "{a:?} и {b:?} перекрываются");
            }
        }
    }

    #[test]
    fn beyond_mesh_meets_map_tiles_without_t_junctions() {
        let (water, height) = edge_map();
        let size = 64.0 * TILE;
        let pieces = beyond_edge(&water, height);
        let vertices = beyond_mesh(&pieces, size);
        assert!(!vertices.is_empty());
        let points: Vec<Vec3> = vertices.chunks_exact(3).map(|v| Vec3::new(v[0], v[1], v[2])).collect();
        // На краю карты — вершина на каждой границе тайла, как у тайлов воды карты.
        for c in 10..=30 {
            let x = c as f32 * TILE;
            assert!(points.iter().any(|p| p.x == x && p.z == 0.0), "нет вершины x={x}");
        }
        // Ни один треугольник не заходит внутрь карты.
        for tri in points.chunks_exact(3) {
            let c = (tri[0] + tri[1] + tri[2]) / 3.0;
            assert!(!(c.x > 0.0 && c.x < size && c.z > 0.0 && c.z < size));
        }
    }

    #[test]
    fn shore_along_map_edge_is_skipped() {
        let size = 2048.0;
        assert!(along_edge(Vec3::new(100.0, 0.0, 3.0), Vec3::new(140.0, 0.0, 5.0), size));
        assert!(along_edge(Vec3::new(size - 2.0, 0.0, 100.0), Vec3::new(size - 4.0, 0.0, 130.0), size));
        assert!(!along_edge(Vec3::new(100.0, 0.0, 3.0), Vec3::new(140.0, 0.0, 40.0), size));
    }
}
