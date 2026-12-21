//! Лужи в дождь (№319, решение пользователя 19.11.2026; у оригинала нет): где на карте может стоять вода — общее для
//! рендера (`render/puddles.wgsl`) и боя (брызги колёс в лужах, `Drive::wheel_splashes`). Шум, низины и грунт здесь —
//! те же, что в шейдере: меняя одно, менять и другое, иначе брызги разойдутся с нарисованными лужами.

use crate::game::Game;
use crate::level::{Level, CELL};

/// Окрестность низины, узлов сетки высот: ±2 — квадрат 40 м, порядка крупной лужи.
const BASIN_RADIUS: usize = 2;
/// Насколько узел ниже средней окрестности, м: с первого — низина (ровное и ровный склон совпадают со средней — не
/// низина; мелкие неровности сетки до 15 см — тоже нет: с 5 см низиной была половина узлов r1m1), со второго — дно ямы. 0.0.14.9–0.0.14.12 начинали с −0,1: ровное и склоны получали долю, как в ямке.
const BASIN_FROM: f32 = 0.15;
const BASIN_TO: f32 = 0.6;
/// Размер пятен шума края, м (`PUDDLE_SIZE`, `PUDDLE_DETAIL` в `puddles.wgsl`).
const SIZE: f32 = 10.0;
const DETAIL: f32 = 3.5;
/// Размах шума и порог при полной мокрости (`PUDDLE_NOISE`, `PUDDLE_FULL`): лужа — где низина + шум выше порога.
const NOISE: f32 = 0.2;
/// Сдвиг точки чтения грунта, м (`PUDDLE_SOIL_WARP`).
const SOIL_WARP: f32 = 10.0;
const FULL: f32 = 0.55;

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

