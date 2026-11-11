//! Тени рельефа под текущее солнце (№233, просьба пользователя 11.11.2026; у оригинала тени рельефа — только в
//! лайтмапе, запечённом под солнце карты). Нужны при переопределённом солнце (№232, `Graphics::sun_override`): оно
//! много ниже солнца карты, и тени моделей тянулись по склонам, повёрнутым от солнца, и через гребни — лайтмап там
//! светлый, а рельеф тень не отбрасывал.
//!
//! Вычислительный шейдер идёт от каждой вершины сетки высот к солнцу по азимуту и пишет текстуру горизонта:
//! `r` — тангенс угла горизонта, `g` — расстояние до гребня, давшего этот угол, м, `ba` — x и z нормали земли (по
//! точным высотам: в f16 высоты в сотни метров ступенчаты на четверть метра). Высоту солнца
//! шейдеры сцены сравнивают с горизонтом каждый кадр сами (`terrain_sun` в `globals.wgsl`), поэтому пересчёт нужен
//! только при сдвиге солнца по азимуту — не чаще, чем на [`AZIMUTH_STEP`], полосами по [`BANDS`] кадрам (на карте
//! 1024² пересчёт целиком — ~2 мс видеокарты); скачок солнца — целиком за кадр. Проходов отрисовки модуль не добавляет.
//! Без опции текстура 1×1, шейдеры её не читают.

use glam::{Vec2, Vec3};

use crate::level::{Level, CELL};

/// Сдвиг солнца по азимуту, после которого горизонт считается заново, рад. Край тени за гребнем в километре сдвигается
/// на 4 м — полклетки сетки высот, меньше размытия её текселя.
const AZIMUTH_STEP: f32 = 0.004;

/// На сколько кадров делится пересчёт при плавном движении солнца (полосами строк сетки).
const BANDS: u32 = 8;

/// Сдвиг по азимуту, который считается скачком (загрузка, время суток от скрипта): горизонт — целиком сразу, иначе
/// полосы прежнего и нового солнца разойдутся заметно.
const AZIMUTH_JUMP: f32 = 0.05;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    /// xy — направление на солнце по сетке (x, z мира), z — наибольшая высота карты, w — шаг сетки, м.
    dir: [f32; 4],
    /// x — первая строка сетки этого прохода.
    rows: [u32; 4],
}

const SHADER: &str = r#"
struct Params { dir: vec4<f32>, rows: vec4<u32> }
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var heights: texture_2d<f32>;
@group(0) @binding(2) var horizon: texture_storage_2d<rgba16float, write>;

// Шаг хода к солнцу растёт с расстоянием: не меньше клетки сетки, дальше — эта доля пройденного.
const STEP_RATIO: f32 = 0.03125;

// Высота земли в точке сетки — по тем же треугольникам, что рельеф отрисовки и физики (диагональ
// (строка+1, столбец)–(строка, столбец+1)).
fn height_at(q: vec2<f32>) -> f32 {
    let n = i32(textureDimensions(heights).x);
    let c = clamp(vec2<i32>(floor(q)), vec2<i32>(0), vec2<i32>(n - 2));
    let f = clamp(q - vec2<f32>(c), vec2<f32>(0.0), vec2<f32>(1.0));
    let h00 = textureLoad(heights, c, 0).r;
    let h10 = textureLoad(heights, c + vec2<i32>(1, 0), 0).r;
    let h01 = textureLoad(heights, c + vec2<i32>(0, 1), 0).r;
    if (f.x + f.y <= 1.0) {
        return h00 + f.x * (h10 - h00) + f.y * (h01 - h00);
    }
    let h11 = textureLoad(heights, c + vec2<i32>(1, 1), 0).r;
    return h11 + (1.0 - f.x) * (h01 - h11) + (1.0 - f.y) * (h10 - h11);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = textureDimensions(heights).x;
    let id = vec3<u32>(gid.x, gid.y + p.rows.x, 0u);
    if (id.x >= n || id.y >= n) {
        return;
    }
    let h0 = textureLoad(heights, vec2<i32>(id.xy), 0).r;
    let start = vec2<f32>(id.xy);
    let last = f32(n - 1u);
    let cell = p.dir.w;
    var best = -1.0e6;
    var at = 1.0;
    var d = 1.0;
    loop {
        let q = start + p.dir.xy * d;
        if (q.x < 0.0 || q.y < 0.0 || q.x > last || q.y > last) {
            break;
        }
        let t = (height_at(q) - h0) / (d * cell);
        if (t > best) {
            best = t;
            at = d;
        }
        d = d + max(1.0, d * STEP_RATIO);
        // Дальше даже высшая точка карты горизонт не поднимет.
        if ((p.dir.z - h0) / (d * cell) <= best) {
            break;
        }
    }
    // Нормаль — разностью через вершину, как `terrain_normal` у отрисовки рельефа.
    let c = vec2<i32>(id.xy);
    let edge = i32(n) - 1;
    let hx = textureLoad(heights, vec2<i32>(min(c.x + 1, edge), c.y), 0).r - textureLoad(heights, vec2<i32>(max(c.x - 1, 0), c.y), 0).r;
    let hz = textureLoad(heights, vec2<i32>(c.x, min(c.y + 1, edge)), 0).r - textureLoad(heights, vec2<i32>(c.x, max(c.y - 1, 0)), 0).r;
    let normal = normalize(vec3<f32>(-hx, 2.0 * cell, -hz));
    textureStore(horizon, c, vec4<f32>(clamp(best, -16.0, 16.0), at * cell, normal.x, normal.z));
}
"#;

