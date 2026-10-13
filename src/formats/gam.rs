//! Модель `.gam` — скомпилированная модель движка m3d (контейнер `ecbnt`, тип `IVR`).
//!
//! Чанки: 1 заголовок, 2 кости, 4 меши и bbox, 8 анимации, 15 скины с материалами,
//! 16 сетка столкновений, 32 примитивы столкновений, 240 группы мешей. Примитивы на костях
//! (64) и габариты костей (128) пока не читаются.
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
/// Параметры поверхности: R — блик, G — отражение, B — затенение, A — прозрачность.
pub const TEX_PARAMS: u32 = 2;
/// Детали поверх краски: RGB — рисунок, A — где краска видна.
pub const TEX_DETAIL: u32 = 4;

#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

pub struct Mesh {
    pub name: String,
    pub mesh_type: i32,
    /// Кость, к которой меш привязан. В позе покоя вершины уже стоят в осях модели.
    pub node: i32,
    pub material: usize,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u16>,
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
    pub fn texture(&self, kind: u32) -> Option<&str> {
        self.textures.iter().find(|t| t.kind == kind).map(|t| t.file.as_str())
    }

    pub fn diffuse_texture(&self) -> Option<&str> {
        self.textures
            .iter()
            .find(|t| t.kind == TEX_DIFFUSE)
            .or(self.textures.first())
            .map(|t| t.file.as_str())
    }
}

pub struct Bone {
    pub name: String,
    pub parent: i32,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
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
    /// Пределы поворота костей (чанк 128): номер кости, наименьшие и наибольшие углы по осям,
    /// радианы. По ним оригинал ограничивает наведение орудий.
    pub limits: Vec<(u32, [f32; 3], [f32; 3])>,
    pub bbox_min: [f32; 3],
    pub bbox_max: [f32; 3],
}