/// Наклон рельефа (dh/dx, dh/dz) по узлам сетки высот (`n`×`n`), разностями через соседние узлы, байтами
/// `0,5 + 2·наклон` (±0,25). Шейдер берёт его сплайном и только потом сравнивает с порогом ровности: порог по узлам и
/// сплайн после него растягивали ровность дна на скат, и у подножий холмов лужи ложились на склон (пользователь
/// 20.11.2026); порог по наклону треугольников резал лужи прямыми («угловатые лужи»).
pub fn slopes(n: usize, heights: &[f32]) -> Vec<[u8; 2]> {
    if n == 0 || heights.len() < n * n {
        return vec![[128, 128]; n * n];
    }
    let at = |r: usize, c: usize| heights[r.min(n - 1) * n + c.min(n - 1)];
    let enc = |g: f32| ((0.5 + 2.0 * g).clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut out = vec![[0u8; 2]; n * n];
    for r in 0..n {
        for c in 0..n {
            let (c0, c1, r0, r1) = (c.saturating_sub(1), (c + 1).min(n - 1), r.saturating_sub(1), (r + 1).min(n - 1));
            let dx = (at(r, c1) - at(r, c0)) / ((c1 - c0).max(1) as f32 * CELL);
            let dz = (at(r1, c) - at(r0, c)) / ((r1 - r0).max(1) as f32 * CELL);
            out[r * n + c] = [enc(dx), enc(dz)];
        }
    }
    out
}

/// Ровность 0…1 по наклону (тангенсу): до `FLAT_FULL` — вся, с `FLAT_NONE` — нет (`puddle_flat` шейдера).
/// До 0.0.14.16 — порог по y нормали 0,965…0,995 (тангенс 0,27…0,1) на каждом узле.
const FLAT_FULL: f32 = 0.08;
const FLAT_NONE: f32 = 0.16;
fn flatness(gx: f32, gz: f32) -> f32 {
    1.0 - smooth(FLAT_FULL, FLAT_NONE, (gx * gx + gz * gz).sqrt())
}

/// Слой 0 текстуры луж `puddle_basin_map` (`Rgba8Unorm`): r — низина ([`basins`]), g, b — наклон ([`slopes`]).
pub fn basin_map(n: usize, heights: &[f32]) -> Vec<u8> {
    basins(n, heights).into_iter().zip(slopes(n, heights)).flat_map(|(b, [gx, gz])| [b, gx, gz, 0]).collect()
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

/// Лужицы полотна дорог по клеткам сетки высот (`n`×`n`, слой 1 текстуры луж): 4 байта на клетку — середина в клетке
/// (x, z: 0…255 на 8 м), рыск длинной оси (0…255 на π: эллипс симметричен), полуоси (`spot_axes`). 0 в последнем —
/// клетки без лужицы; вторая лужица в той же клетке отбрасывается.
pub fn road_spot_cells(n: usize, spots: &[crate::roads::RoadSpot]) -> Vec<u8> {
    let mut out = vec![0u8; n * n * 4];
    for s in spots {
        let (fx, fz) = (s.x / CELL, s.z / CELL);
        let (cx, cz) = (fx.floor(), fz.floor());
        if cx < 0.0 || cz < 0.0 || cx >= n as f32 || cz >= n as f32 {
            continue;
        }
        let i = 4 * (cz as usize * n + cx as usize);
        if out[i + 3] != 0 {
            continue;
        }
        // Полуоси: вдоль — 0,6 + 0,12·q (q 1…15), поперёк — доля вдоль (r+1)/16 вниз, чтобы лужица не вышла из
        // ровной середины, куда её поставил `roads::road_spots`.
        let q = ((s.along - 0.6) / 0.12).round().clamp(1.0, 15.0);
        let along = 0.6 + 0.12 * q;
        let r = (s.across / along * 16.0 - 1.0).floor().clamp(0.0, 15.0);
        let angle = s.angle.rem_euclid(std::f32::consts::PI) / std::f32::consts::PI;
        out[i] = ((fx - cx) * 255.0).round() as u8;
        out[i + 1] = ((fz - cz) * 255.0).round() as u8;
        out[i + 2] = (angle * 255.0).round().min(255.0) as u8;
        out[i + 3] = (q as u8) << 4 | r as u8;
    }
    out
}

/// Полуоси лужицы вдоль и поперёк, м, по последнему байту клетки (`puddle_road_spot` шейдера).
fn spot_axes(b: u8) -> (f32, f32) {
    let along = 0.6 + 0.12 * (b >> 4) as f32;
    (along, along * ((b & 15) as f32 + 1.0) / 16.0)
}

/// Лужица полотна в точке 0…1 по таблице клеток (`puddle_road_spot` шейдера, край без смягчения по расстоянию).
fn road_spot(n: usize, cells: &[u8], x: f32, z: f32, wet: f32) -> f32 {
    let (cx, cz) = ((x / CELL).floor() as i64, (z / CELL).floor() as i64);
    let level = 1.0 - 0.75 * wet.min(1.0);
    let mut best = 0.0f32;
    for dz in -1..=1 {
        for dx in -1..=1 {
            let (ix, iz) = (cx + dx, cz + dz);
            if ix < 0 || iz < 0 || ix >= n as i64 || iz >= n as i64 {
                continue;
            }
            let t = &cells[4 * (iz as usize * n + ix as usize)..][..4];
            if t[3] == 0 {
                continue;
            }
            let (ox, oz) = ((ix as f32 + t[0] as f32 / 255.0) * CELL, (iz as f32 + t[1] as f32 / 255.0) * CELL);
            let angle = t[2] as f32 / 255.0 * std::f32::consts::PI;
            let (along, across) = spot_axes(t[3]);
            let (dx, dz) = (x - ox, z - oz);
            let u = (dx * angle.cos() + dz * angle.sin()) / along;
            let v = (-dx * angle.sin() + dz * angle.cos()) / across;
            let wobble = 0.6 * value(x / 1.3 + 7.7, z / 1.3 + 2.9) + 0.4 * value(x / 0.45 + 3.3, z / 0.45 + 8.1);
            let field = 1.0 - (u * u + v * v).sqrt() + 0.5 * (wobble - 0.5);
            best = best.max(smooth(level, level + 0.06, field));
        }
    }
    best
}

/// Где на карте может стоять вода: низины и грунт — для боя, как их видит шейдер.
pub struct Field {
    n: usize,
    /// Низина и наклон по узлам, по 4 байта ([`basin_map`]).
    map: Vec<u8>,
    /// Лужицы полотна дорог ([`road_spot_cells`]).
    spots: Vec<u8>,
    side: usize,
    tile_step: f32,
    cells: Vec<u8>,
    water: Vec<bool>,
}

impl Field {
    pub fn new(game: &Game, level: &Level) -> Field {
        Field {
            n: level.terrain.n,
            map: basin_map(level.terrain.n, &level.terrain.heights),
            spots: road_spot_cells(level.terrain.n, &level.road_spots),
            side: level.tiles.side,
            tile_step: level.tiles.step,
            cells: level.tiles.cells.clone(),
            water: water_tiles(game, level),
        }
    }

    /// Низина и ровность в точке 0…1 — кубический B-сплайн по узлам, как `puddle_basin` шейдера (там — четыре
    /// выборки с фильтрацией; это то же самое, края карты — повтором крайнего узла).
    fn basin(&self, x: f32, z: f32) -> (f32, f32) {
        if self.n == 0 {
            return (0.0, 0.0);
        }
        let weights = |f: f32| {
            let (f2, f3) = (f * f, f * f * f);
            [(1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0, (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0, (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0, f3 / 6.0]
        };
        let (sx, sz) = (x / CELL, z / CELL);
        let (ix, iz) = (sx.floor(), sz.floor());
        let (wx, wz) = (weights(sx - ix), weights(sz - iz));
        let last = self.n as i64 - 1;
        let (mut basin, mut gx, mut gz) = (0.0, 0.0, 0.0);
        for (j, wzj) in wz.iter().enumerate() {
            let r = (iz as i64 - 1 + j as i64).clamp(0, last) as usize;
            for (k, wxk) in wx.iter().enumerate() {
                let c = (ix as i64 - 1 + k as i64).clamp(0, last) as usize;
                let i = 4 * (r * self.n + c);
                let w = wzj * wxk / 255.0;
                basin += w * self.map[i] as f32;
                gx += w * self.map[i + 1] as f32;
                gz += w * self.map[i + 2] as f32;
            }
        }
        (basin, flatness((gx - 0.5) / 2.0, (gz - 0.5) / 2.0))
    }

    /// Грунт по узлам сетки высот 0…255 — для травы (`puddle_grass` шейдера): `a` слоя 0 текстуры луж.
    pub fn soil_map(&self) -> Vec<u8> {
        (0..self.n * self.n).map(|i| (self.soil((i % self.n) as f32 * CELL, (i / self.n) as f32 * CELL) * 255.0).round() as u8).collect()
    }

    /// Держит ли грунт воду (`puddle_soil` шейдера): по четырём соседним клеткам тайлов с весами их рисунка, точка
    /// сдвинута плавным шумом (`puddle_soil_warp`).
    fn soil(&self, x: f32, z: f32) -> f32 {
        if self.side == 0 {
            return 0.0;
        }
        let (wx, wz) = (x / 12.0, z / 12.0);
        let (x, z) = (x + (value(wx + 31.7, wz + 3.9) * 2.0 - 1.0) * SOIL_WARP, z + (value(wx + 5.3, wz + 47.1) * 2.0 - 1.0) * SOIL_WARP);
        let offset = if self.tile_step == CELL { 0.0 } else { 0.5 };
        let (px, pz) = (x / self.tile_step - offset, z / self.tile_step - offset);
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

    /// Доля лужи в точке (`puddle_area` шейдера): `wet` — мокрость погоды, `road` — полотно дороги: на нём — только
    /// лужицы ровной середины (`puddle_road_area`, №324), лужа низины полотна не мочит.
    pub fn depth(&self, x: f32, z: f32, wet: f32, road: bool) -> f32 {
        if road {
            if wet <= 0.0 {
                return 0.0;
            }
            return road_spot(self.n, &self.spots, x, z, wet) * self.basin(x, z).1;
        }
        let wet = wet * self.soil(x, z);
        if wet <= 0.0 {
            return 0.0;
        }
        let (basin, flat) = self.basin(x, z);
        let level = 1.0 - (1.0 - FULL) * wet.min(1.0);
        let (qx, qz) = (0.8 * x + 0.6 * z, -0.6 * x + 0.8 * z);
        let n = 0.65 * value(x / SIZE, z / SIZE) + 0.35 * value(qx / DETAIL + 17.3, qz / DETAIL + 5.1);
        smooth(level, level + 0.03, basin + NOISE * (2.0 * n - 1.0)) * flat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Лужица полотна — в своём эллипсе и не шире его поперёк (иначе вышла бы из ровной середины), у сухой — нет.
    #[test]
    fn road_spot_stays_inside_its_ellipse() {
        let n = 16;
        let spot = crate::roads::RoadSpot { x: 50.3, z: 61.7, angle: 0.4, along: 2.0, across: 1.1 };
        let cells = road_spot_cells(n, &[spot]);
        assert!(road_spot(n, &cells, spot.x, spot.z, 1.0) > 0.99);
        assert_eq!(road_spot(n, &cells, spot.x, spot.z, 0.0), 0.0);
        let (along, across) = spot_axes(cells[4 * (7 * n + 6) + 3]);
        assert!(across <= 1.1 && across > 0.9 && (along - 2.0).abs() < 0.07, "{along} {across}");
        // Поперёк оси (рыск 0,4 → поперёк (−sin, cos)) за полуосью — сухо при любой мокрости.
        let (px, pz) = (spot.x - 0.4f32.sin() * (spot.across + 0.1), spot.z + 0.4f32.cos() * (spot.across + 0.1));
        assert_eq!(road_spot(n, &cells, px, pz, 1.0), 0.0);
    }

    /// В ямке — во всю силу, на бугре и на ровном склоне — нет.
    #[test]
    fn puddles_gather_in_hollows_not_on_bumps() {
        let n = 21;
        let mut h = vec![100.0f32; n * n];
        // Ямка глубиной 1 м с центром в (5, 10), бугор высотой 1 м в (15, 10), всё на склоне 5% вдоль x.
        for r in 0..n {
            for c in 0..n {
                let dip = |cc: f32, cr: f32| (-((c as f32 - cc).powi(2) + (r as f32 - cr).powi(2)) / 2.0).exp();
                h[r * n + c] += dip(15.0, 10.0) - dip(5.0, 10.0) + c as f32 * 8.0 * 0.05;
            }
        }
        let b = basins(n, &h);
        assert_eq!(b[10 * n + 5], 255, "дно ямки");
        assert_eq!(b[10 * n + 15], 0, "макушка бугра");
        assert_eq!(b[2 * n + 10], 0, "ровный склон");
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
