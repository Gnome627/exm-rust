//! Лужи в дождь (№319, решение пользователя 19.11.2026; у оригинала нет): где на карте может стоять вода — общее для
//! рендера (`render/puddles.wgsl`) и боя (брызги колёс в лужах, `Drive::wheel_splashes`). Шум, низины и грунт здесь —
//! те же, что в шейдере: меняя одно, менять и другое, иначе брызги разойдутся с нарисованными лужами.

use crate::game::Game;
use crate::level::Level;

/// Шаг сетки высот, м (`level::CELL`).
const CELL: f32 = 8.0;
/// Сторона клетки тайлов, м.
const TILE: f32 = 32.0;
/// Окрестность низины, узлов сетки высот: ±2 — квадрат 40 м, порядка крупной лужи.
const BASIN_RADIUS: usize = 2;
/// Насколько узел ниже средней окрестности, м: с первого лужи могут быть (ровное — чуть выше нуля), со второго — во
/// всю силу. Выше средней больше первого — выпуклость, луж нет.
const BASIN_FROM: f32 = -0.1;
const BASIN_TO: f32 = 0.3;
/// Размер пятен шума, м (`PUDDLE_SIZE`, `PUDDLE_DETAIL` в `puddles.wgsl`).
const SIZE: f32 = 10.0;
const DETAIL: f32 = 3.5;
/// Доля ровной земли с грунтом под лужами при полной мокрости. Мало крупных — решение пользователя 19.11.2026: при 25%
/// и пятнах 6 м (0.0.14.5–0.0.14.6) мелкие лужи были «засилием». `EXM_PUDDLE_AREA` — подбор в прогоне.
pub const AREA: f32 = 0.15;

pub fn area() -> f32 {
    static AREA_SET: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *AREA_SET.get_or_init(|| std::env::var("EXM_PUDDLE_AREA").ok().and_then(|v| v.parse().ok()).map_or(AREA, |v: f32| v.clamp(0.0, 0.3)))
}

/// Держит ли грунт тайла воду, по номеру палитры карты. Тип — как у физики (`Physics::load_soil`): `TilesProps.xml`,
/// свой `type` тайла, неизвестный — трава. Вода стоит на земле и камне (`GROUND_GENERAL`, `ROCK_GENERAL`: грунт, бетон,
/// асфальт), траву и песок она пропитывает.
pub fn water_tiles(game: &Game, level: &Level) -> Vec<bool> {
    let Ok(doc) = crate::formats::xml::load(&game.root.join("data/tiles/TilesProps.xml")) else { return vec![false; level.tiles.palette.len()] };
    let tiles = doc.child("tiles");
    level
        .tiles
        .palette
        .iter()
        .map(|path| {
            let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
            let name = file.split('.').next().unwrap_or(file);
            let kind = tiles.and_then(|ts| ts.children.iter().find(|c| c.name.eq_ignore_ascii_case(name))).and_then(|e| e.attr("type"));
            matches!(kind.map(str::trim), Some("GROUND_GENERAL" | "ROCK_GENERAL"))
        })
        .collect()
}

