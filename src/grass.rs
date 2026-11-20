//! Трава: `grass.xml` — вопреки расширению двоичный контейнер `ecbnt` (тип `Grass`) со всеми
//! кустиками карты поимённо. Формат снят в vibemapper и сходится на всех картах байт в байт.

use crate::formats::tagged::Tagged;
use crate::game::Game;
use crate::level::Terrain;
use crate::roads::RoadBatch;
use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Плечо выборки склона под кустиком, м: половина клетки рельефа, чтобы пучок на стыке двух треугольников брал их
/// средний наклон, а не один из них.
const SLOPE_STEP: f32 = 4.0;
/// Клетка сетки треугольников полотна дорог, м.
const ROAD_CELL: f32 = 16.0;

pub struct GrassKind {
    /// Файл модели кустика.
    pub model: PathBuf,
    /// Матрицы кустиков: поворот вокруг Y, равномерный масштаб, позиция.
    pub instances: Vec<[f32; 16]>,
}

/// Высота кустика в файле местами не та (ошибка карт оригинала: на r1m1 776 кустиков висят выше полуметра, до 4 м,
/// тысячи утоплены) — низ ставится на нарисованную поверхность рельефа под ним.
///
/// Лучше оригинала (решение пользователя 26.10.2026): у оригинала пучок стоит горизонтально и на склоне одним краем
/// уходит в землю, другим висит — склоны r3m1 идут ступеньками. Здесь основание пучка сдвигом ложится на плоскость
/// склона, стебли остаются отвесными. Кустики на полотне дорог (обрывы не в счёт) не ставятся.
pub fn load(game: &Game, path: &Path, terrain: &Terrain, roads: &[RoadBatch]) -> Result<Vec<GrassKind>> {
    let on_road = RoadMask::new(roads);
    let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
    let file = Tagged::parse(&bytes).with_context(|| format!("{}", path.display()))?;
    // В версии 1 (отладочные карты) у кустика нет размера.
    let has_size = file.version() >= 2;

    let mut header = file.require(1)?;
    let model_count = header.u32()? as usize;
    let cell_count = header.u32()? as usize;

    let names = file.require(2)?;
    let mut kinds: Vec<GrassKind> = names
        .rest()
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .take(model_count)
        .map(|s| {
            // В путях записано `.sam`, на диске лежат скомпилированные `.gam`.
            let name = String::from_utf8_lossy(s).replace('\\', "/");
            let mut model = game.root.join(name);
            if model.extension().is_some_and(|e| e.eq_ignore_ascii_case("sam")) {
                model.set_extension("gam");
            }
            GrassKind { model, instances: Vec::new() }
        })
        .collect();

    let mut r = file.require(3)?;
    for _ in 0..cell_count {
        let _cell = r.u32()?;
        let groups = r.u32()?;
        r.u32()?;
        for _ in 0..groups {
            let kind = r.u32()? as usize;
            let count = r.u32()? as usize;
            for _ in 0..count {
                let mut pos = Vec3::from(r.vec3()?);
                pos.y = terrain.surface(pos.x, pos.z);
                let size = if has_size { r.f32()? } else { 1.0 };
                let (dx, dz) = (r.f32()?, r.f32()?);
                if on_road.contains(pos.x, pos.z) {
                    continue;
                }
                let slope = slope_at(terrain, pos);
                if too_steep(slope) {
                    continue;
                }
                if let Some(k) = kinds.get_mut(kind) {
                    let m = slope_shear(pos, slope) * Mat4::from_scale_rotation_translation(Vec3::splat(size), Quat::from_rotation_y(dx.atan2(dz)), Vec3::ZERO);
                    k.instances.push(m.to_cols_array());
                }
            }
        }
    }
    kinds.retain(|k| !k.instances.is_empty());
    Ok(kinds)
}

/// Уклон рельефа под кустиком (gx, gz) — средний по плечу `SLOPE_STEP`.
fn slope_at(terrain: &Terrain, pos: Vec3) -> Vec2 {
    let h = |x: f32, z: f32| terrain.surface(x, z);
    let gx = (h(pos.x + SLOPE_STEP, pos.z) - h(pos.x - SLOPE_STEP, pos.z)) / (2.0 * SLOPE_STEP);
    let gz = (h(pos.x, pos.z + SLOPE_STEP) - h(pos.x, pos.z - SLOPE_STEP)) / (2.0 * SLOPE_STEP);
    Vec2::new(gx, gz)
}

/// Самый пологий склон, на котором трава уже не ставится, градусы. Отступление от оригинала (решение пользователя
/// 06.11.2026, №172): кустики `grass.xml` стоят и на обрывах, а там отвесные стебли на крутой плоскости выглядят плохо.
const MAX_SLOPE_DEG: f32 = 54.0;

