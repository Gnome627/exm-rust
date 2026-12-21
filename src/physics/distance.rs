//! VehicleUpdater оригинала: вне ODE машина едет как материальная точка по грунту.
use super::*;
use rapier3d::parry::{query::ShapeCastOptions, shape::Cuboid};

#[derive(Default)]
pub(super) struct OwnUpdate {
    pub active: bool,
    pub velocity: Vec3,
    pub bounds: Option<Aabb>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_vehicle_stops_at_fence_without_climbing_onto_it() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        p.colliders.insert_with_parent(
            ColliderBuilder::cuboid(8.0, 0.36, 0.08).translation(Vector3::new(100.0, 0.36, 112.0)),
            p.world_body, &mut p.bodies,
        );
        let mut car = p.add_car(&spec, Vec3::new(100.0, 1.5, 100.0), Quat::IDENTITY);
        p.refresh_queries(true);
        p.set_body_updating(car.body, false);
        car.pilot = Some(Input { throttle: 1.0, ..Default::default() });
        for _ in 0..360 { p.step(None, &mut [&mut car]); }
        let stopped = p.car_transform(&car).w_axis.truncate();
        assert!((103.0..110.2).contains(&stopped.z) && stopped.y < 1.2, "{stopped}");
        assert!(p.car_velocity(&car).length() < 0.2);
        car.pilot = Some(Input { throttle: -1.0, ..Default::default() });
        for _ in 0..90 { p.step(None, &mut [&mut car]); }
        assert!(p.car_transform(&car).w_axis.z < stopped.z - 1.0);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_vehicle_drives_brakes_and_returns_with_wheels() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let spec = crate::vehicle::build(&game,"Sml301").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0;64*64] };
        let mut p = Physics::new(&terrain);
        let mut car = p.add_car(&spec,Vec3::new(100.0,2.0,100.0),Quat::IDENTITY);
        p.refresh_queries(true);
        let wheels = p.wheel_bodies(car.body);
        p.set_body_updating(car.body,false);
        assert!(p.own_active(car.body));
        assert!(p.bodies[car.body].is_kinematic());
        assert!(wheels.iter().all(|&w| p.bodies[w].is_kinematic() && p.bodies[w].is_enabled()));
        car.pilot = Some(Input { throttle: 1.0, ..Default::default() });
        for _ in 0..180 { p.step(None,&mut [&mut car]); }
        let at = p.car_transform(&car).w_axis.truncate();
        assert!(at.z > 101.0,"дальняя машина не едет: {at}");
        let speed = p.car_velocity(&car).length();
        assert!(speed > 0.1);
        assert_eq!(p.body_velocity(car.body),p.car_velocity(&car));
        let motion = p.motion(&car);
        let mut replacement = p.add_car(&spec,at+Vec3::X*20.0,Quat::IDENTITY);
        p.set_motion(&mut replacement,&motion,true);
        assert!(p.own_active(replacement.body));
        assert_eq!(p.car_velocity(&replacement),p.car_velocity(&car));
        p.remove_car(&replacement);
        assert!(!p.own_updates.contains_key(&replacement.body));
        car.pilot = Some(Input { handbrake: true, ..Default::default() });
        for _ in 0..180 { p.step(None,&mut [&mut car]); }
        assert!(p.car_velocity(&car).length() < speed,"ручник не тормозит");
        p.set_body_updating(car.body,true);
        assert!(!p.own_active(car.body));
        assert!(wheels.iter().all(|&w| p.bodies[w].is_dynamic()));
        assert_eq!(p.car_velocity(&car),Vec3::ZERO);
        for _ in 0..60 { p.step(None,&mut [&mut car]); }
        assert!(p.car_transform(&car).is_finite());
        assert!(p.car_transform(&car).w_axis.y > -1.0);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_vehicle_uses_water_surface_for_ground_placement() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0;64*64] };
        let mut p = Physics::new(&terrain);
        p.water_surface = Some(crate::level::Water { side: 16, levels: vec![(5.0/crate::level::WATER_STEP).round() as u16;16*16] });
        let surface = p.water_surface.as_ref().unwrap().level_at(100.0,100.0);
        let mut car = p.add_car(&crate::vehicle::build(&game,"Sml301").unwrap(),Vec3::new(100.0,2.0,100.0),Quat::IDENTITY);
        p.refresh_queries(true); p.set_body_updating(car.body,false);
        p.step(None,&mut [&mut car]);
        assert!((p.car_transform(&car).w_axis.y-surface-car.hover_height().unwrap()).abs()<0.01);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_vehicle_stays_on_deck_under_roof() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        let mut p = Physics::new(&terrain);
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        for y in [3.5, 10.0] {
            p.colliders.insert_with_parent(
                ColliderBuilder::cuboid(4.0, 0.5, 20.0).translation(Vector3::new(100.0, y, 100.0)),
                p.world_body, &mut p.bodies,
            );
        }
        let mut car = p.add_car(&spec, Vec3::new(100.0, 4.0, 90.0), Quat::IDENTITY);
        let hover = car.hover_height().unwrap();
        p.place_car(car.body, Vec3::new(100.0, 4.0 + hover, 90.0), None);
        p.refresh_queries(true);
        p.set_body_updating(car.body, false);
        car.pilot = Some(Input { throttle: 0.5, ..Default::default() });
        for _ in 0..60 {
            p.step(None, &mut [&mut car]);
        }
        let at = p.car_transform(&car).w_axis.truncate();
        assert!(at.z > 90.3 && (at.y - 4.0 - hover).abs() < 0.01, "{at}");
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_vehicle_follows_pilot_turn() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut level = crate::level::Level::load(&game, "r1m1").unwrap();
        level.terrain = Terrain { n: 128, heights: vec![0.0; 128 * 128] };
        level.water.levels.fill(0);
        let mut p = Physics::new(&level.terrain);
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        let mut car = p.add_car(&spec, Vec3::new(200.0, 2.0, 200.0), Quat::IDENTITY);
        p.refresh_queries(true); p.set_body_updating(car.body,false);
        let mut pilot = crate::pilot::Pilot::default();
        let target = Vec3::new(300.0,0.0,300.0);
        for tick in 0..600 {
            let goal = crate::pilot::Target { point: target, path_aim: None, bias: Vec3::ZERO, stop: true, cruise: car.cruise };
            car.pilot = Some(pilot.drive(&p, &level, &car, spec.size(), goal, tick, 1, None));
            p.step(None,&mut [&mut car]);
        }
        let at = p.car_transform(&car).w_axis.truncate();
        assert!(at.x > 210.0 && at.distance(target)<130.0,"машина не поворачивает к цели: {at}; оси {} / {}",car.wheels.first().unwrap().0.w_axis.z,car.wheels.last().unwrap().0.w_axis.z);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_vehicle_holds_requested_cruise_on_a_clear_straight() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut level = crate::level::Level::load(&game, "r1m1").unwrap();
        level.terrain = Terrain { n: 256, heights: vec![0.0; 256 * 256] };
        level.water.levels.fill(0);
        let spec = crate::vehicle::build(&game, "Sml301").unwrap();
        for cruise in [8.5, 22.0] {
            let mut p = Physics::new(&level.terrain);
            let mut car = p.add_car(&spec, Vec3::new(256.0, 2.0, 256.0), Quat::IDENTITY);
            p.refresh_queries(true);
            p.set_body_updating(car.body, false);
            car.cruise = cruise;
            let mut pilot = crate::pilot::Pilot::default();
            for tick in 0..900 {
                let goal = crate::pilot::Target {
                    point: Vec3::new(256.0, 0.0, 1600.0), path_aim: None, bias: Vec3::ZERO, stop: true, cruise,
                };
                car.pilot = Some(pilot.drive(&p, &level, &car, spec.size(), goal, tick, 1, None));
                p.step(None, &mut [&mut car]);
            }
            let speed = p.car_velocity(&car).length();
            assert!((cruise - 0.8..=cruise + 0.8).contains(&speed), "{speed:.2} м/с при цели {cruise:.2}");
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_vehicle_steers_right_in_the_direction_of_travel() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let spec = crate::vehicle::build(&game, "Traktor01").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        for throttle in [1.0, -1.0] {
            let mut p = Physics::new(&terrain);
            let mut car = p.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
            p.refresh_queries(true);
            p.set_body_updating(car.body, false);
            car.pilot = Some(Input { throttle, steer: 0.5, ..Default::default() });
            for _ in 0..60 {
                p.step(None, &mut [&mut car]);
            }
            let nose = p.car_transform(&car).z_axis.truncate();
            assert!(nose.x * throttle > 0.02, "ход {throttle}: нос повернул в неверную сторону: {nose}");
            assert!(p.car_velocity(&car).x > 0.05, "ход {throttle}: машина ушла влево");
        }
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn point_tractor_keeps_trailer_and_restores_entire_family() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let terrain = Terrain { n: 128, heights: vec![0.0;128*128] };
        let mut p = Physics::new(&terrain);
        let mut tractor = p.add_car(&crate::vehicle::build(&game,"Molokovoz01").unwrap(),Vec3::new(200.0,2.0,200.0),Quat::IDENTITY);
        let mut trailer = p.add_car(&crate::vehicle::build(&game,"MolokovozTrailer").unwrap(),Vec3::new(200.0,2.0,185.0),Quat::IDENTITY);
        p.attach_trailer(&tractor,&mut trailer,Vec3::new(0.0,0.0,-3.0),Vec3::new(0.0,0.0,4.0),true);
        p.refresh_queries(true);
        p.set_body_updating(tractor.body,false);
        assert!(p.own_active(tractor.body) && p.own_active(trailer.body));
        tractor.pilot = Some(Input { throttle: 1.0, ..Default::default() });
        let relative = p.body_transform(tractor.body).inverse()*p.body_transform(trailer.body);
        for _ in 0..180 { p.step(None,&mut [&mut tractor,&mut trailer]); }
        assert!(p.car_transform(&tractor).w_axis.z > 201.0);
        let now = p.body_transform(tractor.body).inverse()*p.body_transform(trailer.body);
        assert!(now.w_axis.distance(relative.w_axis)<0.01,"сцепка разорвалась");
        p.set_body_updating(tractor.body,true);
        assert!(!p.own_active(tractor.body) && !p.own_active(trailer.body));
        assert!(p.bodies[trailer.body].is_dynamic());
        assert!(p.wheel_bodies(trailer.body).iter().all(|&b| p.bodies[b].is_dynamic()));
        assert_eq!(trailer.towed_by,Some(tractor.body));
    }
}

