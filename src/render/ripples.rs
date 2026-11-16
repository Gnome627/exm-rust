//! Рябь улучшенной воды от объектов (№144, просьба пользователя 02.11/04.11.2026). У оригинала её нет: вода у него
//! не знает, что в ней едет машина.
//!
//! Сетка высот [`CELLS`]² клеток по [`CELL`] м вокруг точки перед камерой — волновое уравнение на видеокарте
//! (`h' = h + (h − h₋₁)·затухание + (c·dt/dx)²·∇²h`, шаг [`STEP`] с), состояние (h, h₋₁) — две текстуры по очереди.
//! Сетка привязана к миру: сдвинулась за камерой — состояние читается со сдвигом на целое число клеток, а у края
//! волны гаснут (поглощение, не отражение).
//!
//! Возмущают её подвижные модели рендера (части машин, колёса, обломки, ящики, снаряды) — сам рендер, без боя: модель,
//! габариты которой пересекают уровень воды, вытесняет воду своим следом на поверхности (прямоугольник габаритов в
//! плане — вписанный в габариты эллипс, глубина погружения до [`IMMERSION`] м). В сетку идёт разница вытеснения прошлого и нынешнего кадра: стоящая
//! машина волн не даёт, едущая поднимает воду перед собой и оставляет ямку за собой — расходится кильватер. Всплеск
//! снаряда (`ET_PS_…WATERSPLASH`) — разовая ямка ([`RipplePass::splash`]).
//!
//! Вода берёт итог одной выборкой: высота и наклоны в текстуре показа (`fs_show`), место сетки — `WaterParams::ripple`.

use glam::{IVec2, Mat4, Vec2, Vec3};

/// Клеток сетки по стороне.
pub const CELLS: u32 = 512;
/// Размер клетки, м: сетка — 128 м.
pub const CELL: f32 = 0.25;
/// Шаг симуляции, с.
const STEP: f32 = 1.0 / 60.0;
/// Скорость волн, м/с: с медленными (1,6) след не расходился от пути и лежал «блинчиками»; с 5 м/с за машиной на
/// 80 км/ч — клин ~13°.
const SPEED: f32 = 5.0;
/// Затухание за шаг: кильватер гаснет за несколько секунд.
const DAMP: f32 = 0.99;
/// Предел шагов за кадр: долгий кадр не догоняется (как шаги физики).
const MAX_STEPS: usize = 4;
/// Наибольшая глубина вытеснения, м: глубже вода над моделью не расходится.
const IMMERSION: f32 = 0.6;
/// Наибольшее число возмущений за кадр (ближние к середине сетки).
const MAX_SOURCES: usize = 48;
/// Скачок модели дальше этого за кадр — телепорт (перестановка скриптом, переезд), не движение.
const JUMP: f32 = 6.0;
/// Сила вытеснения: доля разницы вытеснения, что уходит в высоту воды.
const PUSH: f32 = 0.6;

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// Текстура показа: высота, наклоны по x и z.
pub const SHOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

const SHADER: &str = r#"
struct Sim {
    // сдвиг чтения в клетках (x, z), число возмущений, запас
    info: vec4<f32>,
    // (c·dt/dx)², затухание, размер клетки, сила вытеснения
    consts: vec4<f32>,
    // угол сетки в мире (x, z); доли кадра начала и конца шага — источник идёт от прошлого места к нынешнему
    // по шагам, а не прыжком на первом
    origin: vec4<f32>,
    // на возмущение три вектора: нынешний след (середина x, z, ось x, z), прошлый след, (полудлина, полуширина,
    // погружение сейчас, погружение раньше)
    sources: array<vec4<f32>, SOURCES3>,
};
@group(0) @binding(0) var state: texture_2d<f32>;
@group(0) @binding(1) var<uniform> s: Sim;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn at(c: vec2<i32>) -> vec2<f32> {
    if (any(c < vec2<i32>(0)) || any(c >= vec2<i32>(CELLS))) { return vec2<f32>(0.0); }
    return textureLoad(state, c, 0).rg;
}

// Вытеснение следа в точке: эллипс, вписанный в габариты в плане, с мягким краем (полметра) — глубина погружения.
// Эллипс, а не прямоугольник: у идущего вперёд корпуса вода меняется у острых носа и кормы, а борта у середины
// идут вдоль себя — волна расходится клином от концов, а не фронтом во всю ширину и не от всего борта в повороте.
fn footprint(p: vec2<f32>, pose: vec4<f32>, half: vec2<f32>, depth: f32) -> f32 {
    if (depth <= 0.0) { return 0.0; }
    let d = p - pose.xy;
    let ax = pose.zw;
    let q = vec2<f32>(dot(d, ax), dot(d, vec2<f32>(-ax.y, ax.x))) / half;
    let r = length(q);
    // Расстояние до края эллипса в метрах (по наклону `r`).
    let edge = (r - 1.0) * r / max(length(q / half), 0.0001);
    let soft = 0.5;
    return depth * (1.0 - smoothstep(-soft, soft, edge));
}

