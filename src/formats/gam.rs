//! Модель m3d. Скомпилированная GAM (IVR) и исходная SAM (DFT) дают один Model.
//!
//! Чанки: 1 заголовок, 2 кости, 4 меши и bbox, 8 анимации (`AnimatedModel::LoadGAM`), 15 скины с материалами,
//! 16 сетка столкновений, 32 примитивы столкновений, 240 группы мешей, 64 примитивы на костях, 128 пределы поворота.
//! Раскладка проверена на всех 1232 моделях игры: каждый чанк мешей кончается ровно на bbox.

// Поля под анимацию, материалы и столкновения читаются уже сейчас, а используются со следующих этапов.
#![allow(dead_code)]

use super::tagged::{Reader, Tagged};
use anyhow::{ensure, Context, Result};
use std::path::{Path, PathBuf};

/// Тип меша: как его вершины попадают на экран.
pub const MESH_TRI: i32 = 1;
pub const MESH_SKIN: i32 = 2;
pub const MESH_STATIC: i32 = 4;

/// Тип текстуры в материале.
pub const TEX_DIFFUSE: u32 = 0;
/// Карта нормалей (`BUMP_MAP_0`): RGB — нормаль в осях касательных, A — блик или отражение (по шейдеру).
pub const TEX_BUMP: u32 = 1;
/// Кубическая карта отражений (`CUBE_MAP_0`, `lobbycube.dds`).
pub const TEX_CUBE: u32 = 3;
/// Параметры поверхности: R — блик, G — отражение, B — затенение, A — прозрачность.
pub const TEX_PARAMS: u32 = 2;
/// Детали поверх краски: RGB — рисунок, A — где краска видна.
pub const TEX_DETAIL: u32 = 4;
/// Маска окраски SAM (`embm_mask.fx`).
pub const TEX_MASK: u32 = 5;

#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [u8; 4],
    /// Второй набор UV (лайтмапы `DiffuseAO`, `SpecularAO`); у вершины без него — первый.
    pub uv1: [f32; 2],
    /// Третий набор UV (`VERTEX_XYZNT3`: деталь `lightmap_detail`, №320); у вершины без него — второй.
    pub uv2: [f32; 2],
}

pub struct Mesh {
    pub name: String,
    pub mesh_type: i32,
    /// Кость, к которой меш привязан. В позе покоя вершины уже стоят в осях модели.
    pub node: i32,
    pub material: usize,
    /// Меш логотипа (номер материала < 0): материал — из `Logos.gam` по группировке узла (`MeshMaterialManager`).
    pub logo: bool,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u16>,
    /// Меш на кости (`MESH_TRI`): вторая копия вершин — в осях кости (позиция и нормаль); её оригинал и
    /// рисует, поставив матрицу кости (`RenderMesh`).
    pub local: Vec<([f32; 3], [f32; 3])>,
    /// Меш с весами (`MESH_SKIN`): у каждой вершины до четырёх костей (`Influences`).
    pub influences: Vec<Influences>,
}

/// Влияние кости на вершину: номер кости, вес, вершина и нормаль в осях кости.
#[derive(Clone, Copy, Debug, Default)]
pub struct Influence {
    pub bone: i16,
    pub weight: f32,
    pub offset: [f32; 3],
    pub normal: [f32; 3],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Influences {
    pub count: u16,
    pub list: [Influence; 4],
}

/// Ключ кадра анимации (`AnimationTransform`): кость, перенос, поворот.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub bone: i16,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
}

/// Анимация модели (`AnimatedModel::Animation`).
pub struct Animation {
    pub name: String,
    pub frames: usize,
    /// Длительность кадра в миллисекундах (`m_fps` оригинала — несмотря на имя).
    pub fps: i32,
    pub next: i32,
    /// Смены родителя костей на время анимации (`HierarchyChange`, `NEW_PARENT` = 0): кость, новый родитель.
    pub changes: Vec<(i32, i16, i16)>,
    /// Ключей в кадре (`m_numNodes`).
    pub nodes: usize,
    /// Ключи кадр за кадром: `frames * nodes`.
    pub keys: Vec<Key>,
}