impl Physics {
    pub fn own_active(&self, body: RigidBodyHandle) -> bool {
        self.own_updates.get(&body).is_some_and(|v| v.active)
    }

    /// Проверка перемещения тягача и прицепа без контактного решателя (решение пользователя 09.12.2026).
    fn point_vehicle_blocked(&self, body: RigidBodyHandle, next: Isometry3<f32>, hover: f32) -> bool {
        let trailer = self.tows.get(&body).copied();
        let solid = |h: ColliderHandle, c: &Collider| {
            self.terrain != Some(h) && !self.roads.contains(&h) && !c.is_sensor()
                && c.collision_groups().filter != Group::NONE
                && self.breakable_colliders.get(&h).is_none_or(|&i| !self.breakables[i].removed)
                && c.parent().is_none_or(|other| {
                    let root = self.spaces.get(&other).copied().unwrap_or(other);
                    root != body && Some(root) != trailer && Some(other) != self.pass_body
                        && !self.flyers.contains(&root)
                })
        };
        let options = ShapeCastOptions { max_time_of_impact: 1.0, stop_at_penetration: false, ..Default::default() };
        std::iter::once(body).chain(trailer).any(|root| {
            let Some(bounds) = self.own_updates.get(&root).and_then(|state| state.bounds) else { return false };
            let from = self.bodies[root].position();
            let to = if root == body { next } else { next * self.bodies[body].position().inv_mul(from) };
            let mut center = bounds.center();
            // Выступающие колёса встречают низкий забор раньше подрезанного днища.
            let trimmed = bounds.mins.y + 0.18_f32.min(bounds.half_extents().y);
            let bottom = if root == body { trimmed.min(0.30 - hover) } else { trimmed };
            center.y = (bottom + bounds.maxs.y) * 0.5;
            let travel = to.transform_point(&center) - from.transform_point(&center);
            let mut half = bounds.half_extents();
            // Страхуем вынос углов при повороте. Подрезка низа оставляет место для опорного настила.
            let angular = half.norm() * from.rotation.angle_to(&to.rotation) * 0.5;
            half.x += angular;
            half.z += angular;
            half.y = bounds.maxs.y - center.y;
            let mid = from.rotation.slerp(&to.rotation, 0.5);
            let at = Isometry3::from_parts(from.transform_point(&center).coords.into(), mid);
            let shape = Cuboid::new(half);
            let filter = QueryFilter::default().predicate(&solid);
            [&self.query, &self.query_moving].into_iter().any(|query| {
                query.cast_shape(&self.bodies, &self.colliders, &at, &travel, &shape, options, filter).is_some()
            })
        })
    }

