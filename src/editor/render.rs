//! Обновление сетки и положения кисти в общем рендере сцены.

use super::{terrain_chunk_bounds, Renderer, TERRAIN_BLOCK};
use crate::level::CELL;

impl Renderer {
    pub(crate) fn editor_brush(&mut self, brush: Option<(glam::Vec2, f32)>) {
        // Обзор всей карты с высоты должен показывать дальнюю сторону даже при игровом коротком тумане.
        let world = self.globals.params[0];
        self.globals.params[2] = world * 0.8;
        self.globals.params[3] = world * 2.0;
        self.globals.editor_brush = brush.map_or([0.0, 0.0, 0.0, 1.0], |(pos, radius)| {
            [pos.x, pos.y, radius, 1.0]
        });
    }

    /// В режиме редактора геометрия и текстура используют одну сетку без береговой поправки.
    /// Меняются строки вершин и границы затронутых блоков, индексы и привязки остаются общими.
    pub(crate) fn update_editor_terrain(
        &mut self,
        terrain: &crate::level::Terrain,
        rows: std::ops::Range<usize>,
    ) {
        let n = terrain.n;
        let heights = &terrain.heights[rows.start * n..rows.end * n];
        let mut vertices = Vec::with_capacity(heights.len());
        for (i, &height) in heights.iter().enumerate() {
            vertices.push([
                (i % n) as f32 * CELL,
                height,
                (rows.start + i / n) as f32 * CELL,
            ]);
        }
        self.queue.write_buffer(
            &self.terrain_vertices,
            (rows.start * n * 12) as u64,
            bytemuck::cast_slice(&vertices),
        );
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.terrain_heights,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: rows.start as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(heights),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(n as u32 * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: n as u32,
                height: rows.len() as u32,
                depth_or_array_layers: 1,
            },
        );
        let cols = (n - 1).div_ceil(TERRAIN_BLOCK);
        for row in (rows.start.saturating_sub(1) / TERRAIN_BLOCK)
            ..=(rows.end - 1).min(n - 2) / TERRAIN_BLOCK
        {
            for col in 0..cols {
                let chunk = &mut self.terrain_chunks[row * cols + col];
                (chunk.center, chunk.radius) = terrain_chunk_bounds(
                    n,
                    &terrain.heights,
                    col * TERRAIN_BLOCK,
                    row * TERRAIN_BLOCK,
                );
            }
        }
    }
}
