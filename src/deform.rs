//! Деформация машин — опция «Деформация машин» вкладки «Игра» (решение пользователя 02.11.2026; у оригинала её нет):
//! вмятины кабин и кузовов от ударов, взрывных волн и снарядов вида `BLAST` (от волн и снарядов — небольшие).
//!
//! Вмятина — шар в осях модели части (середина, радиус, вектор вдавливания). Смещение точки — сумма вмятин с мягким
//! спадом к краю шара и рябью «жести», не длиннее предела части. Одна функция (`Dents::offset`) двигает вершины мешей
//! (`Renderer::set_dynamic_dents`), точки крепления детей (орудия встают на мятое место), декали и коробки корпуса для
//! столкновений (`shrink_box`). Всё хранится в осях модели без деформации — попадания, декали и сейв считаются как
//! раньше, а вмятины просто ложатся поверх.

use crate::formats::gam;
use glam::{Mat4, Vec3};

/// Пределы ползунка силы, проценты (`Settings::deform_power`).
pub const POWER_MIN: u32 = 10;
pub const POWER_MAX: u32 = 100;
pub const POWER_DEFAULT: u32 = 50;

/// Вмятин на части не больше: новая сверх того сливается с ближайшей.
const MAX_DENTS: usize = 24;
/// Предел смещения точки — доля наименьшего габарита части, но не больше `MAX_DEPTH` (сильно не мнём).
const DEPTH_SHARE: f32 = 0.2;
const MAX_DEPTH: f32 = 0.35;
/// Коробка корпуса ужимается не больше чем на эту долю своего полуразмера с каждой стороны.
const BOX_SHRINK: f32 = 0.3;

/// Удар корпусом: вмятина начинается со сближения `CRASH_SPEED` м/с, глубина — `CRASH_DEPTH` м на каждый м/с сверх него.
pub const CRASH_SPEED: f32 = 4.0;
const CRASH_DEPTH: f32 = 0.012;
/// Складки удара корпусом (`Dent::fold`): поперечный сдвиг — доля глубины, длина волны складки вдоль удара ~0,6 м.
/// Широкая вмятина без складок двигает всю морду почти ровно — машина выглядит короче, а не смятой (№125).
const CRASH_FOLD: f32 = 0.8;
const FOLD_WAVE: f32 = 10.0;
/// Снаряд вида `BLAST` и взрывная волна (у волны — у самого центра, к краю шара волны слабеет).
const SHELL_DEPTH: f32 = 0.03;
const SHELL_RADIUS: f32 = 0.3;
const WAVE_DEPTH: f32 = 0.04;
const WAVE_RADIUS: f32 = 0.7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dent {
    pub center: Vec3,
    pub push: Vec3,
    pub radius: f32,
    /// Складки (доля глубины): у удара корпусом жесть сминается гармошкой поперёк удара, у снаряда и волны — 0.
    pub fold: f32,
}

/// Размер вмятины: глубина, радиус, складки.
pub type Size = (f32, f32, f32);

/// Вмятины части и предел смещения её точки.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dents {
    pub list: Vec<Dent>,
    pub limit: f32,
}

/// Вмятина удара корпусом: глубина и радиус по скорости сближения; доля массы — сколько удара досталось этой машине.
pub fn crash(speed: f32, share: f32, power: f32) -> Option<Size> {
    let over = speed - CRASH_SPEED;
    (over > 0.0).then(|| (CRASH_DEPTH * over * share.clamp(0.0, 1.0) * power, (0.35 + 0.04 * speed).clamp(0.4, 1.2), CRASH_FOLD))
}

/// Вмятина снаряда вида `BLAST`.
pub fn shell(power: f32) -> Size {
    (SHELL_DEPTH * power, SHELL_RADIUS, 0.0)
}

/// Вмятина взрывной волны: `near` — 1 у центра волны, 0 у края её шара.
pub fn wave(near: f32, power: f32) -> Size {
    (WAVE_DEPTH * near.clamp(0.0, 1.0) * power, WAVE_RADIUS, 0.0)
}

