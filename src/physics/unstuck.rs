//! Кнопка «выбраться из трудного места» (№272, решение пользователя 17.11.2026): задевает ли корпус машины что-нибудь
//! в позе и где под точкой опора — без крыш над машиной.
use super::*;
use rapier3d::parry::shape::Cuboid;

impl Physics {
    /// Коробки корпуса машины, что сталкиваются с миром (без подрезанного низа и шаров орудий), — место в осях тела и
    /// половины сторон.
    fn hull_boxes(&self, car: &Car) -> Vec<(Isometry3<f32>, Vector3<f32>)> {
        self.bodies[car.body]
            .colliders()
            .iter()
            .filter_map(|&h| {
                let c = self.colliders.get(h)?;
                if c.is_sensor() || c.collision_groups().filter == Group::NONE {
                    return None;
                }
                Some((*c.position_wrt_parent()?, c.shape().as_cuboid()?.half_extents))
            })
            .collect()
    }

    /// Что держит машину на месте: всё твёрдое, кроме её пространства (корпус, колёса, прицеп), датчиков, летунов,
    /// стен `player_passmap` (их проверяет `Drive`) и убранных ломаемых. Обломки и мелочь (`GROUP_2`) — тоже держат.
    fn unstuck_solid(&self, car: &Car, h: ColliderHandle, c: &Collider) -> bool {
        !c.is_sensor()
            && c.collision_groups().filter != Group::NONE
            && self.breakable_colliders.get(&h).is_none_or(|&i| !self.breakables[i].removed)
            && !c.parent().is_some_and(|b| {
                let space = self.spaces.get(&b).copied().unwrap_or(b);
                b == car.body || space == car.body || self.flyers.contains(&b) || Some(b) == self.pass_body
            })
    }

    /// Задевает ли корпус машины, поставленной телом в `pos`/`rot`, что-нибудь (см. `unstuck_solid`): коробки раздуты
    /// на `margin`, а низ у них срезан на `trim` (в осях машины) — опора под днищем не держит: у многих машин в покое
    /// подвеска проседает, и днище лежит на полу (туннель r1m4, ангар r3m2) на 1–2 см; стены, деревья, скалы, своды и
    /// погружение в землю глубже `trim` — держат. Рельеф — своей проверкой (шар и коробка против `HeightField` у parry
    /// 0.17 перебирают всю карту, №153): треугольники клеток под коробкой и середина коробки под землёй.
    pub fn car_hull_blocked(&self, car: &Car, pos: Vec3, rot: Quat, margin: f32, trim: f32) -> bool {
        let body = iso(pos, rot);
        let terrain = self.terrain.and_then(|h| self.colliders.get(h));
        let wanted = |h: ColliderHandle, c: &Collider| self.terrain != Some(h) && self.unstuck_solid(car, h, c);
        self.hull_boxes(car).into_iter().any(|(local, half)| {
            let cut = trim.min(half.y);
            let half = Vector3::new(half.x, half.y - cut * 0.5, half.z);
            let local = Isometry3::translation(0.0, cut * 0.5, 0.0) * local;
            let cuboid = Cuboid::new(half.add_scalar(margin));
            let at = body * local;
            if let Some(c) = terrain {
                let center = at.translation.vector;
                let from = Ray::new(Point3::new(center.x, center.y + 5000.0, center.z), -Vector3::y());
                if super::ray_ok(&from, 10_000.0) && c.shape().cast_ray(c.position(), &from, 10_000.0, true).is_some_and(|t| 5000.0 - t > center.y) {
                    return true;
                }
                if let Some(hf) = c.shape().as_heightfield() {
                    let in_terrain = c.position().inverse() * at;
                    let aabb = cuboid.compute_aabb(&in_terrain);
                    let mut hit = false;
                    hf.map_elements_in_local_aabb(&aabb, &mut |_, tri| {
                        hit = hit || rapier3d::parry::query::intersection_test(&in_terrain, &cuboid, &Isometry3::identity(), tri).unwrap_or(false);
                    });
                    if hit {
                        return true;
                    }
                }
            }
            let mut blocked = false;
            self.q_intersections_with_shape(&at, &cuboid, QueryFilter::default().predicate(&wanted), |_| {
                blocked = true;
                false
            });
            blocked
        })
    }

