//! Трассировка лучей (опция «Трассировка», `graphics.rs`): тени солнца и затенение окружением (AO) лучами ray query
//! wgpu по сцене, вместо каскадов. Своё, у оригинала такого нет (графику можно делать лучше оригинала).
//!
//! Работает только там, где адаптер умеет `EXPERIMENTAL_RAY_QUERY` и `EXPERIMENTAL_RAY_TRACING_ACCELERATION_STRUCTURE`
//! (в wgpu 24 — только Vulkan). Без них шейдеры собираются с заглушками (`rt_off.wgsl`), опция ничего не делает.
//!
//! Сцена — две верхние структуры: статика карты (пересобирается, только когда сдвинули расстановку) и подвижные
//! модели (каждый кадр, их сотни). Нижняя структура — на модель: её непрозрачные меши в позе покоя. Меши с альфа-тестом
//! (листва) в трассировку не идут — в naga 24 нет `rayQueryConfirmIntersection`, луч не может пропустить прозрачный
//! пиксель; их тень по-прежнему дают каскады (при включённой трассировке каскады рисуют только их, итог — меньшее).
//!
//! Маски экземпляров: `MASK_SHADOW` — отбрасывает тень (у модели нет `casts_shadow` — только AO), `MASK_AO` — затеняет.

use glam::Mat4;
use std::collections::HashMap;
use wgpu::util::DeviceExt;

use crate::formats::gam;

pub const FEATURES: wgpu::Features =
    wgpu::Features::EXPERIMENTAL_RAY_QUERY.union(wgpu::Features::EXPERIMENTAL_RAY_TRACING_ACCELERATION_STRUCTURE);
const MASK_SHADOW: u8 = 1;
const MASK_AO: u8 = 2;
/// Запас верхней структуры подвижных; не хватит — растёт вдвое.
const DYNAMIC_START: u32 = 1024;
/// Шары подвижных для AO берутся не дальше этого от камеры (м): дальше AO нет (`RT_AO_FAR` в `rt_on.wgsl` + запас).
const NEAR_FAR: f32 = 80.0;
/// Запас буфера шаров; не хватит — растёт вдвое.
const NEAR_START: usize = 256;

/// Умеет ли устройство трассировку.
pub fn supported(device: &wgpu::Device) -> bool {
    device.features().contains(FEATURES)
}

/// Код шейдера под возможности устройства: функции `rt_sun` и `rt_ao` (с лучами или заглушки).
pub fn shader(device: &wgpu::Device) -> &'static str {
    if supported(device) {
        include_str!("rt_on.wgsl")
    } else {
        include_str!("rt_off.wgsl")
    }
}

/// Привязки 10 и 11 группы `globals` (верхние структуры) и 12 (шары подвижных у камеры); 5–9 заняты SSR и светом.
pub fn layout_entries(device: &wgpu::Device) -> Vec<wgpu::BindGroupLayoutEntry> {
    if !supported(device) {
        return Vec::new();
    }
    (10..=11)
        .map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::AccelerationStructure,
            count: None,
        })
        .chain(std::iter::once(wgpu::BindGroupLayoutEntry {
            binding: 12,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }))
        .collect()
}

/// Нижняя структура модели: геометрия — свои буферы мест и индексов (с `BLAS_INPUT`), один на все меши.
struct Bottom {
    blas: wgpu::Blas,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    sizes: Vec<wgpu::BlasTriangleGeometrySizeDescriptor>,
    /// Первая вершина и первый индекс каждого меша.
    starts: Vec<(u32, u32)>,
    /// Шар вокруг геометрии в осях модели: середина и радиус.
    bound: (glam::Vec3, f32),
}

