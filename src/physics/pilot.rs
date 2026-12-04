//! Запросы водителя к тем же коллайдерам, по которым катятся колёса и с которыми сталкивается корпус.
use super::*;
use rapier3d::parry::{query::ShapeCastOptions, shape::Cuboid};

pub(crate) struct PilotGround {
    pub height: f32,
    pub normal: Vec3,
    pub road: bool,
    pub landscape: bool,
}

impl Physics {
    /// Ближайшая опора ниже заданной высоты, в том числе внутри тоннеля или на настиле моста.
    pub(crate) fn pilot_ground(&self, at: Vec3, depth: f32) -> Option<PilotGround> {
        let ray = Ray::new(Point3::new(at.x, at.y, at.z), -Vector3::y());
        let solid = |h: ColliderHandle, c: &Collider| self.pilot_solid(h, c);
        if let Some((h, hit)) = self.query.cast_ray_and_get_normal(
            &self.bodies, &self.colliders, &ray, depth, true, QueryFilter::default().predicate(&solid),
        ) {
            return Some(PilotGround {
                height: at.y - hit.time_of_impact,
                normal: Vec3::new(hit.normal.x, hit.normal.y, hit.normal.z),
                road: self.roads.contains(&h),
                landscape: self.terrain == Some(h),
            });
        }
        // Вертикальный луч Parry может пропустить рельеф точно на границе клетки.
        let edge = self.ground.world_size() - crate::level::CELL;
        if !(0.0..=edge).contains(&at.x) || !(0.0..=edge).contains(&at.z) {
            return None;
        }
        let height = self.ground.surface(at.x, at.z);
        if !(0.0..=depth).contains(&(at.y - height)) {
            return None;
        }
        let h = |x, z| self.ground.surface(x, z);
        Some(PilotGround {
            height,
            normal: Vec3::new(h(at.x - 0.25, at.z) - h(at.x + 0.25, at.z), 0.5,
                h(at.x, at.z - 0.25) - h(at.x, at.z + 0.25)).normalize(),
            road: false,
            landscape: true,
        })
    }

    fn pilot_solid(&self, h: ColliderHandle, c: &Collider) -> bool {
        !c.is_sensor()
            && c.collision_groups().filter != Group::NONE
            && self.breakable_colliders.get(&h).is_none_or(|&i| !self.breakables[i].removed)
    }

    /// Коридор корпуса над найденной опорой. Рельеф проверяется по опоре и её уклону.
    pub(crate) fn pilot_clearance(&self, car: &Car, from: Vec3, to: Vec3, size: Vec3) -> f32 {
        let travel = to - from;
        let direction = travel.normalize_or_zero();
        let side = Vec3::Y.cross(direction).normalize_or_zero();
        let up = direction.cross(side);
        let rot = Quat::from_mat3(&glam::Mat3::from_cols(side, up, direction));
        let bottom = 0.38;
        let half_height = ((size.y - bottom) * 0.5).max(0.25);
        let pose = iso(from + up * (bottom + half_height), rot);
        let shape = Cuboid::new(Vector3::new(size.x * 0.5 + 0.12, half_height, size.z * 0.42));
        let velocity = Vector3::new(travel.x, travel.y, travel.z);
        let my_passable = self.passable.contains(&car.body);
        let solid = |h: ColliderHandle, c: &Collider| {
            self.terrain != Some(h) && self.pilot_solid(h, c) && c.parent().is_none_or(|b| {
                let space = self.spaces.get(&b).copied().unwrap_or(b);
                space != car.body && b != car.body
                    && (self.bodies[b].is_fixed() || !(my_passable || self.passable.contains(&b)))
            })
        };
        let filter = QueryFilter::default().predicate(&solid);
        let mut options = ShapeCastOptions { max_time_of_impact: 1.0, stop_at_penetration: false, ..Default::default() };
        if let Some((_, hit)) = self.query.cast_shape(&self.bodies, &self.colliders, &pose, &velocity, &shape, options, filter) {
            options.max_time_of_impact = hit.time_of_impact;
        }
        if let Some((_, hit)) = self.query_moving.cast_shape(&self.bodies, &self.colliders, &pose, &velocity, &shape, options, filter) {
            options.max_time_of_impact = hit.time_of_impact;
        }
        options.max_time_of_impact
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_uses_deck_and_ignores_overhead_surface() {
        let terrain = Terrain { n: 16, heights: vec![0.0; 256] };
        let mut world = Physics::new(&terrain);
        let deck = world.colliders.insert_with_parent(
            ColliderBuilder::cuboid(3.0, 0.5, 8.0).translation(Vector3::new(64.0, 3.5, 64.0)),
            world.world_body, &mut world.bodies,
        );
        world.colliders.insert_with_parent(
            ColliderBuilder::cuboid(3.0, 0.5, 8.0).translation(Vector3::new(64.0, 9.5, 64.0)),
            world.world_body, &mut world.bodies,
        );
        world.refresh_queries(true);
        let at = Vec3::new(64.0, 6.0, 64.0);
        let support = world.pilot_ground(at, 3.0).unwrap();
        assert!((support.height - 4.0).abs() < 0.01);
        assert!(support.normal.y > 0.99 && !support.road && !support.landscape);
        assert!(world.pilot_ground(at + Vec3::X * 4.0, 3.0).is_none());
        assert!(world.pilot_ground(at - Vec3::Y * 4.0, 3.0).unwrap().landscape);

        world.roads.insert(deck);
        assert!(world.pilot_ground(at, 3.0).unwrap().road);
    }

    #[test]
    fn pilot_sweeps_hull_against_static_and_moving_obstacles() {
        let terrain = Terrain { n: 16, heights: vec![0.0; 256] };
        let mut world = Physics::new(&terrain);
        let spec = VehicleSpec { mass_size: Vec3::ONE, ..Default::default() };
        let car = world.add_car(&spec, Vec3::new(64.0, 1.0, 64.0), Quat::IDENTITY);
        let size = Vec3::new(2.0, 2.0, 4.0);
        let from = Vec3::new(64.0, 0.0, 64.0);
        let to = from + Vec3::Z * 10.0;
        let wall = world.colliders.insert_with_parent(
            ColliderBuilder::cuboid(0.25, 2.0, 0.25).translation(Vector3::new(65.0, 2.0, 69.0)),
            world.world_body, &mut world.bodies,
        );
        world.refresh_queries(true);
        assert!(world.pilot_clearance(&car, from, to, size) < 0.5);
        assert_eq!(world.pilot_clearance(&car, from - Vec3::X * 3.0, to - Vec3::X * 3.0, size), 1.0);
        world.colliders.remove(wall, &mut world.islands, &mut world.bodies, true);
        let other = world.bodies.insert(RigidBodyBuilder::dynamic().translation(Vector3::new(64.0, 1.0, 69.0)));
        world.colliders.insert_with_parent(ColliderBuilder::cuboid(0.8, 0.8, 0.8), other, &mut world.bodies);
        world.refresh_queries(true);
        assert!(world.pilot_clearance(&car, from, to, size) < 0.5);
        world.set_passable(other);
        world.refresh_queries(false);
        assert_eq!(world.pilot_clearance(&car, from, to, size), 1.0);
    }
}
