//! AnimatedModel::LoadSAM и Convert. DFT хранит массивы компонентов и позу покоя
//! в осях модели. На выходе те же вершины и локальные смещения, что в GAM.
use crate::formats::{gam::*, tagged::{Reader, Tagged}};
use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec3};
use std::path::PathBuf;

pub(crate) fn read(file: &Tagged, dir: PathBuf) -> Result<(Model, usize)> {
    ensure!(matches!(file.version(), 1 | 2), "версия SAM {}", file.version());
    let mut h = file.require(6)?;
    let (meshes, materials, nodes, clips) = (h.u32()?, h.u32()? as usize, h.u32()? as usize, h.u32()?);
    let mut model = Model { dir, ..Model::default() };
    let mut r = file.require(3)?;
    ensure!(nodes <= i16::MAX as usize && r.remaining() == nodes * 82, "неверное число костей SAM");
    for _ in 0..nodes {
        let name = r.fixed_str(40)?;
        let parent = r.i16()? as i32;
        let (translation, rotation) = transform(&mut r)?;
        model.bones.push(Bone { name, parent, translation, rotation, inv_bind: [0.; 16] });
    }
    let mut bind = crate::anim::rest_pose(&model);
    for (m, bone) in bind.iter_mut().zip(&mut model.bones) {
        *m = m.inverse();
        bone.inv_bind = m.to_cols_array();
    }

    if clips > 0 {
        let mut r = file.require(4)?;
        for _ in 0..clips {
            let name = r.fixed_str(25)?;
            let (frames, fps, next) = (r.u32()? as usize, r.i32()?, r.i32()?);
            let mut changes = Vec::new();
            for _ in 0..r.u32()? {
                changes.push((r.i32()?, r.i16()?, r.i16()?));
            }
            ensure!(nodes > 0 && frames * nodes <= r.remaining() / 40, "обрезана анимация {name}");
            let mut keys = Vec::with_capacity(frames * nodes);
            for i in 0..frames * nodes {
                let (translation, rotation) = transform(&mut r)?;
                keys.push(Key { bone: (i % nodes) as i16, translation, rotation });
            }
            model.animations.push(Animation { name, frames, fps, next, changes, nodes, keys });
        }
    }

    let mut r = file.require(1)?;
    let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
    for i in 0..meshes {
        let mesh = read_mesh(&mut r, i, &bind, &model.animations)?;
        for v in &mesh.vertices {
            min = min.min(v.pos.into());
            max = max.max(v.pos.into());
        }
        model.meshes.push(mesh);
    }
    if min.x <= max.x {
        model.bbox_min = min.into();
        model.bbox_max = max.into();
    }
    ensure!(r.remaining() == 0, "лишние данные мешей SAM");
    Ok((model, materials))
}

fn transform(r: &mut Reader) -> Result<([f32; 3], [f32; 4])> {
    let t = r.vec3()?;
    let q = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
    r.bytes(12)?; // Convert не переносит масштаб.
    Ok((t, q))
}

