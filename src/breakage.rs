//! Повреждения частей по группам мешей (`VehiclePart::BreakModel`, `_CalcMeshToBreak`,
//! `_OnDurabilityValueAfterChange`, `VehiclePartPrototypeInfo::_InitModelMeshes`).
//!
//! У каждой группы мешей модели части своё здоровье (`ModelPart`): из `<GroupsHealth имя_группы="…">` прототипа,
//! иначе прочность части поровну. Удар (точка, направление, нормаль) выбирает видимый меш лучом длиной 8 м через
//! точку удара в осях части — касание, ближайшее к точке в 100 м от удара со стороны нормали; группа меша теряет
//! здоровье на износ прочности части, и её вариант меша сдвигается к более разбитому (вариант 0 — целый). Ремонт
//! (прочность выросла) лечит каждую группу на тот же прирост и пересчитывает варианты.

use crate::formats::gam::Model;
use crate::game::Game;
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const HALF_RAY_LENGTH: f32 = 4.0;
const CAUSE_POINT_DISTANCE: f32 = 100.0;

/// Модели частей (с диска — один раз).
pub fn model(game: &Game, id: &str) -> Option<Arc<Model>> {
    static CACHE: Mutex<Option<HashMap<String, Option<Arc<Model>>>>> = Mutex::new(None);
    let id = id.to_ascii_lowercase();
    let mut c = CACHE.lock().unwrap();
    let map = c.get_or_insert_with(HashMap::new);
    map.entry(id.clone()).or_insert_with(|| game.model_file(&id).and_then(|p| Model::load(&p).ok()).map(Arc::new)).clone()
}

/// Дым разрушенных групп по группам (`JadedEffect<i>` сейва): заготовка и место в осях части.
pub type Jaded = Vec<Option<(String, Vec3)>>;

/// Здоровье групп мешей части и их варианты (`m_modelParts`, `Configuration::m_groupVariants`).
#[derive(Clone, Debug, Default)]
pub struct Groups {
    pub health: Vec<f32>,
    pub max: Vec<f32>,
    pub variants: Vec<usize>,
    /// Дым, огонь или искры разрушенной группы (`ModelPart::jadedEffect`): заготовка и место в осях части.
    pub jaded: Jaded,
}

impl Groups {
    /// `_InitModelMeshes`: группы модели, здоровье — `GroupsHealth` прототипа или прочность поровну. Без групп — нет.
    pub fn new(game: &Game, model: &Model, prototype: &str, durability: f32) -> Option<Groups> {
        let n = model.groups.len();
        if n == 0 {
            return None;
        }
        let even = durability / n as f32;
        let node = game.prototype_chain(prototype).into_iter().find_map(|p| p.child("GroupsHealth"));
        let max: Vec<f32> = model.groups.iter().map(|g| node.and_then(|e| e.attr_f32(&g.name)).unwrap_or(even)).collect();
        Some(Groups { health: max.clone(), max, variants: vec![0; n], jaded: vec![None; n] })
    }

    /// Номер конфигурации (`FromGroupVariants`): смешанная запись вариантов, первая группа — старшая.
    pub fn cfg(&self, model: &Model) -> usize {
        let mut num = 0;
        for (g, group) in model.groups.iter().enumerate() {
            num = num * group.variants.len().max(1) + self.variants.get(g).copied().unwrap_or(0).min(group.variants.len().saturating_sub(1));
        }
        num
    }

    /// Варианты из номера конфигурации (`FromCfgNum`; сейв: `Cfg`).
    pub fn set_cfg(&mut self, model: &Model, cfg: usize) {
        let size: usize = model.groups.iter().map(|g| g.variants.len().max(1)).product();
        let (mut num, mut rest) = (cfg.min(size.saturating_sub(1)), size);
        for (g, group) in model.groups.iter().enumerate() {
            let step = rest / group.variants.len().max(1);
            if let Some(v) = self.variants.get_mut(g) {
                *v = if step > 0 { num / step } else { 0 };
            }
            if step > 0 {
                num %= step;
            }
            rest = step;
        }
    }

    /// `BreakModel` после выбора меша: группа `group` теряет `damage`; `true` — вариант сменился (`GE_PART_BROKEN`).
    pub fn hit(&mut self, model: &Model, group: usize, damage: f32) -> bool {
        let Some(g) = model.groups.get(group) else { return false };
        let n = g.variants.len();
        if n <= 1 {
            return false;
        }
        let (max, h) = (self.max[group], &mut self.health[group]);
        *h = (*h - damage).max(0.0).min(max);
        // Здоровье группы 0 (`GroupsHealth` с нулём): у оригинала деление на ноль даёт самый разбитый вариант.
        let steps = if max > 0.0 { ((n - 1) as f64 / max as f64 * *h as f64 + 1.0 - 0.001) as i64 } else { i64::MIN / 2 };
        let mut var = n as i64 - steps - 1;
        if var < 0 || var >= n as i64 {
            var = n as i64 - 1;
        }
        let changed = self.variants[group] != var as usize;
        self.variants[group] = var as usize;
        changed
    }

