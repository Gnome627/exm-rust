//! Трассировка отражений (№209, решение пользователя 10.11.2026): флажок «Трассировка отражений» под «Отражениями».
//! У оригинала нет. Аппаратные лучи wgpu 24 (`EXPERIMENTAL_RAY_QUERY`; на 10.11.2026 — только Vulkan, у DX12 wgpu их
//! ещё не даёт): шейдер моделей пускает луч отражения по ускоряющей структуре сцены (`raytrace.wgsl`).
//!
//! Устройство:
//! - BLAS — на модель (её меши — геометрии), из тех же буферов вершин и индексов, что рисует кадр (у устройства с
//!   лучами они с `BLAS_INPUT | STORAGE`, `vertex_buffer`/`index_buffer`). Модели с теми же буферами делят BLAS: все
//!   Sml301 карты — один. Собираются по мере надобности, не больше `BUILD_TRIS` треугольников за кадр.
//! - Свойства треугольников для точки попадания (нормаль грани, цвет текстуры у середины) считает один раз
//!   вычислительный шейдер (`raytrace_attrs.wgsl`) в общий буфер `tris`; запись меша (`records`) — где его треугольники
//!   и какой он (растение, земля). У материалов с альфа-тестом сохраняются UV и текстура для проверки попаданий.
//! - TLAS — каждый кадр из экземпляров ближе дальности луча к камере: статика по своим копиям матриц, подвижные (машины,
//!   ящики, обломки) — по `dynamic_world`, земля и обрывы. Трава, вода, частицы и дороги (лежат на земле) в лучи не идут.
//! - Привязки группы 0 (`entries`) у устройства с лучами есть всегда (пустой TLAS собран при создании); вариант
//!   шейдера моделей с лучами (`model_source`) — только при включённой опции, обычный кадр их не платит.
use super::*;

/// Возможности устройства, нужные лучам.
pub const FEATURES: wgpu::Features = wgpu::Features::EXPERIMENTAL_RAY_QUERY.union(wgpu::Features::EXPERIMENTAL_RAY_TRACING_ACCELERATION_STRUCTURE);

/// Треугольников новых BLAS за кадр: первый кадр с опцией не должен стоить секунды.
const BUILD_TRIS: u32 = 400_000;
/// Свойств треугольников всего (8 байт на треугольник; предел привязки хранилища — 128 МБ). Кончились — всё заново.
const MAX_TRIS: u32 = 12_000_000;
/// BLAS, не нужный столько кадров подряд (машина уехала, модель сменилась), отпускается.
const EVICT_FRAMES: u64 = 600;
/// Список статики рядом пересчитывается, когда камера ушла дальше этого, м, или раз в `STATIC_FRAMES` кадров
/// (сдвинутые расстановки — ломаемые объекты): обход копий матриц всей статики стоил 0,2–0,3 мс каждый кадр.
const STATIC_MOVE: f32 = 8.0;
const STATIC_FRAMES: u64 = 30;
/// Вершина модели (`gam::Vertex`) — в f32, и где в ней uv.
const MODEL_STRIDE: u32 = (std::mem::size_of::<gam::Vertex>() / 4) as u32;
const MODEL_UV: u32 = 6;
const NO_UV: u32 = u32::MAX;
/// Мип выборки цвета треугольника: средний цвет места, а не одна точка текстуры.
const COLOR_LOD: f32 = 3.0;
/// Вид меша в записи (`raytrace.wgsl`, `RT_*`).
const PLANT: u32 = 1;
const TERRAIN: u32 = 2;
const CUTOUT: u32 = 4;
const CLAMP_UV: u32 = 8;
/// Размер стороны копии текстуры для альфа-теста (`RT_CUTOUT_SIZE`), плюс рамка для билинейной выборки.
const CUTOUT_SIZE: u32 = 256;
const CUTOUT_TILE: u32 = CUTOUT_SIZE + 2;
const CUTOUT_TEXTURE_BYTES: u64 = CUTOUT_TILE as u64 * CUTOUT_TILE as u64 * 4;
const CUTOUT_UV_BYTES: u64 = 24;

pub fn supported(device: &wgpu::Device) -> bool {
    device.features().contains(FEATURES)
}

