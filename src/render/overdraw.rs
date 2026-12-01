//! Замер перерисовки (№228): сколько точек каждой группы прохода сцены дошло до фрагментного шейдера — статистика
//! конвейера wgpu (`PIPELINE_STATISTICS_QUERY`). Только для стенда (`EXM_DEBUG_OVERDRAW=1` с `EXM_BENCH`): точек
//! шейдера на точку экрана — это и есть число слоёв, которые видеокарта посчитала (отброшенные ранним тестом глубины
//! сюда не входят, отброшенные `discard` — входят).

const GROUPS: [&str; 5] = ["статика мира", "подвижные модели", "трава", "земля", "статика: альфа-тест"];
pub(super) const STATIC_CUTOUT: usize = 4;

pub struct Overdraw {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    groups: usize,
    /// Какие группы кадр замерил.
    used: [bool; GROUPS.len()],
    /// Суммы за кадры: треугольников после отсечения и вызовов фрагментного шейдера.
    totals: [(u64, u64); GROUPS.len()],
    pub frames: u64,
}

const STATS: wgpu::PipelineStatisticsTypes = wgpu::PipelineStatisticsTypes::CLIPPER_PRIMITIVES_OUT.union(wgpu::PipelineStatisticsTypes::FRAGMENT_SHADER_INVOCATIONS);

impl Overdraw {
    fn asked() -> bool {
        std::env::var_os("EXM_DEBUG_OVERDRAW").is_some()
    }

    /// Фича, которую просить у устройства (только с замером: обычный запуск устройство не меняет).
    pub fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
        if Self::asked() {
            adapter.features() & wgpu::Features::PIPELINE_STATISTICS_QUERY
        } else {
            wgpu::Features::empty()
        }
    }

    pub fn new(device: &wgpu::Device, split_static: bool) -> Option<Overdraw> {
        if !Self::asked() || !device.features().contains(wgpu::Features::PIPELINE_STATISTICS_QUERY) {
            return None;
        }
        let size = GROUPS.len() as u64 * 16;
        Some(Overdraw {
            set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("overdraw"), ty: wgpu::QueryType::PipelineStatistics(STATS), count: GROUPS.len() as u32 }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
            read: device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false }),
            groups: if split_static { GROUPS.len() } else { STATIC_CUTOUT },
            used: [false; GROUPS.len()],
            totals: [(0, 0); GROUPS.len()],
            frames: 0,
        })
    }

    pub fn begin(&mut self, pass: &mut wgpu::RenderPass, group: usize) {
        self.used[group] = true;
        pass.begin_pipeline_statistics_query(&self.set, group as u32);
    }

    pub fn end(&self, pass: &mut wgpu::RenderPass) {
        pass.end_pipeline_statistics_query();
    }

    /// Счётчики кадра — в буфер чтения (до отправки кодировщика). Кадр должен замерить все группы.
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.used[..self.groups].iter().all(|&u| u) {
            encoder.resolve_query_set(&self.set, 0..self.groups as u32, &self.resolve, 0);
            encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, self.groups as u64 * 16);
        }
    }

    /// После кадра (видеокарта его дорисовала): счётчики — в итог.
    pub fn collect(&mut self, device: &wgpu::Device) {
        if !self.used[..self.groups].iter().all(|&u| u) {
            return;
        }
        self.used = [false; GROUPS.len()];
        let slice = self.read.slice(..self.groups as u64 * 16);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::Maintain::Wait);
        let v: Vec<u64> = bytemuck::cast_slice(&slice.get_mapped_range()).to_vec();
        self.read.unmap();
        for (g, t) in self.totals[..self.groups].iter_mut().enumerate() {
            t.0 += v[g * 2];
            t.1 += v[g * 2 + 1];
        }
        self.frames += 1;
    }

    /// Средние за кадр: группа, треугольников, вызовов фрагментного шейдера.
    pub fn report(&self) -> Vec<(&'static str, f64, f64)> {
        let n = self.frames.max(1) as f64;
        GROUPS[..self.groups].iter().zip(&self.totals).enumerate().map(|(i, (&g, &(t, f)))| {
            let name = if i == 0 && self.groups > STATIC_CUTOUT { "статика: непрозрачная" } else { g };
            (name, t as f64 / n, f as f64 / n)
        }).collect()
    }
}
