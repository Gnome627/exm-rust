//! Матрицы подвижных моделей: одна запись в очередь перед всеми проходами кадра.

#[derive(Default)]
pub(super) struct DynamicInstances {
    buffer: Option<wgpu::Buffer>,
    matrices: Vec<[f32; 16]>,
    dirty: bool,
}

impl DynamicInstances {
    /// Номер слота совпадает с handle подвижной модели; при росте буфер меняется у всех моделей.
    pub fn push(&mut self, device: &wgpu::Device, matrix: [f32; 16]) -> (wgpu::Buffer, u64, bool) {
        let offset = (self.matrices.len() * 64) as u64;
        self.matrices.push(matrix);
        self.dirty = true;
        let grow = self.buffer.as_ref().is_none_or(|b| b.size() < offset + 64);
        if grow {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("dynamic instances"),
                size: (offset + 64).max(256 * 64).next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST
                    | if cfg!(test) { wgpu::BufferUsages::COPY_SRC } else { wgpu::BufferUsages::empty() },
                mapped_at_creation: false,
            }));
        }
        (self.buffer.as_ref().unwrap().clone(), offset, grow)
    }

    pub fn set(&mut self, handle: usize, matrix: [f32; 16]) {
        self.matrices[handle] = matrix;
        self.dirty = true;
    }

    pub fn upload(&mut self, queue: &wgpu::Queue) {
        if std::mem::take(&mut self.dirty) {
            if let Some(buffer) = &self.buffer {
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.matrices));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_keeps_slots_after_growth_and_multiple_updates() {
        let instance = wgpu::Instance::default();
        // Без create_device движка: он публикует возможности MSAA глобально, а тесты меню
        // проверяют список сглаживания до появления настоящего устройства.
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        let mut batch = DynamicInstances::default();
        let (_, offset, grew) = batch.push(&device, [1.0; 16]);
        assert_eq!(offset, 0);
        assert!(grew);
        batch.upload(&queue);
        assert!(!batch.dirty);
        for i in 1..=256 {
            let (_, offset, grew) = batch.push(&device, [i as f32; 16]);
            assert_eq!(offset, i as u64 * 64);
            assert_eq!(grew, i == 256);
        }
        // Переиспользованный слот и несколько синхронизаций до кадра: в GPU — последняя поза.
        batch.set(0, [10.0; 16]);
        batch.set(256, [20.0; 16]);
        batch.set(256, [30.0; 16]);
        batch.upload(&queue);
        batch.upload(&queue);
        assert!(!batch.dirty);
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instance test readback"), size: 128,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let source = batch.buffer.as_ref().unwrap();
        encoder.copy_buffer_to_buffer(source, 0, &read, 0, 64);
        encoder.copy_buffer_to_buffer(source, 256 * 64, &read, 64, 64);
        queue.submit([encoder.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        let _ = device.poll(wgpu::Maintain::Wait);
        let data = read.slice(..).get_mapped_range();
        let values: &[f32] = bytemuck::cast_slice(&data);
        assert_eq!(&values[..16], &[10.0; 16]);
        assert_eq!(&values[16..], &[30.0; 16]);
    }
}
