//! Широкая фаза столкновений для rapier: какие коллайдеры могут касаться друг друга.
//!
//! Своя вместо `BroadPhaseMultiSap` из rapier 0.22: та каждый шаг помечает «грязными» все
//! подобласти каждой области и перебирает весь мир, даже если ничего не сдвинулось (на `r1m2` —
//! около 3 мс шага). У нас вся обстановка неподвижна и висит на одном теле, поэтому пары нужны
//! только для подвижных тел: машин, обломков, сорванных объектов. Неподвижные коллайдеры лежат в
//! сетке по земле, огромные (рельеф, дорожные сетки на всю карту) — отдельным списком; каждый
//! шаг подвижные проверяются против них и друг друга, а разница с прошлым шагом уходит в
//! события пар.

use rapier3d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d::prelude::{BroadPhase, BroadPhasePairEvent, Collider, ColliderHandle, ColliderPair, ColliderSet, Real, RigidBodySet, RigidBodyType};
use std::collections::{HashMap, HashSet};

/// Клетка сетки неподвижных коллайдеров, м.
const CELL: Real = 64.0;
/// Коллайдер шире этого — «огромный»: его проверяют со всеми подвижными без сетки.
const HUGE: Real = 512.0;

fn key(a: ColliderHandle, b: ColliderHandle) -> (ColliderHandle, ColliderHandle) {
    if a.into_raw_parts() <= b.into_raw_parts() { (a, b) } else { (b, a) }
}

#[derive(Default)]
pub struct GridBroadPhase {
    /// Габариты всех известных коллайдеров (с запасом на предсказание).
    aabbs: HashMap<ColliderHandle, Aabb>,
    /// Подвижные коллайдеры (их тело не неподвижно).
    moving: HashSet<ColliderHandle>,
    /// Неподвижные: сетка клеток по X и Z и огромные.
    grid: HashMap<(i32, i32), Vec<ColliderHandle>>,
    cells_of: HashMap<ColliderHandle, Vec<(i32, i32)>>,
    huge: HashSet<ColliderHandle>,
    /// Пары, о которых узкая фаза уже знает, — по возрастанию номеров (`order`).
    pairs: Vec<(ColliderHandle, ColliderHandle)>,
}

/// Порядок пар — по номерам коллайдеров: порядок обхода `HashSet` свой в каждом запуске, а от порядка пар зависит
/// порядок решения контактов, и прогон бы не повторялся.
fn order(&(a, b): &(ColliderHandle, ColliderHandle)) -> ((u32, u32), (u32, u32)) {
    (a.into_raw_parts(), b.into_raw_parts())
}

impl GridBroadPhase {
    fn cells(aabb: &Aabb) -> impl Iterator<Item = (i32, i32)> {
        let (x0, x1) = ((aabb.mins.x / CELL).floor() as i32, (aabb.maxs.x / CELL).floor() as i32);
        let (z0, z1) = ((aabb.mins.z / CELL).floor() as i32, (aabb.maxs.z / CELL).floor() as i32);
        (x0..=x1).flat_map(move |x| (z0..=z1).map(move |z| (x, z)))
    }