/// Склон под кустиком не круче `MAX_SLOPE_DEG`? Угол — по тому же среднему уклону, по которому кладётся основание.
fn too_steep(slope: Vec2) -> bool {
    slope.length() >= MAX_SLOPE_DEG.to_radians().tan()
}

/// Перенос в точку и сдвиг по склону: `y += gx·x + gz·z`, где (gx, gz) — уклон рельефа под кустиком.
fn slope_shear(pos: Vec3, slope: Vec2) -> Mat4 {
    Mat4::from_cols(Vec4::new(1.0, slope.x, 0.0, 0.0), Vec4::Y, Vec4::new(0.0, slope.y, 1.0, 0.0), pos.extend(1.0))
}

/// Треугольники полотна дорог в плане, разложенные по клеткам.
struct RoadMask {
    tris: Vec<[Vec2; 3]>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl RoadMask {
    fn new(roads: &[RoadBatch]) -> Self {
        let mut mask = RoadMask { tris: Vec::new(), cells: HashMap::new() };
        for batch in roads.iter().filter(|b| b.ground) {
            for t in batch.indices.chunks_exact(3) {
                let p = [t[0], t[1], t[2]].map(|i| {
                    let v = batch.vertices[i as usize].pos;
                    Vec2::new(v[0], v[2])
                });
                let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
                let id = mask.tris.len() as u32;
                mask.tris.push(p);
                for cx in (lo.x / ROAD_CELL).floor() as i32..=(hi.x / ROAD_CELL).floor() as i32 {
                    for cz in (lo.y / ROAD_CELL).floor() as i32..=(hi.y / ROAD_CELL).floor() as i32 {
                        mask.cells.entry((cx, cz)).or_default().push(id);
                    }
                }
            }
        }
        mask
    }

    fn contains(&self, x: f32, z: f32) -> bool {
        let p = Vec2::new(x, z);
        let Some(ids) = self.cells.get(&((x / ROAD_CELL).floor() as i32, (z / ROAD_CELL).floor() as i32)) else { return false };
        ids.iter().any(|&i| {
            let [a, b, c] = self.tris[i as usize];
            let side = |u: Vec2, v: Vec2| (v - u).perp_dot(p - u);
            let (d0, d1, d2) = (side(a, b), side(b, c), side(c, a));
            (d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0) || (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::gam::Vertex;

    #[test]
    fn tuft_base_lies_on_slope() {
        // Наклонная плоскость y = 0,5·x + 0,25·z: край основания пучка в 1,5 м от середины — на земле, стебель отвесен.
        let n = 32;
        let heights = (0..n * n).map(|i| 0.5 * ((i % n) as f32 * 8.0) + 0.25 * ((i / n) as f32 * 8.0)).collect();
        let terrain = Terrain { n, heights };
        let pos = Vec3::new(100.0, terrain.surface(100.0, 100.0), 100.0);
        let m = slope_shear(pos, slope_at(&terrain, pos));
        let edge = m.transform_point3(Vec3::new(1.5, 0.0, -1.0));
        assert!((edge.y - terrain.surface(edge.x, edge.z)).abs() < 1e-3);
        let up = m.transform_vector3(Vec3::Y);
        assert_eq!(up, Vec3::Y);
    }

    #[test]
    fn no_grass_on_slopes_of_54_degrees_and_more() {
        // Склон по x с тангенсом 1,30 (52,4°) — трава есть, 1,40 (54,5°) — нет; уклон по двум осям складывается.
        let at = |gx: f32, gz: f32| {
            let n = 32;
            let heights = (0..n * n).map(|i| gx * ((i % n) as f32 * 8.0) + gz * ((i / n) as f32 * 8.0)).collect();
            let terrain = Terrain { n, heights };
            too_steep(slope_at(&terrain, Vec3::new(100.0, 0.0, 100.0)))
        };
        assert!(!at(1.30, 0.0));
        assert!(at(1.40, 0.0));
        assert!(at(1.0, 1.0)); // √2 = 1,41 — 54,7°
        assert!(!at(0.0, 0.0));
    }

    #[test]
    fn road_mask_takes_only_road_surface() {
        let vertex = |x: f32, z: f32| Vertex { pos: [x, 0.0, z], normal: [0.0, 1.0, 0.0], uv: [0.0; 2], color: [255; 4], uv1: [0.0; 2], uv2: [0.0; 2] };
        let batch = |ground| RoadBatch {
            texture: None,
            ground,
            detail: None,
            soft_detail: false,
            trace: None,
            vertices: vec![vertex(0.0, 0.0), vertex(40.0, 0.0), vertex(0.0, 40.0)],
            indices: vec![0, 1, 2],
        };
        let road = RoadMask::new(&[batch(true)]);
        assert!(road.contains(10.0, 10.0));
        assert!(!road.contains(30.0, 30.0));
        // Обрыв — не полотно.
        assert!(!RoadMask::new(&[batch(false)]).contains(10.0, 10.0));
    }
}