/// Буферы вершин и индексов мешей у устройства с лучами — ещё и вход BLAS и хранилище для `raytrace_attrs.wgsl`.
pub fn mesh_usage(device: &wgpu::Device) -> wgpu::BufferUsages {
    if supported(device) {
        wgpu::BufferUsages::BLAS_INPUT | wgpu::BufferUsages::STORAGE
    } else {
        wgpu::BufferUsages::empty()
    }
}

/// Привязки группы 0 у устройства с лучами.
pub fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 7] {
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    };
    [
        wgpu::BindGroupLayoutEntry { binding: 15, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::AccelerationStructure, count: None },
        storage(16),
        storage(17),
        wgpu::BindGroupLayoutEntry {
            binding: 18,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Uint, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 19,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false },
            count: None,
        },
        storage(25),
        storage(26),
    ]
}

pub fn model_source(mut source: String, reflections: bool) -> String {
    if reflections {
        source = source.replace("// @RT_REFLECT", "env = rt_reflect(in.world, r, vn);");
        source.insert_str(0, "\n");
        source.insert_str(0, crate::render::wgsl::RAYTRACE);
    }
    source
}

/// Меш для BLAS: буферы, сколько вершин и индексов, шаг вершины, где uv, текстура цвета и вид.
struct Part<'a> {
    vertices: &'a wgpu::Buffer,
    indices: &'a wgpu::Buffer,
    index32: bool,
    index_count: u32,
    stride: u32,
    uv: u32,
    texture: &'a wgpu::TextureView,
    /// Карта деталей шейдера Skinned: краска диффуза видна по её альфе (`model.wgsl`, `extra.y`).
    detail: Option<&'a wgpu::TextureView>,
    clamp: bool,
    cutout: bool,
    kind: u32,
}

/// Готовая модель: BLAS, первая её запись и кадр последнего использования.
struct Entry {
    blas: wgpu::Blas,
    base: u32,
    used: u64,
}

/// Ключ модели: буферы индексов мешей и текстуры, из которых запечён цвет треугольников (№229: смена скина даёт
/// новые текстуры при тех же индексах — без них в ключе отражение держало прежнюю краску).
type Key = (Vec<wgpu::Buffer>, Vec<wgpu::TextureView>);

pub struct RayTrace {
    /// Модели по буферам индексов мешей: они у модели постоянны, а вершины анимированных и мятых подвижных пишутся
    /// новыми буферами (№73) — по вершинам BLAS собирался бы каждый кадр. Форма — та, что была при сборке.
    entries: HashMap<Key, Entry>,
    tlas: wgpu::Tlas,
    /// Экземпляры TLAS — сырыми записями Vulkan (`VkAccelerationStructureInstanceKHR`, 64 байта, как
    /// `tlas_instance_to_bytes` wgpu-hal): безопасный `TlasPackage` проверяет каждый экземпляр, это ~0,2 мс на тысячу.
    instance_buffer: wgpu::Buffer,
    raw: Vec<u8>,
    capacity: u32,
    /// Статика рядом: номер модели и матрицы её экземпляров; где и в каком кадре собрана.
    statics: Vec<(usize, Vec<[f32; 12]>)>,
    statics_at: Option<(Vec3, u64, f32)>,
    records: wgpu::Buffer,
    records_cpu: Vec<[u32; 4]>,
    records_uploaded: usize,
    tris: wgpu::Buffer,
    tris_capacity: u32,
    tris_used: u32,
    attrs: wgpu::ComputePipeline,
    attrs_layout: wgpu::BindGroupLayout,
    repeat: wgpu::Sampler,
    clamp: wgpu::Sampler,
    cutout_uvs: wgpu::Buffer,
    cutout_uvs_used: u32,
    cutout_texels: wgpu::Buffer,
    cutout_textures: HashMap<(wgpu::TextureView, bool), u32>,
    copy_cutout: wgpu::ComputePipeline,
    /// Тайлы земли: индекс клеток и массив (`Renderer::terrain_views`).
    tiles: [wgpu::TextureView; 2],
    frame: u64,
    /// Ещё не все нужные модели собраны (кадр без части отражений): снимок `--shot` дорисовывает.
    pub pending: bool,
    /// Экземпляров в TLAS и собранных моделей — для стенда.
    pub instances: usize,
}

