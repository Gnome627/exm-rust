//! Вертикальная проекция треугольников машины и расстояние до открытой земли.

use glam::{Vec2, Vec3};

pub(super) const COUNT: usize = 3;
const SIDE: usize = 32;
const CELLS: usize = SIDE * SIDE;

#[derive(Clone, Copy)]
pub(super) struct Grid {
    origin: Vec2,
    cell: Vec2,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct Projection {
    // Минимальный xz и размер ячейки вдоль каждой оси.
    bounds: [f32; 4],
    origin: [f32; 4],
    axis_height: [f32; 4],
    // Высота низа меша над опорной отметкой и расстояние до края, оба в мм.
    samples: [[u32; 4]; CELLS / 4],
}

impl Projection {
    pub(super) fn placed(mut self, center: Vec3, right: Vec2) -> Self {
        self.origin = center.extend(0.0).into();
        self.axis_height[0] = right.x;
        self.axis_height[1] = right.y;
        self
    }
}

/// Рабочие буферы проекции переиспользуются между машинами и кадрами.
#[derive(Default)]
pub(super) struct Raster {
    points: Vec<Vec3>,
    indices: Vec<u32>,
    cells: Vec<Vec2>,
}

pub(super) type Grids = [Option<((u32, u32), Grid)>; COUNT];
pub(super) type Placements = [Option<((u32, u32), Vec3, Vec2)>; COUNT];

pub(super) struct Frame {
    pub rasters: [Raster; COUNT],
    pub grids: Grids,
    pub projections: [Projection; COUNT],
    pub ms: f64,
}

impl Frame {
    pub(super) fn project(mut rasters: [Raster; COUNT], placements: Placements, previous: Grids) -> Self {
        let started = std::time::Instant::now();
        let mut projections: [Projection; COUNT] = bytemuck::Zeroable::zeroed();
        let mut grids = [None; COUNT];
        for (slot, place) in placements.into_iter().enumerate() {
            let Some((body, center, right)) = place else { continue };
            let grid = previous.iter().flatten().find_map(|(id, grid)| (*id == body).then_some(*grid));
            if let Some((projection, grid)) = rasters[slot].project(grid) {
                projections[slot] = projection.placed(center, right);
                grids[slot] = Some((body, grid));
            }
        }
        Self { rasters, grids, projections, ms: started.elapsed().as_secs_f64() * 1000.0 }
    }
}

impl Raster {
    pub(super) fn clear(&mut self) {
        self.points.clear();
        self.indices.clear();
    }

    pub(super) fn add_mesh(&mut self, points: impl Iterator<Item = Vec3>, indices: &[u16]) {
        let offset = self.points.len() as u32;
        self.points.extend(points);
        // Как и раньше, неполный треугольник в хвосте меша пропускается.
        self.indices.extend(indices[..indices.len() / 3 * 3].iter().map(|&i| offset + u32::from(i)));
    }

