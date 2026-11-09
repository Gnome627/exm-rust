//! Повторное использование команд прохода одним render bundle (№197). Вызов wgpu стоит процессору 1–2 мкс (проверка и
//! запись при закрытии прохода), а набор видимого меняется редко: при смене клеток, скина, вмятины или буфера. Ключ —
//! сами GPU-ресурсы и диапазоны, как у солнечных теней (`shadow.rs`); содержимое буферов (матрицы подвижных, камера,
//! ветер) в него не входит. После `execute_bundles` состояние прохода сброшено — дальше его ставят заново.

use std::ops::Range;

/// Единственный экземпляр: обрывы, дороги, рельеф.
pub(super) static ONE: [Range<u32>; 1] = [0..1];

/// Вызовы команды: индексы `0..count` по диапазонам экземпляров (модели) или диапазоны индексов одним экземпляром
/// (рельеф по клеткам).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Draws<'a> {
    Instances(u32, &'a [Range<u32>]),
    Indices(&'a [Range<u32>]),
}

#[derive(Clone, Copy)]
pub(super) struct Cmd<'a> {
    pub pipeline: &'a wgpu::RenderPipeline,
    pub material: &'a wgpu::BindGroup,
    pub vertices: &'a wgpu::Buffer,
    pub indices: &'a wgpu::Buffer,
    pub format: wgpu::IndexFormat,
    /// Буфер матриц со смещением; у рельефа его нет.
    pub instances: Option<(&'a wgpu::Buffer, u64)>,
    pub draws: Draws<'a>,
}

struct Owned {
    pipeline: wgpu::RenderPipeline,
    material: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    format: wgpu::IndexFormat,
    instances: Option<(wgpu::Buffer, u64)>,
    /// `Some(count)` — по экземплярам, `None` — по индексам.
    count: Option<u32>,
    ranges: Vec<Range<u32>>,
}

impl Owned {
    fn matches(&self, c: &Cmd<'_>) -> bool {
        let (count, ranges) = match c.draws {
            Draws::Instances(n, r) => (Some(n), r),
            Draws::Indices(r) => (None, r),
        };
        self.pipeline == *c.pipeline && self.material == *c.material && self.vertices == *c.vertices && self.indices == *c.indices
            && self.format == c.format && self.instances.as_ref().map(|(b, o)| (b, *o)) == c.instances && self.count == count
            && self.ranges == ranges
    }

    fn new(c: Cmd<'_>) -> Self {
        let (count, ranges) = match c.draws {
            Draws::Instances(n, r) => (Some(n), r),
            Draws::Indices(r) => (None, r),
        };
        Self { pipeline: c.pipeline.clone(), material: c.material.clone(), vertices: c.vertices.clone(), indices: c.indices.clone(),
            format: c.format, instances: c.instances.map(|(b, o)| (b.clone(), o)), count, ranges: ranges.to_vec() }
    }
}

/// Цель прохода: формат цвета (нет — только глубина), формат глубины, выборки MSAA.
pub(super) type Target = (Option<wgpu::TextureFormat>, wgpu::TextureFormat, u32);

#[derive(Default)]
pub(super) struct Cache {
    bundle: Option<wgpu::RenderBundle>,
    bind: Option<wgpu::BindGroup>,
    target: Option<Target>,
    cmds: Vec<Owned>,
    /// Пересборок и повторных использований — для стенда.
    pub builds: u64,
    pub hits: u64,
}

impl Cache {
    /// Готовые команды для `cmds` с группой 0 `bind`; пересобираются, только если что-то в ключе сменилось.
    pub fn prepare<'a>(&mut self, device: &wgpu::Device, label: &str, target: Target, bind: &wgpu::BindGroup,
        cmds: impl Iterator<Item = Cmd<'a>> + Clone,
    ) -> &wgpu::RenderBundle {
        let mut current = cmds.clone();
        let same = self.bundle.is_some() && self.bind.as_ref() == Some(bind) && self.target == Some(target)
            && self.cmds.iter().all(|old| current.next().is_some_and(|c| old.matches(&c)))
            && current.next().is_none();
        if same {
            self.hits += 1;
            return self.bundle.as_ref().unwrap();
        }
        self.builds += 1;
        self.cmds = cmds.map(Owned::new).collect();
        let (color, depth, samples) = target;
        let colors = [color];
        let mut encoder = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: Some(label),
            color_formats: if color.is_some() { &colors } else { &[] },
            depth_stencil: Some(wgpu::RenderBundleDepthStencil { format: depth, depth_read_only: false, stencil_read_only: true }),
            sample_count: samples,
            multiview: None,
        });
        encoder.set_bind_group(0, bind, &[]);
        let (mut pipeline, mut material, mut instances, mut vertices, mut indices) = (None, None, None, None, None);
        for c in &self.cmds {
            if pipeline != Some(&c.pipeline) {
                encoder.set_pipeline(&c.pipeline);
                pipeline = Some(&c.pipeline);
            }
            if material != Some(&c.material) {
                encoder.set_bind_group(1, &c.material, &[]);
                material = Some(&c.material);
            }
            if let Some((buffer, offset)) = &c.instances {
                if instances != Some((buffer, *offset)) {
                    encoder.set_vertex_buffer(1, buffer.slice(*offset..));
                    instances = Some((buffer, *offset));
                }
            }
            if vertices != Some(&c.vertices) {
                encoder.set_vertex_buffer(0, c.vertices.slice(..));
                vertices = Some(&c.vertices);
            }
            if indices != Some((&c.indices, c.format)) {
                encoder.set_index_buffer(c.indices.slice(..), c.format);
                indices = Some((&c.indices, c.format));
            }
            match c.count {
                Some(count) => c.ranges.iter().for_each(|r| encoder.draw_indexed(0..count, 0, r.clone())),
                None => c.ranges.iter().for_each(|r| encoder.draw_indexed(r.clone(), 0, 0..1)),
            }
        }
        self.bundle = Some(encoder.finish(&wgpu::RenderBundleDescriptor { label: Some(label) }));
        self.bind = Some(bind.clone());
        self.target = Some(target);
        self.bundle.as_ref().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_is_reused_until_resources_or_ranges_change() {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        let buffer = || device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 256, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (vertices, indices, instances, replacement) = (buffer(), buffer(), buffer(), buffer());
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[] });
        let group = || device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &[] });
        let (bind, material, other_material) = (group(), group(), group());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl("@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }".into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None, bind_group_layouts: &[&layout, &layout], push_constant_ranges: &[],
            })),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: true, depth_compare: wgpu::CompareFunction::Less,
                stencil: Default::default(), bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview: None,
            cache: None,
        });
        let target: Target = (None, wgpu::TextureFormat::Depth32Float, 1);
        let (ranges, moved) = ([0..2, 5..6], [0..2, 5..7]);
        let cmd = |vertices, material, ranges| Cmd {
            pipeline: &pipeline, material, vertices, indices: &indices, format: wgpu::IndexFormat::Uint16,
            instances: Some((&instances, 0)), draws: Draws::Instances(3, ranges),
        };
        let mut cache = Cache::default();
        let mut run = |cmds: &[Cmd<'_>], target| {
            cache.prepare(&device, "тест", target, &bind, cmds.iter().copied());
            (cache.builds, cache.hits)
        };
        assert_eq!(run(&[cmd(&vertices, &material, &ranges)], target), (1, 0));
        // Матрицы, анимация и ветер меняют содержимое прежних буферов, а не команды.
        queue.write_buffer(&vertices, 0, &[1; 8]);
        queue.write_buffer(&instances, 0, &[1; 8]);
        queue.submit([]);
        assert_eq!(run(&[cmd(&vertices, &material, &ranges)], target), (1, 1));
        assert_eq!(run(&[cmd(&replacement, &material, &ranges)], target), (2, 1));
        assert_eq!(run(&[cmd(&replacement, &other_material, &ranges)], target), (3, 1));
        assert_eq!(run(&[cmd(&replacement, &other_material, &moved)], target), (4, 1));
        assert_eq!(run(&[cmd(&replacement, &other_material, &moved), cmd(&vertices, &material, &ranges)], target), (5, 1));
        assert_eq!(run(&[cmd(&replacement, &other_material, &moved)], target), (6, 1));
        assert_eq!(run(&[cmd(&replacement, &other_material, &moved)], target), (6, 2));
        let terrain = Cmd { instances: None, draws: Draws::Indices(&ranges), ..cmd(&vertices, &material, &ranges) };
        assert_eq!(run(&[terrain], target), (7, 2));
        assert_eq!(run(&[terrain], target), (7, 3));
        assert_eq!(run(&[Cmd { draws: Draws::Instances(3, &ranges), ..terrain }], target), (8, 3));
    }
}
