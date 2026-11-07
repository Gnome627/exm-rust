//! Повторное использование команд солнечных теней; данные буферов обновляются независимо от команд.

use super::{ModelGpu, DEPTH_FORMAT};
use std::ops::Range;

struct Draw<'a> {
    stage: u8,
    vertices: &'a wgpu::Buffer,
    indices: &'a wgpu::Buffer,
    count: u32,
    format: wgpu::IndexFormat,
    instances: &'a wgpu::Buffer,
    offset: u64,
    material: Option<&'a wgpu::BindGroup>,
    ranges: &'a [Range<u32>],
}

struct RecordedDraw {
    stage: u8,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    format: wgpu::IndexFormat,
    instances: wgpu::Buffer,
    offset: u64,
    material: Option<wgpu::BindGroup>,
    ranges: Vec<Range<u32>>,
}

impl RecordedDraw {
    fn matches(&self, draw: &Draw<'_>) -> bool {
        self.stage == draw.stage && self.vertices == *draw.vertices && self.indices == *draw.indices
            && self.count == draw.count && self.format == draw.format && self.instances == *draw.instances && self.offset == draw.offset
            && self.material.as_ref() == draw.material && self.ranges == draw.ranges
    }

    fn new(draw: Draw<'_>) -> Self {
        Self { stage: draw.stage, vertices: draw.vertices.clone(), indices: draw.indices.clone(), count: draw.count, format: draw.format,
            instances: draw.instances.clone(), offset: draw.offset, material: draw.material.cloned(), ranges: draw.ranges.to_vec() }
    }
}