impl Bottom {
    /// Непрозрачные меши модели (`meshes` — номер меша `.gam` и вырезан ли его материал); `None` — таких нет.
    fn new(device: &wgpu::Device, model: &gam::Model, meshes: impl Iterator<Item = (usize, bool)>) -> Option<Bottom> {
        let (mut pos, mut idx, mut sizes, mut starts) = (Vec::<[f32; 3]>::new(), Vec::<u16>::new(), Vec::new(), Vec::new());
        for (source, cutout) in meshes {
            let Some(m) = model.meshes.get(source) else { continue };
            if cutout || m.indices.len() < 3 || m.vertices.is_empty() {
                continue;
            }
            let count = m.indices.len() / 3 * 3;
            starts.push((pos.len() as u32, idx.len() as u32));
            sizes.push(wgpu::BlasTriangleGeometrySizeDescriptor {
                vertex_format: wgpu::VertexFormat::Float32x3,
                vertex_count: m.vertices.len() as u32,
                index_format: Some(wgpu::IndexFormat::Uint16),
                index_count: Some(count as u32),
                flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
            });
            pos.extend(m.vertices.iter().map(|v| v.pos));
            idx.extend_from_slice(&m.indices[..count]);
        }
        if sizes.is_empty() {
            return None;
        }
        let (lo, hi) = pos.iter().fold((glam::Vec3::splat(f32::MAX), glam::Vec3::splat(f32::MIN)), |(lo, hi), p| {
            let p = glam::Vec3::from(*p);
            (lo.min(p), hi.max(p))
        });
        let bound = ((lo + hi) * 0.5, (hi - lo).length() * 0.5);
        // Буфер индексов — кратный 4 байтам.
        if idx.len() % 2 == 1 {
            idx.push(0);
        }
        let usage = wgpu::BufferUsages::BLAS_INPUT;
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("rt pos"), contents: bytemuck::cast_slice(&pos), usage });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("rt idx"), contents: bytemuck::cast_slice(&idx), usage });
        let blas = device.create_blas(
            &wgpu::CreateBlasDescriptor {
                label: Some("rt blas"),
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::Build,
            },
            wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: sizes.clone() },
        );
        Some(Bottom { blas, vertices, indices, sizes, starts, bound })
    }

    fn entry(&self) -> wgpu::BlasBuildEntry<'_> {
        let geometry = self
            .sizes
            .iter()
            .zip(&self.starts)
            .map(|(size, &(first_vertex, first_index))| wgpu::BlasTriangleGeometry {
                size,
                vertex_buffer: &self.vertices,
                first_vertex,
                vertex_stride: 12,
                index_buffer: Some(&self.indices),
                first_index: Some(first_index),
                transform_buffer: None,
                transform_buffer_offset: None,
            })
            .collect();
        wgpu::BlasBuildEntry { blas: &self.blas, geometry: wgpu::BlasGeometries::TriangleGeometries(geometry) }
    }
}

/// Матрица экземпляра — 3×4 по строкам; вырожденная (масштаб 0 — скрытая модель) — `None`.
fn transform(m: &Mat4) -> Option<[f32; 12]> {
    let c = m.to_cols_array();
    let scale = m.x_axis.truncate().length_squared().max(m.y_axis.truncate().length_squared()).max(m.z_axis.truncate().length_squared());
    (scale > 1e-12 && c.iter().all(|x| x.is_finite())).then(|| [c[0], c[4], c[8], c[12], c[1], c[5], c[9], c[13], c[2], c[6], c[10], c[14]])
}

/// Статическая модель: нижняя структура, маска и первое место в верхней структуре статики.
struct StaticModel {
    bottom: Option<usize>,
    mask: u8,
    first: usize,
}

pub struct Rt {
    bottoms: Vec<Bottom>,
    /// Ещё не построенные нижние структуры.
    unbuilt: Vec<usize>,
    statics: Vec<StaticModel>,
    /// Места экземпляров статики (по моделям подряд), пока не собрана верхняя структура (`finish`).
    static_instances: Vec<Option<wgpu::TlasInstance>>,
    static_tlas: Option<wgpu::TlasPackage>,
    static_dirty: bool,
    dynamic_tlas: wgpu::TlasPackage,
    /// Нижняя структура подвижной модели по её ключу (`None` — у модели нечего трассировать).
    dynamic_bottoms: HashMap<super::ModelKey, Option<usize>>,
    /// Шары подвижных у камеры (`vec4`: середина и радиус; в первом `x` — их число): AO лучами к подвижным шейдер
    /// пускает, только если точка рядом с одним из них, — иначе каждый пиксель земли платил бы за 8 лучей впустую.
    near: wgpu::Buffer,
    near_list: Vec<[f32; 4]>,
    /// Верхние структуры пересоздались — привязку `globals` надо собрать заново.
    pub rebind: bool,
}

impl Rt {
    pub fn new(device: &wgpu::Device) -> Rt {
        Rt {
            bottoms: Vec::new(),
            unbuilt: Vec::new(),
            statics: Vec::new(),
            static_instances: Vec::new(),
            static_tlas: None,
            static_dirty: true,
            dynamic_tlas: tlas(device, DYNAMIC_START),
            dynamic_bottoms: HashMap::new(),
            near: near_buffer(device, NEAR_START),
            near_list: Vec::new(),
            rebind: false,
        }
    }

    fn add_bottom(&mut self, bottom: Option<Bottom>) -> Option<usize> {
        let b = bottom?;
        self.bottoms.push(b);
        self.unbuilt.push(self.bottoms.len() - 1);
        Some(self.bottoms.len() - 1)
    }

    /// Статическая модель (по порядку `Renderer::models`) с экземплярами в порядке её буфера экземпляров.
    pub fn add_static(&mut self, device: &wgpu::Device, model: &gam::Model, meshes: impl Iterator<Item = (usize, bool)>, casts_shadow: bool, instances: &[[f32; 16]]) {
        let bottom = Bottom::new(device, model, meshes);
        let bottom = self.add_bottom(bottom);
        let mask = MASK_AO | if casts_shadow { MASK_SHADOW } else { 0 };
        let first = self.static_instances.len();
        for m in instances {
            let inst = bottom.and_then(|b| transform(&Mat4::from_cols_array(m)).map(|t| wgpu::TlasInstance::new(&self.bottoms[b].blas, t, 0, mask)));
            self.static_instances.push(inst);
        }
        self.statics.push(StaticModel { bottom, mask, first });
    }

