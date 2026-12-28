//! Деформация машин — опция «Деформация машин» вкладки «Игра» (решение пользователя 02.11.2026; у оригинала её нет):
//! вмятины кабин и кузовов от ударов, взрывных волн и снарядов вида `BLAST` (от волн и снарядов — небольшие).
//!
//! Вмятина — шар или вытянутый эллипсоид в осях модели части. Смещение точки — сумма вмятин с мягким
//! спадом к краю шара и рябью «жести», не длиннее предела части. Одна функция (`Dents::offset`) двигает вершины мешей
//! (`Renderer::set_dynamic_dents`), точки крепления детей (орудия встают на мятое место), декали и коробки корпуса для
//! столкновений (`shrink_box`). Всё хранится в осях модели без деформации — попадания, декали и сейв считаются как
//! раньше, а вмятины просто ложатся поверх.

use crate::formats::gam;
use glam::{Mat4, Vec3};
use rapier3d::na::{Point3, Vector3};
use rapier3d::parry::{query::{PointQuery, Ray, RayCast}, shape::TriMesh};
use std::sync::{Arc, OnceLock};

/// Пределы ползунка силы, проценты (`Settings::deform_power`).
pub const POWER_MIN: u32 = 10;
pub const POWER_MAX: u32 = 100;
pub const POWER_DEFAULT: u32 = 50;

/// Вмятин на части не больше: новую сравниваем с самой мелкой.
const MAX_DENTS: usize = 24;
/// При таком коэффициенте полуось вдоль скольжения вдвое длиннее кругового радиуса.
const MAX_STRETCH: f32 = 0.8660254;
/// Предел смещения точки — доля наименьшего габарита части, но не больше `MAX_DEPTH` (сильно не мнём).
const DEPTH_SHARE: f32 = 0.2;
const MAX_DEPTH: f32 = 0.35;
/// Сильный удар может смять саму раму: предельное продольное смещение участка кузова.
const MAX_CRUSH: f32 = 1.35;
/// Коробка корпуса ужимается не больше чем на эту долю своего полуразмера с каждой стороны.
const BOX_SHRINK: f32 = 0.3;

/// Удар корпусом: вмятина начинается со сближения `CRASH_SPEED` м/с, глубина — `CRASH_DEPTH` м на каждый м/с сверх него.
pub const CRASH_SPEED: f32 = 4.0;
pub const SCRAPE_SPEED: f32 = 5.0;
const CRASH_DEPTH: f32 = 0.008;
const FULL_CRUSH_SPEED: f32 = 32.0;
/// Вытеснение жести поперёк удара (`Dent::fold`).
const CRASH_FOLD: f32 = 0.8;
/// Бюджет отношения суммы глубин к радиусам. У (1−t²)² наибольший наклон 8/(3√3).
/// Ограничение сохраняет порядок близких вершин при перекрытии следов.
const FRAME_SLOPE_BUDGET: f32 = 0.40;
const PANEL_SLOPE_BUDGET: f32 = 0.16;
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
    /// Доля выпучивания жести поперёк удара. У снаряда и волны — 0.
    pub fold: f32,
    /// Ось эллипсоида, умноженная на sqrt(1 − (короткая полуось / длинная)²); ноль у шара.
    pub stretch: Vec3,
    /// Смятие рамы двигает точки подвески и имеет собственный предел смещения.
    pub crush: bool,
    /// Верх машины в осях части. У продольного смятия смещение общее для всего сечения.
    pub crush_up: Vec3,
}

/// Ограничение для округлённых данных из сейва.
pub fn bounded_stretch(value: Vec3) -> Vec3 {
    if value.is_finite() { value.clamp_length_max(MAX_STRETCH) } else { Vec3::ZERO }
}

#[derive(Clone, Copy)]
pub struct Size {
    pub depth: f32,
    pub radius: f32,
    pub fold: f32,
    /// Скорость скольжения в мире. Для попаданий и взрывов — ноль.
    pub slide: Vec3,
    /// Повторные отсчёты притирки уточняют глубину следа, не складывают её.
    pub scrape: bool,
    /// Доля предельного смятия рамы при тяжёлом ударе.
    pub crush: f32,
}