// След между прошлым и нынешним местом: доля `t` кадра.
fn pose_at(before: vec4<f32>, now: vec4<f32>, t: f32) -> vec4<f32> {
    let axis = mix(before.zw, now.zw, t);
    return vec4<f32>(mix(before.xy, now.xy, t), axis / max(length(axis), 0.0001));
}

@fragment
fn fs(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let cell = vec2<i32>(frag.xy);
    let src = cell + vec2<i32>(s.info.xy);
    let h = at(src);
    let lap = at(src + vec2<i32>(1, 0)).x + at(src - vec2<i32>(1, 0)).x + at(src + vec2<i32>(0, 1)).x + at(src - vec2<i32>(0, 1)).x - 4.0 * h.x;
    var next = h.x + (h.x - h.y) * s.consts.y + s.consts.x * lap;
    let p = s.origin.xy + (vec2<f32>(cell) + 0.5) * s.consts.z;
    let count = u32(s.info.z);
    var push = 0.0;
    for (var i = 0u; i < count; i = i + 1u) {
        let now = s.sources[i * 3u];
        let before = s.sources[i * 3u + 1u];
        let k = s.sources[i * 3u + 2u];
        let reach = length(k.xy) + 1.0;
        if (distance(p, now.xy) > reach && distance(p, before.xy) > reach) { continue; }
        let a = pose_at(before, now, s.origin.z);
        let b = pose_at(before, now, s.origin.w);
        let da = mix(k.w, k.z, s.origin.z);
        let db = mix(k.w, k.z, s.origin.w);
        push = push + (footprint(p, a, k.xy, da) - footprint(p, b, k.xy, db)) * s.consts.w;
    }
    // Вытеснение сдвигает поверхность, а не её скорость: и нынешнюю высоту, и прошлую. Только в нынешнюю — схема
    // считала бы его толчком, и поверхность за шагом шаг уходила бы ещё на столько же (бугор по всему пути).
    // У края сетки волны гаснут, а не отражаются.
    let edge = f32(min(min(cell.x, cell.y), min(i32(CELLS) - 1 - cell.x, i32(CELLS) - 1 - cell.y)));
    let absorb = smoothstep(0.0, 24.0, edge);
    next = clamp((next + push) * absorb, -0.5, 0.5);
    return vec4<f32>(next, clamp((h.x + push) * absorb, -0.5, 0.5), 0.0, 0.0);
}

