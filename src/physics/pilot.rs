//! Запросы водителя к тем же коллайдерам, по которым катятся колёса и с которыми сталкивается корпус.
use super::*;
use rapier3d::parry::{bounding_volume::BoundingVolume, query::ShapeCastOptions, shape::Cuboid};

pub(crate) struct PilotGround {
    pub height: f32,
    pub normal: Vec3,
    pub road: bool,
    pub landscape: bool,
}

pub(crate) struct PilotVehicle {
    pub body: RigidBodyHandle,
    pub center: Vec3,
    pub half: Vec3,
    pub velocity: Vec3,
    pub forward: Vec3,
}

#[derive(Clone, Copy)]
pub(crate) struct PilotHull {
    pub center: Vec3,
    pub half: Vec3,
    pub road_step: f32,
}

impl Physics {
    /// Габариты коллайдеров в осях тягача. У сцепки учитываем и хвост прицепа.
    pub(crate) fn pilot_hull(&self, car: &Car, size: Vec3) -> PilotHull {
        let mut bounds = self.pilot_body_bounds(car.body, Isometry3::identity());
        if let Some(&trailer) = self.tows.get(&car.body) {
            let local = self.bodies[car.body].position().inverse() * self.bodies[trailer].position();
            if let Some(tow_bounds) = self.pilot_body_bounds(trailer, local) {
                bounds = Some(bounds.map_or(tow_bounds, |b| b.merged(&tow_bounds)));
            }
        }
        // Подрезка корпуса над осью колеса задаёт допуск для низкой дорожной сетки.
        let road_step = car.wheel_props.iter().map(|w| w.0).reduce(f32::min).unwrap_or(0.0) * (1.0 + HULL_FLOOR);
        bounds.map_or(PilotHull { center: Vec3::ZERO, half: size * 0.5, road_step }, |b| {
            let center = b.center();
            let half = b.half_extents();
            PilotHull { center: Vec3::new(center.x, center.y, center.z), half: Vec3::new(half.x, half.y, half.z), road_step }
        })
    }

    pub(super) fn pilot_body_bounds(&self, body: RigidBodyHandle, relative: Isometry3<f32>) -> Option<Aabb> {
        let hull = self.bodies[body].colliders().iter().filter_map(|&h| {
            let c = self.colliders.get(h)?;
            if !c.is_enabled() || !self.pilot_solid(h, c) {
                return None;
            }
            let local = relative * c.position_wrt_parent()?;
            Some(c.shape().compute_aabb(&local))
        }).reduce(|a, b| a.merged(&b))?;
        // Колёса БелАЗа и некоторых грузовиков выступают за кузов. Берём
        // их габарит по земле, сохраняя высоту кузова для проверки сводов.
        let inverse = self.bodies[body].position().inverse();
        let mut bounds = hull;
        if let Some(wheels) = self.car_wheels.get(&body) {
            for wheel in wheels.iter().flatten() {
                let Some(c) = self.colliders.get(wheel.collider).filter(|c| c.is_enabled()) else { continue };
                let at = relative * inverse * c.position();
                let footprint = c.shape().compute_aabb(&at);
                bounds.mins.x = bounds.mins.x.min(footprint.mins.x);
                bounds.mins.z = bounds.mins.z.min(footprint.mins.z);
                bounds.maxs.x = bounds.maxs.x.max(footprint.maxs.x);
                bounds.maxs.z = bounds.maxs.z.max(footprint.maxs.z);
            }
        }
        Some(bounds)
    }

