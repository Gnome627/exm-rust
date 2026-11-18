//! Тени рельефа под текущее солнце (№233, просьба пользователя 11.11.2026; у оригинала тени рельефа — только в
//! лайтмапе, запечённом под солнце карты). Нужны при переопределённом солнце (№232, `Graphics::sun_override`): оно
//! много ниже солнца карты, и тени моделей тянулись по склонам, повёрнутым от солнца, и через гребни — лайтмап там
//! светлый, а рельеф тень не отбрасывал.
//!
//! Вычислительный шейдер идёт от каждой вершины сетки высот к солнцу по азимуту и пишет горизонт: тангенс угла
//! горизонта и расстояние до гребня, давшего этот угол, м. Высоту солнца шейдеры сцены сравнивают с горизонтом каждый
//! кадр сами (`terrain_sun` в `globals.wgsl`), поэтому пересчёт нужен только при сдвиге солнца по азимуту.
//!
//! Плавность (№291): горизонт считается в три слота под азимуты через [`AZIMUTH_STEP`] — `lo` (солнце прошло), `hi`
//! (солнце идёт к нему) и следующий за `hi` (считается полосами по [`BANDS`] кадрам, пока солнце идёт от `lo` к `hi`).
//! Шейдеры читают одну текстуру — смесь `lo` и `hi` по доле пути солнца между ними (проход смеси, он же пишет нормаль
//! земли по точным высотам: в f16 высоты в сотни метров ступенчаты на четверть метра). Смесь пересчитывается, только
//! когда доля ушла на [`BLEND_STEP`], — в постоянной смене суток это редкие кадры, выборок в шейдерах не прибавилось.
//! Раньше горизонт менялся ступенью раз в шаг — тени гребней сдвигались рывками. Скачок солнца — целиком за кадр.
//! Без опции текстура 1×1, шейдеры её не читают.

use glam::{Vec2, Vec3};

use crate::level::{Level, CELL};

/// Шаг азимута между слотами горизонта, рад. Край тени за гребнем в километре сдвигается на 4 м — полклетки сетки
/// высот; смесь двух слотов ведёт его между ними плавно.
const AZIMUTH_STEP: f32 = 0.004;

/// На сколько кадров делится счёт следующего слота (полосами строк сетки; на карте 1024² слот целиком — ~2 мс
/// видеокарты).
const BANDS: u32 = 8;

/// Сдвиг по азимуту, который считается скачком (загрузка, время суток от скрипта): горизонт — целиком сразу.
const AZIMUTH_JUMP: f32 = 0.05;

/// Доля шага азимута, на которую должно уйти солнце, чтобы смесь слотов пересчиталась: 1/16 шага — четверть метра
/// края тени за гребнем в километре.
const BLEND_STEP: f32 = 1.0 / 16.0;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Слот с нормалями земли (x, z), после трёх слотов горизонта.
const NORMALS: usize = 3;

/// Слот горизонта: тангенс и расстояние до гребня, `pack2x16float`.
const SLOT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    /// xy — направление на солнце по сетке (x, z мира), z — наибольшая высота карты, w — шаг сетки, м.
    dir: [f32; 4],
    /// x — первая строка сетки этого прохода.
    rows: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlendParams {
    /// x — доля слота `hi`.
    mix: [f32; 4],
}

const SHADER: &str = r#"
struct Params { dir: vec4<f32>, rows: vec4<u32> }
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var heights: texture_2d<f32>;
@group(0) @binding(2) var horizon: texture_storage_2d<r32uint, write>;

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
    textureStore(horizon, vec2<i32>(id.xy), vec4<u32>(pack2x16float(vec2<f32>(clamp(best, -16.0, 16.0), at * cell)), 0u, 0u, 0u));
}

// Нормаль земли (x, z) — разностью через вершину, как `terrain_normal` у отрисовки рельефа; от солнца не зависит,
// считается раз на карту.
@compute @workgroup_size(8, 8)
fn normals(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = textureDimensions(heights).x;
    if (gid.x >= n || gid.y >= n) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let cell = p.dir.w;
    let edge = i32(n) - 1;
    let hx = textureLoad(heights, vec2<i32>(min(c.x + 1, edge), c.y), 0).r - textureLoad(heights, vec2<i32>(max(c.x - 1, 0), c.y), 0).r;
    let hz = textureLoad(heights, vec2<i32>(c.x, min(c.y + 1, edge)), 0).r - textureLoad(heights, vec2<i32>(c.x, max(c.y - 1, 0)), 0).r;
    let normal = normalize(vec3<f32>(-hx, 2.0 * cell, -hz));
    textureStore(horizon, c, vec4<u32>(pack2x16float(normal.xz), 0u, 0u, 0u));
}
"#;

