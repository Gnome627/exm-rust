//! Source-режим (просьба пользователя 26.10.2026: «две игры, но мувмент из Source по команде консоли»): по `/source`
//! игрок выходит из машины человеком на ходьбе LeakNet (`movement.rs`) — бег, прыжки, стрейф-джампы, автобхоп, — с
//! моделью `player.mdl` и монтировкой (`v_crowbar.mdl` у глаз, `w_crowbar.mdl` в руке). Модели и текстуры вшиты в exe:
//! пакет `source.pack` собирает `tools/source_pack.py` из файлов игры Valve, `build.rs` кладёт его в бинарь (в git
//! пакета нет). Здесь — разбор пакета, модели в виде `.gam` для рендера и позы секвенций; в бою режим ведёт
//! `drive/pawn.rs`.
//!
//! Оси: Source — X вперёд, Y влево, Z вверх, дюймы; игра — X восток, Y вверх, Z север, метры:
//! `игра = (−y, z, x) · 0,0254` (`to_game`). Преобразование с определителем −1, поэтому у треугольников обход меняется.

pub mod movement;

use crate::formats::gam;
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

static PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/source.pack"));

/// Дюйм в метрах.
pub const INCH: f32 = 0.0254;

/// Точка Source (дюймы) в осях игры (метры).
pub fn to_game(v: Vec3) -> Vec3 {
    Vec3::new(-v.y, v.z, v.x) * INCH
}

/// Точка игры в осях Source.
pub fn to_source(v: Vec3) -> Vec3 {
    Vec3::new(v.z, -v.x, v.y) / INCH
}

/// Направление игры (нормаль) в осях Source, без масштаба.
pub fn dir_to_source(v: Vec3) -> Vec3 {
    Vec3::new(v.z, -v.x, v.y)
}

/// Поворот осей Source в оси игры (столбцы — куда идут X, Y, Z Source).
fn axes() -> Mat4 {
    Mat4::from_cols(Vec4::new(0.0, 0.0, 1.0, 0.0), Vec4::new(-1.0, 0.0, 0.0, 0.0), Vec4::new(0.0, 1.0, 0.0, 0.0), Vec4::W)
}

/// Матрица Source в дюймах — в метры (перенос × `INCH`, поворот как есть).
fn scaled(m: Mat4) -> Mat4 {
    let mut m = m;
    m.w_axis = (m.w_axis.truncate() * INCH).extend(1.0);
    m
}

pub struct Sequence {
    pub name: String,
    pub activity: String,
    pub looped: bool,
    pub fps: f32,
    /// Матрицы костей кадр за кадром в осях модели игры (`bonetoworld`, `axes() · scaled(...)`).
    pub poses: Vec<Vec<Mat4>>,
}

pub struct Model {
    pub name: String,
    pub bones: Vec<String>,
    pub parents: Vec<i32>,
    /// Покой каждой кости относительно родителя (Source, дюймы).
    rest: Vec<Mat4>,
    pub sequences: Vec<Sequence>,
    /// Модель для рендера (`Renderer::cached`, `source:<имя>`).
    gam: gam::Model,
}

impl Model {
    pub fn sequence(&self, name: &str) -> Option<usize> {
        self.sequences.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    pub fn bone(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.eq_ignore_ascii_case(name))
    }

    /// Поза секвенции на времени `t` с начала (с; у петли — по кругу, иначе последний кадр), кадры смешаны линейно.
    pub fn pose(&self, seq: usize, t: f32) -> Vec<Mat4> {
        let Some(s) = self.sequences.get(seq).filter(|s| !s.poses.is_empty()) else { return self.rest_pose() };
        let n = s.poses.len();
        if n == 1 {
            return s.poses[0].clone();
        }
        let f = t.max(0.0) * s.fps;
        let (a, b, k) = if s.looped {
            let f = f % (n - 1) as f32;
            (f as usize, (f as usize + 1).min(n - 1), f.fract())
        } else if f >= (n - 1) as f32 {
            (n - 1, n - 1, 0.0)
        } else {
            (f as usize, f as usize + 1, f.fract())
        };
        s.poses[a].iter().zip(&s.poses[b]).map(|(x, y)| lerp(*x, *y, k)).collect()
    }

    /// Длина секвенции, с.
    pub fn duration(&self, seq: usize) -> f32 {
        self.sequences.get(seq).map_or(0.0, |s| (s.poses.len().max(1) - 1) as f32 / s.fps.max(1.0))
    }

    /// Поза покоя (`value` костей).
    pub fn rest_pose(&self) -> Vec<Mat4> {
        world_bones(&self.parents, &self.rest)
    }
}