    /// Экземпляр статики сдвинут (`set_placement`).
    pub fn move_static(&mut self, model: usize, instance: usize, m: &Mat4) {
        let Some(s) = self.statics.get(model) else { return };
        let Some(b) = s.bottom else { return };
        let inst = transform(m).map(|t| wgpu::TlasInstance::new(&self.bottoms[b].blas, t, 0, s.mask));
        let slot = s.first + instance;
        match &mut self.static_tlas {
            Some(p) => {
                if let Some(x) = p.get_mut_single(slot) {
                    *x = inst;
                }
            }
            None => {
                if let Some(x) = self.static_instances.get_mut(slot) {
                    *x = inst;
                }
            }
        }
        self.static_dirty = true;
    }

    /// Нижняя структура подвижной модели заводится при первом показе.
    pub fn dynamic_bottom(&mut self, device: &wgpu::Device, key: &super::ModelKey, model: &gam::Model, meshes: impl Iterator<Item = (usize, bool)>) -> Option<usize> {
        if let Some(b) = self.dynamic_bottoms.get(key) {
            return *b;
        }
        let bottom = Bottom::new(device, model, meshes);
        let b = self.add_bottom(bottom);
        self.dynamic_bottoms.insert(key.clone(), b);
        b
    }

    /// Статика загружена: построить её и пустую структуру подвижных (привязке нужны построенные).
    pub fn finish(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let mut instances = std::mem::take(&mut self.static_instances);
        if instances.is_empty() {
            instances.push(None);
        }
        self.static_tlas = Some(wgpu::TlasPackage::new_with_instances(raw_tlas(device, instances.len() as u32), instances));
        self.static_dirty = true;
        let mut encoder = device.create_command_encoder(&Default::default());
        self.build(device, queue, &mut encoder, &[], glam::Vec3::ZERO);
        queue.submit([encoder.finish()]);
    }

    /// Построить на кадр: новые нижние структуры, статику (если сдвигали), подвижные (`(нижняя, матрица, тень)`) и
    /// шары подвижных у камеры `eye`.
    pub fn build(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, dynamics: &[(usize, Mat4, bool)], eye: glam::Vec3) {
        self.near_list.clear();
        self.near_list.push([0.0; 4]);
        for (b, m, _) in dynamics {
            let (c, r) = self.bottoms[*b].bound;
            let scale = m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
            let c = m.transform_point3(c);
            let r = r * scale;
            if scale > 1e-6 && c.is_finite() && c.distance(eye) < NEAR_FAR + r {
                self.near_list.push([c.x, c.y, c.z, r]);
            }
        }
        self.near_list[0][0] = (self.near_list.len() - 1) as f32;
        if self.near_list.len() * 16 > self.near.size() as usize {
            self.near = near_buffer(device, self.near_list.len().next_power_of_two());
            self.rebind = true;
        }
        queue.write_buffer(&self.near, 0, bytemuck::cast_slice(&self.near_list));
        if dynamics.len() > self.dynamic_tlas.get().len() {
            self.dynamic_tlas = tlas(device, (dynamics.len() as u32).next_power_of_two());
            self.rebind = true;
        }
        let max = self.dynamic_tlas.get().len();
        for i in 0..max {
            let inst = dynamics.get(i).and_then(|(b, m, shadow)| {
                transform(m).map(|t| wgpu::TlasInstance::new(&self.bottoms[*b].blas, t, 0, MASK_AO | if *shadow { MASK_SHADOW } else { 0 }))
            });
            *self.dynamic_tlas.get_mut_single(i).expect("место подвижной") = inst;
        }
        let entries: Vec<_> = self.unbuilt.drain(..).map(|b| self.bottoms[b].entry()).collect();
        let mut tops = vec![&self.dynamic_tlas];
        if std::mem::take(&mut self.static_dirty) {
            tops.push(self.static_tlas.as_ref().expect("статика"));
        }
        encoder.build_acceleration_structures(entries.iter(), tops);
    }

    /// Записи привязок 10 (статика), 11 (подвижные) и 12 (шары) группы `globals`; до `finish` — нет.
    pub fn bind_entries(&self) -> Vec<wgpu::BindGroupEntry<'_>> {
        let Some(st) = &self.static_tlas else { return Vec::new() };
        vec![
            wgpu::BindGroupEntry { binding: 10, resource: st.as_binding() },
            wgpu::BindGroupEntry { binding: 11, resource: self.dynamic_tlas.as_binding() },
            wgpu::BindGroupEntry { binding: 12, resource: self.near.as_entire_binding() },
        ]
    }
}

fn near_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some("rt near"), size: (count * 16) as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

fn raw_tlas(device: &wgpu::Device, max_instances: u32) -> wgpu::Tlas {
    device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("rt tlas"),
        max_instances,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    })
}

fn tlas(device: &wgpu::Device, max_instances: u32) -> wgpu::TlasPackage {
    wgpu::TlasPackage::new(raw_tlas(device, max_instances))
}