/// Привязка 21 группы 0 — текстура горизонта (вершинный шейдер читает её у травы).
pub fn layout_entry() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: 21,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

pub struct TerrainShadow {
    /// Текстура в размер сетки (опция включена), иначе 1×1.
    on: bool,
    /// Сторона сетки высот, вершин.
    n: u32,
    /// Наибольшая высота карты, м.
    top: f32,
    heights: wgpu::TextureView,
    view: wgpu::TextureView,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    bind: Option<wgpu::BindGroup>,
    /// Направление на солнце (по сетке), под которое посчитан горизонт.
    azimuth: Option<Vec2>,
    /// Идёт пересчёт полосами: следующая полоса.
    band: Option<u32>,
}

impl TerrainShadow {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, level: &Level) -> Self {
        let storage = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain shadow"),
            entries: &[
                storage(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
                storage(1, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }),
                storage(2, wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: FORMAT, view_dimension: wgpu::TextureViewDimension::D2 }),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("terrain shadow"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("terrain shadow"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("terrain shadow"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain shadow"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let top = level.terrain.heights.iter().copied().fold(f32::MIN, f32::max);
        TerrainShadow {
            on: false,
            n: level.terrain.n as u32,
            top,
            heights: super::height_texture(device, queue, level),
            view: Self::texture(device, 1),
            pipeline,
            layout,
            params,
            bind: None,
            azimuth: None,
            band: None,
        }
    }

    fn texture(device: &wgpu::Device, side: u32) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("terrain horizon"),
                size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default())
    }

    /// Сетка высот рельефа (`R32Float`, вершины через `CELL`): сумеречные лучи по ней поднимают горизонт к точке
    /// воздуха (`godrays.rs`, №236).
    pub fn heights(&self) -> &wgpu::TextureView {
        &self.heights
    }

    /// Текстура для привязки 21 группы 0.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Текстура в размер сетки (`on`) или 1×1. Истина — текстура сменилась: группу 0 собрать заново.
    pub fn ensure(&mut self, device: &wgpu::Device, on: bool) -> bool {
        let on = on && self.n >= 2;
        if on == self.on {
            return false;
        }
        self.on = on;
        self.view = Self::texture(device, if on { self.n } else { 1 });
        self.bind = None;
        self.azimuth = None;
        self.band = None;
        true
    }

    /// Горизонт заново, если солнце (`sun` — направление на него) ушло по азимуту дальше [`AZIMUTH_STEP`]: очередная
    /// полоса или, при скачке, целиком. Истина — проход был (для метки времени видеокарты).
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, sun: Vec3) -> bool {
        if !self.on {
            return false;
        }
        let dir = Vec2::new(sun.x, sun.z).try_normalize();
        let turn = match (dir, self.azimuth) {
            (Some(d), Some(a)) => d.dot(a).clamp(-1.0, 1.0).acos(),
            (Some(_), None) => f32::INFINITY,
            (None, _) => 0.0,
        };
        let band = if turn > AZIMUTH_JUMP {
            None
        } else if let Some(b) = self.band {
            Some(b)
        } else if turn > AZIMUTH_STEP {
            Some(0)
        } else {
            return false;
        };
        // Полосы одного пересчёта — под одно солнце; скачок посреди них считает всё заново.
        if band.is_none_or(|b| b == 0) {
            self.azimuth = dir;
        }
        let Some(dir) = self.azimuth else { return false };
        let rows_per = self.n.div_ceil(BANDS);
        let (first, rows) = match band {
            Some(b) => (b * rows_per, rows_per.min(self.n.saturating_sub(b * rows_per))),
            None => (0, self.n),
        };
        self.band = band.map(|b| b + 1).filter(|&b| b < BANDS);
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&Params { dir: [dir.x, dir.y, self.top, CELL], rows: [first, 0, 0, 0] }));
        let bind = self.bind.get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("terrain shadow"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.heights) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.view) },
                ],
            })
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("terrain shadow"), timestamp_writes: None });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &*bind, &[]);
        pass.dispatch_workgroups(self.n.div_ceil(8), rows.div_ceil(8), 1);
        true
    }
}

#[cfg(test)]
mod tests {
    /// Шейдер горизонта разбирается и проверяется naga (как его соберёт wgpu).
    #[test]
    fn terrain_shadow_shader_validates() {
        let module = wgpu::naga::front::wgsl::parse_str(super::SHADER).unwrap_or_else(|e| panic!("{}", e.emit_to_string(super::SHADER)));
        wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all()).validate(&module).unwrap();
    }
}
