//! Замер видеокарты по частям кадра — метки времени wgpu (`TIMESTAMP_QUERY`). Только для стенда (`EXM_GPU_TIMES` с
//! `EXM_BENCH`): каждая метка — конец части, время части — от прошлой метки. Видеокарта без меток внутри прохода
//! (`TIMESTAMP_QUERY_INSIDE_PASSES`) отдаёт проход сцены одним куском.

use std::collections::HashMap;

const MAX_MARKS: u32 = 48;

pub struct GpuTimer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    /// Наносекунд в такте метки.
    period: f64,
    pub inside_passes: bool,
    labels: Vec<&'static str>,
    /// Миллисекунд по частям за все кадры и сколько кадров, в порядке первого появления части.
    totals: Vec<(&'static str, f64)>,
    frames: u64,
}

impl GpuTimer {
    /// Фичи меток, которые умеет адаптер (их и просить у устройства).
    pub fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
        adapter.features() & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES)
    }

    /// Замер, если он просим (`EXM_GPU_TIMES`) и видеокарта ставит метки между проходами.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<GpuTimer> {
        let need = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if std::env::var_os("EXM_GPU_TIMES").is_none() || !device.features().contains(need) {
            return None;
        }
        let size = MAX_MARKS as u64 * 8;
        Some(GpuTimer {
            set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("gpu times"), ty: wgpu::QueryType::Timestamp, count: MAX_MARKS }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
            read: device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false }),
            period: queue.get_timestamp_period() as f64,
            inside_passes: device.features().contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES),
            labels: Vec::new(),
            totals: Vec::new(),
            frames: 0,
        })
    }

    pub fn begin_frame(&mut self) {
        self.labels.clear();
    }

    fn next(&mut self, label: &'static str) -> Option<u32> {
        let i = self.labels.len() as u32;
        (i < MAX_MARKS).then(|| {
            self.labels.push(label);
            i
        })
    }

    /// Метка между проходами: здесь кончилась часть `label`.
    pub fn mark(&mut self, encoder: &mut wgpu::CommandEncoder, label: &'static str) {
        if let Some(i) = self.next(label) {
            encoder.write_timestamp(&self.set, i);
        }
    }

    /// Метка внутри прохода (если видеокарта умеет).
    pub fn mark_pass(&mut self, pass: &mut wgpu::RenderPass, label: &'static str) {
        if !self.inside_passes {
            return;
        }
        if let Some(i) = self.next(label) {
            pass.write_timestamp(&self.set, i);
        }
    }

    /// Метки кадра — в буфер чтения (до отправки кодировщика).
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        let n = self.labels.len() as u32;
        if n == 0 {
            return;
        }
        encoder.resolve_query_set(&self.set, 0..n, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, n as u64 * 8);
    }

    /// После кадра (видеокарта его дорисовала): времена частей — в итог.
    pub fn collect(&mut self, device: &wgpu::Device) {
        let n = self.labels.len();
        if n < 2 {
            return;
        }
        let slice = self.read.slice(..n as u64 * 8);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::Maintain::Wait);
        let ticks: Vec<u64> = bytemuck::cast_slice(&slice.get_mapped_range()).to_vec();
        self.read.unmap();
        let mut by: HashMap<&str, f64> = HashMap::new();
        for k in 1..n {
            let ms = ticks[k].saturating_sub(ticks[k - 1]) as f64 * self.period / 1e6;
            *by.entry(self.labels[k]).or_default() += ms;
        }
        for (label, ms) in by {
            match self.totals.iter_mut().find(|t| t.0 == label) {
                Some(t) => t.1 += ms,
                None => self.totals.push((label, ms)),
            }
        }
        // Порядок частей — как в кадре.
        let order: Vec<&str> = self.labels.clone();
        self.totals.sort_by_key(|t| order.iter().position(|l| *l == t.0).unwrap_or(usize::MAX));
        self.frames += 1;
    }

    /// Средние по частям за кадр, мс.
    pub fn report(&self) -> Vec<(&'static str, f64)> {
        let n = self.frames.max(1) as f64;
        self.totals.iter().map(|&(l, ms)| (l, ms / n)).collect()
    }
}