/// Точки модели части (вершины всех мешей, без повторов) — куда садится середина вмятины; один список на модель.
pub struct Surface {
    // Индекс сохраняет прежний порядок выбора при равных расстояниях и проекциях.
    points: Vec<(Vec3, usize)>,
}

pub fn surface(id: &str, model: &gam::Model) -> std::sync::Arc<Surface> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    static CACHE: Mutex<Option<HashMap<String, Arc<Surface>>>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap();
    c.get_or_insert_with(HashMap::new)
        .entry(id.to_ascii_lowercase())
        .or_insert_with(|| {
            let mut seen = std::collections::HashSet::new();
            let points = model.meshes.iter().flat_map(|m| m.vertices.iter())
                .map(|v| Vec3::from(v.pos))
                .filter(|p| p.is_finite() && seen.insert(p.to_array().map(f32::to_bits)));
            Arc::new(Surface::new(points))
        })
        .clone()
}

/// Ближайшая к `p` точка модели.
pub fn nearest(surface: &Surface, p: Vec3) -> Option<Vec3> {
    let (left, right) = surface.split_at_x(p.x);
    let mut best = None;
    let mut distance = f32::INFINITY;
    let mut index = usize::MAX;
    for (points, reverse) in [(left, true), (right, false)] {
        for j in 0..points.len() {
            let (point, i) = points[if reverse { points.len() - 1 - j } else { j }];
            let dx = point.x - p.x;
            if dx * dx > distance {
                break;
            }
            let d = point.distance_squared(p);
            if d < distance || (d == distance && i < index) {
                best = Some(point);
                distance = d;
                index = i;
            }
        }
    }
    best
}

impl Surface {
    fn new(points: impl IntoIterator<Item = Vec3>) -> Self {
        let mut points: Vec<_> = points.into_iter().enumerate().map(|(i, point)| (point, i)).collect();
        points.sort_unstable_by(|a, b| a.0.x.total_cmp(&b.0.x));
        Self { points }
    }

    fn split_at_x(&self, x: f32) -> (&[(Vec3, usize)], &[(Vec3, usize)]) {
        self.points.split_at(self.points.partition_point(|(point, _)| point.x < x))
    }
}

/// Складка удара корпусом в точке `r` от середины вмятины: поперёк удара, от его оси наружу, волной вдоль удара —
/// капот и крылья за мятой мордой встают гармошкой. На оси удара — ноль (направления «наружу» там нет); фаза — по
/// середине вмятины, у каждой своя.
fn fold(dent: &Dent, r: Vec3) -> Vec3 {
    let depth = dent.push.length();
    let n = dent.push / depth;
    let along = r.dot(n);
    let side = r - n * along;
    let off = side.length();
    if off < 1e-4 {
        return Vec3::ZERO;
    }
    let seed = dent.center.dot(Vec3::new(1.7, 2.3, 3.1));
    let wave = (along * FOLD_WAVE + off * 3.0 + seed).sin();
    let ramp = (off / (0.25 * dent.radius)).min(1.0);
    side / off * (depth * dent.fold * wave * ramp)
}

/// Точка модели в шаре `reach` вокруг `c`, дальше всех выступающая против вдавливания `push` (что преграда встречает
/// первой).
pub fn foremost(surface: &Surface, c: Vec3, push: Vec3, reach: f32) -> Option<Vec3> {
    let reach2 = reach * reach;
    let (left, right) = surface.split_at_x(c.x);
    let in_x = |point: Vec3| {
        let dx = point.x - c.x;
        dx * dx < reach2
    };
    left.iter().rev().take_while(|(p, _)| in_x(*p))
        .chain(right.iter().take_while(|(p, _)| in_x(*p)))
        .filter(|(p, _)| p.distance_squared(c) < reach2)
        .max_by(|(a, i), (b, j)| (-a.dot(push)).total_cmp(&-b.dot(push)).then_with(|| i.cmp(j)))
        .map(|(p, _)| *p)
}

/// Спад вмятины к краю шара: 1 в середине, 0 и плоско на краю.
fn bump(t2: f32) -> f32 {
    let k = 1.0 - t2;
    k * k
}

