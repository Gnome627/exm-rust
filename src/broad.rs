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
use rapier3d::prelude::{BroadPhase, BroadPhasePairEvent, ColliderHandle, ColliderPair, ColliderSet, Real, RigidBodySet};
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
    /// Пары, о которых узкая фаза уже знает.
    pairs: HashSet<(ColliderHandle, ColliderHandle)>,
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

        // Изменённые: новые габариты; неподвижные — в сетку.
        for &handle in modified_colliders {
            let Some(co) = colliders.get(handle) else { continue };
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

        // Пары подвижных: с огромными, с неподвижными по сетке и между собой.
        let movers: Vec<ColliderHandle> = self.moving.iter().copied().collect();
        let mut current = HashSet::new();
        for (i, &a) in movers.iter().enumerate() {
            let Some(box_a) = self.aabbs.get(&a) else { continue };
            for &b in &self.huge {
                if self.aabbs.get(&b).is_some_and(|box_b| box_a.intersects(box_b)) {
                    current.insert(key(a, b));
                }
            }
            for cell in Self::cells(box_a) {
                for &b in self.grid.get(&cell).into_iter().flatten() {
                    if self.aabbs.get(&b).is_some_and(|box_b| box_a.intersects(box_b)) {
                        current.insert(key(a, b));
                    }
                }
            }
            for &b in &movers[i + 1..] {
                if self.aabbs.get(&b).is_some_and(|box_b| box_a.intersects(box_b)) {
                    current.insert(key(a, b));
                }
            }
        }

        // Пары — по номерам коллайдеров: порядок обхода `HashSet` свой в каждом запуске, а от
        // порядка пар зависит порядок решения контактов, и прогон бы не повторялся.
        let order = |(a, b): &(ColliderHandle, ColliderHandle)| (a.into_raw_parts(), b.into_raw_parts());
        let mut added: Vec<_> = current.difference(&self.pairs).copied().collect();
        added.sort_unstable_by_key(order);
        for (a, b) in added {
            events.push(BroadPhasePairEvent::AddPair(ColliderPair::new(a, b)));
        }
        let mut gone: Vec<_> = self.pairs.difference(&current).copied().collect();
        gone.sort_unstable_by_key(order);
        for (a, b) in gone {
            if colliders.contains(a) && colliders.contains(b) {
                events.push(BroadPhasePairEvent::DeletePair(ColliderPair::new(a, b)));
            }
        }
        self.pairs = current;
    }
}