/// Карта низин по сетке высот (`n`×`n`, строки по z): 0…255 на узел — насколько узел ниже средней окрестности
/// ±[`BASIN_RADIUS`] (в 0.0.14.8 лужи ложились и на выпуклости рельефа и дорог). Средняя — суммами по прямоугольникам.
pub fn basins(n: usize, heights: &[f32]) -> Vec<u8> {
    if n == 0 || heights.len() < n * n {
        return vec![0; n * n];
    }
    // Суммы по прямоугольнику от начала: `sum[(r+1)(n+1) + c+1]` — узлы строк ≤ r и столбцов ≤ c.
    let w = n + 1;
    let mut sum = vec![0f64; w * w];
    for r in 0..n {
        let mut row = 0f64;
        for c in 0..n {
            row += heights[r * n + c] as f64;
            sum[(r + 1) * w + c + 1] = sum[r * w + c + 1] + row;
        }
    }
    let mut out = vec![0u8; n * n];
    for r in 0..n {
        let (r0, r1) = (r.saturating_sub(BASIN_RADIUS), (r + BASIN_RADIUS).min(n - 1) + 1);
        for c in 0..n {
            let (c0, c1) = (c.saturating_sub(BASIN_RADIUS), (c + BASIN_RADIUS).min(n - 1) + 1);
            let total = sum[r1 * w + c1] - sum[r0 * w + c1] - sum[r1 * w + c0] + sum[r0 * w + c0];
            let mean = total / ((r1 - r0) * (c1 - c0)) as f64;
            let below = (mean - heights[r * n + c] as f64) as f32;
            out[r * n + c] = (smooth(BASIN_FROM, BASIN_TO, below) * 255.0).round() as u8;
        }
    }
    out
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// `puddle_hash` шейдера.
fn hash(x: f32, y: f32) -> f32 {
    let (mut a, mut b, mut c) = (fract(x * 0.1031), fract(y * 0.1031), fract(x * 0.1031));
    let d = a * (b + 33.33) + b * (c + 33.33) + c * (a + 33.33);
    (a, b, c) = (a + d, b + d, c + d);
    fract((a + b) * c)
}

/// `puddle_value` шейдера.
fn value(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (a, b) = (hash(ix, iy), hash(ix + 1.0, iy));
    let (c, d) = (hash(ix, iy + 1.0), hash(ix + 1.0, iy + 1.0));
    let top = a + (b - a) * ux;
    top + (c + (d - c) * ux - top) * uy
}

/// Где на карте может стоять вода: низины и грунт — для боя, как их видит шейдер.
pub struct Field {
    n: usize,
    basins: Vec<u8>,
    side: usize,
    cells: Vec<u8>,
    water: Vec<bool>,
}

impl Field {
    pub fn new(game: &Game, level: &Level) -> Field {
        Field {
            n: level.terrain.n,
            basins: basins(level.terrain.n, &level.terrain.heights),
            side: level.tiles.side,
            cells: level.tiles.cells.clone(),
            water: water_tiles(game, level),
        }
    }

    /// Низина в точке 0…1 — как выборка с фильтрацией текстуры `puddle_basin_map`.
    fn basin(&self, x: f32, z: f32) -> f32 {
        if self.n == 0 {
            return 0.0;
        }
        let max = (self.n - 1) as f32;
        let (fx, fz) = ((x / CELL).clamp(0.0, max), (z / CELL).clamp(0.0, max));
        let (c, r) = (fx.floor() as usize, fz.floor() as usize);
        let (c1, r1) = ((c + 1).min(self.n - 1), (r + 1).min(self.n - 1));
        let (tx, tz) = (fx - c as f32, fz - r as f32);
        let at = |c: usize, r: usize| self.basins[r * self.n + c] as f32 / 255.0;
        let top = at(c, r) + (at(c1, r) - at(c, r)) * tx;
        top + (at(c, r1) + (at(c1, r1) - at(c, r1)) * tx - top) * tz
    }

    /// Держит ли грунт воду (`puddle_soil` шейдера): по четырём соседним клеткам тайлов с весами их рисунка.
    fn soil(&self, x: f32, z: f32) -> f32 {
        if self.side == 0 {
            return 0.0;
        }
        let (px, pz) = (x / TILE - 0.5, z / TILE - 0.5);
        let (bx, bz) = (px.floor(), pz.floor());
        let (fx, fz) = (px - bx, pz - bz);
        let last = self.side as i64 - 1;
        let at = |dx: i64, dz: i64| {
            let (cx, cz) = ((bx as i64 + dx).clamp(0, last) as usize, (bz as i64 + dz).clamp(0, last) as usize);
            let layer = self.cells[cz * self.side + cx] as usize;
            self.water.get(layer).copied().unwrap_or(false) as u8 as f32
        };
        let top = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
        top + (at(0, 1) + (at(1, 1) - at(0, 1)) * fx - top) * fz
    }

    /// Доля лужи в точке (`puddle_area` шейдера × ровность `wet_ground`): `wet` — мокрость погоды, `up` — y нормали
    /// поверхности, `road` — полотно дороги (вода стоит при любом грунте).
    pub fn depth(&self, x: f32, z: f32, wet: f32, up: f32, road: bool) -> f32 {
        let soil = if road { 1.0 } else { self.soil(x, z) };
        let wet = wet * soil * self.basin(x, z);
        if wet <= 0.0 {
            return 0.0;
        }
        let (qx, qz) = (0.8 * x + 0.6 * z, -0.6 * x + 0.8 * z);
        let n = 0.65 * value(x / SIZE, z / SIZE) + 0.35 * value(qx / DETAIL + 17.3, qz / DETAIL + 5.1);
        let level = 0.99 - 0.57 * (area() * wet.min(1.0)).powf(0.3);
        smooth(level, level + 0.015, n) * smooth(0.965, 0.995, up)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// В ямке — во всю силу, на бугре — нет, на ровном — немного.
    #[test]
    fn puddles_gather_in_hollows_not_on_bumps() {
        let n = 21;
        let mut h = vec![100.0f32; n * n];
        // Ямка глубиной 1 м с центром в (5, 10), бугор высотой 1 м в (15, 10).
        for r in 0..n {
            for c in 0..n {
                let dip = |cc: f32, cr: f32| (-((c as f32 - cc).powi(2) + (r as f32 - cr).powi(2)) / 2.0).exp();
                h[r * n + c] += dip(15.0, 10.0) - dip(5.0, 10.0);
            }
        }
        let b = basins(n, &h);
        assert_eq!(b[10 * n + 5], 255, "дно ямки");
        assert_eq!(b[10 * n + 15], 0, "макушка бугра");
        let flat = b[2 * n + 10];
        assert!((10..80).contains(&flat), "ровное: {flat}");
    }

    /// Шум — как в шейдере: распределение (по нему порог доли) — квантиль 25% ≈ 0,614.
    #[test]
    fn noise_matches_shader_distribution() {
        let mut v: Vec<f32> = (0..200_000)
            .map(|i| {
                let (x, z) = ((i % 1000) as f32 * 7.31 + 3.0, (i / 1000) as f32 * 11.7 + 5.0);
                let (qx, qz) = (0.8 * x + 0.6 * z, -0.6 * x + 0.8 * z);
                0.65 * value(x / 6.0, z / 6.0) + 0.35 * value(qx / 2.1 + 17.3, qz / 2.1 + 5.1)
            })
            .collect();
        v.sort_by(f32::total_cmp);
        let q = v[v.len() * 3 / 4];
        assert!((q - 0.614).abs() < 0.01, "квантиль 75%: {q}");
    }
}