/// Порядок прежнего прохода: глубина, вырезные/качающиеся, провода; внутри — модели, меши и диапазоны.
fn draws<'a>(shown: &'a [(bool, &'a ModelGpu, Vec<Range<u32>>)]) -> impl Iterator<Item = Draw<'a>> + 'a {
    (0..3).flat_map(move |stage| {
        shown.iter().filter(move |(thin, _, _)| *thin == (stage == 2)).flat_map(move |(_, model, ranges)| {
            let merged = model.shadow_meshes.as_deref();
            (0..merged.map_or(model.meshes.len(), |m| m.len())).filter_map(move |i| {
                let (mat, vertices, indices, count, format) = match merged {
                    Some(meshes) => { let mesh = &meshes[i]; (mesh.material, &mesh.vertices, &mesh.indices, mesh.count, mesh.format) }
                    None => { let mesh = &model.meshes[i]; (mesh.material, &mesh.vertices, &mesh.indices, mesh.index_count, wgpu::IndexFormat::Uint16) }
                };
                let material = &model.materials[mat];
                let with_material = material.cutout || material.sway;
                if stage < 2 && with_material != (stage == 1) { return None }
                Some(Draw { stage, vertices, indices, count, format,
                    instances: &model.instances, offset: model.instance_offset,
                    material: (stage != 0).then_some(&material.bind_group.group), ranges })
            })
        })
    })
}

#[derive(Default)]
pub(super) struct Cache {
    bundle: Option<wgpu::RenderBundle>,
    bind: Option<wgpu::BindGroup>,
    pipelines: Option<[wgpu::RenderPipeline; 3]>,
    draws: Vec<RecordedDraw>,
    count: u64,
}

impl Cache {
    pub fn prepare(&mut self, device: &wgpu::Device, bind: &wgpu::BindGroup,
        pipelines: [&wgpu::RenderPipeline; 3], shown: &[(bool, &ModelGpu, Vec<Range<u32>>)],
    ) -> (&wgpu::RenderBundle, u64, bool) {
        // Сравниваем сами GPU-ресурсы, а не хэш: смена меша/вмятины, скина, фильтрации или общего
        // буфера матриц не должна оставлять в командах прежние ссылки. На попадании кэша — без клонирования.
        let mut current = draws(shown);
        let same = self.bundle.is_some() && self.bind.as_ref() == Some(bind)
            && self.pipelines.as_ref().is_some_and(|old| old.iter().zip(pipelines).all(|(a, b)| a == b))
            && self.draws.iter().all(|old| current.next().is_some_and(|draw| old.matches(&draw)))
            && current.next().is_none();
        if !same {
            self.draws = draws(shown).map(RecordedDraw::new).collect();
            self.count = self.draws.iter().map(|d| d.ranges.len() as u64).sum();
            let mut encoder = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                label: Some("sun shadow commands"), color_formats: &[],
                depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                    format: DEPTH_FORMAT, depth_read_only: false, stencil_read_only: true,
                }), sample_count: 1, multiview: None,
            });
            encoder.set_bind_group(0, bind, &[]);
            let mut stage = u8::MAX;
            let mut instances = None;
            let mut material = None;
            for draw in &self.draws {
                if stage != draw.stage {
                    stage = draw.stage;
                    encoder.set_pipeline(pipelines[stage as usize]);
                }
                if instances != Some((&draw.instances, draw.offset)) {
                    encoder.set_vertex_buffer(1, draw.instances.slice(draw.offset..));
                    instances = Some((&draw.instances, draw.offset));
                }
                if let Some(bind) = &draw.material {
                    if material != Some(bind) {
                        encoder.set_bind_group(1, bind, &[]);
                        material = Some(bind);
                    }
                }
                encoder.set_vertex_buffer(0, draw.vertices.slice(..));
                encoder.set_index_buffer(draw.indices.slice(..), draw.format);
                for range in &draw.ranges { encoder.draw_indexed(0..draw.count, 0, range.clone()); }
            }
            self.bundle = Some(encoder.finish(&wgpu::RenderBundleDescriptor { label: Some("sun shadow commands") }));
            self.bind = Some(bind.clone());
            self.pipelines = Some(pipelines.map(Clone::clone));
        }
        (self.bundle.as_ref().unwrap(), self.count, !same)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_key_tracks_resources_and_ranges_but_not_buffer_contents() {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        let buffer = || device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 128, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let vertices = buffer();
        let indices = buffer();
        let instances = buffer();
        let replacement = buffer();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[] });
        let material = || device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &[] });
        let bind = material();
        let other_bind = material();
        let ranges = [0..2];
        let moved_range = [1..3];
        let mut draw = Draw { stage: 1, vertices: &vertices, indices: &indices, count: 3, format: wgpu::IndexFormat::Uint16,
            instances: &instances, offset: 0, material: Some(&bind), ranges: &ranges };
        let recorded = RecordedDraw::new(Draw { ..draw });
        assert!(recorded.matches(&draw));
        // Анимация, матрицы и ветер меняют содержимое прежних буферов, а не команды.
        queue.write_buffer(&vertices, 0, &[0; 4]);
        queue.write_buffer(&instances, 0, &[0; 4]);
        queue.submit([]);
        assert!(recorded.matches(&draw));
        draw.vertices = &replacement;
        assert!(!recorded.matches(&draw));
        draw.vertices = &vertices;
        draw.indices = &replacement;
        assert!(!recorded.matches(&draw));
        draw.indices = &indices;
        draw.instances = &replacement;
        assert!(!recorded.matches(&draw));
        draw.instances = &instances;
        draw.offset = 64;
        assert!(!recorded.matches(&draw));
        draw.offset = 0;
        draw.count = 6;
        assert!(!recorded.matches(&draw));
        draw.count = 3;
        draw.format = wgpu::IndexFormat::Uint32;
        assert!(!recorded.matches(&draw));
        draw.format = wgpu::IndexFormat::Uint16;
        draw.material = Some(&other_bind);
        assert!(!recorded.matches(&draw));
        draw.material = Some(&bind);
        draw.stage = 2;
        assert!(!recorded.matches(&draw));
        draw.stage = 1;
        draw.ranges = &moved_range;
        assert!(!recorded.matches(&draw));
    }
}