pub struct MaterialTexture {
    pub file: String,
    pub uv_set: u32,
    pub kind: u32,
}

pub struct Material {
    pub diffuse: [f32; 4],
    pub ambient: [f32; 4],
    pub specular: [f32; 4],
    pub emissive: [f32; 4],
    pub specular_power: f32,
    /// Имя эффекта из `data/shaders` без расширения: `diffuse`, `bump`, `tree_nolights`…
    pub shader: String,
    pub textures: Vec<MaterialTexture>,
}

impl Material {
    /// Текстура вида `kind`. Видов в материале может быть по нескольку (у `agro_tech3` — две диффузные): оригинал
    /// (`AnimatedModel::ApplyMaterial`) ставит их в слот по порядку, и в слоте остаётся последняя.
    pub fn texture(&self, kind: u32) -> Option<&str> {
        self.textures.iter().rev().find(|t| t.kind == kind).map(|t| t.file.as_str())
    }

    /// Текстура вида `kind` и её набор UV.
    pub fn texture_uv(&self, kind: u32) -> Option<(&str, u32)> {
        self.textures.iter().rev().find(|t| t.kind == kind).map(|t| (t.file.as_str(), t.uv_set))
    }

    pub fn diffuse_texture(&self) -> Option<&str> {
        self.texture(TEX_DIFFUSE).or(self.textures.first().map(|t| t.file.as_str()))
    }
}

pub struct Bone {
    pub name: String,
    pub parent: i32,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    /// Обратная матрица кости в позе покоя (`m_initialBoneInvMatrices`), строки D3D.
    pub inv_bind: [f32; 16],
}

/// Вид примитива столкновений.
pub const GEOM_BOX: i32 = 0;
pub const GEOM_SPHERE: i32 = 1;
pub const GEOM_CYLINDER: i32 = 2;

/// Примитив столкновений в осях модели.
pub struct Geom {
    pub kind: i32,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    /// Коробка — полные размеры по осям; сфера — радиус в первом числе; цилиндр — радиус и длина.
    pub sizes: [f32; 3],
}

/// Сетка столкновений: упрощённая геометрия модели.
pub struct CollisionMesh {
    pub points: Vec<[f32; 3]>,
    pub triangles: Vec<[u16; 3]>,
}

/// Группа взаимозаменяемых мешей: показывается один из вариантов (целая часть, битая…).
pub struct MeshGroup {
    pub name: String,
    /// Меши группы.
    pub meshes: Vec<u32>,
    /// Варианты: каждый — номера в списке `meshes` (не номера мешей модели).
    pub variants: Vec<Vec<u32>>,
}

#[derive(Default)]
pub struct Model {
    /// Папка файла — текстуры лежат рядом с моделью.
    pub dir: PathBuf,
    pub bones: Vec<Bone>,
    pub meshes: Vec<Mesh>,
    /// Скины: у каждого свой набор материалов, индекс материала у мешей общий.
    pub skins: Vec<Vec<Material>>,
    pub groups: Vec<MeshGroup>,
    pub collision: Option<CollisionMesh>,
    pub geoms: Vec<Geom>,
    /// Геометрии костей (чанк 64, `DRAFT_HierGeom`): коробка и кость-хозяин. По ним модель разбирается на обломки
    /// (`CompositeObj::Init`).
    pub hier_geoms: Vec<(Geom, i32)>,
    /// Пределы поворота костей (чанк 128): номер кости, наименьшие и наибольшие углы по осям,
    /// радианы. По ним оригинал ограничивает наведение орудий.
    pub limits: Vec<(u32, [f32; 3], [f32; 3])>,
    pub bbox_min: [f32; 3],
    pub bbox_max: [f32; 3],
    pub animations: Vec<Animation>,
}

impl Model {
    pub fn load(path: &Path) -> Result<Self> {
        crate::perf::file(crate::perf::Disk::Model, path, || Self::load_now(path))
    }