    pub(super) fn project(&mut self, previous: Option<Grid>) -> Option<(Projection, Grid)> {
        // Границы строятся по вершинам треугольников. Неиспользуемые вершины не
        // должны расширять сетку и менять отпечаток.
        let mut low = Vec3::splat(f32::INFINITY);
        let mut high = Vec3::splat(f32::NEG_INFINITY);
        for &index in &self.indices {
            let p = self.points[index as usize];
            low = low.min(p);
            high = high.max(p);
        }
        project(&self.points, &self.indices, &mut self.cells, low, high, previous)
    }
}

fn project(points: &[Vec3], indices: &[u32], cells: &mut Vec<Vec2>, low: Vec3, high: Vec3, previous: Option<Grid>) -> Option<(Projection, Grid)> {
    let lo = Vec2::new(low.x, low.z);
    let hi = Vec2::new(high.x, high.z);
    let size = hi - lo;
    if !size.is_finite() || size.min_element() <= 0.0 {
        return None;
    }
    // Перекос подвески и поворот башни меняют габариты. Пока меш помещается,
    // держим центры ячеек на прежних местах относительно шасси.
    let grid = previous.filter(|g| {
        lo.cmpge(g.origin + g.cell).all()
            && hi.cmple(g.origin + g.cell * (SIDE - 1) as f32).all()
    }).unwrap_or_else(|| {
        let cell = size / (SIDE - 6) as f32;
        Grid { origin: lo - 3.0 * cell, cell }
    });
    let Grid { origin, cell } = grid;
    let mut floor = [f32::INFINITY; CELLS];
    // Общие вершины переводятся в координаты сетки один раз.
    cells.clear();
    cells.extend(points.iter().map(|v| (Vec2::new(v.x, v.z) - origin) / cell - Vec2::splat(0.5)));
    for &[ia, ib, ic] in indices.as_chunks::<3>().0 {
        let [a, b, c] = [cells[ia as usize], cells[ib as usize], cells[ic as usize]];
        let ab = b - a;
        let ac = c - a;
        let area = ab.perp_dot(ac);
        if area.abs() < 1e-6 {
            continue;
        }
        let lo = a.min(b).min(c).ceil().max(Vec2::ZERO);
        let hi = a.max(b).max(c).floor().min(Vec2::splat((SIDE - 1) as f32));
        if lo.x > hi.x || lo.y > hi.y {
            continue;
        }
        for y in lo.y as usize..=hi.y as usize {
            for x in lo.x as usize..=hi.x as usize {
                let d = Vec2::new(x as f32, y as f32) - a;
                let u = d.perp_dot(ac) / area;
                let v = ab.perp_dot(d) / area;
                // Общая кромка двух треугольников не должна оставлять пустую ячейку из-за округления.
                if u >= -1e-5 && v >= -1e-5 && u + v <= 1.0 + 1e-5 {
                    let ay = points[ia as usize].y;
                    let height = ay + u * (points[ib as usize].y - ay) + v * (points[ic as usize].y - ay);
                    let index = y * SIDE + x;
                    floor[index] = floor[index].min(height);
                }
            }
        }
    }
    // Восемь соседей в двух проходах. Бесконечная рамка исключает
    // соседей за пределами сетки без проверки координат при каждой выборке.
    const STRIDE: usize = SIDE + 2;
    let mut distance = [f32::INFINITY; STRIDE * STRIDE];
    let diagonal = cell.length();
    let angular_correction = (0.5 * (cell.max_element() / cell.min_element()).atan()).cos();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let i = (y + 1) * STRIDE + x + 1;
            let initial = if floor[y * SIDE + x].is_finite() { f32::INFINITY } else { 0.0 };
            distance[i] = initial.min(distance[i - 1] + cell.x)
                .min(distance[i - STRIDE - 1] + diagonal)
                .min(distance[i - STRIDE] + cell.y)
                .min(distance[i - STRIDE + 1] + diagonal);
        }
    }
    for y in (1..=SIDE).rev() {
        for x in (1..=SIDE).rev() {
            let i = y * STRIDE + x;
            distance[i] = distance[i].min(distance[i + 1] + cell.x)
                .min(distance[i + STRIDE + 1] + diagonal)
                .min(distance[i + STRIDE] + cell.y)
                .min(distance[i + STRIDE - 1] + diagonal);
        }
    }
    let samples = std::array::from_fn(|i| std::array::from_fn(|lane| {
        let index = 4 * i + lane;
        if !floor[index].is_finite() {
            return 0;
        }
        // Расстояние до центра пустой ячейки уменьшаем на её полудиагональ.
        let mm = ((distance[(index / SIDE + 1) * STRIDE + index % SIDE + 1] * angular_correction - 0.5 * diagonal).max(0.0) * 1000.0).min(65535.0) as u32;
        (mm << 16) | ((floor[index] - low.y).max(0.0) * 1000.0).min(65535.0) as u32
    }));
    let projection = Projection { bounds: [origin.x, origin.y, cell.x, cell.y], origin: [0.0; 4], axis_height: [1.0, 0.0, low.y, 0.0], samples };
    Some((projection, grid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_keeps_holes_and_uses_lowest_mesh() {
        let lower = [Vec3::ZERO, Vec3::new(4.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 4.0)];
        let upper = lower.map(|v| v + Vec3::Y);
        let high = Vec3::new(4.0, 1.0, 4.0);
        let mut raster = Raster::default();
        // Общие индексы и неиспользуемая вершина за границей отпечатка.
        raster.add_mesh(upper.into_iter().chain(lower).chain([high * 10.0]), &[0, 1, 2, 3, 4, 5, 5, 4, 3]);
        let (result, grid) = raster.project(None).unwrap();
        let sample = |x, y| {
            let index: usize = y * SIDE + x;
            result.samples[index / 4][index % 4]
        };
        assert_eq!(sample(23, 23), 0);
        assert_eq!(sample(0, 6), 0);
        assert_eq!(sample(6, 6) & 65535, 0);
        assert!(sample(6, 6) >> 16 > 400);
        let (next, _) = raster.project(Some(grid)).unwrap();
        assert_eq!(next.bounds, result.bounds);
        assert_eq!(next.samples, result.samples);
    }
}