impl Dents {
    /// Пустой список для части с полуразмерами `half`.
    pub fn new(half: Vec3) -> Dents {
        Dents { list: Vec::new(), limit: (half.min_element() * 2.0 * DEPTH_SHARE).clamp(0.03, MAX_DEPTH) }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Выправить вмятины ремонтом: остаётся доля `keep` глубины (0 — гладко). Совсем мелкие (меньше миллиметра) уходят.
    pub fn relax(&mut self, keep: f32) {
        let keep = keep.clamp(0.0, 1.0);
        for d in &mut self.list {
            d.push *= keep;
        }
        self.list.retain(|d| d.push.length_squared() >= 1e-6);
    }

    /// Вдавить точку `center` части на `push` (направление и глубина) в шаре `radius`. Рядом с вмятиной того же
    /// направления — углубить её.
    pub fn add(&mut self, center: Vec3, push: Vec3, radius: f32, fold: f32) {
        if !push.is_finite() || !center.is_finite() || push.length_squared() < 1e-8 {
            return;
        }
        let dir = push.normalize();
        let limit = self.limit;
        let deepen = |d: &mut Dent| {
            d.push = (d.push + push).clamp_length_max(limit);
            d.radius = d.radius.max(radius);
            d.fold = d.fold.max(fold);
        };
        if let Some(d) = self.list.iter_mut().find(|d| d.center.distance(center) < d.radius * 0.5 && d.push.normalize_or_zero().dot(dir) > 0.5) {
            deepen(d);
            return;
        }
        if self.list.len() >= MAX_DENTS {
            if let Some(d) = self.list.iter_mut().min_by(|a, b| a.center.distance_squared(center).total_cmp(&b.center.distance_squared(center))) {
                deepen(d);
            }
            return;
        }
        self.list.push(Dent { center, push: push.clamp_length_max(limit), radius, fold });
    }

    /// Смещение точки части.
    pub fn offset(&self, p: Vec3) -> Vec3 {
        offset_in(&self.list, self.limit, p)
    }

    /// Вершины меша под вмятинами: место и нормаль (нормаль — по смещённым соседним точкам касательной плоскости).
    /// Считаются только вмятины, чей шар задевает рамку вершин меша (№241): остальные дают точкам меша ровно ноль
    /// (`t2 >= 1`) — итог тот же побитно, порядок сложения прежний. Анимированный меш мнётся так же в покое, один раз на
    /// смену вмятин (№242, `anim::dent_mesh`).
    pub fn deform(&self, vertices: &mut [gam::Vertex]) {
        const E: f32 = 0.03;
        let Some(first) = vertices.first() else { return };
        let (mut lo, mut hi) = (Vec3::from(first.pos), Vec3::from(first.pos));
        for v in vertices.iter() {
            let p = Vec3::from(v.pos);
            lo = lo.min(p);
            hi = hi.max(p);
        }
        // Точки нормали отстоят от вершины на `E`; запас порога — чтобы округление не отбросило касающуюся вмятину.
        let (lo, hi) = (lo - Vec3::splat(E), hi + Vec3::splat(E));
        let near: Vec<Dent> = self.list.iter().filter(|d| (d.center.clamp(lo, hi) - d.center).length_squared() < d.radius * d.radius * 1.001 + 1e-6).copied().collect();
        if near.is_empty() {
            return;
        }
        let offset = |p: Vec3| offset_in(&near, self.limit, p);
        for v in vertices {
            let p = Vec3::from(v.pos);
            let d = offset(p);
            if d.length_squared() < 1e-10 {
                continue;
            }
            let n = Vec3::from(v.normal);
            if let Some(n) = n.try_normalize() {
                let (t1, t2) = n.any_orthonormal_pair();
                let a = t1 * E + offset(p + t1 * E) - d;
                let b = t2 * E + offset(p + t2 * E) - d;
                if let Some(m) = a.cross(b).try_normalize() {
                    v.normal = (if m.dot(n) < 0.0 { -m } else { m }).into();
                }
            }
            v.pos = (p + d).into();
        }
    }
}

/// Смещение точки от вмятин `list` (`Dents::offset`).
fn offset_in(list: &[Dent], limit: f32, p: Vec3) -> Vec3 {
    let mut d = Vec3::ZERO;
    for dent in list {
        let r = p - dent.center;
        let t2 = r.length_squared() / (dent.radius * dent.radius);
        if t2 >= 1.0 {
            continue;
        }
        // Рябь жести: ±25% по точке, неподвижная на детали; у мятой складками — сильнее.
        let k = bump(t2);
        let w = 1.0 + (0.25 + 0.35 * dent.fold) * (r.x * 11.0 + r.z * 7.0).sin() * (r.y * 9.0 - r.x * 5.0).sin();
        d += dent.push * k * w;
        if dent.fold > 0.0 {
            d += fold(dent, r) * k;
        }
    }
    d.clamp_length_max(limit)
}

/// Коробка корпуса части после вмятин: середина и полуразмеры в осях машины. `local` — место части в машине. Каждая
/// грань уходит внутрь на среднее между средним и наибольшим вдавливанием своих точек (сетка 5×5), не больше
/// `BOX_SHRINK` полуразмера.
pub fn shrink_box(dents: &Dents, local: Mat4, center: Vec3, half: Vec3) -> (Vec3, Vec3) {
    if dents.is_empty() {
        return (center, half);
    }
    let inv = local.inverse();
    let (mut c, mut h) = (center, half);
    for k in 0..3 {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        let mut shrink = [0.0f32; 2];
        for (side, s) in [-1.0f32, 1.0].into_iter().enumerate() {
            let (mut sum, mut max) = (0.0f32, 0.0f32);
            for i in 0..5 {
                for j in 0..5 {
                    let mut q = center;
                    q[k] += s * half[k];
                    q[a] += (i as f32 * 0.5 - 1.0) * half[a];
                    q[b] += (j as f32 * 0.5 - 1.0) * half[b];
                    let d = local.transform_vector3(dents.offset(inv.transform_point3(q)));
                    let inward = (-s * d[k]).max(0.0);
                    sum += inward;
                    max = max.max(inward);
                }
            }
            shrink[side] = ((sum / 25.0 + max) * 0.5).min(half[k] * BOX_SHRINK);
        }
        c[k] += (shrink[0] - shrink[1]) * 0.5;
        h[k] -= (shrink[0] + shrink[1]) * 0.5;
    }
    (c, h)
}

/// Вмятины в узел сейва (своё, оригинал этот узел не читает): `<ExmDents Limit Size>`, у каждой — `Center<i>`,
/// `Push<i>`, `Radius<i>` и, если есть складки, `Fold<i>`.
pub fn write(dents: &Dents, rt: &mut crate::formats::xml::Element) {
    if dents.is_empty() {
        return;
    }
    let v = |p: Vec3| format!("{:.3} {:.3} {:.3}", p.x, p.y, p.z);
    let e = rt.add(crate::formats::xml::Element::new("ExmDents"));
    e.set("Limit", format!("{:.3}", dents.limit)).set("Size", dents.list.len());
    for (i, d) in dents.list.iter().enumerate() {
        e.set(&format!("Center{i}"), v(d.center)).set(&format!("Push{i}"), v(d.push)).set(&format!("Radius{i}"), format!("{:.3}", d.radius));
        if d.fold > 0.0 {
            e.set(&format!("Fold{i}"), format!("{:.3}", d.fold));
        }
    }
}

/// Вмятины из узла `Runtime` части сейва.
pub fn read(rt: &crate::formats::xml::Element) -> Dents {
    let Some(n) = rt.child("ExmDents") else { return Dents::default() };
    let vec = |k: &str| n.attr_floats(k).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
    let num = |k: &str| n.attr(k).and_then(|v| v.trim().parse::<f32>().ok());
    let size = num("Size").unwrap_or(0.0).max(0.0) as usize;
    let list = (0..size.min(MAX_DENTS))
        .filter_map(|i| Some(Dent { center: vec(&format!("Center{i}"))?, push: vec(&format!("Push{i}"))?, radius: num(&format!("Radius{i}"))?.max(0.01), fold: num(&format!("Fold{i}")).unwrap_or(0.0).max(0.0) }))
        .collect();
    Dents { list, limit: num("Limit").unwrap_or(MAX_DEPTH).clamp(0.0, MAX_DEPTH) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Отбор вмятин по рамке меша (№241) не меняет ни одного бита: сверка с полным перебором `offset` на мешах, задетых
    /// вмятинами целиком (мелком и большом), краем и не задетых вовсе.
    #[test]
    fn deform_culling_is_exact() {
        let mut seed = 12345u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let mut dents = Dents::new(Vec3::new(1.2, 0.8, 2.0));
        for _ in 0..MAX_DENTS {
            let c = Vec3::new(rnd() * 4.0 - 2.0, rnd() * 3.0 - 1.5, rnd() * 6.0 - 3.0);
            dents.add(c, Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5) * 0.3, 0.2 + rnd() * 0.8, if rnd() > 0.5 { rnd() } else { 0.0 });
        }
        for (shift, size, count) in [(Vec3::ZERO, 2.0, 400), (Vec3::ZERO, 3.0, 4103), (Vec3::new(1.5, 0.0, 2.5), 0.4, 400), (Vec3::new(0.0, 9.0, 0.0), 0.5, 400)] {
            let mut verts: Vec<gam::Vertex> = (0..count)
                .map(|_| gam::Vertex {
                    pos: (shift + Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5) * size).into(),
                    normal: Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5).normalize_or(Vec3::Y).into(),
                    uv: [0.0; 2],
                    color: [0; 4],
                    uv1: [0.0; 2],
                    uv2: [0.0; 2],
                })
                .collect();
            let mut full = verts.clone();
            // Прежний `deform`: все вмятины для каждой точки.
            const E: f32 = 0.03;
            for v in &mut full {
                let p = Vec3::from(v.pos);
                let d = dents.offset(p);
                if d.length_squared() < 1e-10 {
                    continue;
                }
                let n = Vec3::from(v.normal);
                if let Some(n) = n.try_normalize() {
                    let (t1, t2) = n.any_orthonormal_pair();
                    let a = t1 * E + dents.offset(p + t1 * E) - d;
                    let b = t2 * E + dents.offset(p + t2 * E) - d;
                    if let Some(m) = a.cross(b).try_normalize() {
                        v.normal = (if m.dot(n) < 0.0 { -m } else { m }).into();
                    }
                }
                v.pos = (p + d).into();
            }
            dents.deform(&mut verts);
            for (a, b) in verts.iter().zip(&full) {
                assert_eq!((a.pos.map(f32::to_bits), a.normal.map(f32::to_bits)), (b.pos.map(f32::to_bits), b.normal.map(f32::to_bits)), "сдвиг {shift}");
            }
        }
    }

    #[test]
    fn dent_is_limited_and_local() {
        let mut d = Dents::new(Vec3::new(1.0, 0.8, 1.5));
        assert!((d.limit - 0.32).abs() < 1e-5);
        for _ in 0..20 {
            d.add(Vec3::new(0.0, 0.0, 1.5), Vec3::new(0.0, 0.0, -0.1), 0.8, 0.0);
        }
        assert_eq!(d.list.len(), 1, "удары в одно место углубляют одну вмятину");
        let at = d.offset(Vec3::new(0.0, 0.0, 1.5));
        assert!(at.z < -0.2 && at.length() <= d.limit + 1e-5, "{at}");
        assert_eq!(d.offset(Vec3::new(0.0, 0.0, -1.5)), Vec3::ZERO, "дальняя сторона не тронута");
    }

    /// Ремонт выправляет на долю, полный — гладко (issue #73).
    #[test]
    fn repair_relaxes_dents() {
        let mut d = Dents::new(Vec3::ONE);
        d.add(Vec3::Z, Vec3::new(0.0, 0.0, -0.2), 0.8, 0.0);
        d.relax(0.5);
        assert!((d.list[0].push.z + 0.1).abs() < 1e-5);
        d.relax(0.0);
        assert!(d.is_empty());
    }

    /// Середина вмятины садится на ближайшую точку модели, а не на угол коробки корпуса (issue #73).
    #[test]
    fn nearest_surface_point() {
        let pts = [Vec3::new(0.0, -0.5, 1.9), Vec3::new(0.9, 0.4, -1.0)];
        assert_eq!(nearest(&Surface::new(pts), Vec3::new(1.4, 1.3, 2.0)), Some(pts[0]));
        assert_eq!(nearest(&Surface::new([]), Vec3::ZERO), None);
        // Удар назад (-Z): первым встречает самая передняя точка в досягаемости, дальняя не берётся.
        let pts = [Vec3::new(0.0, 1.5, 3.8), Vec3::new(0.0, 0.6, 4.0), Vec3::new(0.0, 0.0, 6.0)];
        assert_eq!(foremost(&Surface::new(pts), pts[0], Vec3::NEG_Z, 1.2), Some(pts[1]));
        let pts = [Vec3::X, Vec3::NEG_X, Vec3::X * 3.0];
        let surface = Surface::new(pts);
        assert_eq!(nearest(&surface, Vec3::ZERO), Some(pts[0]));
        assert_eq!(foremost(&surface, Vec3::ZERO, Vec3::Z, 2.0), Some(pts[1]));
    }

    #[test]
    fn box_shrinks_on_hit_side_only() {
        let mut d = Dents::new(Vec3::new(1.0, 0.8, 1.5));
        d.add(Vec3::new(0.0, 0.5, 1.5), Vec3::new(0.0, 0.0, -0.3), 1.2, 0.0);
        let (c, h) = shrink_box(&d, Mat4::IDENTITY, Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.0, 0.8, 1.5));
        assert!(h.z < 1.5 && h.z >= 1.5 * (1.0 - BOX_SHRINK * 0.5) - 1e-4, "{h}");
        assert!(c.z < 0.0, "середина уходит от удара: {c}");
        assert!((c.z + h.z - 1.5).abs() > 0.01 && (c.z - h.z + 1.5).abs() < 1e-4, "задняя грань на месте");
        assert_eq!((c.x, h.x), (0.0, 1.0));
    }

    #[test]
    fn normals_tilt_inside_dent() {
        let mut d = Dents::new(Vec3::splat(1.0));
        d.add(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, -0.3, 0.0), 1.0, 0.0);
        let mut v = [gam::Vertex { pos: [0.5, 1.0, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.0; 2], color: [255; 4], uv1: [0.0; 2], uv2: [0.0; 2] }];
        d.deform(&mut v);
        assert!(v[0].pos[1] < 1.0);
        assert!(v[0].normal[0] < -0.05 && v[0].normal[1] > 0.5, "нормаль склона вмятины смотрит к её середине: {:?}", v[0].normal);
    }

    #[test]
    fn save_roundtrip() {
        let mut d = Dents::new(Vec3::splat(1.0));
        d.add(Vec3::new(0.1, 0.2, 0.3), Vec3::new(0.0, -0.1, 0.0), 0.5, 0.8);
        let mut rt = crate::formats::xml::Element::new("Runtime");
        write(&d, &mut rt);
        let back = read(&rt);
        assert_eq!(back.list.len(), 1);
        assert!((back.list[0].center - d.list[0].center).length() < 1e-3 && (back.limit - d.limit).abs() < 1e-3);
        assert!((back.list[0].fold - 0.8).abs() < 1e-3);
    }
    /// Удар корпусом в лоб: капот за мордой встаёт складками поперёк удара, а не только уезжает назад (№125).
    #[test]
    fn crash_folds_rise_across_push() {
        let pts: Vec<Vec3> = (0..10).map(|i| Vec3::new(0.0, 0.9, 1.4 - i as f32 * 0.08)).collect();
        let lift = |fold: f32| {
            let mut d = Dents::new(Vec3::new(0.8, 0.8, 1.5));
            d.add(Vec3::new(0.0, 0.5, 1.5), Vec3::new(0.0, 0.0, -0.25), 1.0, fold);
            pts.iter().map(|&p| d.offset(p).y.abs()).fold(0.0f32, f32::max)
        };
        assert!(lift(0.0) < 1e-6, "гладкая вмятина капот не поднимает");
        assert!(lift(super::CRASH_FOLD) > 0.05, "складки: {}", lift(super::CRASH_FOLD));
        assert_eq!(crash(10.0, 1.0, 1.0).map(|s| s.2), Some(super::CRASH_FOLD));
        assert_eq!(shell(1.0).2, 0.0);
    }
}