impl Model {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
        Self::parse(&bytes, dir).with_context(|| format!("модель {}", path.display()))
    }

    pub fn parse(bytes: &[u8], dir: PathBuf) -> Result<Self> {
        let file = Tagged::parse(bytes)?;
        ensure!(file.title() == "IVR", "тип контейнера {:?}, ожидался IVR", file.title());

        let mut r = file.require(1)?;
        let tri = r.i16()?;
        let skin = r.i16()?;
        let stat = r.i16()?;
        let _animations = r.i16()?;
        let material_count = r.i16()?.max(0) as usize;
        let node_count = r.i16()?.max(0) as usize;

        let mut r = file.require(2)?;
        let mut bones = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let name = r.fixed_str(40)?;
            let parent = r.i32()?;
            let translation = r.vec3()?;
            let rotation = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
            r.bytes(64)?; // обратная матрица позы покоя — понадобится для анимации
            bones.push(Bone { name, parent, translation, rotation });
        }

        let mut r = file.require(4)?;
        let mesh_count = (tri as i32 + skin as i32 + stat as i32).max(0) as usize;
        let mut meshes = Vec::with_capacity(mesh_count);
        for _ in 0..mesh_count {
            meshes.push(read_mesh(&mut r)?);
        }
        let bbox_min = r.vec3()?;
        let bbox_max = r.vec3()?;

        let mut skins = Vec::new();
        if let Some(mut r) = file.chunk(15) {
            let skin_count = r.u32()? as usize;
            for _ in 0..skin_count {
                let mut materials = Vec::with_capacity(material_count);
                for _ in 0..material_count {
                    materials.push(read_material(&mut r)?);
                }
                skins.push(materials);
            }
        }

        let mut groups = Vec::new();
        if let Some(mut r) = file.chunk(240) {
            for _ in 0..r.u32()? {
                let name = r.fixed_str(20)?;
                r.bytes(8)?; // VisibleAtOnceMin/Max
                let mesh_count = r.u32()? as usize;
                let mut meshes = Vec::with_capacity(mesh_count);
                for _ in 0..mesh_count {
                    meshes.push(r.u32()?);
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
                groups.push(MeshGroup { name, meshes, variants });
            }
        }

        let mut collision = None;
        if let Some(mut r) = file.chunk(16) {
            let (point_count, triangle_count) = (r.u32()? as usize, r.u32()? as usize);
            let mut points = Vec::with_capacity(point_count);
            for _ in 0..point_count {
                points.push(r.vec3()?);
            }
            let mut triangles = Vec::with_capacity(triangle_count);
            for _ in 0..triangle_count {
                triangles.push([r.u16()?, r.u16()?, r.u16()?]);
            }
            if !points.is_empty() && !triangles.is_empty() {
                collision = Some(CollisionMesh { points, triangles });
            }
        }

        let mut geoms = Vec::new();
        if let Some(mut r) = file.chunk(32) {
            for _ in 0..r.u32()? {
                geoms.push(Geom {
                    kind: r.i32()?,
                    translation: r.vec3()?,
                    rotation: [r.f32()?, r.f32()?, r.f32()?, r.f32()?],
                    sizes: r.vec3()?,
                });
            }
        }

        let mut limits = Vec::new();
        if let Some(mut r) = file.chunk(128) {
            for _ in 0..r.u32()? {
                limits.push((r.u32()?, r.vec3()?, r.vec3()?));
            }
        }

        Ok(Self { dir, bones, meshes, skins, groups, collision, geoms, limits, bbox_min, bbox_max })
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

    pub fn default_visible(&self) -> Vec<bool> {
        if self.groups.is_empty() {
            return vec![true; self.meshes.len()];
        }
        let mut visible = vec![false; self.meshes.len()];
        for group in &self.groups {
            for &slot in group.variants.first().into_iter().flatten() {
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
    let material = r.i32()?.max(0) as usize;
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
    ensure!(vertex_size >= uv_offset + 8, "меш {name:?}: формат вершины {vertex_type} короче ожидаемого");

    let raw = r.bytes(vertex_size * vertex_count)?;
    let f = |v: &[u8], off: usize| f32::from_le_bytes(v[off..off + 4].try_into().unwrap());
    let vertices = raw
        .chunks_exact(vertex_size)
        .map(|v| Vertex {
            pos: [f(v, 0), f(v, 4), f(v, 8)],
            normal: [f(v, 12), f(v, 16), f(v, 20)],
            uv: [f(v, uv_offset), f(v, uv_offset + 4)],
            // D3DCOLOR лежит как BGRA.
            color: if has_color { [v[26], v[25], v[24], v[27]] } else { [255; 4] },
        })
        .collect();

    match mesh_type {
        // У анимируемых мешей вершины записаны дважды: рабочая копия и исходная.
        MESH_TRI => {
            r.bytes(vertex_size * vertex_count)?;
        }
        // Веса костей: счётчик и четыре влияния по 30 байт на вершину.
        MESH_SKIN => {
            r.bytes(vertex_count * 122)?;
        }
        _ => {}
    }

    let indices = r
        .bytes(face_count as usize * 6)?
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();

    Ok(Mesh { name, mesh_type, node, material, vertices, indices })
}

fn read_material(r: &mut Reader) -> Result<Material> {
    let mut color = || -> Result<[f32; 4]> { Ok([r.f32()?, r.f32()?, r.f32()?, r.f32()?]) };
    let diffuse = color()?;
    let ambient = color()?;
    let specular = color()?;
    let emissive = color()?;
    let specular_power = r.f32()?;
    let texture_count = r.u32()?;
    let shader = r.fixed_str(100)?;
    let mut textures = Vec::new();
    for _ in 0..texture_count {
        let file = r.fixed_str(40)?;
        let uv_set = r.u32()?;
        let kind = r.u32()?;
        textures.push(MaterialTexture { file, uv_set, kind });
    }
    Ok(Material { diffuse, ambient, specular, emissive, specular_power, shader, textures })
}