const BLEND_SHADER: &str = r#"
struct Params { mix: vec4<f32> }
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var heights: texture_2d<f32>;
@group(0) @binding(2) var lo: texture_2d<u32>;
@group(0) @binding(3) var hi: texture_2d<u32>;
@group(0) @binding(4) var shown: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var normals: texture_2d<u32>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = textureDimensions(heights).x;
    if (gid.x >= n || gid.y >= n) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let a = unpack2x16float(textureLoad(lo, c, 0).r);
    let b = unpack2x16float(textureLoad(hi, c, 0).r);
    let h = mix(a, b, p.mix.x);
    let normal = unpack2x16float(textureLoad(normals, c, 0).r);
    textureStore(shown, c, vec4<f32>(h, normal));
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

/// Угол поворота от `a` к `b` (направления по сетке), со знаком.
fn turn(a: Vec2, b: Vec2) -> f32 {
    a.perp_dot(b).atan2(a.dot(b))
}

fn rotate(v: Vec2, angle: f32) -> Vec2 {
    Vec2::from_angle(angle).rotate(v)
}

/// Слот, который считается полосами.
struct Pending {
    slot: usize,
    dir: Vec2,
    /// Следующая полоса; [`BANDS`] — слот готов.
    band: u32,
}

pub struct TerrainShadow {
    /// Текстуры в размер сетки (опция включена), иначе смесь 1×1 и слотов нет.
    on: bool,
    /// Сторона сетки высот, вершин.
    n: u32,
    /// Наибольшая высота карты, м.
    top: f32,
    heights: wgpu::TextureView,
    /// Смесь слотов — её читают шейдеры.
    view: wgpu::TextureView,
    /// Три слота горизонта и нормали земли ([`NORMALS`]).
    slots: Vec<wgpu::TextureView>,
    pipeline: wgpu::ComputePipeline,
    normals_pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Группа счёта по слоту.
    binds: [Option<wgpu::BindGroup>; 4],
    blend_pipeline: wgpu::ComputePipeline,
    blend_layout: wgpu::BindGroupLayout,
    blend_params: wgpu::Buffer,
    /// Группа смеси по паре слотов (`lo`, `hi`).
    blend_binds: [[Option<wgpu::BindGroup>; 3]; 3],
    /// Слот и азимут, который солнце прошло.
    lo: Option<(usize, Vec2)>,
    /// Слот и азимут, к которому солнце идёт.
    hi: Option<(usize, Vec2)>,
    /// Слот за `hi` (или первый `hi`), который считается.
    next: Option<Pending>,
    /// Что в смеси сейчас: слоты `lo`, `hi` и доля `hi`.
    shown: Option<(usize, usize, f32)>,
}