impl RayTrace {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, tiles: [wgpu::TextureView; 2]) -> Self {
        let capacity = 16_384;
        let tris_capacity = 1 << 20;
        let storage = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("свойства треугольников для лучей"),
            source: wgpu::ShaderSource::Wgsl(crate::render::wgsl::RAYTRACE_ATTRS.into()),
        });
        let read = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let attrs_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("свойства треугольников"),
            entries: &[
                read(0, true),
                read(1, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                read(4, false),
                read(5, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
            ],
        });
        let attrs = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("свойства треугольников для лучей"),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&attrs_layout], push_constant_ranges: &[] })),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let copy_cutout = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("текстуры альфа-теста для лучей"),
            layout: None,
            module: &module,
            entry_point: Some("copy_cutout"),
            compilation_options: Default::default(),
            cache: None,
        });
        let filtering = |mode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        };
        let tlas = new_tlas(device, capacity);
        let instance_buffer = instance_buffer(device, capacity);
        // Пустой TLAS собирается сразу: привязка требует собранного.
        let mut encoder = device.create_command_encoder(&Default::default());
        // SAFETY: экземпляров ноль — буфер не читается.
        unsafe {
            encoder.build_acceleration_structures_unsafe_tlas(std::iter::empty(), std::iter::once(&wgpu::TlasBuildEntry { tlas: &tlas, instance_buffer: &instance_buffer, instance_count: 0 }));
        }
        queue.submit(Some(encoder.finish()));
        RayTrace {
            entries: HashMap::new(),
            tlas,
            instance_buffer,
            raw: Vec::new(),
            capacity,
            statics: Vec::new(),
            statics_at: None,
            records: storage("записи мешей для лучей", 16 * 4096),
            records_cpu: Vec::new(),
            records_uploaded: 0,
            tris: storage("треугольники для лучей", tris_capacity as u64 * 8),
            tris_capacity,
            tris_used: 0,
            attrs,
            attrs_layout,
            repeat: filtering(wgpu::AddressMode::Repeat),
            clamp: filtering(wgpu::AddressMode::ClampToEdge),
            cutout_uvs: storage("UV альфа-теста для лучей", CUTOUT_UV_BYTES * 4096),
            cutout_uvs_used: 0,
            cutout_texels: storage("текстуры альфа-теста для лучей", CUTOUT_TEXTURE_BYTES),
            cutout_textures: HashMap::new(),
            copy_cutout,
            tiles,
            frame: 0,
            pending: false,
            instances: 0,
        }
    }

    pub fn entries(&self) -> [wgpu::BindGroupEntry<'_>; 7] {
        [
            wgpu::BindGroupEntry { binding: 15, resource: wgpu::BindingResource::AccelerationStructure(&self.tlas) },
            wgpu::BindGroupEntry { binding: 16, resource: self.records.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 17, resource: self.tris.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 18, resource: wgpu::BindingResource::TextureView(&self.tiles[0]) },
            wgpu::BindGroupEntry { binding: 19, resource: wgpu::BindingResource::TextureView(&self.tiles[1]) },
            wgpu::BindGroupEntry { binding: 25, resource: self.cutout_uvs.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 26, resource: self.cutout_texels.as_entire_binding() },
        ]
    }

    /// Ускоряющая структура кадра: экземпляры ближе `radius` к `eye`, недостающие BLAS (сколько влезет в кадр).
    /// `true` — сменились буферы привязок: группу 0 собрать заново.
    pub fn update(&mut self, r: &Renderer, encoder: &mut wgpu::CommandEncoder, eye: Vec3, radius: f32) -> bool {
        self.frame += 1;
        let frame = self.frame;
        let t0 = std::time::Instant::now();
        let mut rebind = false;
        let mut budget = BUILD_TRIS;
        let mut builds: Vec<(usize, Vec<Part<'_>>)> = Vec::new();
        // Сначала — какие модели нужны и чьих BLAS нет. Экземпляр — номер ключа модели и матрица.
        let near = |c: Vec3, rad: f32| c.distance(eye) <= radius + rad;
        let mut key_of: HashMap<Key, usize> = HashMap::new();
        let mut resolved = Vec::new();
        let mut instances: Vec<(usize, [f32; 12])> = Vec::new();
        let mut parts_of: Vec<(usize, Vec<Part<'_>>)> = Vec::new();
        fn model_parts(m: &ModelGpu) -> Vec<Part<'_>> {
            m.meshes
                .iter()
                .map(|mesh| {
                    let mat = &m.materials[mesh.material];
                    Part {
                        vertices: &mesh.vertices,
                        indices: &mesh.indices,
                        index32: false,
                        index_count: mesh.index_count,
                        stride: MODEL_STRIDE,
                        uv: MODEL_UV,
                        texture: &mat.bind_group.views[0],
                        detail: mat.skinned.then_some(&mat.bind_group.views[1]),
                        clamp: mat.bind_group.clamp,
                        cutout: mat.cutout,
                        kind: if mat.sway { PLANT } else { 0 },
                    }
                })
                .collect()
        }
        // Номер ключа и нужна ли ему сборка (новый в кадре и без готового BLAS).
        let mut intern = |key: Key, entries: &mut HashMap<Key, Entry>| -> (usize, bool) {
            let i = key_of.len();
            match key_of.entry(key) {
                std::collections::hash_map::Entry::Occupied(entry) => (*entry.get(), false),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let ready = entries.get_mut(entry.key()).map(|e| {
                        e.used = frame;
                        (e.blas.handle().unwrap_or(0), e.base)
                    });
                    resolved.push(ready);
                    entry.insert(i);
                    (i, ready.is_none())
                }
            }
        };
        let model_key = |m: &ModelGpu| -> Key {
            let mut textures = Vec::new();
            for mesh in &m.meshes {
                let mat = &m.materials[mesh.material];
                textures.push(mat.bind_group.views[0].clone());
                if mat.skinned {
                    textures.push(mat.bind_group.views[1].clone());
                }
            }
            (m.meshes.iter().map(|mesh| mesh.indices.clone()).collect(), textures)
        };
        // Статика — с запасом `STATIC_MOVE` к дальности, чтобы за время до пересчёта ничего не выпало.
        if self.statics_at.is_none_or(|(at, frame, cached_radius)| {
            cached_radius != radius || at.distance(eye) > STATIC_MOVE || self.frame - frame >= STATIC_FRAMES
        }) {
            let reach = radius + STATIC_MOVE;
            let near_static = |c: Vec3, rad: f32| c.distance(eye) <= reach + rad;
            self.statics.clear();
            for (i, m) in r.models.iter().enumerate() {
                if m.instance_count == 0 || m.meshes.is_empty() {
                    continue;
                }
                let chunks: Vec<std::ops::Range<u32>> = if m.chunks.is_empty() {
                    vec![0..m.cpu.len() as u32]
                } else {
                    m.chunks.iter().filter(|c| near_static(c.center, c.radius + m.radius)).map(|c| c.range.clone()).collect()
                };
                let mut list = Vec::new();
                for range in chunks {
                    for a in m.cpu.get(range.start as usize..(range.end as usize).min(m.cpu.len())).into_iter().flatten() {
                        if near_static(Vec3::new(a[12], a[13], a[14]), m.radius) && a[0] * a[0] + a[1] * a[1] + a[2] * a[2] >= 1e-8 {
                            list.push(row_major(a));
                        }
                    }
                }
                if !list.is_empty() {
                    self.statics.push((i, list));
                }
            }
            self.statics_at = Some((eye, self.frame, radius));
        }
        for (i, list) in &self.statics {
            let Some(m) = r.models.get(*i) else { continue };
            let (k, build) = intern(model_key(m), &mut self.entries);
            if build {
                parts_of.push((k, model_parts(m)));
            }
            instances.extend(list.iter().map(|t| (k, *t)));
        }
        for (h, m) in r.dynamic.iter().enumerate() {
            if m.instance_count == 0 || m.meshes.is_empty() {
                continue;
            }
            let Some(world) = r.dynamic_world.get(h) else { continue };
            if !near(world.w_axis.truncate(), m.radius) {
                continue;
            }
            let a = world.to_cols_array();
            if a[0] * a[0] + a[1] * a[1] + a[2] * a[2] < 1e-8 {
                continue;
            }
            let (k, build) = intern(model_key(m), &mut self.entries);
            if build {
                parts_of.push((k, model_parts(m)));
            }
            instances.push((k, row_major(&a)));
        }
        let identity = row_major(&Mat4::IDENTITY.to_cols_array());
        for batch in &r.cliffs {
            let parts = || {
                vec![Part {
                    vertices: &batch.vertices,
                    indices: &batch.indices,
                    index32: false,
                    index_count: batch.index_count,
                    stride: MODEL_STRIDE,
                    uv: MODEL_UV,
                    texture: &batch.bind_group.views[0],
                    detail: None,
                    clamp: batch.bind_group.clamp,
                    cutout: false,
                    kind: 0,
                }]
            };
            let (k, build) = intern((vec![batch.indices.clone()], vec![batch.bind_group.views[0].clone()]), &mut self.entries);
            if build {
                parts_of.push((k, parts()));
            }
            instances.push((k, identity));
        }
        let terrain = || {
            vec![Part {
                vertices: &r.terrain_vertices,
                indices: &r.terrain_indices,
                index32: true,
                index_count: (r.terrain_indices.size() / 4) as u32,
                stride: 3,
                uv: NO_UV,
                texture: &r.textures.white,
                detail: None,
                clamp: true,
                cutout: false,
                kind: TERRAIN,
            }]
        };
        let (terrain_key, build) = intern((vec![r.terrain_indices.clone()], Vec::new()), &mut self.entries);
        if build {
            parts_of.push((terrain_key, terrain()));
        }
        instances.push((terrain_key, identity));
        drop(intern);
        // Недостающие — по порядку, пока влезают в кадр; землю — первой (она больше всех и видна всегда).
        let mut todo = parts_of;
        todo.sort_by_key(|(_, parts)| std::cmp::Reverse(parts.iter().any(|p| p.kind == TERRAIN)));
        self.pending = false;
        for (key, parts) in todo {
            let tris: u32 = parts.iter().map(|p| p.index_count / 3).sum();
            if tris > budget && budget < BUILD_TRIS {
                self.pending = true;
                continue;
            }
            budget = budget.saturating_sub(tris);
            if std::env::var("EXM_DEBUG_RT").is_ok() && self.frame > 30 {
                println!("лучи: кадр {} новая модель: мешей {}, треугольников {tris}, вид {}", self.frame, parts.len(), parts[0].kind);
            }
            builds.push((key, parts));
        }
        // Место под свойства новых треугольников: кончилось — всё заново (старые места не освобождаются).
        let new_tris: u32 = builds.iter().flat_map(|(_, p)| p.iter()).map(|p| p.index_count / 3).sum();
        if self.tris_used + new_tris > MAX_TRIS {
            self.entries.clear();
            self.records_cpu.clear();
            self.records_uploaded = 0;
            self.tris_used = 0;
            self.cutout_uvs_used = 0;
            self.cutout_textures.clear();
            self.pending = true;
            return false;
        }
        if self.tris_used + new_tris > self.tris_capacity {
            let mut cap = self.tris_capacity;
            while self.tris_used + new_tris > cap {
                cap *= 2;
            }
            let bigger = r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("треугольники для лучей"),
                size: cap as u64 * 8,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            encoder.copy_buffer_to_buffer(&self.tris, 0, &bigger, 0, self.tris_used as u64 * 8);
            (self.tris, self.tris_capacity) = (bigger, cap);
            rebind = true;
        }
        // Свойства треугольников и BLAS новых моделей.
        let max_uvs = r.device.limits().max_storage_buffer_binding_size as u64 / CUTOUT_UV_BYTES;
        let new_uvs: u64 = builds.iter().flat_map(|(_, parts)| parts).filter(|p| p.cutout).map(|p| (p.index_count / 3) as u64).sum();
        let needed_uvs = (self.cutout_uvs_used as u64 + new_uvs).min(max_uvs);
        if needed_uvs * CUTOUT_UV_BYTES > self.cutout_uvs.size() {
            let bigger = r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("UV альфа-теста для лучей"),
                size: needed_uvs.next_power_of_two().min(max_uvs) * CUTOUT_UV_BYTES,
                usage: self.cutout_uvs.usage(),
                mapped_at_creation: false,
            });
            if self.cutout_uvs_used > 0 {
                encoder.copy_buffer_to_buffer(&self.cutout_uvs, 0, &bigger, 0, self.cutout_uvs_used as u64 * CUTOUT_UV_BYTES);
            }
            self.cutout_uvs = bigger;
            rebind = true;
        }
        let mut blas_jobs: Vec<(usize, wgpu::Blas, Vec<wgpu::BlasTriangleGeometrySizeDescriptor>, u32)> = Vec::new();
        let mut keep_parts: Vec<Vec<Part<'_>>> = Vec::new();
        for (key, parts) in builds {
            let base = self.records_cpu.len() as u32;
            let mut sizes = Vec::with_capacity(parts.len());
            for p in &parts {
                let count = p.index_count / 3;
                let mut uv_base = NO_UV;
                let mut tile = 0;
                let mut kind = p.kind;
                if p.cutout {
                    kind |= CUTOUT;
                    if p.clamp {
                        kind |= CLAMP_UV;
                    }
                    if (self.cutout_uvs_used as u64 + count as u64) <= max_uvs {
                        if let Some(index) = self.cutout_texture(r, encoder, p, &mut rebind) {
                            tile = index;
                            uv_base = self.cutout_uvs_used;
                            self.cutout_uvs_used += count;
                        }
                    }
                }
                self.records_cpu.push([self.tris_used, kind, uv_base, tile]);
                self.attributes(r, encoder, p, count, uv_base);
                self.tris_used += count;
                let vertex_count = (p.vertices.size() / (p.stride as u64 * 4)) as u32;
                sizes.push(wgpu::BlasTriangleGeometrySizeDescriptor {
                    vertex_format: wgpu::VertexFormat::Float32x3,
                    vertex_count,
                    index_format: Some(if p.index32 { wgpu::IndexFormat::Uint32 } else { wgpu::IndexFormat::Uint16 }),
                    index_count: Some(count * 3),
                    flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
                });
            }
            let blas = r.device.create_blas(
                &wgpu::CreateBlasDescriptor { label: Some("модель для лучей"), flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE, update_mode: wgpu::AccelerationStructureUpdateMode::Build },
                wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: sizes.clone() },
            );
            blas_jobs.push((key, blas, sizes, base));
            keep_parts.push(parts);
        }
        if self.records_cpu.len() > self.records_uploaded {
            let need = (self.records_cpu.len() * 16) as u64;
            if need > self.records.size() {
                let size = need.next_power_of_two();
                self.records = r.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("записи мешей для лучей"),
                    size,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                self.records_uploaded = 0;
                rebind = true;
            }
            let from = self.records_uploaded;
            r.queue.write_buffer(&self.records, from as u64 * 16, bytemuck::cast_slice(&self.records_cpu[from..]));
            self.records_uploaded = self.records_cpu.len();
        }
        // Экземпляры кадра: только модели с готовым BLAS (новые этого кадра — тоже, они собираются тем же вызовом).
        for (k, blas, _, base) in &blas_jobs {
            resolved[*k] = Some((blas.handle().unwrap_or(0), *base));
        }
        let count = instances.len();
        if count > self.capacity as usize {
            while count > self.capacity as usize {
                self.capacity *= 2;
            }
            self.tlas = new_tlas(&r.device, self.capacity);
            self.instance_buffer = instance_buffer(&r.device, self.capacity);
            rebind = true;
        }
        let t1 = std::time::Instant::now();
        self.raw.clear();
        for (k, transform) in &instances {
            let Some((address, base)) = resolved[*k].filter(|(a, _)| *a != 0) else { continue };
            self.raw.extend_from_slice(bytemuck::cast_slice(transform));
            self.raw.extend_from_slice(&((base & 0x00FF_FFFF) | 0xFF00_0000).to_le_bytes());
            self.raw.extend_from_slice(&0u32.to_le_bytes());
            self.raw.extend_from_slice(&address.to_le_bytes());
        }
        let n = self.raw.len() / 64;
        if n > 0 {
            r.queue.write_buffer(&self.instance_buffer, 0, &self.raw);
        }
        self.instances = n;
        let t2 = std::time::Instant::now();
        {
            let entries: Vec<wgpu::BlasBuildEntry<'_>> = blas_jobs
                .iter()
                .zip(&keep_parts)
                .map(|((_, blas, sizes, _), parts)| wgpu::BlasBuildEntry {
                    blas,
                    geometry: wgpu::BlasGeometries::TriangleGeometries(
                        parts
                            .iter()
                            .zip(sizes)
                            .map(|(p, size)| wgpu::BlasTriangleGeometry {
                                size,
                                vertex_buffer: p.vertices,
                                first_vertex: 0,
                                vertex_stride: p.stride as u64 * 4,
                                index_buffer: Some(p.indices),
                                first_index: Some(0),
                                transform_buffer: None,
                                transform_buffer_offset: None,
                            })
                            .collect(),
                    ),
                })
                .collect();
            // SAFETY: записи — по раскладке Vulkan wgpu-hal; каждый BLAS в них собран раньше или здесь же и жив (лежит в
            // `entries`, отпускается только через `EVICT_FRAMES` кадров без нужды — GPU прошлых кадров его уже не читает).
            unsafe {
                encoder.build_acceleration_structures_unsafe_tlas(entries.iter(), std::iter::once(&wgpu::TlasBuildEntry { tlas: &self.tlas, instance_buffer: &self.instance_buffer, instance_count: n as u32 }));
            }
        }
        if std::env::var("EXM_DEBUG_RT").is_ok() && self.frame % 120 == 0 {
            println!("лучи: экземпляров {n}, моделей {}, rebind {rebind}, сбор {:.3} мс, TLAS {:.3} мс, сборка {:.3} мс", self.entries.len(), (t1 - t0).as_secs_f64() * 1e3, (t2 - t1).as_secs_f64() * 1e3, t2.elapsed().as_secs_f64() * 1e3);
        }
        if !blas_jobs.is_empty() {
            let mut built: Vec<_> = std::iter::repeat_with(|| None).take(key_of.len()).collect();
            for (i, blas, _, base) in blas_jobs {
                built[i] = Some(Entry { blas, base, used: frame });
            }
            for (key, i) in key_of {
                if let Some(entry) = built[i].take() {
                    self.entries.insert(key, entry);
                }
            }
        }
        // Давно не нужные отпускаются (их места в `tris` — нет: до переполнения).
        if self.frame % 120 == 0 {
            self.entries.retain(|_, e| frame - e.used < EVICT_FRAMES);
        }
        rebind
    }

    fn cutout_texture(&mut self, r: &Renderer, encoder: &mut wgpu::CommandEncoder, p: &Part<'_>, rebind: &mut bool) -> Option<u32> {
        let key = (p.texture.clone(), p.clamp);
        if let Some(&index) = self.cutout_textures.get(&key) {
            return Some(index);
        }
        let index = self.cutout_textures.len() as u64;
        let max = r.device.limits().max_storage_buffer_binding_size as u64 / CUTOUT_TEXTURE_BYTES;
        if index >= max {
            // Для оставшихся мешей альфа и цвет берутся из запечённой записи треугольника.
            return None;
        }
        let bytes_used = index * CUTOUT_TEXTURE_BYTES;
        if bytes_used >= self.cutout_texels.size() {
            let bigger = r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("текстуры альфа-теста для лучей"),
                size: (index + 1).next_power_of_two().min(max) * CUTOUT_TEXTURE_BYTES,
                usage: self.cutout_texels.usage(),
                mapped_at_creation: false,
            });
            encoder.copy_buffer_to_buffer(&self.cutout_texels, 0, &bigger, 0, bytes_used);
            self.cutout_texels = bigger;
            *rebind = true;
        }
        let index = index as u32;
        let params = [index, 0, 0, 0, 0, 0, (CUTOUT_SIZE as f32).to_bits(), 0];
        let uniform = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&params), usage: wgpu::BufferUsages::UNIFORM });
        let bind = r.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.copy_cutout.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(p.texture) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(if p.clamp { &self.clamp } else { &self.repeat }) },
                wgpu::BindGroupEntry { binding: 6, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: self.cutout_texels.as_entire_binding() },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("текстура альфа-теста для лучей"), timestamp_writes: None });
        pass.set_pipeline(&self.copy_cutout);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(CUTOUT_TILE.div_ceil(8), CUTOUT_TILE.div_ceil(8), 1);
        self.cutout_textures.insert(key, index);
        Some(index)
    }

    /// Свойства треугольников меша и UV для альфа-теста.
    fn attributes(&self, r: &Renderer, encoder: &mut wgpu::CommandEncoder, p: &Part<'_>, count: u32, uv_base: u32) {
        if count == 0 {
            return;
        }
        let params: [u32; 8] = [count, p.stride, p.uv, self.tris_used, p.index32 as u32, uv_base, COLOR_LOD.to_bits(), p.detail.is_some() as u32];
        let uniform = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&params), usage: wgpu::BufferUsages::UNIFORM });
        let bind = r.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.attrs_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: p.vertices.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: p.indices.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(p.texture) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(if p.clamp { &self.clamp } else { &self.repeat }) },
                wgpu::BindGroupEntry { binding: 4, resource: self.tris.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: self.cutout_uvs.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(p.detail.unwrap_or(&r.textures.white)) },
            ],
        });
        let groups = count.div_ceil(64);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("свойства треугольников"), timestamp_writes: None });
        pass.set_pipeline(&self.attrs);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(groups.min(65_535), groups.div_ceil(65_535), 1);
    }
}

