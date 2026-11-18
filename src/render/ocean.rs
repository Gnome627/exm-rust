//! Волны воды «Ультра» спектром (№264, решение пользователя 16.11.2026): три каскада 128² по ветру погоды, обратное
//! БПФ на видеокарте (`ocean.wgsl`), мипы с квадратами наклонов и живая пена барашков. Шейдер воды берёт итог
//! привязками 9–12 (`water_ultra.wgsl`). Физический уровень воды не меняется.

/// Сторона каскада в точках: каскад ведёт 3 октавы длин волн (стороны соседних — ×8), самой короткой из них — 4 точки.
const SIZE: u32 = 128;
const LEVELS: u32 = 8;
/// Стороны каскадов, м: некратные, чтобы повторы плиток не совпадали. Каждый ведёт свою полосу длин волн (`Sea::bands`).
pub const CASCADES: [f32; 3] = [192.0, 24.3, 3.1];
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Море по ветру погоды — одни числа для спектра (`ocean.wgsl`) и для шейдера воды.
#[derive(Clone, Copy, Debug)]
pub struct Sea {
    /// Уровень насыщенного спектра Ψ = B·k⁻⁴.
    pub b: f32,
    /// Средний квадрат наклона ряби короче самого мелкого каскада — шероховатость блика.
    pub micro: f32,
    /// Ход гребней (≤ 1: поверхность не перехлёстывается).
    pub choppy: f32,
    /// Порог сжатия гребня для пены и его разброс σ.
    pub foam: [f32; 2],
}

/// Длина самой длинной волны, м: озёра и берега карт больше не разгоняют.
const LONGEST: f32 = 48.0;
/// Капиллярная волна, м: короче ряби на воде нет.
const CAPILLARY: f32 = 0.017;
/// Границы полос каскадов (длины волн, м): каскад 0 — длиннее 6 м, 1 — до 0,75 м, 2 — короче.
const BANDS: [f32; 2] = [6.0, 0.75];
/// Волны короче — только в нормали: шаг сетки воды 4 м (`water_mesh`) передаёт волну не короче 16 м без ряби.
const GEOMETRY: [f32; 2] = [24.0, 16.0];
/// Время жизни пены барашка, с (полевые наблюдения — секунды).
const FOAM_LIFE: f32 = 3.0;