    /// _UpdateForceAndVelocity + Update, vehicleupdater.cpp (0x7BFC60/0x7C0C10).
    pub(super) fn update_point_vehicle(&mut self, car: &mut Car, throttle: f32) {
        let body = &self.bodies[car.body];
        let t = body.translation(); let q = body.rotation();
        let pos = Vec3::new(t.x,t.y,t.z);
        let mut rot = Quat::from_xyzw(q.i,q.j,q.k,q.w);
        let hover = car.hover_height().unwrap_or(car.hover_without_wheels);
        let ground = pos - Vec3::Y * hover;
        let mut velocity = self.own_updates[&car.body].velocity;
        let up = rot * Vec3::Y;
        let dir = rot * Vec3::Z;
        let mass = car.game_mass;
        if mass <= 0.0 { return; }
        let (mu,resistance) = if self.soil_side == 0 { (1.0,0.0) } else { self.soil[self.soil_index(ground.x,ground.z)] };
        // Дальняя машина ведётся по поверхности без прыжков, как машина с опорой на колёса.
        let gravity = Vec3::NEG_Y * (super::ORIGINAL_GRAVITY * mass);
        let slope = gravity - up * gravity.dot(up);
        let reaction = (gravity-slope).length();
        let service_brake = car.is_braking();
        let (brake_grip, drive_share) = if service_brake {
            (1.0, 0.0)
        } else if car.brake_hold == BrakeHold::Handbrake {
            // У материальной точки нет отдельных сил на колёсах: берём долю колёс без руления.
            let wheels = car.wheels.iter().zip(&car.wheel_props).filter(|(_, props)| props.2);
            let total = wheels.clone().count();
            let fixed = wheels.filter(|((_, steering), _)| *steering == 0.0).count();
            let fixed_share = fixed as f32 / total.max(1) as f32;
            (HANDBRAKE * fixed_share, 1.0 - fixed_share)
        } else {
            (0.0, 1.0)
        };
        let wheel = car.wheel_props.iter().find(|p| p.2);
        let radius = wheel.map_or(1.0, |p| p.0);
        let spin = if wheel.is_some() { velocity.dot(dir) / radius } else { 0.0 };
        car.gear = (0..GEAR_RATIOS.len()).find(|&g| GEAR_RATIOS[g]*car.engine.diff_ratio*1.8*spin*9.5492964 < car.engine.high_shift).unwrap_or(GEAR_RATIOS.len()-1);
        car.rpm = GEAR_RATIOS[car.gear]*car.engine.diff_ratio*1.8*spin*9.5492964;
        let mut pull = Vec3::ZERO;
        if drive_share > 0.0 {
            let mut torque = car.forced_torque.unwrap_or(car.engine.max_torque) * throttle;
            if spin.abs()*radius-car.cruise > 0.1 || car.rpm > car.engine.max_rpm || car.rpm < -4000.0 { torque = 0.0; }
            pull = dir * (GEAR_RATIOS[car.gear]*car.engine.diff_ratio*1.8*torque/radius) * drive_share;
            let grip = reaction * mu * drive_share;
            if pull.length() > grip { pull = pull.normalize_or_zero() * grip; }
        }
        let side = dir.cross(up);
        let friction = if brake_grip > 0.0 {
            let braking = if velocity.length_squared() > 0.001 { -velocity.normalize() * reaction * mu * brake_grip }
            else {
                let f = -slope.normalize_or_zero() * reaction * mu * brake_grip;
                if f.length_squared() > slope.length_squared() { -slope } else { f }
            };
            if service_brake {
                braking
            } else {
                // Здесь brake_grip содержит только долю колёс под ручником.
                braking - side * braking.dot(side) * (1.0 - HANDBRAKE_SIDE_GRIP)
            }
        } else {
            let slip = side * velocity.dot(side);
            if slip.length_squared() > 0.1 { -slip.normalize()*reaction*mu } else { Vec3::ZERO }
        };
        let rolling = wheel.map_or(Vec3::ZERO, |w| -velocity * (resistance*car.wheels.len() as f32*w.1/w.0));
        let dv = (pull+slope+friction+rolling) / mass * STEP;
        let mut next = ground + velocity*STEP + dv*(STEP*0.5);
        let size = self.ground.world_size();
        next.x = next.x.clamp(0.0,size); next.z = next.z.clamp(0.0,size);
        // Тот же слой опоры, который видел водитель. Короткий луч заменяет прежний луч с 3000 м,
        // чтобы далёкая машина могла ехать по настилу и оставаться под крышей в тоннеле.
        let support = self.pilot_ground(next.with_y(ground.y + 0.85), 2.5);
        let height = support.as_ref().map_or_else(|| self.ground.surface(next.x, next.z), |s| s.height);
        let travel = (next - ground).with_y(0.0).length();
        // Луч над узким забором может принять его верх за опору. Настил допустим при
        // непрерывном подъёме, дорожная сетка может лежать ступенькой над грунтом.
        if travel > 0.001 && height - ground.y > 0.10 + travel * 0.65
            && support.as_ref().is_some_and(|s| !s.landscape && !s.road)
        {
            self.own_updates.get_mut(&car.body).unwrap().velocity = Vec3::ZERO;
            return;
        }
        let water = self.water_surface.as_ref().map_or(0.0, |w| w.level_at(next.x,next.z));
        let normal = if water > height { Vec3::Y } else { support.map_or(Vec3::Y, |s| s.normal) };
        let z = (dir-normal*dir.dot(normal)).normalize_or_zero();
        if z.length_squared() > 0.001 { rot = Quat::from_mat3(&glam::Mat3::from_cols(normal.cross(z),normal,z)); }
        velocity += dv;
        let max_velocity = Vec3::new(next.x, height.max(water), next.z).distance(ground) / STEP;
        if velocity.length() > max_velocity { velocity = velocity.normalize_or_zero()*max_velocity; }
        let steer = car.wheels.iter().zip(&car.wheel_props).find(|((_,s),w)| *s != 0.0 && w.2).map_or(0.0, |((_,s),_)| car.steer*s*s);
        if !car.wheels.is_empty() && steer.abs() > 0.0099999998 && car.brake < 0.5 {
            let base = car.wheels.first().unwrap().0.w_axis.z-car.wheels.last().unwrap().0.w_axis.z;
            if base.abs() > f32::EPSILON {
                let factor = (2.0/(1.0-steer.cos())).sqrt();
                // Положительный руль в наших осях уже поворачивает передние колёса к +X.
                // При движении задом знак поворота меняет продольная скорость.
                let yaw = velocity.dot(rot * Vec3::Z) / (factor * steer.signum() * base) * STEP;
                rot = (Quat::from_axis_angle(rot*Vec3::Y,yaw)*rot).normalize();
            }
        }
        let place = Vec3::new(next.x, height.max(water) + hover, next.z);
        if travel > 0.001 && self.point_vehicle_blocked(car.body, iso(place, rot), hover) {
            self.own_updates.get_mut(&car.body).unwrap().velocity = Vec3::ZERO;
            return;
        }
        let roots = std::iter::once(car.body).chain(self.tows.get(&car.body).copied());
        let previous: Vec<_> = roots.flat_map(|b| std::iter::once(b).chain(self.wheel_bodies(b))).filter_map(|b| self.prev_poses.get(&b).map(|p| (b,*p))).collect();
        self.place_car(car.body,place,Some(rot));
        self.prev_poses.extend(previous);
        self.own_updates.get_mut(&car.body).unwrap().velocity = velocity;
        car.on_ground = car.wheel_props.iter().filter(|w| w.2).count();
    }
}
