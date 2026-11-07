//! Инстансинг уже видимых подвижных мешей солнечных теней; анимации/вмятины разделены GPU-буферами.

use super::shadow::RecordedDraw;
use glam::Mat4;
use std::collections::HashMap;

// Малые пакеты не окупают упаковку: на Revision экономия 14 draw за кадр замедляла тени.
// Применяем только при заметном сокращении команд одного каскада; состав геометрии от этого не меняется.
const MIN_SAVED_DRAWS: usize = 16;

#[derive(PartialEq, Eq, Hash)]
struct Geometry {
    stage: u8,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    format: wgpu::IndexFormat,
    material: Option<wgpu::BindGroup>,
}

impl Geometry {
    fn of(draw: &RecordedDraw) -> Self {
        Self { stage: draw.stage, vertices: draw.vertices.clone(), indices: draw.indices.clone(), count: draw.count,
            format: draw.format, material: draw.material.clone() }
    }
}

struct Group {
    first: usize,
    output: usize,
    start: usize,
    handles: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Packing {
    buffer: Option<wgpu::Buffer>,
    groups: Vec<Group>,
    matrices: Vec<[f32; 16]>,
    dirty: bool,
}

impl Packing {
    /// Только при смене исходных команд/видимости. Одиночные и статические меши сохраняют прежние буферы.
    pub fn rebuild(&mut self, device: &wgpu::Device, source: &[RecordedDraw]) -> Option<Vec<RecordedDraw>> {
        self.groups.clear();
        self.matrices.clear();
        self.dirty = false;
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ENABLED.get_or_init(|| std::env::var("EXM_SHADOW_BATCH").as_deref() != Ok("0")) {
            return None;
        }
        if source.iter().filter(|d| d.handle.is_some() && d.ranges == [0..1]).count() <= MIN_SAVED_DRAWS {
            return None;
        }
        let mut slots: HashMap<Geometry, usize> = HashMap::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut membership = vec![None; source.len()];
        for (i, draw) in source.iter().enumerate() {
            let Some(handle) = draw.handle.filter(|_| draw.ranges == [0..1]) else {
                continue;
            };
            let key = Geometry::of(draw);
            if let Some(&slot) = slots.get(&key) {
                groups[slot].handles.push(handle);
                membership[i] = Some(slot);
            } else {
                slots.insert(key, groups.len());
                membership[i] = Some(groups.len());
                groups.push(Group { first: i, output: 0, start: 0, handles: vec![handle] });
            }
        }
        if groups.iter().map(|g| g.handles.len() - 1).sum::<usize>() < MIN_SAVED_DRAWS {
            return None;
        }
        let mut result = Vec::new();
        for (i, draw) in source.iter().enumerate() {
            if let Some(slot) = membership[i] {
                let group = &mut groups[slot];
                if group.handles.len() > 1 && group.first != i { continue }
                group.output = result.len();
            }
            result.push(draw.clone());
        }
        groups.retain(|g| g.handles.len() > 1);
        let total: usize = groups.iter().map(|g| g.handles.len()).sum();
        if total > 0 {
            let size = (total * 64) as u64;
            if self.buffer.as_ref().is_none_or(|buffer| buffer.size() < size) {
                self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("batched shadow instances"), size: size.max(1024).next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST
                        | if cfg!(test) { wgpu::BufferUsages::COPY_SRC } else { wgpu::BufferUsages::empty() },
                    mapped_at_creation: false,
                }));
            }
            let buffer = self.buffer.as_ref().unwrap();
            let mut start = 0;
            for group in &mut groups {
                group.start = start;
                let draw = &mut result[group.output];
                draw.instances = buffer.clone();
                draw.offset = (start * 64) as u64;
                draw.ranges = vec![0..group.handles.len() as u32];
                draw.handle = None;
                start += group.handles.len();
            }
        }
        self.groups = groups;
        self.matrices.resize(total, [0.0; 16]);
        self.dirty = total > 0;
        Some(result)
    }

    /// На каждом рисовании каскада: позы меняются независимо от закэшированных команд.
    pub fn update(&mut self, queue: &wgpu::Queue, world: &[Mat4]) -> bool {
        for group in &self.groups {
            for (i, &handle) in group.handles.iter().enumerate() {
                let matrix = world[handle].to_cols_array();
                let slot = &mut self.matrices[group.start + i];
                if *slot != matrix {
                    *slot = matrix;
                    self.dirty = true;
                }
            }
        }
        let dirty = std::mem::take(&mut self.dirty);
        if dirty {
            queue.write_buffer(self.buffer.as_ref().unwrap(), 0, bytemuck::cast_slice(&self.matrices));
        }
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_shared_geometry_and_updates_poses_without_merging_private_meshes() {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        let buffer = || device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 4096, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX,
            mapped_at_creation: false,
        });
        let vertices = buffer();
        let second_vertices = buffer();
        let private_vertices = buffer();
        let indices = buffer();
        let instances = buffer();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[] });
        let bind = || device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &[] });
        let a = bind();
        let b = bind();
        let draw = |handle, vertices: &wgpu::Buffer, stage, material| RecordedDraw {
            handle, stage, vertices: vertices.clone(), indices: indices.clone(), count: 3, format: wgpu::IndexFormat::Uint16,
            instances: instances.clone(), offset: handle.unwrap_or(0) as u64 * 64, material, ranges: vec![0..1],
        };
        let mut source = vec![draw(None, &vertices, 0, None)];
        source.extend((0..9).map(|h| draw(Some(h), &vertices, 0, None)));
        source.push(draw(Some(18), &private_vertices, 0, None));
        source.extend((9..18).map(|h| draw(Some(h), &second_vertices, 0, None)));
        source.extend([draw(Some(19), &vertices, 1, Some(a)), draw(Some(20), &vertices, 1, Some(b)),
            draw(None, &vertices, 0, None)]);
        let mut packing = Packing::default();
        let grouped = packing.rebuild(&device, &source).unwrap();
        assert_eq!(grouped.len(), 7);
        assert_eq!(grouped[0].instances, instances); // статика перед пакетами
        assert_eq!(grouped[1].ranges, [0..9]);
        assert_eq!(grouped[1].offset, 0);
        assert_eq!(grouped[2].vertices, private_vertices);
        assert_eq!(grouped[2].instances, instances);
        assert_eq!(grouped[3].ranges, [0..9]);
        assert_eq!(grouped[3].offset, 9 * 64); // второй пакет после пропущенных дубликатов
        assert_eq!(packing.groups.len(), 2);
        let mut world: Vec<_> = (0..21).map(|i| Mat4::from_translation(glam::Vec3::X * i as f32)).collect();
        world[0] = Mat4::from_translation(glam::Vec3::X);
        world[1] = Mat4::from_translation(glam::Vec3::Y);
        assert!(packing.update(&queue, &world));
        assert!(!packing.update(&queue, &world));
        world[17] = Mat4::from_translation(glam::Vec3::Z * 7.0);
        assert!(packing.update(&queue, &world));
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 18 * 64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(packing.buffer.as_ref().unwrap(), 0, &read, 0, 18 * 64);
        queue.submit([encoder.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        let _ = device.poll(wgpu::Maintain::Wait);
        let data = read.slice(..).get_mapped_range();
        let matrices: &[[f32; 16]] = bytemuck::cast_slice(&data);
        let expected: Vec<_> = world[..18].iter().map(Mat4::to_cols_array).collect();
        assert_eq!(matrices, expected);
        let small = packing.rebuild(&device, &source[..2]);
        assert!(small.is_none());
        assert!(packing.groups.is_empty());
        // Скрытие второго экземпляра возвращает первому обычный вызов и исходный буфер.
        let single = packing.rebuild(&device, &source[..1]);
        assert!(single.is_none());
        assert!(packing.groups.is_empty());
        assert!(!packing.update(&queue, &world));
    }
}