// Показ: высота и наклоны (dh/dx, dh/dz) — вода берёт их одной выборкой с фильтрацией.
@fragment
fn fs_show(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(frag.xy);
    let h = at(c).x;
    let gx = (at(c + vec2<i32>(1, 0)).x - at(c - vec2<i32>(1, 0)).x) / (2.0 * s.consts.z);
    let gz = (at(c + vec2<i32>(0, 1)).x - at(c - vec2<i32>(0, 1)).x) / (2.0 * s.consts.z);
    return vec4<f32>(h, gx, gz, 0.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Sim {
    info: [f32; 4],
    consts: [f32; 4],
    origin: [f32; 4],
    sources: [[f32; 4]; MAX_SOURCES * 3],
}

/// След модели на воде в кадре: середина и ось в плане, полуразмеры, погружение.
#[derive(Clone, Copy)]
struct Print {
    center: Vec2,
    axis: Vec2,
    half: Vec2,
    depth: f32,
}

pub struct RipplePass {
    sim: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    states: [wgpu::TextureView; 2],
    /// Итог для воды (`SHOW_FORMAT`).
    pub view: wgpu::TextureView,
    /// На шаг кадра — свой буфер и привязки к обоим состояниям.
    slots: Vec<(wgpu::Buffer, [wgpu::BindGroup; 2])>,
    /// Какое из `states` — нынешнее.
    current: usize,
    /// Угол сетки в клетках мира; `None` — сетка ещё не стояла (состояние пустое).
    origin: Option<IVec2>,
    last_seconds: Option<f32>,
    lag: f32,
    /// Уровни воды по тайлам (`Level::water`).
    water: crate::level::Water,
    /// След подвижной в прошлом кадре — по номеру подвижной.
    prints: Vec<Option<Print>>,
    splashes: Vec<Print>,
    /// Сетка шла в этом кадре: вода берёт рябь.
    active: bool,
    /// Шагов, записанных в буферы `frame`, — проходы ждут `encode`.
    pending: Option<usize>,
}

fn state_texture(device: &wgpu::Device, format: wgpu::TextureFormat, label: &str) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: CELLS, height: CELLS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl RipplePass {
    pub fn new(device: &wgpu::Device, water: &crate::level::Water) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("рябь"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let source = SHADER.replace("SOURCES3", &(MAX_SOURCES * 3).to_string()).replace("CELLS", &CELLS.to_string());
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("рябь"), source: wgpu::ShaderSource::Wgsl(source.into()) });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("рябь"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = |entry: &str, format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("рябь"),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let states = [state_texture(device, FORMAT, "рябь 0"), state_texture(device, FORMAT, "рябь 1")];
        // Шаги кадра и показ — у каждого свой буфер: записи очереди ложатся до всех проходов кадра.
        let slots = (0..=MAX_STEPS)
            .map(|_| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("рябь"),
                    size: std::mem::size_of::<Sim>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bind = |i: usize| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("рябь"),
                        layout: &layout,
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&states[i]) },
                            wgpu::BindGroupEntry { binding: 1, resource: buffer.as_entire_binding() },
                        ],
                    })
                };
                let binds = [bind(0), bind(1)];
                (buffer, binds)
            })
            .collect();
        Self {
            sim: pipeline("fs", FORMAT),
            show: pipeline("fs_show", SHOW_FORMAT),
            states,
            view: state_texture(device, SHOW_FORMAT, "рябь показ"),
            slots,
            current: 0,
            origin: None,
            last_seconds: None,
            lag: 0.0,
            water: crate::level::Water { side: water.side, levels: water.levels.clone() },
            prints: Vec::new(),
            splashes: Vec::new(),
            active: false,
            pending: None,
        }
    }

    /// Всплеск в точке `at` (снаряд ушёл в воду): разовая ямка радиусом `radius` м глубиной `depth`.
    pub fn splash(&mut self, at: Vec3, radius: f32, depth: f32) {
        if self.splashes.len() < 16 {
            self.splashes.push(Print { center: Vec2::new(at.x, at.z), axis: Vec2::X, half: Vec2::splat(radius), depth });
        }
    }

    /// Место сетки для воды: угол (x, z), 1 / размер сетки, есть ли рябь.
    pub fn params(&self) -> [f32; 4] {
        match (self.active, self.origin) {
            (true, Some(o)) => [o.x as f32 * CELL, o.y as f32 * CELL, 1.0 / (CELLS as f32 * CELL), 1.0],
            _ => [0.0; 4],
        }
    }

    /// След подвижной на воде: габариты `bounds` (в осях модели) под матрицей `m` пересекают уровень воды.
    fn print(water: &crate::level::Water, m: Mat4, bounds: [Vec3; 2]) -> Option<Print> {
        let mid = m.transform_point3((bounds[0] + bounds[1]) * 0.5);
        let level = water.level_at(mid.x, mid.z);
        if level <= 0.0 {
            return None;
        }
        let half = (bounds[1] - bounds[0]) * 0.5;
        // Низ и верх габаритов в мире.
        let reach_y = m.x_axis.y.abs() * half.x + m.y_axis.y.abs() * half.y + m.z_axis.y.abs() * half.z;
        let (bottom, top) = (mid.y - reach_y, mid.y + reach_y);
        if bottom >= level || top < level - 1.0 {
            return None;
        }
        let ax = Vec2::new(m.x_axis.x, m.x_axis.z);
        let az = Vec2::new(m.z_axis.x, m.z_axis.z);
        let (sx, sz) = (ax.length() * half.x, az.length() * half.z);
        // Ось следа — длинная сторона габаритов в плане.
        let (axis, along, across) = if sx >= sz { (ax, sx, sz) } else { (az, sz, sx) };
        let axis = axis.normalize_or(Vec2::X);
        // Тонкое (колесо сбоку, провод) — не уже клетки-другой.
        let half = Vec2::new(along.max(CELL * 2.0), across.max(CELL * 2.0));
        // Вытеснение растёт с погружением и сходит на нет, когда модель уходит под воду глубже метра: вход, выход и
        // погружение — без скачков.
        let depth = (level - bottom).min(top - bottom).min(IMMERSION) * (1.0 - (level - top).clamp(0.0, 1.0));
        Some(Print { center: Vec2::new(mid.x, mid.z), axis, half, depth })
    }

    /// Шаги ряби кадра. `seconds` — часы воды (`Look::water_seconds`: стоят в паузе), `at` — камера, `bodies` —
    /// показанные подвижные (номер, матрица, габариты в своих осях). `on` — улучшенная вода есть в кадре.
    pub fn frame(
        &mut self,
        queue: &wgpu::Queue,
        seconds: f32,
        at: Vec3,
        forward: Vec3,
        bodies: impl Iterator<Item = (usize, Mat4, [Vec3; 2])>,
        on: bool,
    ) {
        let dt = self.last_seconds.map_or(0.0, |l| (seconds - l).clamp(0.0, 0.25));
        self.last_seconds = Some(seconds);
        // Середина сетки — перед камерой: под ней и вдаль, куда смотрит взгляд.
        let flat = Vec2::new(forward.x, forward.z).normalize_or_zero();
        let center = Vec2::new(at.x, at.z) + flat * (CELLS as f32 * CELL * 0.25);
        let near_water = on && self.water_near(center);
        if !near_water {
            self.active = false;
            self.origin = None;
            self.prints.clear();
            self.splashes.clear();
            self.lag = 0.0;
            self.pending = None;
            return;
        }
        let origin = IVec2::new(((center.x / CELL) as i32) - CELLS as i32 / 2, ((center.y / CELL) as i32) - CELLS as i32 / 2);
        // Первый кадр сетки — состояние читать нечего: сдвиг за пределы стирает его.
        let mut shift = self.origin.map_or(IVec2::splat(CELLS as i32 * 2), |o| origin - o);
        let fresh = self.origin.is_none();
        self.lag += dt;
        if fresh {
            self.lag = STEP;
        }
        let steps = ((self.lag / STEP) as usize).min(MAX_STEPS);
        self.lag = if steps == MAX_STEPS { 0.0 } else { self.lag - steps as f32 * STEP };
        // Шагов в кадре нет (часы стоят, кадр короче шага): следы остаются прошлыми — вытеснение ждёт шага.
        if steps == 0 {
            self.active = true;
            self.pending = None;
            return;
        }
        // Нынешние следы: разница с прошлым кадром.
        let mut sources: Vec<(f32, Print, Print)> = Vec::new();
        let mut seen = Vec::new();
        for (handle, m, bounds) in bodies {
            let now = Self::print(&self.water, m, bounds);
            let before = self.prints.get(handle).copied().flatten();
            if self.prints.len() <= handle {
                self.prints.resize(handle + 1, None);
            }
            seen.push(handle);
            self.prints[handle] = now;
            let pair = match (now, before) {
                (Some(n), Some(b)) if n.center.distance(b.center) > JUMP => None,
                (Some(n), Some(b)) => Some((n, b)),
                // Ушла в воду (упала, въехала) — до того погружения не было. В первом кадре сетки всё, что в воде, уже
                // стояло там.
                (Some(n), None) if !fresh => Some((n, Print { depth: 0.0, ..n })),
                // Вышла из воды.
                (None, Some(b)) => Some((Print { depth: 0.0, ..b }, b)),
                _ => None,
            };
            if let Some((n, b)) = pair {
                let moved = n.center.distance(b.center) + (n.depth - b.depth).abs() + (1.0 - n.axis.dot(b.axis).abs()) * n.half.x;
                if moved > 0.002 {
                    sources.push((n.center.distance(center), n, b));
                }
            }
        }
        // Пропавшие подвижные (спрятаны, отданы) — без следа: при новой выдаче номера след не тянется от старого места.
        seen.sort_unstable();
        for (h, p) in self.prints.iter_mut().enumerate() {
            if p.is_some() && seen.binary_search(&h).is_err() {
                *p = None;
            }
        }
        for s in self.splashes.drain(..) {
            sources.push((s.center.distance(center), s, Print { depth: 0.0, ..s }));
        }
        sources.sort_by(|a, b| a.0.total_cmp(&b.0));
        sources.truncate(MAX_SOURCES);
        if std::env::var_os("EXM_DEBUG_RIPPLES").is_some() && !sources.is_empty() {
            let deepest = sources.iter().map(|s| s.1.depth.max(s.2.depth)).fold(0.0, f32::max);
            println!("рябь: {seconds:.2} с, шагов {steps}, возмущений {}, погружение до {deepest:.2} м", sources.len());
        }

        self.origin = Some(origin);
        let c = SPEED * STEP / CELL;
        let mut sim = Sim {
            info: [0.0; 4],
            consts: [c * c, DAMP, CELL, PUSH],
            origin: [origin.x as f32 * CELL, origin.y as f32 * CELL, 0.0, 0.0],
            sources: [[0.0; 4]; MAX_SOURCES * 3],
        };
        for (i, (_, n, b)) in sources.iter().enumerate() {
            sim.sources[i * 3] = [n.center.x, n.center.y, n.axis.x, n.axis.y];
            // Ось следа без знака: прошлую — в ту же сторону, что нынешняя, иначе середина шага её перевернёт.
            let back = if n.axis.dot(b.axis) < 0.0 { -b.axis } else { b.axis };
            sim.sources[i * 3 + 1] = [b.center.x, b.center.y, back.x, back.y];
            sim.sources[i * 3 + 2] = [n.half.x.max(b.half.x), n.half.y.max(b.half.y), n.depth, b.depth];
        }
        for step in 0..steps {
            sim.info = [shift.x as f32, shift.y as f32, sources.len() as f32, 0.0];
            sim.origin[2] = step as f32 / steps as f32;
            sim.origin[3] = (step + 1) as f32 / steps as f32;
            shift = IVec2::ZERO;
            queue.write_buffer(&self.slots[step].0, 0, bytemuck::bytes_of(&sim));
        }
        let (buffer, _) = &self.slots[MAX_STEPS];
        queue.write_buffer(buffer, 0, bytemuck::bytes_of(&sim));
        self.pending = Some(steps);
        self.active = true;
    }

    /// Проходы ряби, рассчитанные `frame`, — в начало кадра `encoder`, до воды.
    pub fn encode(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(steps) = self.pending.take() else { return };
        let mut pass = |view: &wgpu::TextureView, pipeline: &wgpu::RenderPipeline, bind: &wgpu::BindGroup| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("рябь"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        };
        for step in 0..steps {
            let target = 1 - self.current;
            pass(&self.states[target], &self.sim, &self.slots[step].1[self.current]);
            self.current = target;
        }
        pass(&self.view, &self.show, &self.slots[MAX_STEPS].1[self.current]);
    }

    /// Есть ли вода в тайлах под сеткой с серединой `center`.
    fn water_near(&self, center: Vec2) -> bool {
        let half = CELLS as f32 * CELL * 0.5;
        let tile = crate::level::TILE;
        let mut z = center.y - half;
        while z <= center.y + half + tile {
            let mut x = center.x - half;
            while x <= center.x + half + tile {
                if self.water.level_at(x, z) > 0.0 {
                    return true;
                }
                x += tile;
            }
            z += tile;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вода на 10 м по всей карте 4×4 тайла.
    fn lake() -> crate::level::Water {
        crate::level::Water { side: 4, levels: vec![(10.0 / crate::level::WATER_STEP).round() as u16; 16] }
    }

    #[test]
    fn print_follows_immersion() {
        let water = lake();
        let level = water.level_at(50.0, 50.0);
        // Колесо радиуса 0,5 м: над водой следа нет, наполовину в воде — по глубине погружения, под водой глубже
        // метра — вытеснения на поверхности нет.
        let wheel = [Vec3::splat(-0.5), Vec3::splat(0.5)];
        let at = |y: f32| Mat4::from_translation(Vec3::new(50.0, y, 50.0));
        assert!(RipplePass::print(&water, at(level + 0.6), wheel).is_none());
        let half = RipplePass::print(&water, at(level), wheel).unwrap();
        assert!((half.depth - 0.5).abs() < 1e-3, "{}", half.depth);
        let deep = RipplePass::print(&water, at(level - 2.0), wheel);
        assert!(deep.is_none_or(|p| p.depth < 1e-3));
        // Длинный корпус, развёрнутый на 90°: ось следа — вдоль длинной стороны.
        let hull = [Vec3::new(-1.0, -0.5, -3.0), Vec3::new(1.0, 0.5, 3.0)];
        let turned = Mat4::from_translation(Vec3::new(50.0, level, 50.0)) * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let p = RipplePass::print(&water, turned, hull).unwrap();
        assert!(p.axis.x.abs() > 0.99 && (p.half.x - 3.0).abs() < 1e-3 && (p.half.y - 1.0).abs() < 1e-3);
        // Без воды — без следа.
        assert!(RipplePass::print(&water, Mat4::from_translation(Vec3::new(-50.0, 0.0, 50.0)), wheel).is_none());
    }

    #[test]
    fn simulation_is_stable() {
        // Условие Куранта для схемы на пять точек: c·dt/dx ≤ 1/√2.
        assert!(SPEED * STEP / CELL < std::f32::consts::FRAC_1_SQRT_2);
    }
}
