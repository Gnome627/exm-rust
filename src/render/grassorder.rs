//! Трава от ближних к дальним (№228). Кустик — полянка 8–10 м из десятков почти прозрачных листов, и в поле на точку
//! экрана приходилось ~15 вызовов шейдера травы: кустики лежат в буфере по клеткам 256 м, а в клетке — в порядке
//! файла, так что дальние слои рисовались целиком, хотя ближние их уже закрыли. Здесь видимые кустики каждого вида
//! сортируются по удалению от камеры в свой буфер экземпляров, а вызовы идут полосами удаления (`BANDS`), в полосе —
//! по видам: ближняя трава пишет глубину первой, и ранний тест глубины отбрасывает закрытые слои до шейдера. Картинка
//! та же при одинаковой плотности. Средняя и дальняя трава читают сокращённые наборы индексов тех же мешей.
//! Буфер `ModelGpu::instances` травы не меняется — его читают тени источников света.

use super::{bundle, index_buffer, MeshGpu, ModelGpu};
use glam::{Vec3, Vec4};
use std::ops::Range;

/// Границы полос удаления, м: в полосе вызовы по видам травы, полосы — от ближней.
const BANDS: [f32; 5] = [12.0, 25.0, 50.0, 100.0, f32::INFINITY];
const LOD_BY_BAND: [Option<usize>; BANDS.len()] = [None, None, Some(0), Some(1), Some(1)];
const LOD_FADES: [f32; 2] = [BANDS[1], BANDS[2]];
const LOD_LEVELS: [u8; 2] = [1, 0];