/// Вмятины части и предел смещения её точки.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dents {
    pub list: Vec<Dent>,
    pub limit: f32,
}

/// При ударе вдоль рамы полное смятие достижимо около максимальной скорости машины.
/// Минимум ограничивает смятие очень медленных машин, поперёк рамы действует общий предел.
pub fn full_crush_speed(top_speed: f32, alignment: f32) -> f32 {
    if !top_speed.is_finite() || top_speed <= 0.0 {
        return FULL_CRUSH_SPEED;
    }
    let longitudinal = (0.90 * top_speed).clamp(27.0, FULL_CRUSH_SPEED);
    FULL_CRUSH_SPEED + (longitudinal - FULL_CRUSH_SPEED) * alignment.clamp(0.0, 1.0).powi(2)
}

/// Вмятина удара корпусом: глубина и радиус по скорости сближения; доля массы — сколько удара досталось этой машине.
pub fn crash(speed: f32, slide: Vec3, share: f32, power: f32, full_crush_speed: f32) -> Option<Size> {
    let tangential = slide.length();
    let crush = CRASH_DEPTH * (speed - CRASH_SPEED).max(0.0);
    let scrape = ((tangential - SCRAPE_SPEED).max(0.0) * speed * 0.0015).min(0.035);
    let share = share.clamp(0.0, 1.0);
    let depth = crush.max(scrape) * share * power;
    let start = (full_crush_speed * 0.37).max(9.0);
    let frame = ((speed * speed * share - start * start) / (full_crush_speed * full_crush_speed - start * start)).clamp(0.0, 1.0);
    (depth > 0.0).then(|| {
        let glancing = (tangential / (speed + tangential).max(1e-3)).clamp(0.0, 1.0);
        Size {
            depth,
            radius: (0.35 + 0.04 * speed).clamp(0.4, 1.2) * (1.0 - 0.5 * glancing),
            fold: CRASH_FOLD * (1.0 - 0.85 * glancing),
            slide,
            scrape: scrape > crush,
            crush: frame * power,
        }
    })
}

/// Длинная ось лобовой вмятины идёт поперёк кузова, вытянутый след — вдоль скольжения.
pub fn crash_stretch(push: Vec3, up: Vec3, slide: Vec3, fold: f32) -> Vec3 {
    if fold < CRASH_FOLD * 0.6 {
        return slide.normalize_or_zero() * MAX_STRETCH;
    }
    push.cross(up).normalize_or_zero() * 0.67
}

/// Вмятина снаряда вида `BLAST`.
pub fn shell(power: f32) -> Size {
    Size { depth: SHELL_DEPTH * power, radius: SHELL_RADIUS, fold: 0.0, slide: Vec3::ZERO, scrape: false, crush: 0.0 }
}

/// Вмятина взрывной волны: `near` — 1 у центра волны, 0 у края её шара.
pub fn wave(near: f32, power: f32) -> Size {
    Size { depth: WAVE_DEPTH * near.clamp(0.0, 1.0) * power, radius: WAVE_RADIUS, fold: 0.0, slide: Vec3::ZERO, scrape: false, crush: 0.0 }
}

/// Широкая зона смятия затухает вглубь корпуса, по направлению удара.
pub fn crumple(center: Vec3, dir: Vec3, radius: f32, strength: f32, up: Vec3) -> Dent {
    Dent { center, push: dir * (radius * 0.60).min(MAX_CRUSH) * strength, radius,
        fold: 0.36, stretch: dir * MAX_STRETCH, crush: true, crush_up: up }
}

/// Точки модели части (вершины всех мешей, без повторов) — куда садится середина вмятины; один список на модель.
pub struct Surface {
    // Индекс сохраняет прежний порядок выбора при равных расстояниях и проекциях.
    points: Vec<(Vec3, usize)>,
    model: Option<Arc<gam::Model>>,
    meshes: Vec<OnceLock<Option<TriMesh>>>,
}