/// Смешать две матрицы кости: поворот — slerp, перенос — линейно. В матрице есть зеркальный поворот осей (`axes`),
/// поэтому поворот раскладывается в осях Source.
fn lerp(a: Mat4, b: Mat4, k: f32) -> Mat4 {
    if k <= 0.0 {
        return a;
    }
    let (c, ci) = (axes(), axes().inverse());
    let qa = Quat::from_mat3(&Mat3::from_mat4(ci * a)).normalize();
    let qb = Quat::from_mat3(&Mat3::from_mat4(ci * b)).normalize();
    let mut m = c * Mat4::from_quat(qa.slerp(qb, k));
    m.w_axis = a.w_axis.truncate().lerp(b.w_axis.truncate(), k).extend(1.0);
    m
}

/// `bonetoworld` по локальным матрицам (родитель раньше ребёнка, как в `.mdl`), в осях и метрах игры.
fn world_bones(parents: &[i32], local: &[Mat4]) -> Vec<Mat4> {
    let mut out: Vec<Mat4> = Vec::with_capacity(local.len());
    for (i, l) in local.iter().enumerate() {
        let m = match usize::try_from(parents[i]).ok().filter(|&p| p < i) {
            Some(p) => out[p] * scaled(*l),
            None => axes() * scaled(*l),
        };
        out.push(m);
    }
    out
}

pub struct Pack {
    /// Текстуры: ширина, высота, RGBA.
    pub textures: Vec<(u32, u32, Vec<u8>)>,
    pub models: Vec<Model>,
    /// Звуки: путь от `sound/` (`player/footsteps/dirt1.wav`) → файл WAV целиком.
    pub sounds: HashMap<String, &'static [u8]>,
    /// Картинки интерфейса (`Sprites/w_icons1` → `w_icons1`): ширина, высота, RGBA.
    pub sprites: HashMap<String, (u32, u32, Vec<u8>)>,
    /// Прочие файлы по имени (`DINLi.ttf`).
    pub files: HashMap<String, &'static [u8]>,
}

impl Pack {
    pub fn model(&self, name: &str) -> Option<&Model> {
        self.models.iter().find(|m| m.name.eq_ignore_ascii_case(name))
    }
}

/// Пакет, вшитый при сборке; без него (собрано без `source.pack`) — `None`.
pub fn pack() -> Option<&'static Pack> {
    static CELL: OnceLock<Option<Pack>> = OnceLock::new();
    CELL.get_or_init(|| {
        if PACK.is_empty() {
            return None;
        }
        match parse(PACK) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("source.pack: {e}");
                None
            }
        }
    })
    .as_ref()
}

/// Папка моделей пакета для рендера: текстура `i` — `source:/exsp_<i>.tga` (`texture_key`).
pub const DIR: &str = "source:";

pub fn texture_key(i: usize) -> PathBuf {
    PathBuf::from(DIR).join(format!("exsp_{i}.tga"))
}

/// Модель для рендера по имени без `source:`.
pub fn gam_model(name: &str) -> Option<gam::Model> {
    let m = pack()?.model(name)?;
    Some(clone_gam(&m.gam))
}

fn clone_gam(m: &gam::Model) -> gam::Model {
    gam::Model {
        dir: m.dir.clone(),
        bones: m.bones.iter().map(|b| gam::Bone { name: b.name.clone(), parent: b.parent, translation: b.translation, rotation: b.rotation, inv_bind: b.inv_bind }).collect(),
        meshes: m
            .meshes
            .iter()
            .map(|x| gam::Mesh {
                name: x.name.clone(),
                mesh_type: x.mesh_type,
                node: x.node,
                material: x.material,
                logo: false,
                vertices: x.vertices.clone(),
                indices: x.indices.clone(),
                local: Vec::new(),
                influences: x.influences.clone(),
            })
            .collect(),
        skins: vec![m.skins[0].iter().map(|t| gam::Material { shader: t.shader.clone(), textures: t.textures.iter().map(|x| gam::MaterialTexture { file: x.file.clone(), uv_set: x.uv_set, kind: x.kind }).collect(), ..material(0xFFFF, 0xFFFF, false) }).collect()],
        groups: Vec::new(),
        collision: None,
        geoms: Vec::new(),
        hier_geoms: Vec::new(),
        limits: Vec::new(),
        bbox_min: m.bbox_min,
        bbox_max: m.bbox_max,
        animations: vec![stand()],
    }
}