    /// `_OnDurabilityValueAfterChange` (только рост прочности — ремонт): каждая группа лечится на `delta`,
    /// вариант — по доле потерянного здоровья; группа, сменившая вариант, теряет дым (`jadedEffect`). Итог —
    /// группы, сменившие вариант.
    pub fn repair(&mut self, model: &Model, delta: f32) -> Vec<usize> {
        let mut changed = Vec::new();
        if delta <= 0.0 || self.health.len() != model.groups.len() {
            return changed;
        }
        for (i, g) in model.groups.iter().enumerate() {
            let max = self.max[i];
            self.health[i] = (self.health[i] + delta).max(0.0).min(max);
            let n = g.variants.len();
            let mut var = if max > 0.0 { ((max - self.health[i]) as f64 / max as f64 * n as f64) as usize } else { usize::MAX };
            if var >= n {
                var = n.saturating_sub(1);
            }
            if self.variants[i] != var {
                changed.push(i);
                if let Some(j) = self.jaded.get_mut(i) {
                    *j = None;
                }
            }
            self.variants[i] = var;
        }
        changed
    }
}

/// `_CalcMeshToBreak`: удар в осях мира (`at` — матрица части) → видимый меш конфигурации `cfg`, в который попал луч
/// (все меши `cfg->m_meshes`, и вне групп — на них встаёт только декаль), его группа, точка попадания и нормаль меша в
/// осях части (нормаль — от начала части, как у оригинала).
pub fn pick(model: &Model, cfg: usize, at: Mat4, pos: Vec3, dir: Vec3, normal: Vec3) -> Option<(Option<usize>, usize, Vec3, Vec3)> {
    let inv = at.inverse();
    let d = dir.normalize_or(Vec3::X);
    let start = inv.transform_point3(pos - d * HALF_RAY_LENGTH);
    let end = inv.transform_point3(pos + d * HALF_RAY_LENGTH);
    let local_normal = inv.transform_vector3(normal);
    let hit_point = (start + end) * 0.5;
    let ray = (end - start).normalize_or(Vec3::X);
    let mut to_cause = ray * CAUSE_POINT_DISTANCE;
    if to_cause.dot(local_normal) < 0.0 {
        to_cause = -to_cause;
    }
    let cause = hit_point + to_cause;
    let length = start.distance(end);
    // Видимые меши конфигурации и их группы.
    let visible = model.visible_cfg(cfg);
    let mut group_of = vec![None; model.meshes.len()];
    for (gi, g) in model.groups.iter().enumerate() {
        for &m in &g.meshes {
            if let Some(x) = group_of.get_mut(m as usize) {
                *x = Some(gi);
            }
        }
    }
    let mut best: Option<(f32, Option<usize>, usize, Vec3, Vec3)> = None;
    for (mi, mesh) in model.meshes.iter().enumerate() {
        if !visible.get(mi).copied().unwrap_or(false) {
            continue;
        }
        let gi = group_of[mi];
        // Габарит меша — быстрый отсев; луч, начатый внутри, проверяется всегда.
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for v in &mesh.vertices {
            let p = Vec3::from(v.pos);
            lo = lo.min(p);
            hi = hi.max(p);
        }
        if segment_box(start, ray, length, lo, hi).is_none() {
            continue;
        }
        for tri in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices.get(i as usize).map_or(Vec3::ZERO, |v| Vec3::from(v.pos)));
            let Some(t) = ray_triangle(start, ray, a, b, c).filter(|&t| (0.0..=length).contains(&t)) else { continue };
            let p = start + ray * t;
            let dist = p.distance(cause);
            if best.is_none_or(|(d, ..)| dist < d) {
                let mut n = (b - a).cross(c - a).normalize_or(Vec3::Y);
                if n.dot(p) < 0.0 {
                    n = -n;
                }
                best = Some((dist, gi, mi, p, n));
            }
        }
    }
    best.map(|(_, g, m, p, n)| (g, m, p, n))
}

/// Расстояние до входа отрезка в коробку, ноль при старте внутри.
pub(crate) fn segment_box(o: Vec3, d: Vec3, len: f32, lo: Vec3, hi: Vec3) -> Option<f32> {
    let (mut t0, mut t1) = (0.0f32, len);
    for k in 0..3 {
        if d[k].abs() < 1e-8 {
            if o[k] < lo[k] || o[k] > hi[k] {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

/// Möller–Trumbore, обе стороны треугольника.
pub(crate) fn ray_triangle(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    Some(e2.dot(q) * inv)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Кабина «Жука»: группы с разбитыми вариантами, номер конфигурации туда и обратно, нулевое здоровье — последний
    /// вариант, ремонт на всю прочность — целые меши; удар спереди по кабине выбирает группу.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn bug_cabin_breaks_and_repairs() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let m = model(&game, "bugcab01").expect("модель");
        let mut g = Groups::new(&game, &m, "bugCab01", 4.5).expect("группы");
        assert_eq!(g.health.len(), m.groups.len());
        let breakable = (0..m.groups.len()).find(|&i| m.groups[i].variants.len() > 1).expect("группа с вариантами");
        assert!(g.hit(&m, breakable, 1e6));
        assert_eq!(g.variants[breakable], m.groups[breakable].variants.len() - 1);
        let cfg = g.cfg(&m);
        let mut back = Groups::new(&game, &m, "bugCab01", 4.5).unwrap();
        back.set_cfg(&m, cfg);
        assert_eq!(back.variants, g.variants);
        assert!(!g.repair(&m, 1e6).is_empty());
        assert!(g.variants.iter().all(|&v| v == 0));
        let picked = pick(&m, g.cfg(&m), Mat4::IDENTITY, Vec3::new(0.0, 1.0, 3.0), Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0));
        assert!(picked.is_some(), "удар спереди не задел меши");
    }
}