fn instance_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("экземпляры сцены для лучей"),
        size: capacity as u64 * 64,
        usage: wgpu::BufferUsages::TLAS_INPUT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn new_tlas(device: &wgpu::Device, max_instances: u32) -> wgpu::Tlas {
    device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("сцена для лучей"),
        max_instances,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    })
}

/// Матрица экземпляра (по столбцам) — строками 3×4, как у TLAS.
fn row_major(a: &[f32; 16]) -> [f32; 12] {
    [a[0], a[4], a[8], a[12], a[1], a[5], a[9], a[13], a[2], a[6], a[10], a[14]]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вариант шейдера моделей с лучами: вызов на месте метки и сам `raytrace.wgsl`; разбирается naga.
    #[test]
    fn model_source_with_rays_parses() {
        let base = format!("{}
{}", crate::render::wgsl::GRASSPRESS, crate::render::wgsl::MODEL);
        let source = format!("{}
{}", crate::render::wgsl::GLOBALS, model_source(base, true));
        assert!(source.contains("env = rt_reflect(in.world, r, vn);") && !source.contains("// @RT_REFLECT"));
        let module = wgpu::naga::front::wgsl::parse_str(&source).expect("шейдер моделей с лучами");
        assert!(module.entry_points.iter().any(|e| e.name == "fs"));
        wgpu::naga::front::wgsl::parse_str(crate::render::wgsl::RAYTRACE_ATTRS).expect("шейдер свойств треугольников");
    }

    /// Матрица экземпляра по столбцам — строками 3×4: перенос в четвёртом столбце, поворот строками.
    #[test]
    fn instance_matrix_is_row_major() {
        let m = Mat4::from_rotation_translation(glam::Quat::from_rotation_y(0.5), Vec3::new(1.0, 2.0, 3.0));
        let r = row_major(&m.to_cols_array());
        assert_eq!([r[3], r[7], r[11]], [1.0, 2.0, 3.0]);
        let p = Vec3::new(4.0, -5.0, 6.0);
        let by_rows = Vec3::new(r[0] * p.x + r[1] * p.y + r[2] * p.z + r[3], r[4] * p.x + r[5] * p.y + r[6] * p.z + r[7], r[8] * p.x + r[9] * p.y + r[10] * p.z + r[11]);
        assert!(by_rows.distance(m.transform_point3(p)) < 1e-5);
    }
}
