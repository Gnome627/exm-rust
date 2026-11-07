//! Общая геометрия совместимых мешей статики для солнечной карты глубины.

use super::{gam, index_buffer, vertex_buffer, MaterialGpu, MeshGpu};
use std::collections::HashMap;

pub(super) struct Mesh {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    pub count: u32,
    pub format: wgpu::IndexFormat,
    pub material: usize,
}

fn combined(meshes: &[&gam::Mesh]) -> Option<(Vec<gam::Vertex>, Vec<u32>)> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for mesh in meshes {
        let base = u32::try_from(vertices.len()).ok()?;
        u32::try_from(vertices.len().checked_add(mesh.vertices.len())?).ok()?;
        for &index in &mesh.indices {
            // Повреждённые данные оставляем прежнему пути: индекс за границей меша не должен
            // после объединения попасть в вершины соседнего меша.
            if index as usize >= mesh.vertices.len() { return None }
            indices.push(base.checked_add(index as u32)?);
        }
        vertices.extend_from_slice(&mesh.vertices);
    }
    Some((vertices, indices))
}

/// Непрозрачные — общий проход без материала; вырезные/качающиеся — только с тем же материалом.
/// Вызывается на загрузке неанимированной статики, до потери CPU-геометрии.
pub(super) fn merge(device: &wgpu::Device, model: &gam::Model, meshes: &[MeshGpu], materials: &[MaterialGpu]) -> Option<Vec<Mesh>> {
    let mut groups: Vec<Vec<&MeshGpu>> = Vec::new();
    let mut slots = HashMap::new();
    for mesh in meshes {
        let material = materials.get(mesh.material)?;
        let key = (material.cutout || material.sway).then_some(mesh.material);
        let slot = *slots.entry(key).or_insert_with(|| { groups.push(Vec::new()); groups.len() - 1 });
        groups[slot].push(mesh);
    }
    if groups.iter().all(|g| g.len() == 1) { return None }
    groups.into_iter().map(|group| {
        let first = group[0];
        if group.len() == 1 {
            return Some(Mesh { vertices: first.vertices.clone(), indices: first.indices.clone(), count: first.index_count,
                format: wgpu::IndexFormat::Uint16, material: first.material });
        }
        let source: Option<Vec<_>> = group.iter().map(|m| model.meshes.get(m.source).filter(|src| src.indices.len() == m.index_count as usize)).collect();
        let (vertices, indices) = combined(&source?)?;
        Some(Mesh { vertices: vertex_buffer(device, &vertices), indices: index_buffer(device, &indices),
            count: u32::try_from(indices.len()).ok()?, format: wgpu::IndexFormat::Uint32, material: first.material })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(vertices: usize, marker: f32) -> gam::Mesh {
        let v = gam::Vertex { pos: [marker, 0.0, 0.0], uv: [0.25, 0.75], ..bytemuck::Zeroable::zeroed() };
        gam::Mesh { name: String::new(), mesh_type: 0, node: -1, material: 0, logo: false, vertices: vec![v; vertices],
            indices: vec![(vertices - 3) as u16, (vertices - 2) as u16, (vertices - 1) as u16], local: Vec::new(), influences: Vec::new() }
    }

    #[test]
    fn combined_keeps_triangles_and_attributes_beyond_u16_vertex_limit() {
        let a = mesh(40_000, 1.0);
        let b = mesh(40_000, 2.0);
        let (vertices, indices) = combined(&[&a, &b]).unwrap();
        assert_eq!(vertices.len(), 80_000);
        assert_eq!(indices, [39_997, 39_998, 39_999, 79_997, 79_998, 79_999]);
        let original: Vec<_> = [&a, &b].into_iter().flat_map(|m| m.indices.iter().map(|&i| m.vertices[i as usize])).collect();
        let merged: Vec<_> = indices.iter().map(|&i| vertices[i as usize]).collect();
        assert_eq!(bytemuck::cast_slice::<_, u8>(&original), bytemuck::cast_slice::<_, u8>(&merged));
    }

    #[test]
    fn invalid_index_does_not_reach_next_mesh() {
        let mut a = mesh(3, 1.0);
        let b = mesh(3, 2.0);
        a.indices[0] = 3;
        assert!(combined(&[&a, &b]).is_none());
    }
}
