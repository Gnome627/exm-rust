//! Метки GPU по частям кадра. Чтение отстаёт от записи на несколько кадров.

use std::sync::mpsc::{self, Receiver, TryRecvError};

const MAX_MARKS: u32 = 48;
const READBACK_SLOTS: usize = 8;

pub struct GpuTimer {
    slots: [Slot; READBACK_SLOTS],
    active: Option<(usize, u64)>,
    labels: Vec<&'static str>,
    period: f64,
    pub inside_passes: bool,
}

struct Slot {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    labels: Vec<&'static str>,
    pending: Option<(u64, Receiver<Result<(), wgpu::BufferAsyncError>>)>,
}

pub struct Sample {
    pub frame: u64,
    pub total: f64,
    pub parts: Vec<(&'static str, f64)>,
    pub reordered: usize,
}

/// Индексы начала и концов каскадов зарезервированы до запуска потока теней.
pub struct ShadowMarks {
    set: wgpu::QuerySet,
    next: u32,
}

impl ShadowMarks {
    pub fn mark(&mut self, encoder: &mut wgpu::CommandEncoder) {
        encoder.write_timestamp(&self.set, self.next);
        self.next += 1;
    }
}

impl GpuTimer {
    pub fn requested() -> bool {
        std::env::var_os("EXM_GPU_TIMES").map_or_else(crate::frame_profile::requested, |v| v != "0")
    }

    pub fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
        if !Self::requested() {
            return wgpu::Features::empty();
        }
        adapter.features()
            & (wgpu::Features::TIMESTAMP_QUERY
                | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
                | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES)
    }

    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let need =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        let period = f64::from(queue.get_timestamp_period());
        if !Self::requested() || !device.features().contains(need) || period <= 0.0 {
            return None;
        }
        let size = u64::from(MAX_MARKS) * 8;
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gpu times"),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            slots: std::array::from_fn(|_| Slot {
                set: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("gpu times"),
                    ty: wgpu::QueryType::Timestamp,
                    count: MAX_MARKS,
                }),
                resolve: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
                read: buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ),
                labels: Vec::with_capacity(MAX_MARKS as usize),
                pending: None,
            }),
            active: None,
            labels: Vec::with_capacity(MAX_MARKS as usize),
            period,
            inside_passes: device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES),
        })
    }

    pub fn begin_frame(&mut self, frame: u64) -> bool {
        let Some(slot) = self.slots.iter().position(|s| s.pending.is_none()) else {
            return false;
        };
        self.active = Some((slot, frame));
        true
    }

    pub fn shadow_marks(&mut self, cascades: usize) -> Option<ShadowMarks> {
        let (slot, _) = self.active?;
        self.labels.push("начало");
        self.labels.extend(std::iter::repeat_n("тени", cascades));
        Some(ShadowMarks {
            set: self.slots[slot].set.clone(),
            next: 0,
        })
    }

    fn next(&mut self, label: &'static str) -> Option<(&wgpu::QuerySet, u32)> {
        let (slot, _) = self.active?;
        let i = self.labels.len() as u32;
        // Последняя метка нужна для полного времени кадра.
        if i == MAX_MARKS - 1 {
            return None;
        }
        self.labels.push(label);
        Some((&self.slots[slot].set, i))
    }

    pub fn mark(&mut self, encoder: &mut wgpu::CommandEncoder, label: &'static str) {
        if let Some((set, i)) = self.next(label) {
            encoder.write_timestamp(set, i);
        }
    }

    pub fn mark_pass(&mut self, pass: &mut wgpu::RenderPass, label: &'static str) {
        if self.inside_passes {
            if let Some((set, i)) = self.next(label) {
                pass.write_timestamp(set, i);
            }
        }
    }

    /// Пишется в набор команд после теней и всех проходов кадра.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some((slot, _)) = self.active else { return };
        let slot = &self.slots[slot];
        encoder.write_timestamp(&slot.set, self.labels.len() as u32);
        self.labels.push(if self.inside_passes { "интерфейс" } else { "яркость и интерфейс" });
        let n = self.labels.len() as u32;
        encoder.resolve_query_set(&slot.set, 0..n, &slot.resolve, 0);
        encoder.copy_buffer_to_buffer(&slot.resolve, 0, &slot.read, 0, u64::from(n) * 8);
    }

    /// map_async только после submit набора команд, пишущего в этот буфер.
    pub fn submitted(&mut self) {
        let Some((index, frame)) = self.active.take() else {
            return;
        };
        let slot = &mut self.slots[index];
        let (send, recv) = mpsc::channel();
        slot.read.slice(..self.labels.len() as u64 * 8).map_async(
            wgpu::MapMode::Read,
            move |result| {
                let _ = send.send(result);
            },
        );
        std::mem::swap(&mut self.labels, &mut slot.labels);
        slot.pending = Some((frame, recv));
    }

    /// Готовые результаты приходят через callback wgpu. Пустой слот повторно
    /// используется только после unmap. Ошибка чтения оставляет пустой GPU-замер.
    pub fn collect(&mut self, mut record: impl FnMut(Sample)) {
        for slot in &mut self.slots {
            let Some((frame, ready)) = slot.pending.as_ref() else {
                continue;
            };
            match ready.try_recv() {
                Ok(Ok(())) => {
                    let view = slot
                        .read
                        .slice(..slot.labels.len() as u64 * 8)
                        .get_mapped_range();
                    let ticks: &[u64] = bytemuck::cast_slice(&view);
                    let sample = summarize(*frame, ticks, &slot.labels, self.period / 1e6);
                    drop(view);
                    slot.read.unmap();
                    if let Some(sample) = sample {
                        record(sample);
                    }
                }
                Err(TryRecvError::Empty) => continue,
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {}
            }
            slot.pending = None;
            slot.labels.clear();
        }
    }
}

fn summarize(
    frame: u64,
    ticks: &[u64],
    labels: &[&'static str],
    ms_per_tick: f64,
) -> Option<Sample> {
    let first = *ticks.first()?;
    let total = ticks.last()?.checked_sub(first)? as f64 * ms_per_tick;
    let mut parts: Vec<(&'static str, f64)> = Vec::with_capacity(labels.len() - 1);
    let mut reordered = 0;
    for (pair, &label) in ticks.windows(2).zip(&labels[1..]) {
        let Some(elapsed) = pair[1].checked_sub(pair[0]) else {
            // Проходы могут перекрываться. Такие интервалы нельзя отнести к одной части.
            reordered += 1;
            continue;
        };
        let ms = elapsed as f64 * ms_per_tick;
        match parts.iter_mut().find(|part| part.0 == label) {
            Some(part) => part.1 += ms,
            None => parts.push((label, ms)),
        }
    }
    Some(Sample {
        frame,
        total,
        parts,
        reordered,
    })
}

#[cfg(test)]
mod tests {
    use super::summarize;

    #[test]
    fn gpu_total_uses_frame_boundaries_even_if_pass_timestamps_reorder() {
        let sample = summarize(
            9,
            &[10, 14, 13, 18, 20],
            &["начало", "тени", "пропуск", "тени", "интерфейс"],
            0.5,
        )
        .unwrap();
        assert_eq!(sample.frame, 9);
        assert_eq!(sample.total, 5.0);
        assert_eq!(sample.parts, [("тени", 4.5), ("интерфейс", 1.0)]);
        assert_eq!(sample.reordered, 1);
        assert!(summarize(9, &[20, 10], &["начало", "интерфейс"], 0.5).is_none());
    }
}