/// Материал `VertexLitGeneric`: основа, а с `$bumpmap` и `$envmap` при `$normalmapalphaenvmapmask` — шейдер CR
/// `bumpdiffuse_envalphagloss_nospec` (нормаль из карты, отражение кубкарты по альфе карты нормалей), он то же и считает.
fn material(base: u16, bump: u16, env: bool) -> gam::Material {
    let file = |t: u16| format!("exsp_{}.tga", if t == 0xFFFF { usize::MAX } else { t as usize });
    let mut textures = vec![gam::MaterialTexture { file: file(base), uv_set: 0, kind: gam::TEX_DIFFUSE }];
    let lit = env && bump != 0xFFFF;
    if lit {
        textures.push(gam::MaterialTexture { file: file(bump), uv_set: 0, kind: gam::TEX_BUMP });
    }
    gam::Material {
        diffuse: [1.0; 4],
        ambient: [1.0; 4],
        specular: [0.0; 4],
        emissive: [0.0; 4],
        specular_power: 0.0,
        shader: if lit { "bumpdiffuse_envalphagloss_nospec".into() } else { String::new() },
        textures,
    }
}

/// Пустая `STAND1`: без анимации у модели нет `AnimInfo`, а позу ей ставит хозяин (`set_dynamic_pose`).
fn stand() -> gam::Animation {
    gam::Animation { name: "STAND1".into(), frames: 1, fps: 1000, next: -1, changes: Vec::new(), nodes: 0, keys: Vec::new() }
}

struct Reader<'a> {
    d: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.d.get(self.at..self.at + n).ok_or("пакет обрезан")?;
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn fs<const N: usize>(&mut self) -> Result<[f32; N], String> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.f32()?;
        }
        Ok(out)
    }
    fn str(&mut self) -> Result<String, String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

/// 3×4 построчно (перенос — столбец 3), как `matrix3x4_t`.
fn mat34(r: [f32; 12]) -> Mat4 {
    Mat4::from_cols(Vec4::new(r[0], r[4], r[8], 0.0), Vec4::new(r[1], r[5], r[9], 0.0), Vec4::new(r[2], r[6], r[10], 0.0), Vec4::new(r[3], r[7], r[11], 1.0))
}

fn local(k: [f32; 7]) -> Mat4 {
    Mat4::from_rotation_translation(Quat::from_xyzw(k[3], k[4], k[5], k[6]).normalize(), Vec3::new(k[0], k[1], k[2]))
}