impl TerrainShadow {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, level: &Level) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty, count: None };
        let uniform = wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        let texture = |sample_type| wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false };
        let storage = |format| wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format, view_dimension: wgpu::TextureViewDimension::D2 };
        let float = wgpu::TextureSampleType::Float { filterable: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain shadow"),
            entries: &[entry(0, uniform), entry(1, texture(float)), entry(2, storage(SLOT_FORMAT))],
        });
        let blend_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain shadow blend"),
            entries: &[
                entry(0, uniform),
                entry(1, texture(float)),
                entry(2, texture(wgpu::TextureSampleType::Uint)),
                entry(3, texture(wgpu::TextureSampleType::Uint)),
                entry(4, storage(FORMAT)),
                entry(5, texture(wgpu::TextureSampleType::Uint)),
            ],
        });
        let pipeline_of = |layout: &wgpu::BindGroupLayout, source: &str, label, entry_point| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[layout], push_constant_ranges: &[] });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let buffer = |size: usize, label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let top = level.terrain.heights.iter().copied().fold(f32::MIN, f32::max);
        TerrainShadow {
            on: false,
            n: level.terrain.n as u32,
            top,
            heights: super::height_texture(device, queue, level),
            view: Self::texture(device, 1, FORMAT),
            slots: Vec::new(),
            pipeline: pipeline_of(&layout, SHADER, "terrain shadow", "main"),
            normals_pipeline: pipeline_of(&layout, SHADER, "terrain normals", "normals"),
            layout,
            params: buffer(std::mem::size_of::<Params>(), "terrain shadow"),
            binds: Default::default(),
            blend_pipeline: pipeline_of(&blend_layout, BLEND_SHADER, "terrain shadow blend", "main"),
            blend_layout,
            blend_params: buffer(std::mem::size_of::<BlendParams>(), "terrain shadow blend"),
            blend_binds: Default::default(),
            lo: None,
            hi: None,
            next: None,
            shown: None,
        }
    }

    fn texture(device: &wgpu::Device, side: u32, format: wgpu::TextureFormat) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("terrain horizon"),
                size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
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
        self.view = Self::texture(device, if on { self.n } else { 1 }, FORMAT);
        self.slots = if on { (0..=NORMALS).map(|_| Self::texture(device, self.n, SLOT_FORMAT)).collect() } else { Vec::new() };
        self.binds = Default::default();
        self.blend_binds = Default::default();
        self.lo = None;
        self.hi = None;
        self.next = None;
        self.shown = None;
        true
    }

    /// Счёт горизонта под `dir` в слот: полоса `band` или, без неё, целиком.
    fn compute(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, slot: usize, dir: Vec2, band: Option<u32>) {
        let rows_per = self.n.div_ceil(BANDS);
        let (first, rows) = match band {
            Some(b) => (b * rows_per, rows_per.min(self.n.saturating_sub(b * rows_per))),
            None => (0, self.n),
        };
        if rows == 0 {
            return;
        }
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&Params { dir: [dir.x, dir.y, self.top, CELL], rows: [first, 0, 0, 0] }));
        let bind = self.binds[slot].get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("terrain shadow"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.heights) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.slots[slot]) },
                ],
            })
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("terrain shadow"), timestamp_writes: None });
        pass.set_pipeline(if slot == NORMALS { &self.normals_pipeline } else { &self.pipeline });
        pass.set_bind_group(0, &*bind, &[]);
        pass.dispatch_workgroups(self.n.div_ceil(8), rows.div_ceil(8), 1);
    }

    /// Смесь слотов `lo` и `hi` с долей `f` в текстуру шейдеров.
    fn blend(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, lo: usize, hi: usize, f: f32) {
        queue.write_buffer(&self.blend_params, 0, bytemuck::bytes_of(&BlendParams { mix: [f, 0.0, 0.0, 0.0] }));
        let bind = self.blend_binds[lo][hi].get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("terrain shadow blend"),
                layout: &self.blend_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.blend_params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.heights) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.slots[lo]) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.slots[hi]) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&self.view) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&self.slots[NORMALS]) },
                ],
            })
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("terrain shadow blend"), timestamp_writes: None });
        pass.set_pipeline(&self.blend_pipeline);
        pass.set_bind_group(0, &*bind, &[]);
        pass.dispatch_workgroups(self.n.div_ceil(8), self.n.div_ceil(8), 1);
        self.shown = Some((lo, hi, f));
    }

    /// Горизонт под солнце (`sun` — направление на него): очередная полоса следующего слота, смена слотов, когда
    /// солнце дошло до `hi`, и смесь, когда доля ушла на [`BLEND_STEP`]; при скачке — целиком. Истина — проход был
    /// (для метки времени видеокарты).
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, sun: Vec3) -> bool {
        if !self.on {
            return false;
        }
        let Some(dir) = Vec2::new(sun.x, sun.z).try_normalize() else { return false };
        let mut did = false;
        // Скачок (или первый кадр): слот 0 целиком под нынешнее солнце, пара и следующий — заново. Буфер счёта за кадр
        // пишется один раз, поэтому полосу в этом кадре не считать.
        let jumped = self.lo.is_none_or(|(_, lo)| turn(lo, dir).abs() > AZIMUTH_JUMP);
        if jumped {
            // Нормали — раз на текстуры (первый кадр после `ensure`); буфер параметров у них тот же, шаг сетки в нём один.
            if self.lo.is_none() {
                self.compute(device, queue, encoder, NORMALS, dir, None);
            }
            self.compute(device, queue, encoder, 0, dir, None);
            self.lo = Some((0, dir));
            self.hi = None;
            self.next = None;
            self.shown = None;
            did = true;
        }
        let (lo_slot, lo) = self.lo.expect("слот lo есть после скачка");
        let to_sun = turn(lo, dir);
        // Солнце повернуло обратно (смена суток ступенью, скрипт): ждавшее впереди не нужно — счёт в новую сторону.
        let ahead = self.hi.map(|(_, h)| h).or(self.next.as_ref().map(|p| p.dir));
        if let Some(a) = ahead {
            if to_sun * turn(lo, a) < 0.0 && to_sun.abs() > AZIMUTH_STEP / 4.0 {
                self.hi = None;
                self.next = None;
            }
        }
        if !jumped {
            if self.next.is_none() {
                let start = match self.hi {
                    Some((_, h)) => Some((h, turn(lo, h).signum())),
                    None if to_sun.abs() > AZIMUTH_STEP / 8.0 => Some((lo, to_sun.signum())),
                    None => None,
                };
                if let Some((base, sign)) = start {
                    let used = [Some(lo_slot), self.hi.map(|(s, _)| s)];
                    let slot = (0..3).find(|s| !used.contains(&Some(*s))).expect("свободный слот");
                    self.next = Some(Pending { slot, dir: rotate(base, sign * AZIMUTH_STEP), band: 0 });
                }
            }
            if let Some((slot, d, band)) = self.next.as_ref().filter(|p| p.band < BANDS).map(|p| (p.slot, p.dir, p.band)) {
                self.compute(device, queue, encoder, slot, d, Some(band));
                if let Some(p) = self.next.as_mut() {
                    p.band += 1;
                }
                did = true;
            }
        }
        let fraction = |lo: Vec2, hi: Option<(usize, Vec2)>| hi.map_or(0.0, |(_, h)| (turn(lo, dir) / turn(lo, h)).clamp(0.0, 1.0));
        // Готовый следующий слот: первый — становится `hi`; иначе — когда солнце дошло до `hi`, пара сдвигается.
        if self.next.as_ref().is_some_and(|p| p.band >= BANDS) {
            let (_, lo_dir) = self.lo.expect("слот lo");
            if self.hi.is_none() || fraction(lo_dir, self.hi) >= 1.0 {
                let p = self.next.take().expect("следующий слот");
                if let Some(h) = self.hi {
                    self.lo = Some(h);
                }
                self.hi = Some((p.slot, p.dir));
            }
        }
        let (lo_slot, lo) = self.lo.expect("слот lo");
        let hi_slot = self.hi.map_or(lo_slot, |(s, _)| s);
        let f = fraction(lo, self.hi);
        let stale = match self.shown {
            Some((a, b, g)) => a != lo_slot || b != hi_slot || (f - g).abs() >= BLEND_STEP || (f != g && (f == 0.0 || f == 1.0)),
            None => true,
        };
        if stale {
            if std::env::var_os("EXM_DEBUG_TERRAIN_SHADOW").is_some() {
                let az = |v: Vec2| v.x.atan2(v.y);
                println!("тень рельефа: солнце {:.5}, слоты {lo_slot}/{hi_slot} ({:.5}/{:.5}), доля {f:.3}", az(dir), az(lo), self.hi.map_or(f32::NAN, |(_, h)| az(h)));
            }
            self.blend(device, queue, encoder, lo_slot, hi_slot, f);
            did = true;
        }
        did
    }
}

#[cfg(test)]
mod tests {
    /// Шейдеры горизонта и смеси разбираются и проверяются naga (как их соберёт wgpu).
    #[test]
    fn terrain_shadow_shader_validates() {
        for source in [super::SHADER, super::BLEND_SHADER] {
            let module = wgpu::naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
            wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all()).validate(&module).unwrap();
        }
    }

    /// Знак поворота: солнце, идущее по часовой и против, даёт долю пути от 0 до 1 с обеих сторон.
    #[test]
    fn turn_sign_follows_rotation() {
        use glam::Vec2;
        let a = Vec2::new(1.0, 0.0);
        for sign in [1.0, -1.0] {
            let b = super::rotate(a, sign * super::AZIMUTH_STEP);
            let mid = super::rotate(a, sign * super::AZIMUTH_STEP * 0.25);
            let f = super::turn(a, mid) / super::turn(a, b);
            assert!((f - 0.25).abs() < 1e-3, "{f}");
        }
    }
}