fn fade_to(distance: f32, edge: f32) -> f32 {
    let t = ((distance - (edge - 8.0)) / 8.0).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct Kind {
    buffer: Option<wgpu::Buffer>,
    capacity: usize,
    /// Экземпляры вида в буфере по полосам.
    bands: [Vec<Range<u32>>; BANDS.len()],
}

pub struct GrassOrder {
    kinds: Vec<Kind>,
    lod_meshes: Vec<[Vec<MeshGpu>; LOD_LEVELS.len()]>,
    /// Камера (место, пирамида) и видимые клетки прошлой раскладки: не сдвинулись — буфер прежний.
    last: Option<([f32; 3], [Vec4; 4], Vec<Vec<Range<u32>>>)>,
    scratch: Vec<(f32, u32)>,
    data: Vec<[f32; 16]>,
    pub enabled: bool,
    pub lod_enabled: bool,
}

impl GrassOrder {
    pub fn new(variable_density: bool) -> GrassOrder {
        let enabled = std::env::var("EXM_GRASS_ORDER").as_deref() != Ok("0");
        GrassOrder { kinds: Vec::new(), lod_meshes: Vec::new(), last: None, scratch: Vec::new(), data: Vec::new(), enabled, lod_enabled: enabled && variable_density }
    }

    pub fn add_lod_meshes(&mut self, device: &wgpu::Device, model: &crate::formats::gam::Model, meshes: &[MeshGpu]) {
        if !self.lod_enabled {
            return;
        }
        // Материалы и буфер вершин общие с ближним вариантом. У вариантов свои буферы индексов.
        self.lod_meshes.push(LOD_LEVELS.map(|level| {
            meshes.iter().map(|mesh| {
                let source = &model.meshes[mesh.source];
                let indices: Vec<_> = source.indices.iter().copied()
                    .filter(|&v| source.vertices[usize::from(v)].color[3] <= level)
                    .collect();
                let mut result = mesh.clone();
                if indices.len() < mesh.index_count as usize {
                    result.indices = index_buffer(device, &indices);
                    result.index_count = indices.len() as u32;
                }
                result
            }).collect()
        }));
    }

    /// Раскладка кадра: `visible` — видимые клетки каждого вида травы, `planes` — боковые плоскости пирамиды камеры,
    /// `far` — радиус от камеры, за которым вершинный шейдер отбрасывает куст целиком.
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, grass: &[ModelGpu], visible: &[Vec<Range<u32>>], eye: Vec3, far: f32, planes: &[Vec4; 4]) {
        if self.kinds.len() != grass.len() {
            self.kinds = grass.iter().map(|_| Kind { buffer: None, capacity: 0, bands: Default::default() }).collect();
            self.last = None;
        }
        // Пирамида — тоже: поворот, увеличение и угол обзора на месте меняют её.
        if let Some((pos, last_planes, vis)) = &self.last {
            if *pos == eye.to_array() && last_planes == planes && vis.as_slice() == visible {
                return;
            }
        }
        for ((model, ranges), kind) in grass.iter().zip(visible).zip(&mut self.kinds) {
            self.scratch.clear();
            for r in ranges {
                for i in r.clone() {
                    let m = &model.cpu[i as usize];
                    let at = Vec3::new(m[12], m[13], m[14]);
                    let radius = model.radius * Vec3::new(m[0], m[1], m[2]).length();
                    let distance = at.distance(eye);
                    if distance > far || !planes.iter().all(|p| p.truncate().dot(at) + p.w >= -radius) {
                        continue;
                    }
                    // Пороги соседних кустов разнесены до 10 м. Сдвиг набирается плавно между
                    // полосами, чтобы использовать то же расстояние для морфинга и смены индексов.
                    let order = if self.lod_enabled {
                        let jitter = (i.wrapping_mul(0x9e37_79b9).rotate_left(13) >> 24) as f32;
                        let weight = ((distance - BANDS[0]) / (BANDS[1] - BANDS[0])).clamp(0.0, 1.0);
                        distance - jitter * (10.0 / 255.0) * weight
                    } else {
                        distance
                    };
                    self.scratch.push((order, i));
                }
            }
            self.scratch.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            self.data.clear();
            self.data.extend(self.scratch.iter().map(|&(distance, i)| {
                let mut instance = model.cpu[i as usize];
                if self.lod_enabled {
                    // Свободные w у осей аффинной матрицы в буфере основного прохода травы.
                    instance[3] = fade_to(distance, LOD_FADES[0]);
                    instance[7] = fade_to(distance, LOD_FADES[1]);
                }
                instance
            }));
            let mut start = 0usize;
            for (b, edge) in BANDS.iter().enumerate() {
                let end = start + self.scratch[start..].partition_point(|s| s.0 < *edge);
                kind.bands[b].clear();
                if end > start {
                    kind.bands[b].push(start as u32..end as u32);
                }
                start = end;
            }
            if self.data.is_empty() {
                continue;
            }
            if kind.capacity < self.data.len() {
                kind.capacity = self.data.len().next_power_of_two().max(256);
                kind.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("grass order"),
                    size: (kind.capacity * 64) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            queue.write_buffer(kind.buffer.as_ref().unwrap(), 0, bytemuck::cast_slice(&self.data));
        }
        self.last = Some((eye.to_array(), *planes, visible.to_vec()));
    }

    /// Команды травы: полосы от ближней, в полосе — виды, у вида — его меши.
    pub fn commands<'a>(&'a self, pipelines: [&'a wgpu::RenderPipeline; 2], grass: &'a [ModelGpu]) -> impl Iterator<Item = bundle::Cmd<'a>> + Clone + 'a {
        (0..BANDS.len()).flat_map(move |b| {
            grass.iter().zip(&self.kinds).enumerate().filter(move |(_, (_, k))| !k.bands[b].is_empty() && k.buffer.is_some()).flat_map(move |(i, (model, kind))| {
                let meshes = LOD_BY_BAND[b]
                    .and_then(|lod| self.lod_meshes.get(i).map(|m| &m[lod]))
                    .unwrap_or(&model.meshes);
                meshes.iter().map(move |mesh| {
                    let material = &model.materials[mesh.material];
                    bundle::Cmd {
                        pipeline: pipelines[material.two_sided as usize],
                        material: &material.bind_group.group,
                        vertices: &mesh.vertices,
                        indices: &mesh.indices,
                        format: wgpu::IndexFormat::Uint16,
                        instances: Some((kind.buffer.as_ref().unwrap(), 0)),
                        draws: bundle::Draws::Instances(mesh.index_count, &kind.bands[b]),
                    }
                })
            })
        })
    }
}
