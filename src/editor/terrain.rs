//! Генератор, кисти и выбор точки на треугольной сетке рельефа.

use crate::level::{Terrain, CELL};
use glam::{Vec2, Vec3};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Preset {
    Plains,
    Hills,
    Ridges,
}

impl Preset {
    pub(super) fn generate(self, n: usize, seed: u32) -> Vec<f32> {
        let (stretch, hills, ridge, relief) = match self {
            Self::Plains => (1.2, 0.40, 0.12, 120.0),
            Self::Hills => (1.35, 0.85, 0.22, 145.0),
            Self::Ridges => (2.6, 0.56, 0.72, 170.0),
        };
        let noise =
            |p, layer: u32| value_noise(p, seed.wrapping_add(layer.wrapping_mul(0x9e3779b9)));
        let mut heights = Vec::with_capacity(n * n);
        for row in 0..n {
            for col in 0..n {
                let p = Vec2::new(col as f32, row as f32) * (CELL / 820.0);
                let warp = Vec2::new(noise(p * 0.48, 1), noise(p * 0.48, 2)) * 0.72;
                let q = p + warp;
                let broad = noise(q * 0.44, 3);
                let hill = noise(q, 4) * 0.76 + noise(q * 2.1, 5) * 0.24;
                let along = Vec2::new(0.8 * q.x + 0.6 * q.y, -0.6 * q.x + 0.8 * q.y);
                let crest = 1.0 - noise(along * Vec2::new(1.15, 1.15 / stretch), 6).abs();
                let ridge_mask = smooth(0.5 + broad * 0.7);
                let coarse = broad * 0.48 + hill * hills + crest.powi(3) * ridge * ridge_mask;
                let detail = noise(p * 4.4, 7) * 0.058 + noise(p * 9.7, 8) * 0.018;
                heights.push(coarse + detail);
            }
        }
        let (lo, hi) = extent(&heights);
        let factor = relief / (hi - lo).max(f32::EPSILON);
        let center = (lo + hi) * 0.5;
        for height in &mut heights {
            *height = 300.0 + (*height - center) * factor;
        }
        heights
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn value_noise(p: Vec2, seed: u32) -> f32 {
    let base = p.floor();
    let t = p - base;
    let (x, z) = (base.x as i32, base.y as i32);
    let hash = |x: i32, z: i32| {
        let mut bits =
            seed ^ (x as u32).wrapping_mul(0x8da6b343) ^ (z as u32).wrapping_mul(0xd8163841);
        bits = (bits ^ (bits >> 16)).wrapping_mul(0x7feb352d);
        bits = (bits ^ (bits >> 15)).wrapping_mul(0x846ca68b);
        ((bits ^ (bits >> 16)) >> 8) as f32 / 8_388_608.0 - 1.0
    };
    let lerp = |a, b, t| a + (b - a) * t;
    let a = lerp(hash(x, z), hash(x + 1, z), smooth(t.x));
    let b = lerp(hash(x, z + 1), hash(x + 1, z + 1), smooth(t.x));
    lerp(a, b, smooth(t.y))
}

pub(super) fn extent(heights: &[f32]) -> (f32, f32) {
    heights
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &y| {
            (lo.min(y), hi.max(y))
        })
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Brush {
    Raise,
    Lower,
    Smooth,
    Flatten,
}

impl Brush {
    /// Мазок между соседними кадрами — полоса с круглыми концами. Сглаживание читает прежние
    /// высоты соседей, поэтому результат не зависит от порядка обхода узлов.
    pub(super) fn apply(
        self,
        terrain: &mut Terrain,
        from: Vec2,
        to: Vec2,
        radius: f32,
        amount: f32,
        target: f32,
    ) -> Option<Range<usize>> {
        let min = ((from.min(to) - radius) / CELL).floor().max(Vec2::ZERO);
        let max = ((from.max(to) + radius) / CELL)
            .ceil()
            .min(Vec2::splat((terrain.n - 1) as f32));
        let rows = min.y as usize..max.y as usize + 1;
        let segment = to - from;
        let length_sq = segment.length_squared().max(f32::EPSILON);
        let mut changes = Vec::new();
        for row in rows.clone() {
            for col in min.x as usize..=max.x as usize {
                let pos = Vec2::new(col as f32, row as f32) * CELL;
                let t = ((pos - from).dot(segment) / length_sq).clamp(0.0, 1.0);
                let weight = smooth(1.0 - pos.distance(from + segment * t) / radius);
                if weight == 0.0 {
                    continue;
                }
                let i = row * terrain.n + col;
                let y = terrain.heights[i];
                let adjust = |goal: f32| y + (goal - y) * (1.0 - (-amount * weight * 0.2).exp());
                let next = match self {
                    Self::Raise => y + amount * weight,
                    Self::Lower => y - amount * weight,
                    Self::Flatten => adjust(target),
                    Self::Smooth => {
                        let mut sum = 0.0;
                        for z in [row.saturating_sub(2), row, row + 2] {
                            for x in [col.saturating_sub(2), col, col + 2] {
                                sum += terrain.at(x, z);
                            }
                        }
                        adjust(sum / 9.0)
                    }
                };
                if next != y {
                    changes.push((i, next));
                }
            }
        }
        if changes.is_empty() {
            return None;
        }
        for (i, y) in changes {
            terrain.heights[i] = y;
        }
        Some(rows)
    }
}

/// Отрезки луча между линиями X, Z и X+Z лежат в пределах одного треугольника.
/// На каждом отрезке разность высоты луча и земли линейна.
pub(super) fn pick(terrain: &Terrain, origin: Vec3, direction: Vec3, far: f32) -> Option<Vec3> {
    let edge = (terrain.n - 1) as f32 * CELL;
    let mut start = 0.0_f32;
    let mut end = far;
    for (p, d) in [(origin.x, direction.x), (origin.z, direction.z)] {
        if d.abs() < 1e-7 {
            if !(0.0..=edge).contains(&p) {
                return None;
            }
        } else {
            let a = -p / d;
            let b = (edge - p) / d;
            start = start.max(a.min(b));
            end = end.min(a.max(b));
        }
    }
    if start > end {
        return None;
    }
    let mut crossings = [
        GridLines::new(origin.x, direction.x, start),
        GridLines::new(origin.z, direction.z, start),
        GridLines::new(origin.x + origin.z, direction.x + direction.z, start),
    ];
    let difference = |t| {
        let p: Vec3 = origin + direction * t;
        p.y - terrain.surface(p.x, p.z)
    };
    let mut a = start;
    let mut ya = difference(a);
    while a < end {
        let b = crossings.iter().fold(end, |b, grid| b.min(grid.next));
        let yb = difference(b);
        if ya >= 0.0 && yb <= 0.0 {
            let t = if yb == ya {
                a
            } else {
                a + (b - a) * ya / (ya - yb)
            };
            return Some(origin + direction * t);
        }
        for grid in &mut crossings {
            if grid.next <= b {
                grid.next += grid.step;
            }
        }
        a = b;
        ya = yb;
    }
    None
}

struct GridLines {
    next: f32,
    step: f32,
}

impl GridLines {
    fn new(origin: f32, direction: f32, start: f32) -> Self {
        if direction.abs() < 1e-7 {
            return Self {
                next: f32::INFINITY,
                step: f32::INFINITY,
            };
        }
        let p = (origin + direction * start) / CELL;
        let line = if direction > 0.0 {
            p.floor() + 1.0
        } else {
            p.ceil() - 1.0
        };
        Self {
            next: ((line * CELL - origin) / direction).max(start),
            step: CELL / direction.abs(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_presets_match_reference_relief() {
        for (preset, expected) in [
            (Preset::Plains, 120.0),
            (Preset::Hills, 145.0),
            (Preset::Ridges, 170.0),
        ] {
            let a = preset.generate(512, 7);
            let (lo, hi) = extent(&a);
            assert!((hi - lo - expected).abs() < 0.001);
            assert_eq!(a, preset.generate(512, 7));
            assert_ne!(a, preset.generate(512, 8));
        }
    }

    #[test]
    fn ray_hits_the_drawn_diagonal_and_nearest_slope() {
        let terrain = Terrain {
            n: 3,
            heights: vec![0.0, 0.0, 0.0, 0.0, 16.0, 0.0, 0.0, 0.0, 0.0],
        };
        let hit = pick(&terrain, Vec3::new(6.0, 20.0, 6.0), -Vec3::Y, 100.0).unwrap();
        assert!((hit.y - 8.0).abs() < 0.001);
        let hit = pick(&terrain, Vec3::new(-4.0, 8.0, 8.0), Vec3::X, 100.0).unwrap();
        assert!((hit.x - 4.0).abs() < 0.001);
        assert!(pick(&terrain, Vec3::new(-4.0, 8.0, 8.0), -Vec3::Y, 100.0).is_none());
    }

    #[test]
    fn brushes_cover_the_path_and_stay_local() {
        let mut terrain = Terrain {
            n: 16,
            heights: vec![200.0; 256],
        };
        let from = Vec2::new(16.0, 40.0);
        let to = Vec2::new(96.0, 40.0);
        Brush::Raise.apply(&mut terrain, from, to, 16.0, 20.0, 0.0);
        assert_eq!(terrain.at(7, 5), 220.0);
        assert_eq!(terrain.at(7, 3), 200.0);
        Brush::Smooth.apply(&mut terrain, from, to, 16.0, 20.0, 0.0);
        assert!(terrain.at(7, 5) < 220.0 && terrain.at(7, 5) > 200.0);
        Brush::Flatten.apply(&mut terrain, from, to, 16.0, 100.0, 250.0);
        assert!((terrain.at(7, 5) - 250.0).abs() < 0.001);
        Brush::Lower.apply(&mut terrain, from, to, 16.0, 20.0, 0.0);
        assert!((terrain.at(7, 5) - 230.0).abs() < 0.001);
    }
}
