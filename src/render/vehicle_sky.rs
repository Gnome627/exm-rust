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

pub(super) fn project(triangles: &[[Vec3; 3]], low: Vec3, high: Vec3, previous: Option<Grid>) -> Option<(Projection, Grid)> {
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
    for triangle in triangles {
        let [a, b, c] = triangle.map(|v| (Vec2::new(v.x, v.z) - origin) / cell - Vec2::splat(0.5));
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
                    let height = triangle[0].y + u * (triangle[1].y - triangle[0].y) + v * (triangle[2].y - triangle[0].y);
                    let index = y * SIDE + x;
                    floor[index] = floor[index].min(height);
                }
            }
        }
    }
    // Восемь соседей в двух проходах дают расстояние до ближайшей пустой ячейки.
    let mut distance = floor.map(|h| if h.is_finite() { f32::INFINITY } else { 0.0 });
    let diagonal = cell.length();
    let angular_correction = (0.5 * (cell.max_element() / cell.min_element()).atan()).cos();
    for (start, step) in [(0, 1), (CELLS as isize - 1, -1)] {
        for i in 0..CELLS {
            let index = (start + i as isize * step) as usize;
            let x = (index % SIDE) as isize;
            let y = (index / SIDE) as isize;
            for (dx, dy, cost) in [(-1, 0, cell.x), (-1, -1, diagonal), (0, -1, cell.y), (1, -1, diagonal)] {
                let (nx, ny) = (x + dx * step, y + dy * step);
                if (0..SIDE as isize).contains(&nx) && (0..SIDE as isize).contains(&ny) {
                    distance[index] = distance[index].min(distance[ny as usize * SIDE + nx as usize] + cost);
                }
            }
        }
    }
    let samples = std::array::from_fn(|i| std::array::from_fn(|lane| {
        let index = 4 * i + lane;
        if !floor[index].is_finite() {
            return 0;
        }
        // Расстояние до центра пустой ячейки уменьшаем на её полудиагональ.
        let mm = ((distance[index] * angular_correction - 0.5 * diagonal).max(0.0) * 1000.0).min(65535.0) as u32;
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
        let (result, grid) = project(&[upper, lower], Vec3::ZERO, high, None).unwrap();
        let sample = |x, y| {
            let index: usize = y * SIDE + x;
            result.samples[index / 4][index % 4]
        };
        assert_eq!(sample(23, 23), 0);
        assert_eq!(sample(0, 6), 0);
        assert_eq!(sample(6, 6) & 65535, 0);
        assert!(sample(6, 6) >> 16 > 400);
        let (next, _) = project(&[upper, lower], Vec3::ZERO, high + Vec3::X * 0.1, Some(grid)).unwrap();
        assert_eq!(next.bounds, result.bounds);
        assert_eq!(next.samples, result.samples);
    }
}