    /// Опора под точкой для переноса машины: первое неподвижное на луче вниз с высоты `top` не глубже `depth` (рельеф,
    /// дороги, постройки, скалы). Луч начинается ниже крыш и сводов над машиной, поэтому на них её не ставит (у оригинала —
    /// с 3000 м: из туннеля r1m4 машина вылетала на скалу, в руинах завода r3m2 — на крышу).
    pub fn unstuck_ground(&self, car: &Car, x: f32, z: f32, top: f32, depth: f32) -> Option<f32> {
        let ray = Ray::new(Point3::new(x, top, z), -Vector3::y());
        let fixed = |h: ColliderHandle, c: &Collider| c.parent().is_none_or(|b| self.bodies[b].is_fixed()) && self.unstuck_solid(car, h, c);
        self.q_cast_ray(&ray, depth, true, QueryFilter::default().predicate(&fixed)).map(|(_, toi)| top - toi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Машина на ровной земле, над ней — свод (плита), рядом — стена: корпус в покое не держится землёй, держится
    /// стеной и обломком; опора лучом с высоты машины — земля под сводом, а не его крыша (№272).
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn unstuck_sees_walls_and_debris_but_not_roofs_or_floor() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let car = p.add_car(&spec, Vec3::new(200.0, 2.0, 200.0), Quat::IDENTITY);
        // Свод: плита 40 × 2 × 40 м на высоте 8–10 м.
        let world = p.world_body;
        p.colliders.insert_with_parent(ColliderBuilder::cuboid(20.0, 1.0, 20.0).translation(Vector3::new(200.0, 9.0, 200.0)), world, &mut p.bodies);
        p.refresh_queries(true);
        for _ in 0..120 {
            p.step(None, &mut []);
        }
        let place = p.car_transform(&car);
        let (_, rot, pos) = place.to_scale_rotation_translation();
        assert!(!p.car_hull_blocked(&car, pos, rot, 0.05, 0.2), "стоящую на земле машину держит пол: {pos}");
        let ground = p.unstuck_ground(&car, 210.0, 210.0, pos.y + 4.0, 20.0).unwrap();
        assert!(ground.abs() < 0.5, "опора под сводом — земля, а не крыша: {ground}");
        let roof = p.unstuck_ground(&car, 210.0, 210.0, 3000.0, 3100.0).unwrap();
        assert!(roof > 9.0, "с высоты луч видит крышу свода: {roof}");
        // Стена вплотную к борту.
        let wall = p.colliders.insert_with_parent(ColliderBuilder::cuboid(0.5, 3.0, 10.0).translation(Vector3::new(pos.x + 1.2, 3.0, pos.z)), world, &mut p.bodies);
        p.refresh_queries(true);
        assert!(p.car_hull_blocked(&car, pos, rot, 0.05, 0.2), "стена не держит");
        p.colliders.remove(wall, &mut p.islands, &mut p.bodies, true);
        // Обломок (мелочь, подвижное тело) в корпусе.
        let debris = p.bodies.insert(RigidBodyBuilder::dynamic().translation(Vector3::new(pos.x, pos.y + 1.0, pos.z)));
        p.colliders.insert_with_parent(ColliderBuilder::cuboid(0.3, 0.3, 0.3).collision_groups(InteractionGroups::new(Group::GROUP_2, Group::ALL)), debris, &mut p.bodies);
        p.refresh_queries(true);
        assert!(p.car_hull_blocked(&car, pos, rot, 0.05, 0.2), "обломок не держит");
        // Поглубже в землю — держит рельеф.
        assert!(p.car_hull_blocked(&car, pos - Vec3::Y * 1.0, rot, 0.05, 0.2), "рельеф не держит");
    }
}
