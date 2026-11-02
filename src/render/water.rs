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
    pub specular: [f32; 2],
}

impl Default for Waves {
    fn default() -> Self {
        Self {
            heights: [0.0; 2],
            sizes: [0.0; 2],
            course: 0.0,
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
    surface: Option<(wgpu::Buffer, u32)>,
    shores: Option<(wgpu::Buffer, u32)>,
    buffer: wgpu::Buffer,
    bind: wgpu::BindGroup,
    layers: Vec<Layer>,
    waves: Waves,
    seconds: f32,
    cells: Vec<Vec3>,
    /// Середины всех тайлов с водой — отбор камерой (`visible`).
    tiles: Vec<Vec3>,
    // Для пересборки привязок при смене отражения или преломления (`rebind`).
    big: wgpu::TextureView,
    small: wgpu::TextureView,
    sampler: wgpu::Sampler,
    surf_sampler: wgpu::Sampler,
    heights: wgpu::TextureView,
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
        samples: u32,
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
                texture_entry(
                    4,
                    wgpu::TextureViewDimension::D2,
                    wgpu::TextureSampleType::Float { filterable: false },
                ),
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
            ],
        });
        let (surface_pipeline, surf_pipeline) =
            Self::pipelines(device, format, globals, &layout, samples);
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
        let surface_bind = bind(
            device, &layout, &buffer, &big, &small, &sampler, &heights, reflection, refraction,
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
            shores,
            buffer,
            bind: surface_bind,
            layers,
            waves,
            seconds: 0.0,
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
                    Vec3::new(x, q as f32 * WATER_STEP, z)
                })
                .collect(),
            big,
            small,
            sampler,
            surf_sampler,
            heights,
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
            reflection, refraction,
        );
        for layer in &mut self.layers {
            layer.bind = bind(
                device, &self.layout, &layer.buffer, &layer.texture, &layer.texture, &self.surf_sampler,
                &self.heights, reflection, refraction,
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
        // Полудиагональ тайла плюс запас на волны.
        let radius = TILE * 0.75;
        let (mut lo, mut hi) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
        let mut any = false;
        for &c in &self.tiles {
            if !planes.iter().all(|p| p.truncate().dot(c) + p.w >= -radius) || (c - at).dot(forward) - radius > far {
                continue;
            }
            any = true;
            for corner in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let p = view_proj * c.extend(1.0) + view_proj * Vec3::new(corner.0 * TILE * 0.5, 0.0, corner.1 * TILE * 0.5).extend(0.0);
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
                    bias: false,
                    underlay: false,
                    coverage: None,
                },
            )
        };
        (
            make("вода", include_str!("water.wgsl"), &[POSITION_LAYOUT]),
            make("прибой", include_str!("surf.wgsl"), &[SURF_LAYOUT]),
        )
    }

    pub fn set_samples(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        globals: &wgpu::BindGroupLayout,
        samples: u32,
    ) {
        (self.surface_pipeline, self.surf_pipeline) =
            Self::pipelines(device, format, globals, &self.layout, samples);
    }

    pub fn weather(&mut self, waves: Waves, seconds: f32) {
        self.waves = waves;
        self.seconds = seconds;
    }

    /// Для карт с разными уровнями воды отражается ближайший видимый водоём, остальные используют SSR/небо.
    pub fn plane(&self, camera: &Camera) -> Option<f32> {
        let forward = camera.forward();
        self.cells
            .iter()
            .filter(|p| camera.pos.y > p.y + 0.1 && (**p - camera.pos).dot(forward) > 0.0)
            .min_by(|a, b| {
                a.distance_squared(camera.pos)
                    .total_cmp(&b.distance_squared(camera.pos))
            })
            .map(|p| p.y)
    }

    /// `refracted` — в этом кадре под воду снято преломление (`refraction.rs`): режим 2 шейдера вместо альфы.
    pub fn prepare(&self, queue: &wgpu::Queue, improved: bool, plane: Option<f32>, refracted: bool) {
        let w = self.waves;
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
        if let Some((vertices, count)) = &self.surface {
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

fn shore_vertices(level: &Level, lines: &[Vec<Vec3>]) -> Vec<f32> {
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
        for p in pairs.windows(2) {
            for v in [p[0].0, p[0].1, p[1].0, p[1].0, p[0].1, p[1].1] {
                out.extend_from_slice(&v);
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
        // Настоящий контейнер карты проверяет совместимость с SFF, а не выдуманный формат.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let bytes = std::fs::read(root.join("data/maps/r1m1/shoreline.xml")).unwrap();
        let lines = read_shores(&bytes).unwrap();
        assert!(!lines.is_empty());
        assert!(lines.iter().flatten().all(|p| p.is_finite()));
        let mut broken = bytes;
        broken.truncate(broken.len() / 2);
        assert!(read_shores(&broken).is_err());
    }
}