fn read_mesh(r: &mut Reader, i: u32, bind: &[Mat4], clips: &[Animation]) -> Result<Mesh> {
    let (mut mesh_type, mat) = (r.i32()?, r.i16()?);
    let (count, faces) = (r.u32()? as usize, r.u32()? as usize);
    let mut node = r.i16()? as i32;
    let components = r.u32()? as usize;
    let mut headers = Reader::new(r.bytes(components * 8)?);
    ensure!(count * 32 + faces * 6 <= r.remaining(), "обрезан меш SAM {i}");
    let mut vertices = vec![Vertex { pos: [0.; 3], normal: [0.; 3], color: [255; 4], uv: [0.; 2], uv1: [0.; 2], uv2: [0.; 2] }; count];
    let mut influences = Vec::new();
    let mut local = Vec::new();
    for _ in 0..components {
        match (headers.i32()?, headers.i32()?) {
            (0, 12) => for v in &mut vertices { v.pos = r.vec3()?; },
            (1, 12) => for v in &mut vertices { v.normal = r.vec3()?; },
            (2, 4) => for v in &mut vertices {
                let c = r.bytes(4)?;
                v.color = [c[2], c[1], c[0], c[3]];
            },
            (uv @ 3..=5, 8) => for v in &mut vertices {
                let p = [r.f32()?, r.f32()?];
                if uv == 3 { v.uv = p; }
                if uv <= 4 { v.uv1 = p; }
                v.uv2 = p;
            },
            (20 | 21, size @ (12 | 16)) => { r.bytes(count * size as usize)?; } // Касательные как в GAM.
            (22, -1) => for v in &vertices {
                let mut inf = Influences::default();
                let n = r.u32()? as usize;
                ensure!(n <= inf.list.len(), "SAM: {n} влияний на вершину");
                inf.count = n as u16;
                for x in &mut inf.list[..n] {
                    x.bone = r.i16()?;
                    x.weight = r.f32()?;
                    let m = bind.get(x.bone as usize).context("неверная кость SAM")?;
                    x.offset = m.transform_point3(v.pos.into()).into();
                    x.normal = m.transform_vector3(v.normal.into()).into();
                }
                inf.list[..n].sort_by(|a, b| b.weight.total_cmp(&a.weight));
                influences.push(inf);
            },
            c => anyhow::bail!("неизвестный компонент SAM {c:?}"),
        }
    }
    if clips.is_empty() {
        mesh_type = MESH_STATIC;
    } else if mesh_type == MESH_SKIN {
        node = 0;
    } else if mesh_type == MESH_TRI {
        let m = bind.get(node as usize).context("неверная кость меша SAM")?;
        local = vertices.iter().map(|v| (m.transform_point3(v.pos.into()).into(), m.transform_vector3(v.normal.into()).into())).collect();
    }
    let indices: Vec<_> = r.bytes(faces * 6)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    ensure!(indices.iter().all(|&j| (j as usize) < count), "неверный индекс вершины SAM");
    Ok(Mesh { name: format!("mesh{i}"), mesh_type, node, material: mat.max(0) as usize, logo: mat < 0, vertices, indices, local, influences })
}

/// MeshesGroup::GetNextVariant перебирает сочетания от самых полных до пустого.
pub(crate) fn variants(n: u32, max: u32, min: u32) -> Result<Vec<Vec<u32>>> {
    let max = max.min(n);
    let mut out = Vec::new();
    for k in (min.min(max)..=max).rev() {
        let mut ids: Vec<_> = (0..k).collect();
        loop {
            ensure!(out.len() < 65536, "слишком много вариантов группы SAM");
            out.push(ids.clone());
            let Some(i) = (0..ids.len()).rev().find(|&i| ids[i] < n - k + i as u32) else { break };
            ids[i] += 1;
            for j in i+1..ids.len() { ids[j] = ids[j-1] + 1; }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_variants_keep_damage_order() {
        assert_eq!(variants(3, 2, 0).unwrap(), [vec![0, 1], vec![0, 2], vec![1, 2], vec![0], vec![1], vec![2], vec![]]);
        assert_eq!(variants(3, u32::MAX, u32::MAX).unwrap(), [vec![0, 1, 2]]);
    }

    #[test]
    fn sam_versions_keep_material_and_parent_bone() {
        for version in [1u32, 2] {
            let mut material = vec![0; 68];
            material.extend(1u32.to_le_bytes());
            material.extend(9u32.to_le_bytes());
            material.extend(b"embm_maskpaint.dds");
            material.resize(76 + 9 + 44, 0);
            material.extend(5u32.to_le_bytes());
            let mut geom = vec![0; 4 + 44];
            geom[0] = 1;
            if version == 2 { geom.extend(2u32.to_le_bytes()); }
            geom.extend(1u32.to_le_bytes());
            let mut header = vec![0; 16];
            header[4] = 1;
            header[8] = 2;
            let chunks = [(0xf001u32, b"DFT".to_vec()), (0xf002, version.to_le_bytes().to_vec()),
                (6, header), (3, vec![0; 164]), (1, vec![]), (2, material), (10, geom)];
            let mut bytes = b"ecbnt,t\0".to_vec();
            bytes.extend((chunks.len() as u32).to_le_bytes());
            let mut offset = (12 + 16 * chunks.len()) as u64;
            for (id, data) in &chunks {
                bytes.extend(id.to_le_bytes());
                bytes.extend((data.len() as u32).to_le_bytes());
                bytes.extend(offset.to_le_bytes());
                offset += data.len() as u64;
            }
            for (_, data) in chunks { bytes.extend(data); }
            let model = Model::parse(&bytes, PathBuf::new()).unwrap();
            assert_eq!(model.hier_geoms[0].1, 1);
            assert_eq!(model.skins[0][0].shader, "embm_mask");
            assert_eq!(model.skins[0][0].texture(TEX_MASK), Some("paint.dds"));
        }
    }
}