    /// Кузова машин в пределах обзора, включая дальние кинематические машины и прицепы.
    pub(crate) fn pilot_vehicles(&self, car: &Car, pos: Vec3, reach: f32, vehicles: &mut Vec<PilotVehicle>) {
        vehicles.clear();
        let bounds = Aabb::from_half_extents(Point3::new(pos.x, pos.y, pos.z), Vector3::new(reach, 12.0, reach));
        self.query_moving.colliders_with_aabb_intersecting_aabb(&bounds, |&handle| {
            let Some(collider) = self.colliders.get(handle) else { return true };
            let Some(body) = collider.parent() else { return true };
            if body == car.body || car.towed_by == Some(body)
                || self.tows.get(&car.body) == Some(&body) || !self.car_wheels.contains_key(&body)
                || !self.pilot_solid(handle, collider) || vehicles.iter().any(|v| v.body == body)
            {
                return true;
            }
            let body_ref = &self.bodies[body];
            // Собираем габариты кузова по всем его формам в локальных осях.
            let Some(bounds) = self.pilot_body_bounds(body, Isometry3::identity()) else { return true };
            let center = body_ref.position().transform_point(&bounds.center());
            let half = bounds.half_extents();
            let f = body_ref.rotation() * Vector3::z();
            vehicles.push(PilotVehicle {
                body,
                center: Vec3::new(center.x, center.y, center.z),
                half: Vec3::new(half.x, half.y, half.z),
                velocity: self.body_velocity(body),
                forward: Vec3::new(f.x, 0.0, f.z).normalize_or_zero(),
            });
            true
        });
    }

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
        Some(PilotGround { height, normal: self.pilot_terrain_normal(at), road: false, landscape: true })
    }

    pub(crate) fn pilot_terrain_normal(&self, at: Vec3) -> Vec3 {
        let h = |x, z| self.ground.surface(x, z);
        Vec3::new(h(at.x - 0.25, at.z) - h(at.x + 0.25, at.z), 0.5,
            h(at.x, at.z - 0.25) - h(at.x, at.z + 0.25)).normalize()
    }

    fn pilot_solid(&self, h: ColliderHandle, c: &Collider) -> bool {
        !c.is_sensor()
            && c.collision_groups().filter != Group::NONE
            && self.breakable_colliders.get(&h).is_none_or(|&i| !self.breakables[i].removed)
    }

    /// Дополнительная проверка ребра резервного пути из положения вплотную к стене.
    /// Коробка, повёрнутая по ребру, уже может перекрывать стену в начале sweep.
    pub(crate) fn pilot_center_clear(&self, from: Vec3, to: Vec3) -> bool {
        let at = from + Vec3::Y * 0.55;
        let delta = to - from;
        let ray = Ray::new(Point3::new(at.x, at.y, at.z), Vector3::new(delta.x, delta.y, delta.z));
        let solid = |h: ColliderHandle, c: &Collider| {
            self.terrain != Some(h) && !self.roads.contains(&h) && self.pilot_solid(h, c)
                && (self.pass_body.is_none() || c.parent() != self.pass_body)
        };
        self.query.cast_ray(&self.bodies, &self.colliders, &ray, 1.0, false, QueryFilter::default().predicate(&solid)).is_none()
    }

    /// Коридор корпуса над найденной опорой. Рельеф проверяется по опоре и её уклону.
    pub(crate) fn pilot_clearance(&self, car: &Car, from: Vec3, to: Vec3, hull: PilotHull, reverse: bool, strict: bool) -> f32 {
        let travel = to - from;
        let direction = travel.normalize_or_zero();
        let side = Vec3::Y.cross(direction).normalize_or_zero();
        let up = direction.cross(side);
        let rot = Quat::from_mat3(&glam::Mat3::from_cols(side, up, direction));
        let bottom = 0.38;
        let half_height = (hull.half.y - bottom * 0.5).max(0.25);
        let sign = if reverse { -1.0 } else { 1.0 };
        let center = side * (hull.center.x * sign) + direction * (hull.center.z * sign);
        let pose = iso(from + center + up * (bottom + half_height), rot);
        let shape = Cuboid::new(Vector3::new(hull.half.x + 0.25, half_height, hull.half.z + 0.20));
        let velocity = Vector3::new(travel.x, travel.y, travel.z);
        let solid = |h: ColliderHandle, c: &Collider| {
            self.terrain != Some(h) && self.pilot_solid(h, c) && c.parent().is_none_or(|b| {
                let space = self.spaces.get(&b).copied().unwrap_or(b);
                space != car.body && b != car.body && Some(b) != self.pass_body && !self.car_wheels.contains_key(&space)
            })
        };
        let filter = QueryFilter::default().predicate(&solid);
        let mut options = ShapeCastOptions { max_time_of_impact: 1.0, stop_at_penetration: strict, ..Default::default() };
        if let Some((h, hit)) = self.query.cast_shape(&self.bodies, &self.colliders, &pose, &velocity, &shape, options, filter) {
            if hull.road_step > 0.0 && self.roads.contains(&h) {
                // Полотно между двумя проверенными опорами может подняться под передние
                // колёса. Для дорог допускаем этот подъём, сохраняя проверку сводов.
                let lift = hull.road_step.min(half_height * 1.5);
                let mut upper_pose = pose;
                upper_pose.translation.vector += Vector3::new(up.x, up.y, up.z) * (lift * 0.5);
                let upper_shape = Cuboid::new(shape.half_extents - Vector3::y() * (lift * 0.5));
                let road = |h, c: &Collider| self.roads.contains(&h) && self.pilot_solid(h, c);
                let other = |h, c: &Collider| !self.roads.contains(&h) && solid(h, c);
                if let Some((_, hit)) = self.query.cast_shape(&self.bodies, &self.colliders, &upper_pose, &velocity,
                    &upper_shape, options, QueryFilter::default().predicate(&road))
                {
                    options.max_time_of_impact = hit.time_of_impact;
                }
                if let Some((_, hit)) = self.query.cast_shape(&self.bodies, &self.colliders, &pose, &velocity,
                    &shape, options, QueryFilter::default().predicate(&other))
                {
                    options.max_time_of_impact = hit.time_of_impact;
                }
            } else {
                options.max_time_of_impact = hit.time_of_impact;
            }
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
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn pilot_leaves_dead_end_and_reaches_goal_in_both_physics_modes() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let mut level = crate::level::Level::load(&game, "r1m1").unwrap();
        level.terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        level.water.levels.fill(0);
        let origin = Vec3::new(240.0, 1.5, 246.0);
        let goal = Vec3::new(240.0, 0.0, 302.0);
        for simplified in [false, true] {
            let mut world = Physics::new(&level.terrain);
            for (x, z, w, l) in [(240.0, 270.0, 14.0, 0.3), (226.0, 250.0, 0.3, 20.0), (254.0, 250.0, 0.3, 20.0)] {
                world.colliders.insert_with_parent(
                    ColliderBuilder::cuboid(w, 1.0, l).translation(Vector3::new(x, 1.0, z)),
                    world.world_body, &mut world.bodies,
                );
            }
            let mut car = world.add_car(&spec, origin, Quat::IDENTITY);
            world.refresh_queries(true);
            if simplified { world.set_body_updating(car.body, false); }
            let mut pilot = crate::pilot::Pilot::default();
            let mut furthest_back = origin.z;
            let mut at = origin;
            for tick in 0..4800 {
                let budget = std::cell::Cell::new(crate::pilot::RECOVERY_BUDGET);
                let frame = crate::pilot::RecoveryFrame { map: None, budget: &budget };
                let target = crate::pilot::Target { point: goal, path_aim: None, bias: Vec3::ZERO, stop: true, cruise: 9.0 };
                car.pilot = Some(pilot.drive(&world, &level, &car, spec.size(), target, tick, 1, Some(frame)));
                world.step(None, &mut [&mut car]);
                at = world.car_transform(&car).w_axis.truncate();
                furthest_back = furthest_back.min(at.z);
                if (at - goal).with_y(0.0).length() < 2.5 { break; }
            }
            assert!(furthest_back < 230.0 && (at - goal).with_y(0.0).length() < 2.5,
                "упрощённая физика {simplified}, машина {at}, отход до {furthest_back}");
        }
    }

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
        let hull = PilotHull { center: Vec3::ZERO, half: Vec3::new(1.0, 1.0, 2.0), road_step: 0.0 };
        let from = Vec3::new(64.0, 0.0, 64.0);
        let to = from + Vec3::Z * 10.0;
        let wall = world.colliders.insert_with_parent(
            ColliderBuilder::cuboid(0.25, 2.0, 0.25).translation(Vector3::new(65.0, 2.0, 69.0)),
            world.world_body, &mut world.bodies,
        );
        world.refresh_queries(true);
        assert!(world.pilot_clearance(&car, from, to, hull, false, false) < 0.5);
        assert_eq!(world.pilot_clearance(&car, from - Vec3::X * 3.0, to - Vec3::X * 3.0, hull, false, false), 1.0);
        world.colliders.remove(wall, &mut world.islands, &mut world.bodies, true);
        let other = world.bodies.insert(RigidBodyBuilder::dynamic().translation(Vector3::new(64.0, 1.0, 69.0)));
        world.colliders.insert_with_parent(ColliderBuilder::cuboid(0.8, 0.8, 0.8), other, &mut world.bodies);
        world.refresh_queries(true);
        assert!(world.pilot_clearance(&car, from, to, hull, false, false) < 0.5);
    }

    #[test]
    fn pilot_crosses_raised_road_and_still_detects_barriers() {
        let terrain = Terrain { n: 16, heights: vec![0.0; 256] };
        let mut world = Physics::new(&terrain);
        let spec = VehicleSpec { mass_size: Vec3::ONE, ..Default::default() };
        let car = world.add_car(&spec, Vec3::new(64.0, 1.0, 60.0), Quat::IDENTITY);
        let hull = PilotHull { center: Vec3::ZERO, half: Vec3::new(1.0, 1.0, 2.0), road_step: 1.0 };
        let from = Vec3::new(64.0, 0.0, 60.0);
        let to = from + Vec3::Z * 18.0;
        let raised = world.colliders.insert_with_parent(
            ColliderBuilder::cuboid(4.0, 0.3, 1.0).translation(Vector3::new(64.0, 0.3, 66.0)),
            world.world_body, &mut world.bodies,
        );
        let far_wall = world.colliders.insert_with_parent(
            ColliderBuilder::cuboid(4.0, 1.5, 0.3).translation(Vector3::new(64.0, 1.5, 72.0)),
            world.world_body, &mut world.bodies,
        );
        world.refresh_queries(true);
        assert!(world.pilot_clearance(&car, from, to, hull, false, false) < 0.25);
        world.roads.insert(raised);
        let wall_hit = world.pilot_clearance(&car, from, to, hull, false, false);
        assert!((0.45..0.65).contains(&wall_hit));
        world.roads.insert(far_wall);
        assert!((world.pilot_clearance(&car, from, to, hull, false, false) - wall_hit).abs() < 0.001);
        world.colliders.remove(far_wall, &mut world.islands, &mut world.bodies, true);
        world.refresh_queries(true);
        assert_eq!(world.pilot_clearance(&car, from, to, hull, false, false), 1.0);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn pilot_sees_other_cars_in_both_physics_modes() {
        let terrain = Terrain { n: 16, heights: vec![0.0; 256] };
        let game = Game::open(crate::test_snapshot()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let mut world = Physics::new(&terrain);
        let origin = Vec3::new(64.0, 1.0, 54.0);
        let car = world.add_car(&spec, origin, Quat::IDENTITY);
        let other = world.add_car(&spec, origin + Vec3::Z * 10.0, Quat::IDENTITY);
        let mut traffic = Vec::new();
        for full in [true, false] {
            world.set_body_updating(other.body, full);
            world.refresh_queries(true);
            world.pilot_vehicles(&car, origin, 20.0, &mut traffic);
            assert_eq!(traffic.len(), 1);
            assert_eq!(traffic[0].body, other.body);
            assert!(traffic[0].center.z > origin.z + 8.0);
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn pilots_pass_oncoming_cars_early() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut level = crate::level::Level::load(&game, "r1m1").unwrap();
        level.terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        level.water.levels.fill(0);
        let mut world = Physics::new(&level.terrain);
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let mut a = world.add_car(&spec, Vec3::new(200.0, 1.2, 140.0), Quat::IDENTITY);
        let mut b = world.add_car(&spec, Vec3::new(200.0, 1.2, 280.0), Quat::from_rotation_y(std::f32::consts::PI));
        world.refresh_queries(true);
        let mut pilots = [crate::pilot::Pilot::default(), crate::pilot::Pilot::default()];
        for car in [&mut a, &mut b] {
            world.set_car_velocity(car.body, 13.0);
            car.cruise = 16.0;
        }
        for tick in 0..480 {
            for (i, (car, z)) in [(&mut a, 400.0), (&mut b, 20.0)].into_iter().enumerate() {
                let goal = crate::pilot::Target {
                    point: Vec3::new(200.0, 0.0, z), path_aim: None, bias: Vec3::ZERO, stop: true, cruise: car.cruise,
                };
                car.pilot = Some(pilots[i].drive(&world, &level, car, spec.size(), goal, tick, i + 1, None));
            }
            world.step(None, &mut [&mut a, &mut b]);
            assert!(world.impacts.iter().all(|hit| !matches!(hit.obstacle, Obstacle::Car(_))), "удар на шаге {tick}");
            let p = world.car_transform(&a).w_axis;
            let q = world.car_transform(&b).w_axis;
            if tick == 90 {
                assert!((p.x - q.x).abs() > 0.2, "не начали расходиться: {p} {q}");
            }
            if tick == 479 {
                assert!(p.z > 225.0 && q.z < 195.0, "не разъехались: {p} {q}");
            }
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn caravan_warns_and_backs_out_from_close_player() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut level = crate::level::Level::load(&game, "r1m1").unwrap();
        level.terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        level.water.levels.fill(0);
        let mut world = Physics::new(&level.terrain);
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let mut car = world.add_car(&spec, Vec3::new(200.0, 1.2, 180.0), Quat::IDENTITY);
        let mut player = world.add_car(&spec, Vec3::new(200.0, 1.2, 190.0), Quat::IDENTITY);
        world.refresh_queries(true);
        let mut pilot = crate::pilot::Pilot::default();
        pilot.caravan_player = Some(player.body);
        car.cruise = 16.0;
        let mut backed = false;
        let mut signals = 0;
        for tick in 0..1200 {
            let goal = crate::pilot::Target {
                point: Vec3::new(200.0, 0.0, 380.0), path_aim: None, bias: Vec3::ZERO, stop: true, cruise: car.cruise,
            };
            let before = pilot.horn_until;
            car.pilot = Some(pilot.drive(&world, &level, &car, spec.size(), goal, tick, 1, None));
            if pilot.horn_until > before { signals += 1; }
            world.step(None, &mut [&mut car, &mut player]);
            backed |= world.car_transform(&car).w_axis.z < 179.0;
            assert!(world.impacts.iter().all(|hit| !matches!(hit.obstacle, Obstacle::Car(_))), "удар на шаге {tick}");
        }
        let at = world.car_transform(&car).w_axis;
        assert!(backed && at.z > 210.0, "не объехал игрока: {at}");
        assert_eq!(signals, 1);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn caravan_only_warns_player_on_conflicting_course() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut level = crate::level::Level::load(&game, "r1m1").unwrap();
        level.terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        level.water.levels.fill(0);
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let mut reference = Physics::new(&level.terrain);
        let truck = reference.add_car(&spec, Vec3::new(200., 1.2, 180.), Quat::IDENTITY);
        let width = reference.pilot_hull(&truck, spec.size()).half.x * 2.0;
        for (x, speed, yaw, player, warn) in [(200., -12., 0., true, true), (210., -12., 0., true, false),
            (200., 12., 0., true, false), (200., -12., 0., false, false), (200., -12., 0.9, true, false),
            (200. + width + 0.2, -12., 0., true, false), (200. - width - 0.2, -12., 0., true, false),
            (200. + width - 0.2, -12., 0., true, true)] {
            let mut world = Physics::new(&level.terrain);
            let car = world.add_car(&spec, Vec3::new(200., 1.2, 180.), Quat::from_rotation_y(yaw));
            let other = world.add_car(&spec, Vec3::new(x, 1.2, 205.), Quat::IDENTITY);
            world.refresh_queries(true);
            world.set_car_velocity(car.body, 12.);
            world.set_car_velocity(other.body, speed);
            let mut pilot = crate::pilot::Pilot::default();
            pilot.caravan_player = player.then_some(other.body);
            let goal = crate::pilot::Target {
                point: Vec3::new(200., 0., 380.), path_aim: None, bias: Vec3::ZERO, stop: true, cruise: 16.,
            };
            pilot.drive(&world, &level, &car, spec.size(), goal, 0, 1, None);
            assert_eq!(pilot.horn_until > 0, warn, "x={x}, speed={speed}, yaw={yaw}, player={player}");
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn pilot_passes_crosswise_truck_without_hull_contact() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut level = crate::level::Level::load(&game, "r1m1").unwrap();
        level.terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        level.water.levels.fill(0);
        let mut world = Physics::new(&level.terrain);
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let block_spec = crate::vehicle::build(&game, "Molokovoz01").unwrap();
        let mut car = world.add_car(&spec, Vec3::new(200.0, 1.2, 180.0), Quat::IDENTITY);
        let mut blocker = world.add_car(&block_spec, Vec3::new(200.0, 1.8, 222.0), Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        world.refresh_queries(true);
        world.set_car_velocity(car.body, 13.0);
        let mut pilot = crate::pilot::Pilot::default();
        car.cruise = 16.0;
        for tick in 0..600 {
            let goal = crate::pilot::Target {
                point: Vec3::new(200.0, 0.0, 380.0), path_aim: None, bias: Vec3::ZERO, stop: true, cruise: car.cruise,
            };
            car.pilot = Some(pilot.drive(&world, &level, &car, spec.size(), goal, tick, 1, None));
            world.step(None, &mut [&mut car, &mut blocker]);
            assert!(world.impacts.iter().all(|hit| !matches!(hit.obstacle, Obstacle::Car(_))), "удар на шаге {tick}");
        }
        let at = world.car_transform(&car).w_axis.truncate();
        assert!(at.z > 240.0, "машина не прошла препятствие: {at}");
    }
}