pub fn surface(id: &str, model: Arc<gam::Model>) -> Arc<Surface> {
    use std::collections::HashMap;
    use std::sync::{Mutex, Weak};
    static CACHE: Mutex<Option<HashMap<String, Weak<Surface>>>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap();
    let entry = c.get_or_insert_with(HashMap::new).entry(id.to_ascii_lowercase()).or_default();
    if let Some(surface) = entry.upgrade() {
        return surface;
    }
    let mut seen = std::collections::HashSet::new();
    let points = model.meshes.iter().flat_map(|m| m.vertices.iter())
        .map(|v| Vec3::from(v.pos))
        .filter(|p| p.is_finite() && seen.insert(p.to_array().map(f32::to_bits)));
    let mut surface = Surface::new(points);
    surface.meshes = (0..model.meshes.len()).map(|_| OnceLock::new()).collect();
    surface.model = Some(model);
    let surface = Arc::new(surface);
    *entry = Arc::downgrade(&surface);
    surface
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
        Self { points, model: None, meshes: Vec::new() }
    }

    pub fn model(&self) -> Option<&gam::Model> {
        self.model.as_deref()
    }

    /// Из точки на коробке ищем жесть вдоль удара. На краю панели луч может пройти мимо,
    /// тогда берём ближайшую точку видимого треугольника.
    pub fn contact(&self, cfg: usize, at: Vec3, push: Vec3, reach: f32) -> Option<Vec3> {
        let model = self.model()?;
        let origin = Point3::from((at - push * reach).to_array());
        let ray = Ray::new(origin, Vector3::from(push.to_array()));
        let point = Point3::from(at.to_array());
        let mut time = 2.0 * reach;
        let mut hit = false;
        let mut nearest = None;
        let mut gap = reach * reach;
        for (i, visible) in model.visible_cfg(cfg).into_iter().enumerate() {
            if !visible { continue; }
            let Some(mesh) = self.meshes[i].get_or_init(|| {
                let mesh = &model.meshes[i];
                if mesh.logo { return None; }
                let points = mesh.vertices.iter().map(|v| Point3::from(v.pos)).collect();
                let triangles: Vec<_> = mesh.indices.chunks_exact(3)
                    .filter(|t| t.iter().all(|&i| mesh.vertices.get(i as usize).is_some_and(|v| Vec3::from(v.pos).is_finite())))
                    .map(|t| [t[0] as u32, t[1] as u32, t[2] as u32]).collect();
                (!triangles.is_empty()).then(|| TriMesh::new(points, triangles))
            }) else { continue };
            if let Some(t) = mesh.cast_local_ray(&ray, time, false) {
                time = t;
                hit = true;
            } else if !hit {
                let p = mesh.project_local_point(&point, false).point;
                let d = (p - point).norm_squared();
                if d < gap {
                    gap = d;
                    nearest = Some(p);
                }
            }
        }
        let result = if hit { Some(ray.point_at(time)) } else { nearest }?;
        Some(Vec3::new(result.x, result.y, result.z))
    }

    fn split_at_x(&self, x: f32) -> (&[(Vec3, usize)], &[(Vec3, usize)]) {
        self.points.split_at(self.points.partition_point(|(point, _)| point.x < x))
    }
}