fn parse(d: &'static [u8]) -> Result<Pack, String> {
    let mut r = Reader { d, at: 0 };
    if r.take(4)? != b"EXSP" {
        return Err("не EXSP".into());
    }
    let version = r.u32()?;
    if !(1..=4).contains(&version) {
        return Err(format!("версия {version}, а читается 1–4"));
    }
    let mut textures = Vec::new();
    for _ in 0..r.u32()? {
        let _name = r.str()?;
        let (w, h) = (r.u32()?, r.u32()?);
        let keep_alpha = version >= 3 && r.u8()? != 0;
        let mut rgba = r.take((w * h * 4) as usize)?.to_vec();
        // Альфа основы Source — маска блеска, не прозрачность; у карты нормалей она — маска отражения, её оставить.
        if !keep_alpha {
            for p in rgba.chunks_exact_mut(4) {
                p[3] = 255;
            }
        }
        textures.push((w, h, rgba));
    }
    let mut models = Vec::new();
    for _ in 0..r.u32()? {
        let name = r.str()?;
        let nb = r.u32()? as usize;
        let (mut bones, mut parents, mut pose_to_bone, mut rest) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for _ in 0..nb {
            bones.push(r.str()?);
            parents.push(r.i32()?);
            pose_to_bone.push(mat34(r.fs::<12>()?));
            rest.push(local(r.fs::<7>()?));
        }
        let c = axes();
        let mut meshes = Vec::new();
        let mut skin = Vec::new();
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for mi in 0..r.u32()? {
            let tex = r.u16()?;
            let (bump, env) = if version >= 3 { (r.u16()?, r.u8()? != 0) } else { (0xFFFF, false) };
            let nv = r.u32()? as usize;
            let (mut vertices, mut influences) = (Vec::with_capacity(nv), Vec::with_capacity(nv));
            for _ in 0..nv {
                let v = r.fs::<8>()?;
                let b = [r.u8()?, r.u8()?, r.u8()?, r.u8()?];
                let w = r.fs::<4>()?;
                let (pos, nrm) = (Vec3::new(v[0], v[1], v[2]), Vec3::new(v[3], v[4], v[5]));
                let gp = c.transform_point3(pos * INCH);
                lo = lo.min(gp);
                hi = hi.max(gp);
                vertices.push(gam::Vertex { pos: gp.into(), normal: c.transform_vector3(nrm).into(), uv: [v[6], v[7]], color: [255; 4], uv1: [v[6], v[7]] });
                let mut inf = gam::Influences::default();
                for k in 0..4 {
                    if w[k] <= 0.0 || b[k] as usize >= nb {
                        continue;
                    }
                    let p = pose_to_bone[b[k] as usize];
                    let i = &mut inf.list[inf.count as usize];
                    *i = gam::Influence { bone: b[k] as i16, weight: w[k], offset: (scaled(p).transform_point3(pos * INCH)).into(), normal: p.transform_vector3(nrm).into() };
                    inf.count += 1;
                }
                influences.push(inf);
            }
            let ni = r.u32()? as usize;
            let mut indices = Vec::with_capacity(ni);
            for _ in 0..ni {
                indices.push(r.u16()?);
            }
            // Зеркальные оси — обход треугольников наоборот.
            for t in indices.chunks_exact_mut(3) {
                t.swap(1, 2);
            }
            skin.push(material(tex, bump, env));
            meshes.push(gam::Mesh { name: format!("{name}_{mi}"), mesh_type: gam::MESH_SKIN, node: 0, material: mi as usize, logo: false, vertices, indices, local: Vec::new(), influences });
        }
        let mut sequences = Vec::new();
        for _ in 0..r.u32()? {
            let sname = r.str()?;
            let activity = r.str()?;
            let looped = r.u8()? != 0;
            let fps = r.f32()?;
            let frames = r.u32()? as usize;
            let mut poses = Vec::with_capacity(frames);
            for _ in 0..frames {
                let mut l = Vec::with_capacity(nb);
                for _ in 0..nb {
                    l.push(local(r.fs::<7>()?));
                }
                poses.push(world_bones(&parents, &l));
            }
            sequences.push(Sequence { name: sname, activity, looped, fps, poses });
        }
        let gam = gam::Model {
            dir: PathBuf::from(DIR),
            bones: bones
                .iter()
                .zip(&parents)
                .map(|(n, &p)| gam::Bone { name: n.clone(), parent: p, translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], inv_bind: Mat4::IDENTITY.to_cols_array() })
                .collect(),
            meshes,
            skins: vec![skin],
            groups: Vec::new(),
            collision: None,
            geoms: Vec::new(),
            hier_geoms: Vec::new(),
            limits: Vec::new(),
            bbox_min: lo.into(),
            bbox_max: hi.into(),
            animations: vec![stand()],
        };
        models.push(Model { name, bones, parents, rest, sequences, gam });
    }
    let mut sounds = HashMap::new();
    if version >= 2 {
        for _ in 0..r.u32()? {
            let name = r.str()?;
            let n = r.u32()? as usize;
            let at = r.at;
            r.take(n)?;
            sounds.insert(name.to_ascii_lowercase(), &d[at..at + n]);
        }
    }
    let (mut sprites, mut files) = (HashMap::new(), HashMap::new());
    if version >= 4 {
        for _ in 0..r.u32()? {
            let name = r.str()?;
            let (w, h) = (r.u32()?, r.u32()?);
            sprites.insert(name, (w, h, r.take((w * h * 4) as usize)?.to_vec()));
        }
        for _ in 0..r.u32()? {
            let name = r.str()?;
            let n = r.u32()? as usize;
            files.insert(name, r.take(n)?);
        }
    }
    Ok(Pack { textures, models, sounds, sprites, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_roundtrip() {
        let v = Vec3::new(10.0, -3.0, 72.0);
        assert!((to_source(to_game(v)) - v).length() < 1e-3);
        assert!((axes().transform_point3(v * INCH) - to_game(v)).length() < 1e-5);
        assert!((dir_to_source(Vec3::Y) - Vec3::Z).length() < 1e-6);
    }

    /// Поза покоя через кости совпадает с вершинами покоя (смещения влияний верны).
    #[test]
    fn rest_pose_matches_vertices() {
        let Some(p) = pack() else { return };
        for m in &p.models {
            let bones = m.rest_pose();
            let mut worst = 0.0f32;
            for mesh in &m.gam.meshes {
                for (v, inf) in mesh.vertices.iter().zip(&mesh.influences) {
                    let mut at = Vec3::ZERO;
                    for i in &inf.list[..inf.count as usize] {
                        at += bones[i.bone as usize].transform_point3(Vec3::from(i.offset)) * i.weight;
                    }
                    worst = worst.max((at - Vec3::from(v.pos)).length());
                }
            }
            println!("{}: костей {}, секвенций {}, расхождение покоя {worst:.4} м", m.name, m.bones.len(), m.sequences.len());
        }
    }
}