    fn forget(&mut self, handle: ColliderHandle) {
        self.aabbs.remove(&handle);
        self.moving.remove(&handle);
        self.huge.remove(&handle);
        if let Some(cells) = self.cells_of.remove(&handle) {
            for cell in cells {
                if let Some(list) = self.grid.get_mut(&cell) {
                    list.retain(|&h| h != handle);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d::prelude::{RigidBodyBuilder, ColliderBuilder};
    #[test]
    fn point_cars_keep_dynamic_contacts_without_fixed_or_kinematic_pairs() {
        let mut bodies = RigidBodySet::new();
        let mut colliders = ColliderSet::new();
        let fixed = bodies.insert(RigidBodyBuilder::fixed());
        let far = bodies.insert(RigidBodyBuilder::kinematic_position_based());
        let near = bodies.insert(RigidBodyBuilder::dynamic());
        let handles: Vec<_> = [fixed,far,near].into_iter().map(|b| colliders.insert_with_parent(ColliderBuilder::cuboid(1.0,1.0,1.0),b,&mut bodies)).collect();
        let mut broad = GridBroadPhase::default();
        let mut events = Vec::new();
        broad.update(1.0/60.0,0.0,&mut colliders,&bodies,&handles,&[],&mut events);
        assert_eq!(broad.pairs.len(),2);
        assert!(!broad.pairs.contains(&key(handles[0],handles[1])));
        bodies[far].set_body_type(RigidBodyType::Dynamic,true);
        broad.update(1.0/60.0,0.0,&mut colliders,&bodies,&handles,&[],&mut events);
        assert_eq!(broad.pairs.len(),3);
        bodies[far].set_body_type(RigidBodyType::KinematicPositionBased,true);
        broad.update(1.0/60.0,0.0,&mut colliders,&bodies,&handles,&[],&mut events);
        assert_eq!(broad.pairs.len(),2);
    }

    /// №278: в паре с подвижным неподвижный и кинематический — всегда первые, сколько бы ни был номер; смена вида тела
    /// разворачивает пару — удаление старой раньше добавления новой.
    #[test]
    fn static_and_kinematic_go_first_in_pairs() {
        let mut bodies = RigidBodySet::new();
        let mut colliders = ColliderSet::new();
        let moving = bodies.insert(RigidBodyBuilder::dynamic());
        let other = bodies.insert(RigidBodyBuilder::dynamic());
        let ground = bodies.insert(RigidBodyBuilder::fixed());
        // Подвижные заведены раньше — номера их коллайдеров меньше, чем у земли.
        let handles: Vec<_> = [moving, other, ground].into_iter().map(|b| colliders.insert_with_parent(ColliderBuilder::cuboid(1.0,1.0,1.0),b,&mut bodies)).collect();
        let mut broad = GridBroadPhase::default();
        let mut events = Vec::new();
        broad.update(1.0/60.0,0.0,&mut colliders,&bodies,&handles,&[],&mut events);
        assert!(broad.pairs.contains(&(handles[2], handles[0])), "неподвижный не первый: {:?}", broad.pairs);
        assert!(broad.pairs.contains(&(handles[2], handles[1])));
        bodies[other].set_body_type(RigidBodyType::KinematicPositionBased,true);
        events.clear();
        broad.update(1.0/60.0,0.0,&mut colliders,&bodies,&handles,&[],&mut events);
        assert!(broad.pairs.contains(&(handles[1], handles[0])), "кинематический не первый: {:?}", broad.pairs);
        let kinds: Vec<bool> = events.iter().map(|e| matches!(e, BroadPhasePairEvent::AddPair(_))).collect();
        // Уходят развёрнутая пара и «кинематический — неподвижный» (такие не сталкиваются), приходит одна.
        assert_eq!(kinds, vec![false, false, true], "сначала удаления, потом добавление развёрнутой пары");
    }
}

impl BroadPhase for GridBroadPhase {
    fn update(
        &mut self,
        _dt: Real,
        prediction_distance: Real,
        colliders: &mut ColliderSet,
        bodies: &RigidBodySet,
        modified_colliders: &[ColliderHandle],
        removed_colliders: &[ColliderHandle],
        events: &mut Vec<BroadPhasePairEvent>,
    ) {
        // Удалённые: их пары узкая фаза снимает сама.
        for &handle in removed_colliders {
            self.forget(handle);
            self.pairs.retain(|&(a, b)| a != handle && b != handle);
        }

        // Изменённые: новые габариты; неподвижные — в сетку. Подвижный, оставшийся подвижным (каждый шаг — каждая
        // машина), только меняет коробку: перекладка через `forget` стоила хэш-удалений и вставок на каждый.
        for &handle in modified_colliders {
            let Some(co) = colliders.get(handle) else { continue };
            let movable = co.parent().and_then(|p| bodies.get(p)).is_some_and(|b| !b.is_fixed());
            if movable && co.is_enabled() && self.moving.contains(&handle) {
                self.aabbs.insert(handle, co.compute_aabb().loosened(prediction_distance));
                continue;
            }
            self.forget(handle);
            if !co.is_enabled() {
                continue;
            }
            let aabb = co.compute_aabb().loosened(prediction_distance);
            let movable = co.parent().and_then(|p| bodies.get(p)).is_some_and(|b| !b.is_fixed());
            if movable {
                self.moving.insert(handle);
            } else if aabb.extents().x.max(aabb.extents().z) > HUGE {
                self.huge.insert(handle);
            } else {
                let cells: Vec<_> = Self::cells(&aabb).collect();
                for &cell in &cells {
                    self.grid.entry(cell).or_default().push(handle);
                }
                self.cells_of.insert(handle, cells);
            }
            self.aabbs.insert(handle, aabb);
        }

        // Пары подвижных: с огромными, с неподвижными по сетке и между собой. Подвижные — по возрастанию левого
        // края по X: пара между ними возможна, только пока следующий начинается левее конца этого (развёртка), а не
        // всех со всеми (сотни коллайдеров машин — десятки тысяч проверок на шаг, 0,8 мс на `r1m3`).
        let mut movers: Vec<(ColliderHandle, Aabb)> = self.moving.iter().filter_map(|&h| Some((h, *self.aabbs.get(&h)?))).collect();
        movers.sort_unstable_by(|a, b| a.1.mins.x.total_cmp(&b.1.mins.x).then_with(|| a.0.into_raw_parts().cmp(&b.0.into_raw_parts())));
        let mut current: Vec<(ColliderHandle, ColliderHandle)> = Vec::new();
        for (i, &(a, box_a)) in movers.iter().enumerate() {
            // Неподвижный — всегда первым в паре, по номерам не упорядочивать (№278): номера rapier раздаёт заново из
            // освободившихся, и после переезда колёса с номерами ниже дорог оказывались первыми. rapier тогда
            // разворачивает касание (`relative_dominance < 0`), и у колёс-звеньев связи (№270) многозвенный контакт с
            // дорогой держал хуже — колёса проседали в полотно до 0,1 м и прыгали. Загрузка сейва раздавала номера
            // заново, и всё проходило.
            for &b in &self.huge {
                if self.aabbs.get(&b).is_some_and(|box_b| box_a.intersects(box_b)) {
                    current.push((b, a));
                }
            }
            for cell in Self::cells(&box_a) {
                for &b in self.grid.get(&cell).into_iter().flatten() {
                    if self.aabbs.get(&b).is_some_and(|box_b| box_a.intersects(box_b)) {
                        current.push((b, a));
                    }
                }
            }
            for &(b, box_b) in &movers[i + 1..] {
                if box_b.mins.x > box_a.maxs.x {
                    break;
                }
                if box_a.intersects(&box_b) {
                    // Кинематический (дальняя машина, №182) — тоже первым против подвижного, как неподвижный выше.
                    let dynamic = |h: ColliderHandle| colliders.get(h).and_then(|c| c.parent()).and_then(|p| bodies.get(p)).is_some_and(|b| b.is_dynamic());
                    current.push(match (dynamic(a), dynamic(b)) {
                        (true, false) => (b, a),
                        (false, true) => (a, b),
                        _ => key(a, b),
                    });
                }
            }
        }
        // Дальние машины — кинематические: их геометрия остаётся для запросов, но контакт
        // с ландшафтом и друг с другом не решается. Не передавать в narrow phase заведомо
        // запрещённые пары (то же правило ActiveCollisionTypes, что у самого rapier).
        current.retain(|&(a,b)| {
            let (Some(a),Some(b)) = (colliders.get(a),colliders.get(b)) else { return false };
            let kind = |c: &Collider| c.parent().and_then(|p| bodies.get(p)).map_or(RigidBodyType::Fixed, |b| b.body_type());
            let (ka,kb) = (kind(a),kind(b));
            a.active_collision_types().test(ka,kb) || b.active_collision_types().test(ka,kb)
        });
        // Неподвижный в нескольких клетках находится несколько раз.
        current.sort_unstable_by_key(order);
        current.dedup();

        // Разница с прошлым шагом — слиянием двух упорядоченных списков; события — по номерам.
        // Удаления — раньше добавлений: пара, сменившая порядок (тело стало подвижным или кинематическим), уходит и
        // приходит в одном шаге, и добавление до удаления узкая фаза пропустила бы как уже известное — пара пропала бы.
        let (mut i, mut j) = (0, 0);
        let (mut gone, mut added) = (Vec::new(), Vec::new());
        while i < self.pairs.len() || j < current.len() {
            match (self.pairs.get(i), current.get(j)) {
                (Some(p), Some(c)) if order(p) == order(c) => {
                    i += 1;
                    j += 1;
                }
                (Some(p), Some(c)) if order(p) < order(c) => {
                    gone.push(*p);
                    i += 1;
                }
                (Some(_), Some(c)) | (None, Some(c)) => {
                    added.push(*c);
                    j += 1;
                }
                (Some(p), None) => {
                    gone.push(*p);
                    i += 1;
                }
                (None, None) => break,
            }
        }
        for (a, b) in gone {
            if colliders.contains(a) && colliders.contains(b) {
                events.push(BroadPhasePairEvent::DeletePair(ColliderPair::new(a, b)));
            }
        }
        events.extend(added.into_iter().map(|(a, b)| BroadPhasePairEvent::AddPair(ColliderPair::new(a, b))));
        self.pairs = current;
    }
}