    /// Модель из общего кэша разобранных (№240): сборка машин боя (`vehicle::build_with`) зовётся на каждое появление
    /// машины, и без кэша банда из трёх машин читала с диска 30 моделей прямо в кадре (колесо — 14 раз). Кэш
    /// сбрасывается целиком, когда вершины и индексы в нём перерастают `SHARED_LIMIT`.
    pub fn shared(path: &Path) -> Result<std::sync::Arc<Self>> {
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex};
        const SHARED_LIMIT: usize = 192 << 20;
        static CACHE: Mutex<(BTreeMap<PathBuf, Arc<Model>>, usize)> = Mutex::new((BTreeMap::new(), 0));
        if let Some(m) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).0.get(path) {
            return Ok(m.clone());
        }
        let model = Arc::new(Self::load(path)?);
        let bytes: usize = model.meshes.iter().map(|m| m.vertices.len() * std::mem::size_of::<Vertex>() + m.indices.len() * 2).sum();
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if cache.1 + bytes > SHARED_LIMIT {
            *cache = (BTreeMap::new(), 0);
        }
        cache.1 += bytes;
        cache.0.insert(path.to_path_buf(), model.clone());
        Ok(model)
    }

    fn load_now(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
        Self::parse(&bytes, dir).with_context(|| format!("модель {}", path.display()))
    }

    fn read_gam(file: &Tagged, dir: PathBuf) -> Result<(Self, usize)> {
        let mut r = file.require(1)?;
        let tri = r.i16()?;
        let skin = r.i16()?;
        let stat = r.i16()?;
        let animation_count = r.i16()?.max(0) as usize;
        let material_count = r.i16()?.max(0) as usize;
        let node_count = r.i16()?.max(0) as usize;

        let mut r = file.require(2)?;
        let mut bones = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let name = r.fixed_str(40)?;
            let parent = r.i32()?;
            let translation = r.vec3()?;
            let rotation = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
            let mut inv_bind = [0.0; 16];
            for v in &mut inv_bind {
                *v = r.f32()?;
            }
            bones.push(Bone { name, parent, translation, rotation, inv_bind });
        }

        let mut r = file.require(4)?;
        let mesh_count = (tri as i32 + skin as i32 + stat as i32).max(0) as usize;
        let mut meshes = Vec::with_capacity(mesh_count);
        for _ in 0..mesh_count {
            meshes.push(read_mesh(&mut r)?);
        }
        let bbox_min = r.vec3()?;
        let bbox_max = r.vec3()?;

        let mut animations = Vec::with_capacity(animation_count);
        if let (Some(mut r), true) = (file.chunk(8), animation_count > 0) {
            for _ in 0..animation_count {
                let name = r.fixed_str(25)?;
                let frames = r.i16()?.max(0) as usize;
                let fps = r.i16()? as i32;
                let next = r.i16()? as i32;
                let change_count = r.i16()?.max(0) as usize;
                let nodes = r.i16()?.max(0) as usize;
                let _action = r.i32()?;
                let mut changes = Vec::with_capacity(change_count);
                for _ in 0..change_count {
                    changes.push((r.i32()?, r.i16()?, r.i16()?));
                }
                let mut keys = Vec::with_capacity(frames * nodes);
                for _ in 0..frames * nodes {
                    let bone = r.i16()?;
                    let translation = r.vec3()?;
                    let rotation = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
                    keys.push(Key { bone, translation, rotation });
                }
                animations.push(Animation { name, frames, fps, next, changes, nodes, keys });
            }
        }

        Ok((Self { dir, bones, meshes, bbox_min, bbox_max, animations, ..Self::default() }, material_count))
    }

    pub fn parse(bytes: &[u8], dir: PathBuf) -> Result<Self> {
        let file = Tagged::parse(bytes)?;
        let title = file.title();
        let draft = title == "DFT";
        let (mut model, material_count) = match title.as_str() {
            "IVR" => Self::read_gam(&file, dir)?,
            "DFT" => crate::meridian::sam::read(&file, dir)?,
            _ => anyhow::bail!("неизвестный тип модели {title:?}"),
        };
        let [skins, groups, collision, geoms, hier, limits] =
            if draft { [8, 9, 5, 7, 10, 11] } else { [15, 240, 16, 32, 64, 128] };

        let layers = if let Some(mut r) = file.chunk(skins) {
            Some((r.u32()?, r))
        } else if draft {
            file.chunk(2).map(|r| (1, r))
        } else {
            None
        };
        if let Some((count, mut r)) = layers {
            ensure!((material_count != 0 || count <= 1) && count as usize * material_count <= r.remaining() / 76, "неверное число материалов");
            for _ in 0..count {
                let mut materials = Vec::with_capacity(material_count);
                for _ in 0..material_count {
                    materials.push(read_material(&mut r, draft)?);
                }
                model.skins.push(materials);
            }
        }
        if let Some(mut r) = file.chunk(groups) {
            for _ in 0..r.u32()? {
                let name = r.fixed_str(20)?;
                let (max, min) = (r.u32()?, r.u32()?);
                let mesh_count = r.u32()? as usize;
                ensure!(mesh_count <= r.remaining() / 4, "обрезана группа {name}");
                let mut meshes = Vec::with_capacity(mesh_count);
                for _ in 0..mesh_count {
                    meshes.push(r.u32()?);
                }
                if draft {
                    let variants = crate::meridian::sam::variants(mesh_count as u32, max, min)?;
                    model.groups.push(MeshGroup { name, meshes, variants });
                    continue;
                }
                let mut variants = Vec::new();
                for _ in 0..r.u32()? {
                    let n = r.u32()? as usize;
                    let mut ids = Vec::with_capacity(n);
                    for _ in 0..n {
                        ids.push(r.u32()?);
                    }
                    variants.push(ids);
                }
                model.groups.push(MeshGroup { name, meshes, variants });
            }
        }

        if let Some(mut r) = file.chunk(collision) {
            let (point_count, triangle_count) = (r.u32()? as usize, r.u32()? as usize);
            ensure!(point_count * 12 + triangle_count * 6 <= r.remaining(), "обрезана сетка столкновений");
            let mut points = Vec::with_capacity(point_count);
            for _ in 0..point_count {
                points.push(r.vec3()?);
            }
            let mut triangles = Vec::with_capacity(triangle_count);
            for _ in 0..triangle_count {
                triangles.push([r.u16()?, r.u16()?, r.u16()?]);
            }
            if !points.is_empty() && !triangles.is_empty() {
                model.collision = Some(CollisionMesh { points, triangles });
            }
        }
        let geom = |r: &mut Reader| -> Result<Geom> {
            let g = Geom { kind: r.i32()?, translation: r.vec3()?, rotation: [r.f32()?, r.f32()?, r.f32()?, r.f32()?], sizes: r.vec3()? };
            // В DFT 2 перед индексом родительской кости добавлено поле u32.
            if draft && file.version() == 2 { r.u32()?; }
            Ok(g)
        };
        if let Some(mut r) = file.chunk(geoms) {
            for _ in 0..r.u32()? {
                model.geoms.push(geom(&mut r)?);
            }
        }
        if let Some(mut r) = file.chunk(hier) {
            for _ in 0..r.u32()? {
                model.hier_geoms.push((geom(&mut r)?, r.i32()?));
            }
        }
        if let Some(mut r) = file.chunk(limits) {
            for _ in 0..r.u32()? {
                model.limits.push((r.u32()?, r.vec3()?, r.vec3()?));
            }
        }
        Ok(model)
    }

    /// Положение кости в осях модели: своя трансформация поверх цепочки родителей.
    pub fn bone_matrix(&self, index: usize) -> glam::Mat4 {
        let mut m = glam::Mat4::IDENTITY;
        let mut current = Some(index);
        for _ in 0..64 {
            let Some((i, bone)) = current.and_then(|i| self.bones.get(i).map(|b| (i, b))) else { break };
            let [x, y, z, w] = bone.rotation;
            let rot = glam::Quat::from_xyzw(x, y, z, w);
            let rot = if rot.length_squared() > 1e-6 { rot.normalize() } else { glam::Quat::IDENTITY };
            m = glam::Mat4::from_rotation_translation(rot, bone.translation.into()) * m;
            // У корневых костей родитель записан как -6666.
            current = usize::try_from(bone.parent).ok().filter(|&p| p != i);
        }
        m
    }

    /// Точка крепления (`LP_CAB01`, `LP_WHL01L`…) — это кость с таким именем.
    pub fn load_point(&self, name: &str) -> Option<glam::Mat4> {
        let index = self.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name))?;
        Some(self.bone_matrix(index))
    }

    /// Пределы поворота точки крепления; у кости без записи — полный оборот в обе стороны
    /// (`DRAFT_BoneBounds` оригинала по умолчанию).
    pub fn load_point_limits(&self, name: &str) -> ([f32; 3], [f32; 3]) {
        let index = self.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
        index.and_then(|i| self.limits.iter().find(|l| l.0 as usize == i)).map_or(([-std::f32::consts::TAU; 3], [std::f32::consts::TAU; 3]), |l| (l.1, l.2))
    }

    /// Габариты того, что у модели видно по умолчанию. `bbox` из файла шире: он охватывает
    /// все варианты мешей сразу.
    pub fn visible_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let (mut min, mut max) = (glam::Vec3::MAX, glam::Vec3::MIN);
        for (mesh, _) in self.meshes.iter().zip(self.default_visible()).filter(|(_, v)| *v) {
            for v in &mesh.vertices {
                min = min.min(v.pos.into());
                max = max.max(v.pos.into());
            }
        }
        (min.x <= max.x).then_some((min.into(), max.into()))
    }

    /// Сколько у модели конфигураций мешей (обликов): произведение вариантов групп, без групп — одна.
    pub fn cfg_count(&self) -> usize {
        self.groups.iter().map(|g| g.variants.len().max(1)).product::<usize>().max(1)
    }

    pub fn default_visible(&self) -> Vec<bool> {
        self.visible_cfg(0)
    }

    /// Меши конфигурации `cfg` (`FromCfgNum`, `CalculateMeshes`): номер — смешанная запись вариантов групп,
    /// первая группа старшая; номер больше наибольшего — наибольший. Без групп видны все меши.
    pub fn visible_cfg(&self, cfg: usize) -> Vec<bool> {
        if self.groups.is_empty() {
            return vec![true; self.meshes.len()];
        }
        let size: usize = self.groups.iter().map(|g| g.variants.len().max(1)).product();
        let (mut num, mut rest) = (cfg.min(size.saturating_sub(1)), size);
        let mut visible = vec![false; self.meshes.len()];
        for group in &self.groups {
            let step = rest / group.variants.len().max(1);
            let variant = if step > 0 { num / step } else { 0 };
            if step > 0 {
                num %= step;
            }
            rest = step;
            for &slot in group.variants.get(variant).into_iter().flatten() {
                let Some(&id) = group.meshes.get(slot as usize) else { continue };
                if let Some(v) = visible.get_mut(id as usize) {
                    *v = true;
                }
            }
        }
        visible
    }
}