impl Sea {
    /// `speed` — сглаженная `waterSpeed` погоды: 10 м/с ветра на единицу (как у первой «Ультра», №263).
    pub fn new(speed: f32) -> Self {
        let tau = std::f32::consts::TAU;
        let u = 10.0 * speed.max(0.0);
        // Кокс — Манк: средний квадрат наклона всей ряби по ветру; насыщенный спектр делит его поровну на ln k.
        let mss = 0.003 + 0.00512 * u;
        let (kp, kcap) = (tau / LONGEST, tau / CAPILLARY);
        let b = mss / (kcap / kp).ln();
        let finest = std::f32::consts::PI * SIZE as f32 / CASCADES[2];
        let micro = b * (kcap / finest).max(1.0).ln();
        let choppy = (1.0 / (3.0 * (mss - micro).max(1e-6).sqrt())).min(1.0);
        // Пена: доля моря под ней — закон Монахэна; сжатие каскада 0 распределено почти нормально (дисперсия — его
        // средний квадрат наклона), порог — квантиль 1 − W (Абрамовиц — Стегун 26.2.23).
        let cover = (3.84e-6 * u.powf(3.41)).clamp(1e-6, 0.5);
        let r = (-2.0 * cover.ln()).sqrt();
        let z = r - (2.515517 + 0.802853 * r + 0.010328 * r * r) / (1.0 + 1.432788 * r + 0.189269 * r * r + 0.001308 * r * r * r);
        let sigma = choppy * (b * (tau / BANDS[0] / kp).ln()).sqrt();
        Sea { b, micro, choppy, foam: [z * sigma, sigma] }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    time: [f32; 4],
    wind: [f32; 4],
    sizes: [f32; 4],
    bands: [f32; 4],
    foam: [f32; 4],
}

pub struct Ocean {
    params: wgpu::Buffer,
    /// Начальные амплитуды по ветру (`init`): только когда ветер сменился (`wind`).
    init: (wgpu::ComputePipeline, wgpu::BindGroup),
    wind: Option<[f32; 2]>,
    pending: [f32; 2],
    passes: Vec<(wgpu::ComputePipeline, wgpu::BindGroup, [u32; 3])>,
    down: wgpu::ComputePipeline,
    down_binds: Vec<wgpu::BindGroup>,
    /// Ход (Dx, h, Dz), наклоны (hx, hz, hx², hz²), производные хода (Dxx, Dzz, Dxz, пена) — массивы по каскадам с мипами.
    pub disp: wgpu::TextureView,
    pub slope: wgpu::TextureView,
    pub jac: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    seconds: Option<f32>,
}

impl Ocean {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("волны"),
            source: wgpu::ShaderSource::Wgsl(crate::render::wgsl::OCEAN.into()),
        });
        let pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
        };
        let params = buffer("волны", std::mem::size_of::<Params>() as u64, wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST);
        let cells = (SIZE * SIZE) as u64;
        let spec = buffer("спектр волн", cells * CASCADES.len() as u64 * 32, wgpu::BufferUsages::STORAGE);
        let foam = buffer("пена волн", cells * 4, wgpu::BufferUsages::STORAGE);
        let start = buffer("амплитуды волн", cells * CASCADES.len() as u64 * 16, wgpu::BufferUsages::STORAGE);
        // Ходу мипы не нужны: сетку двигают волны длиннее 16 м, а шейдер берёт его с уровня 0.
        let textures: Vec<wgpu::Texture> = [("ход волн", 1), ("наклоны волн", LEVELS), ("сжатие волн", LEVELS)]
            .iter()
            .map(|&(label, levels)| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: CASCADES.len() as u32 },
                    mip_level_count: levels,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
            })
            .collect();
        let level = |t: &wgpu::Texture, mip: u32| {
            t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_mip_level: mip,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let all = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let bind = |p: &wgpu::ComputePipeline, entries: &[(u32, wgpu::BindingResource)]| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("волны"),
                layout: &p.get_bind_group_layout(0),
                entries: &entries.iter().map(|(binding, resource)| wgpu::BindGroupEntry { binding: *binding, resource: resource.clone() }).collect::<Vec<_>>(),
            })
        };
        let layers = CASCADES.len() as u32;
        let (spectrum, rows, cols, assemble) = (pipeline("spectrum"), pipeline("rows"), pipeline("cols"), pipeline("assemble"));
        let init = pipeline("init");
        let init = (bind(&init, &[(0, params.as_entire_binding()), (8, start.as_entire_binding())]), init);
        let init = (init.1, init.0);
        let outs: Vec<wgpu::TextureView> = textures.iter().map(|t| level(t, 0)).collect();
        let passes = vec![
            (bind(&spectrum, &[(0, params.as_entire_binding()), (1, spec.as_entire_binding()), (8, start.as_entire_binding())]), spectrum, [SIZE / 16, SIZE / 16, layers]),
            (bind(&rows, &[(1, spec.as_entire_binding())]), rows, [SIZE, layers, 1]),
            (bind(&cols, &[(1, spec.as_entire_binding())]), cols, [SIZE, layers, 1]),
            (
                bind(&assemble, &[
                    (0, params.as_entire_binding()),
                    (1, spec.as_entire_binding()),
                    (2, foam.as_entire_binding()),
                    (3, wgpu::BindingResource::TextureView(&outs[0])),
                    (4, wgpu::BindingResource::TextureView(&outs[1])),
                    (5, wgpu::BindingResource::TextureView(&outs[2])),
                ]),
                assemble,
                [SIZE / 16, SIZE / 16, layers],
            ),
        ]
        .into_iter()
        .map(|(b, p, n)| (p, b, n))
        .collect();
        let down = pipeline("down");
        let down_binds = (1..LEVELS)
            .map(|mip| {
                let (s0, s1, j0, j1) = (level(&textures[1], mip - 1), level(&textures[1], mip), level(&textures[2], mip - 1), level(&textures[2], mip));
                bind(&down, &[
                    (6, wgpu::BindingResource::TextureView(&s0)),
                    (7, wgpu::BindingResource::TextureView(&s1)),
                    (9, wgpu::BindingResource::TextureView(&j0)),
                    (10, wgpu::BindingResource::TextureView(&j1)),
                ])
            })
            .collect();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("волны"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            // Размытую мипами рябь шейдер переводит в шероховатость (квадраты наклонов): резкость вдоль взгляда не нужна.
            anisotropy_clamp: 4,
            ..Default::default()
        });
        Ocean {
            params,
            init,
            wind: None,
            pending: [0.0; 2],
            passes,
            down,
            down_binds,
            disp: all(&textures[0]),
            slope: all(&textures[1]),
            jac: all(&textures[2]),
            sampler,
            seconds: None,
        }
    }

    /// Параметры кадра: часы воды `seconds` (в паузе стоят — стоит и пена), сглаженная скорость волн погоды и курс.
    pub fn prepare(&mut self, queue: &wgpu::Queue, seconds: f32, sea: &Sea, course: f32) {
        let tau = std::f32::consts::TAU;
        let dt = self.seconds.map_or(0.0, |s| (seconds - s).clamp(0.0, 0.25));
        self.seconds = Some(seconds);
        // Курс — как ход большой карты нормалей оригинала (`big_uv` в `water.wgsl`).
        let p = Params {
            time: [seconds, dt, sea.choppy, sea.b],
            wind: [-course.sin(), -course.cos(), tau / LONGEST, tau / CAPILLARY],
            sizes: [CASCADES[0], CASCADES[1], CASCADES[2], 0.0],
            bands: [tau / BANDS[0], tau / BANDS[1], tau / GEOMETRY[0], tau / GEOMETRY[1]],
            foam: [sea.foam[0], sea.foam[1], FOAM_LIFE, 0.0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&p));
        // Ветер сменился — амплитуды пересчитать (`compute`): `None` — пересчёт в этом кадре.
        // Сглаженный ветер подходит к новому значению по экспоненте: доли процента его уровня не видны.
        if self.wind.is_some_and(|w| (w[0] - sea.b).abs() > sea.b * 1e-3 || w[1] != course) {
            self.wind = None;
        }
        self.pending = [sea.b, course];
    }

    /// Спектр → БПФ строк и столбцов → поля и пена → мипы; wgpu ставит барьеры между dispatch.
    pub fn compute(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("волны"), timestamp_writes: None });
        if self.wind.is_none() {
            pass.set_pipeline(&self.init.0);
            pass.set_bind_group(0, &self.init.1, &[]);
            pass.dispatch_workgroups(SIZE / 16, SIZE / 16, CASCADES.len() as u32);
            self.wind = Some(self.pending);
        }
        for (pipeline, bind, [x, y, z]) in &self.passes {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(*x, *y, *z);
        }
        pass.set_pipeline(&self.down);
        for (i, bind) in self.down_binds.iter().enumerate() {
            let side = (SIZE >> (i as u32 + 1)).max(1);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(side.div_ceil(8), side.div_ceil(8), CASCADES.len() as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sea_follows_wind() {
        let (calm, storm) = (Sea::new(0.13), Sea::new(1.2));
        // Значительная высота волн 4σ: дисперсия высоты насыщенного спектра от пика ∫ B·k⁻³ dk = B / (2·kp²).
        let kp = std::f32::consts::TAU / LONGEST;
        let hs = |s: &Sea| 4.0 * (s.b / (2.0 * kp * kp)).sqrt();
        // Ветер круче — волны выше, пена ниже порогом; ход гребней не больше 1 и при буре.
        assert!(storm.b > calm.b);
        assert!(storm.foam[0] / storm.foam[1] < calm.foam[0] / calm.foam[1]);
        assert!(Sea::new(2.0).choppy <= 1.0 && calm.micro > 0.0);
        // Озеро в штиль r1m1 — волны в десятки сантиметров, в бурю — около полутора метров.
        assert!((0.3..1.2).contains(&hs(&calm)) && (1.0..2.5).contains(&hs(&storm)), "{calm:?} {storm:?}");
    }
}