/// Складка удара корпусом в точке `r` от середины вмятины: поперёк удара, от его оси наружу, волной вдоль удара —
/// капот и крылья за мятой мордой встают гармошкой. На оси удара — ноль (направления «наружу» там нет); фаза — по
/// середине вмятины, у каждой своя.
fn panel_bulge(dent: &Dent, r: Vec3) -> Vec3 {
    let axis = dent.push.normalize_or_zero();
    let side = r - axis * r.dot(axis);
    side * (0.21 * dent.fold.min(1.0) * dent.push.length() / dent.radius)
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
    pub fn add(&mut self, mut dent: Dent, scrape: bool) -> bool {
        let Dent { center, push, radius, fold, stretch, crush, .. } = dent;
        if !push.is_finite() || !center.is_finite() || push.length_squared() < 1e-8 || self.limit <= 0.0 {
            return false;
        }
        let dir = push.normalize();
        let limit = if crush { MAX_CRUSH } else { self.limit };
        let structural = crush || fold > 0.0;
        if let Some(d) = self.list.iter_mut().find(|d| {
            let delta = d.center - center;
            let delta = delta - d.crush_up * delta.dot(d.crush_up);
            d.crush == crush && (d.fold > 0.0) == (fold > 0.0)
                && delta.length_squared() < (d.radius.min(radius) * 0.5).powi(2)
                && d.push.normalize_or_zero().dot(dir) > 0.5
        }) {
            let old = *d;
            if crush {
                if push.length_squared() > d.push.length_squared() {
                    *d = dent;
                } else if d.crush_up == Vec3::ZERO {
                    d.crush_up = dent.crush_up;
                }
                return *d != old;
            }
            if (scrape || structural) && push.length_squared() <= d.push.length_squared() {
                return false;
            }
            d.push = (if scrape || structural { push } else { d.push + push }).clamp_length_max(limit);
            d.radius = d.radius.max(radius);
            d.fold = d.fold.max(fold);
            if scrape || stretch.length_squared() > d.stretch.length_squared() {
                d.stretch = stretch;
            }
            return *d != old;
        }
        dent.push = push.clamp_length_max(limit);
        if self.list.len() >= MAX_DENTS {
            let weight = |d: &Dent| d.push.length_squared() * d.radius.powi(2);
            let weakest = self.list.iter_mut().min_by(|a, b| weight(a).total_cmp(&weight(b))).unwrap();
            if weight(&dent) <= weight(weakest) { return false; }
            *weakest = dent;
        } else {
            self.list.push(dent);
        }
        true
    }

    /// Смещение точки части.
    pub fn offset(&self, p: Vec3) -> Vec3 {
        offset_in(&self.list, self.limit, crush_scales(&self.list), p)
    }

    /// Крепление фары выдерживает смещение до 15 см включительно (№519).
    pub fn broken_lamp(&self, at: Vec3) -> bool {
        self.offset(at).length_squared() > 0.15_f32.powi(2)
    }

    /// Перенос основы подвески. Мелкие вмятины и складки жести сюда не входят.
    pub fn frame_offset(&self, p: Vec3) -> Vec3 {
        let frame_scale = crush_scales(&self.list).0;
        self.list.iter().filter(|d| d.crush).map(|d| {
            // Продольное смятие от удара выше колёс передаётся вниз на лонжероны.
            let r = p - d.center;
            let r = if d.crush_up == Vec3::ZERO { r * Vec3::new(1.0, 0.40, 1.0) } else { r };
            d.push * dent_weight(d, r)
        })
            .sum::<Vec3>() * frame_scale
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
        let near: Vec<Dent> = self.list.iter().filter(|d| {
            let bound = if d.stretch == Vec3::ZERO { d.radius } else { 2.0 * d.radius };
            if d.crush_up != Vec3::ZERO {
                let r = (lo + hi) * 0.5 - d.center;
                let planar = r - d.crush_up * r.dot(d.crush_up);
                return planar.length_squared() <= (bound + (hi - lo).length() * 0.5).powi(2);
            }
            (d.center.clamp(lo, hi) - d.center).length_squared() < bound * bound * 1.001 + 1e-6
        }).copied().collect();
        if near.is_empty() {
            return;
        }
        let scales = crush_scales(&self.list);
        let offset = |p: Vec3| offset_in(&near, self.limit, scales, p);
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
fn dent_weight(dent: &Dent, r: Vec3) -> f32 {
    let r = if dent.crush_up == Vec3::ZERO { r } else { r - dent.crush_up * r.dot(dent.crush_up) };
    let along = r.dot(dent.stretch);
    let t2 = (r.length_squared() - along * along) / (dent.radius * dent.radius);
    if t2 >= 1.0 { 0.0 } else { bump(t2) }
}

fn crush_scales(list: &[Dent]) -> (f32, f32) {
    let mut frame = 0.0;
    let mut panel = 0.0;
    for dent in list {
        if dent.crush {
            frame += dent.push.length() / dent.radius;
        } else if dent.fold > 0.0 {
            panel += dent.push.length() / dent.radius;
        }
    }
    (FRAME_SLOPE_BUDGET / frame.max(FRAME_SLOPE_BUDGET), PANEL_SLOPE_BUDGET / panel.max(PANEL_SLOPE_BUDGET))
}

fn offset_in(list: &[Dent], limit: f32, (frame_scale, panel_scale): (f32, f32), p: Vec3) -> Vec3 {
    let mut local = Vec3::ZERO;
    let mut panel = Vec3::ZERO;
    let mut frame = Vec3::ZERO;
    for dent in list {
        let r = p - dent.center;
        let k = dent_weight(dent, r);
        if k == 0.0 {
            continue;
        }
        if dent.crush {
            frame += dent.push * k;
        } else if dent.fold > 0.0 {
            panel += (dent.push + panel_bulge(dent, r)) * k;
        } else {
            local += dent.push * k;
        }
    }
    frame * frame_scale + (panel * panel_scale + local).clamp_length_max(limit)
}

/// Коробка корпуса части после вмятин: середина и полуразмеры в осях машины. `local` — место части в машине. Каждая
/// грань уходит внутрь на среднее между средним и наибольшим вдавливанием своих точек (сетка 5×5), не больше
/// `BOX_SHRINK` полуразмера.
pub fn shrink_box(dents: &Dents, local: Mat4, center: Vec3, half: Vec3) -> (Vec3, Vec3) {
    if dents.is_empty() {
        return (center, half);
    }
    let inv = local.inverse();
    let scales = crush_scales(&dents.list);
    let crushed = dents.list.iter().filter(|d| d.crush).map(|d| d.push.length()).fold(0.0, f32::max) * scales.0 / MAX_CRUSH;
    let box_limit = BOX_SHRINK + 0.28 * crushed;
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
                    let d = local.transform_vector3(offset_in(&dents.list, dents.limit, scales, inv.transform_point3(q)));
                    let inward = (-s * d[k]).max(0.0);
                    sum += inward;
                    max = max.max(inward);
                }
            }
            shrink[side] = ((sum / 25.0 + max) * 0.5).min(half[k] * box_limit);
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
        if d.stretch != Vec3::ZERO {
            e.set(&format!("Stretch{i}"), v(d.stretch));
        }
        if d.crush {
            e.set(&format!("Crush{i}"), 1);
            if d.crush_up != Vec3::ZERO {
                e.set(&format!("CrushUp{i}"), v(d.crush_up));
            }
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
        .filter_map(|i| Some(Dent {
            center: vec(&format!("Center{i}"))?,
            push: vec(&format!("Push{i}"))?,
            radius: num(&format!("Radius{i}"))?.max(0.01),
            fold: num(&format!("Fold{i}")).unwrap_or(0.0).max(0.0),
            stretch: bounded_stretch(vec(&format!("Stretch{i}")).unwrap_or_default()),
            crush: n.attr(&format!("Crush{i}")) == Some("1"),
            crush_up: vec(&format!("CrushUp{i}")).unwrap_or_default().normalize_or_zero(),
        }))
        .collect();
    Dents { list, limit: num("Limit").unwrap_or(MAX_DEPTH).clamp(0.0, MAX_DEPTH) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(center: Vec3, push: Vec3, radius: f32, fold: f32) -> Dent {
        Dent { center, push, radius, fold, stretch: Vec3::ZERO, crush: false, crush_up: Vec3::ZERO }
    }

    #[test]
    fn only_displaced_lamp_goes_dark_until_repair() {
        let mut d = Dents::new(Vec3::ONE);
        d.list.push(round(Vec3::X, -Vec3::Z * 0.1, 1.5, 0.8));
        assert!(!d.broken_lamp(Vec3::X));
        d.list[0].push = -Vec3::Z * 0.15;
        assert!(!d.broken_lamp(Vec3::X));
        d.list[0].push = -Vec3::Z * 0.16;
        assert!(d.broken_lamp(Vec3::X));
        assert!(!d.broken_lamp(-Vec3::X));
        d.relax(0.0);
        assert!(!d.broken_lamp(Vec3::X));
    }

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
        for i in 0..MAX_DENTS {
            let c = Vec3::new(rnd() * 4.0 - 2.0, rnd() * 3.0 - 1.5, rnd() * 6.0 - 3.0);
            let mut dent = round(c, Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5) * 0.3, 0.2 + rnd() * 0.8, if rnd() > 0.5 { rnd() } else { 0.0 });
            if i % 2 == 0 { dent.stretch = Vec3::X * MAX_STRETCH; }
            if i % 3 == 0 {
                dent.crush = true;
                dent.crush_up = Vec3::new(0.1, 1.0, 0.2).normalize();
            }
            dents.add(dent, false);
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
            d.add(round(Vec3::new(0.0, 0.0, 1.5), Vec3::new(0.0, 0.0, -0.1), 0.8, 0.0), false);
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
        d.add(round(Vec3::Z, Vec3::new(0.0, 0.0, -0.2), 0.8, 0.0), false);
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
        d.add(round(Vec3::new(0.0, 0.5, 1.5), Vec3::new(0.0, 0.0, -0.3), 1.2, 0.0), false);
        let (c, h) = shrink_box(&d, Mat4::IDENTITY, Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.0, 0.8, 1.5));
        assert!(h.z < 1.5 && h.z >= 1.5 * (1.0 - BOX_SHRINK * 0.5) - 1e-4, "{h}");
        assert!(c.z < 0.0, "середина уходит от удара: {c}");
        assert!((c.z + h.z - 1.5).abs() > 0.01 && (c.z - h.z + 1.5).abs() < 1e-4, "задняя грань на месте");
        assert_eq!((c.x, h.x), (0.0, 1.0));
    }

    #[test]
    fn normals_tilt_inside_dent() {
        let mut d = Dents::new(Vec3::splat(1.0));
        d.add(round(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, -0.3, 0.0), 1.0, 0.0), false);
        let mut v = [gam::Vertex { pos: [0.5, 1.0, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.0; 2], color: [255; 4], uv1: [0.0; 2], uv2: [0.0; 2] }];
        d.deform(&mut v);
        assert!(v[0].pos[1] < 1.0);
        assert!(v[0].normal[0] < -0.05 && v[0].normal[1] > 0.5, "нормаль склона вмятины смотрит к её середине: {:?}", v[0].normal);
    }

    #[test]
    fn save_roundtrip() {
        let mut d = Dents::new(Vec3::splat(1.0));
        let mut dent = round(Vec3::new(0.1, 0.2, 0.3), Vec3::new(0.0, -0.1, 0.0), 0.5, 0.8);
        dent.stretch = Vec3::Z * 0.67;
        d.add(dent, false);
        let mut rt = crate::formats::xml::Element::new("Runtime");
        write(&d, &mut rt);
        let back = read(&rt);
        assert_eq!(back.list.len(), 1);
        assert!((back.list[0].center - d.list[0].center).length() < 1e-3 && (back.limit - d.limit).abs() < 1e-3);
        assert!((back.list[0].fold - 0.8).abs() < 1e-3);
        assert!((back.list[0].stretch - dent.stretch).length() < 1e-3);
        rt.children[0].attrs.retain(|(name, _)| name != "Stretch0");
        assert_eq!(read(&rt).list[0].stretch, Vec3::ZERO);
    }
    /// Удар корпусом в лоб: капот за мордой встаёт складками поперёк удара, а не только уезжает назад (№125).
    #[test]
    fn crash_folds_rise_across_push() {
        let pts: Vec<Vec3> = (0..10).map(|i| Vec3::new(0.0, 0.9, 1.4 - i as f32 * 0.08)).collect();
        let lift = |fold: f32| {
            let mut d = Dents::new(Vec3::new(0.8, 0.8, 1.5));
            d.add(round(Vec3::new(0.0, 0.5, 1.5), Vec3::new(0.0, 0.0, -0.25), 1.0, fold), false);
            pts.iter().map(|&p| d.offset(p).y.abs()).fold(0.0f32, f32::max)
        };
        assert!(lift(0.0) < 1e-6, "гладкая вмятина капот не поднимает");
        assert!(lift(super::CRASH_FOLD) > 0.006, "подъём капота: {}", lift(super::CRASH_FOLD));
        assert_eq!(crash(10.0, Vec3::ZERO, 1.0, 1.0, FULL_CRUSH_SPEED).map(|s| s.fold), Some(super::CRASH_FOLD));
        assert_eq!(shell(1.0).fold, 0.0);
    }

    #[test]
    fn scrape_extends_along_slide() {
        let slide = Vec3::Z * 15.0;
        let size = crash(2.0, slide, 1.0, 1.0, FULL_CRUSH_SPEED).unwrap();
        let mut d = Dents::new(Vec3::ONE);
        let stretch = crash_stretch(Vec3::X, Vec3::Y, slide, size.fold);
        let dent = Dent { center: Vec3::ZERO, push: Vec3::X * size.depth, radius: size.radius, fold: size.fold, stretch, crush: false, crush_up: Vec3::ZERO };
        assert!(size.scrape && d.add(dent, size.scrape));
        assert!(!d.add(dent, size.scrape));
        assert!(size.depth <= 0.035);
        assert!(d.offset(Vec3::Z * 1.5 * size.radius).length() > 0.001);
        assert_eq!(d.offset(Vec3::Y * 1.5 * size.radius), Vec3::ZERO);

        let mut d = Dents::new(Vec3::ONE);
        let crush = Dent { push: Vec3::X * 0.15, stretch: Vec3::Y * 0.67, ..dent };
        assert!(d.add(crush, false));
        assert!(!d.add(dent, size.scrape));
        assert_eq!(d.list, [crush]);
    }

    #[test]
    fn contact_hits_inside_visible_triangle() {
        let panel = |z| gam::Mesh {
            name: String::new(), mesh_type: 0, node: 0, material: 0, logo: false,
            vertices: [[-2.0, -2.0, z], [2.0, -2.0, z], [0.0, 2.0, z]].into_iter()
                .map(|pos| gam::Vertex {
                    pos, normal: [0.0, 0.0, 1.0], uv: [0.0; 2], color: [255; 4], uv1: [0.0; 2], uv2: [0.0; 2],
                }).collect(),
            indices: vec![0, 1, 2], local: Vec::new(), influences: Vec::new(),
        };
        let model = gam::Model {
            dir: Default::default(), bones: Vec::new(), meshes: vec![panel(0.0), panel(0.2)], skins: Vec::new(),
            groups: vec![gam::MeshGroup { name: String::new(), meshes: vec![0, 1], variants: vec![vec![0], vec![1]] }],
            collision: None, geoms: Vec::new(), hier_geoms: Vec::new(), limits: Vec::new(),
            bbox_min: [-2.0, -2.0, 0.0], bbox_max: [2.0, 2.0, 0.2], animations: Vec::new(),
        };
        let surface = surface("test: contact_hits_inside_visible_triangle", Arc::new(model));
        let at = Vec3::new(0.25, 0.0, 0.4);
        for (cfg, z) in [(0, 0.0), (1, 0.2)] {
            let point = surface.contact(cfg, at, -Vec3::Z, 0.6).unwrap();
            assert!(point.distance(Vec3::new(0.25, 0.0, z)) < 1e-5);
        }
    }

    #[test]
    fn full_list_does_not_move_unrelated_hit() {
        let mut d = Dents::new(Vec3::ONE);
        for i in 0..MAX_DENTS {
            d.add(round(Vec3::X * i as f32, Vec3::Y * 0.04, 0.2, 0.0), false);
        }
        let before = d.list.clone();
        let center = Vec3::X * MAX_DENTS as f32;
        assert!(!d.add(round(center, Vec3::Y * 0.01, 0.2, 0.0), false));
        assert_eq!(d.list, before);
        assert!(d.add(round(center, Vec3::Y * 0.10, 0.2, 0.0), false));
        assert!(d.list.iter().any(|dent| dent.center == center));
        assert_eq!(d.list.iter().filter(|dent| before.contains(dent)).count(), MAX_DENTS - 1);
    }

    #[test]
    fn frame_crush_uses_the_same_power_coefficient_and_survives_save() {
        let full = crash(32.0, Vec3::ZERO, 1.0, 1.0, FULL_CRUSH_SPEED).unwrap();
        let half = crash(32.0, Vec3::ZERO, 1.0, 0.5, FULL_CRUSH_SPEED).unwrap();
        assert_eq!(half.crush, full.crush * 0.5);
        assert_eq!(crash(32.0, Vec3::ZERO, 1.0, 0.99, FULL_CRUSH_SPEED).unwrap().crush, full.crush * 0.99);
        assert_eq!(crash(10.0, Vec3::ZERO, 1.0, 1.0, FULL_CRUSH_SPEED).unwrap().crush, 0.0);
        let p = Vec3::new(0.5, 0.0, 0.0);
        let mut d = Dents::new(Vec3::ONE);
        let dent = crumple(Vec3::ZERO, Vec3::X, 1.8, full.crush, Vec3::ZERO);
        assert!(d.add(dent, false));
        assert!(!d.add(dent, false));
        assert!(d.frame_offset(p).length() > 0.6);
        let mut rt = crate::formats::xml::Element::new("Runtime");
        write(&d, &mut rt);
        let mut saved = read(&rt);
        assert!(saved.list[0].crush);
        assert!(saved.frame_offset(p).distance(d.frame_offset(p)) < 1e-3);
        saved.relax(0.5);
        assert!(saved.frame_offset(p).length() < d.frame_offset(p).length());
        saved.relax(0.0);
        assert_eq!(saved.frame_offset(p), Vec3::ZERO);
    }

    #[test]
    fn frontal_crush_at_normal_road_speed() {
        let scout = full_crush_speed(55.0 / 3.6, 1.0);
        let bug = full_crush_speed(90.0 / 3.6, 1.0);
        let severity = |speed, reference| crash(speed, Vec3::ZERO, 1.0, 1.0, reference).unwrap().crush;
        assert!((0.11..0.15).contains(&severity(13.3, scout)));
        assert!((0.36..0.40).contains(&severity(18.5, bug)));
        assert_eq!(severity(8.0, scout), 0.0);
        assert_eq!(full_crush_speed(55.0 / 3.6, 0.0), FULL_CRUSH_SPEED);
        assert_eq!(full_crush_speed(0.0, 1.0), FULL_CRUSH_SPEED);
    }

    #[test]
    fn longitudinal_crush_carries_cabin_frame_and_wheels_together() {
        let upper = Vec3::new(0.25, 1.4, 0.45);
        let lower = Vec3::new(upper.x, 0.0, upper.z);
        let axis = Vec3::new(0.0, -0.12, -1.0).normalize();
        let crush = crumple(Vec3::new(0.0, 1.0, 0.0), axis, 1.8, 0.7, Vec3::Y);
        let mut d = Dents::new(Vec3::ONE);
        d.add(crush, false);
        let trace = |p| d.offset(p).dot(axis);
        assert!((trace(upper) - trace(lower)).abs() < 1e-5);
        assert!((trace(upper) - d.frame_offset(lower).dot(axis)).abs() < 1e-5);
        let mut rt = crate::formats::xml::Element::new("Runtime");
        write(&d, &mut rt);
        assert_eq!(read(&rt).list[0].crush_up, Vec3::Y);
    }

    #[test]
    fn overlapping_old_crashes_preserve_edge_direction() {
        let mut dents = Dents::new(Vec3::ONE);
        for i in 0..5 {
            let center = Vec3::new(0.04 * i as f32, 0.2 * i as f32, 0.19 * i as f32);
            let axis = Vec3::new(0.08 * i as f32, -0.1, -1.0).normalize();
            dents.list.push(Dent { center, push: axis * 1.2, radius: 1.3, fold: 0.36,
                stretch: axis * MAX_STRETCH, crush: true, crush_up: Vec3::Y });
            dents.list.push(round(center, axis * 0.28, 0.55, 0.8));
        }
        for x in -10..10 {
            for z in -20..20 {
                let p = Vec3::new(x as f32 * 0.09, 0.42, z as f32 * 0.09);
                for edge in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::ONE.normalize()] {
                    let edge = edge * 0.06;
                    let deformed = edge + dents.offset(p + edge) - dents.offset(p);
                    assert!(edge.dot(deformed) > 0.3 * edge.length_squared(), "{p}, {edge}: {deformed}");
                }
            }
        }
    }
}