fn read_mesh(r: &mut Reader) -> Result<Mesh> {
    let name = r.fixed_str(40)?;
    let mesh_type = r.i32()?;
    let node = r.i32()?;
    let _group = r.u32()?;
    let material = r.i32()?;
    let (logo, material) = (material < 0, material.max(0) as usize);
    let vertex_size = r.i32()?;
    let vertex_type = r.i32()?;
    let vertex_count = r.i32()?;
    let face_count = r.i32()?;
    ensure!(
        (24..=256).contains(&vertex_size) && vertex_count >= 0 && face_count >= 0,
        "меш {name:?}: размер вершины {vertex_size}, вершин {vertex_count}, граней {face_count}"
    );
    let (vertex_size, vertex_count) = (vertex_size as usize, vertex_count as usize);

    // Все форматы начинаются с позиции и нормали; цвет (если есть) идёт перед UV.
    let has_color = matches!(vertex_type, 8 | 9 | 16);
    let uv_offset = if has_color { 28 } else { 24 };
    // Второй набор UV — только у форматов `…T2`, `…T3` (`VERTEX_XYZNCT2` 9, `VERTEX_XYZNT2` 10, `VERTEX_XYZNT3` 11). У
    // `VERTEX_XYZNT1T` (15) и `VERTEX_XYZNCT1T` (16) за UV лежит касательная — её читали как вторую UV.
    let second_uv = matches!(vertex_type, 9 | 10 | 11) && vertex_size >= uv_offset + 16;
    let third_uv = vertex_type == 11 && vertex_size >= uv_offset + 24;
    ensure!(vertex_size >= uv_offset + 8, "меш {name:?}: формат вершины {vertex_type} короче ожидаемого");

    let raw = r.bytes(vertex_size * vertex_count)?;
    let f = |v: &[u8], off: usize| f32::from_le_bytes(v[off..off + 4].try_into().unwrap());
    let vertices = raw
        .chunks_exact(vertex_size)
        .map(|v| {
            let uv1 = if second_uv { [f(v, uv_offset + 8), f(v, uv_offset + 12)] } else { [f(v, uv_offset), f(v, uv_offset + 4)] };
            Vertex {
                pos: [f(v, 0), f(v, 4), f(v, 8)],
                normal: [f(v, 12), f(v, 16), f(v, 20)],
                uv: [f(v, uv_offset), f(v, uv_offset + 4)],
                uv1,
                uv2: if third_uv { [f(v, uv_offset + 16), f(v, uv_offset + 20)] } else { uv1 },
                // D3DCOLOR лежит как BGRA.
                color: if has_color { [v[26], v[25], v[24], v[27]] } else { [255; 4] },
            }
        })
        .collect();

    let mut local = Vec::new();
    let mut influences = Vec::new();
    match mesh_type {
        // У мешей на кости вершины записаны дважды: в осях модели (поза покоя) и в осях кости.
        MESH_TRI => {
            local = r.bytes(vertex_size * vertex_count)?.chunks_exact(vertex_size).map(|v| ([f(v, 0), f(v, 4), f(v, 8)], [f(v, 12), f(v, 16), f(v, 20)])).collect();
        }
        // Веса костей: счётчик и четыре влияния по 30 байт на вершину.
        MESH_SKIN => {
            influences.reserve(vertex_count);
            for _ in 0..vertex_count {
                let count = r.u16()?;
                let mut list = [Influence::default(); 4];
                for i in &mut list {
                    i.bone = r.i16()?;
                    i.weight = r.f32()?;
                    i.offset = r.vec3()?;
                    i.normal = r.vec3()?;
                }
                influences.push(Influences { count: count.min(4), list });
            }
        }
        _ => {}
    }

    let indices = r
        .bytes(face_count as usize * 6)?
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();

    Ok(Mesh { name, mesh_type, node, material, logo, vertices, indices, local, influences })
}

fn read_material(r: &mut Reader, draft: bool) -> Result<Material> {
    let mut color = || -> Result<[f32; 4]> { Ok([r.f32()?, r.f32()?, r.f32()?, r.f32()?]) };
    let diffuse = color()?;
    let ambient = color()?;
    let specular = color()?;
    let emissive = color()?;
    let specular_power = r.f32()?;
    let texture_count = r.u32()?;
    let len = if draft { r.u32()? as usize } else { 100 };
    let shader = r.fixed_str(len)?;
    let mut textures = Vec::new();
    for _ in 0..texture_count {
        let file = r.fixed_str(40)?;
        let uv_set = r.u32()?;
        let kind = r.u32()?;
        textures.push(MaterialTexture { file, uv_set, kind });
    }
    Ok(Material { diffuse, ambient, specular, emissive, specular_power, shader, textures })
}



