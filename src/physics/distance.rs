//! VehicleUpdater оригинала: вне ODE машина едет как материальная точка по грунту.
use super::*;

#[derive(Default)]
pub(super) struct OwnUpdate {
    pub active: bool,
    pub velocity: Vec3,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_vehicle_drives_brakes_and_returns_with_wheels() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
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
        for _ in 0..180 { p.step(&mut [],&mut [&mut car]); }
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
        for _ in 0..180 { p.step(&mut [],&mut [&mut car]); }
        assert!(p.car_velocity(&car).length() < speed,"ручник не тормозит");
        p.set_body_updating(car.body,true);
        assert!(!p.own_active(car.body));
        assert!(wheels.iter().all(|&w| p.bodies[w].is_dynamic()));
        assert_eq!(p.car_velocity(&car),Vec3::ZERO);
        for _ in 0..60 { p.step(&mut [],&mut [&mut car]); }
        assert!(p.car_transform(&car).is_finite());
        assert!(p.car_transform(&car).w_axis.y > -1.0);
    }

    #[test]
    fn point_vehicle_uses_water_surface_for_ground_placement() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0;64*64] };
        let mut p = Physics::new(&terrain);
        p.water_surface = Some(crate::level::Water { side: 16, levels: vec![(5.0/crate::level::WATER_STEP).round() as u16;16*16] });
        let surface = p.water_surface.as_ref().unwrap().level_at(100.0,100.0);
        let mut car = p.add_car(&crate::vehicle::build(&game,"Sml301").unwrap(),Vec3::new(100.0,2.0,100.0),Quat::IDENTITY);
        p.refresh_queries(true); p.set_body_updating(car.body,false);
        p.step(&mut [],&mut [&mut car]);
        assert!((p.car_transform(&car).w_axis.y-surface-car.hover_height().unwrap()).abs()<0.01);
    }

    #[test]
    fn point_vehicle_follows_pilot_turn() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let terrain = Terrain { n: 128, heights: vec![0.0;128*128] };
        let mut p = Physics::new(&terrain);
        let mut car = p.add_car(&crate::vehicle::build(&game,"Sml301").unwrap(),Vec3::new(200.0,2.0,200.0),Quat::IDENTITY);
        p.refresh_queries(true); p.set_body_updating(car.body,false);
        let mut pilot = crate::pilot::Pilot::default();
        let target = Vec3::new(300.0,0.0,300.0);
        for _ in 0..600 {
            let at = p.car_transform(&car);
            car.pilot = Some(pilot.drive(at,p.car_velocity(&car),(target-at.w_axis.truncate()).with_y(0.0).normalize_or_zero()));
            p.step(&mut [],&mut [&mut car]);
        }
        let at = p.car_transform(&car).w_axis.truncate();
        assert!(at.x > 210.0 && at.distance(target)<130.0,"машина не поворачивает к цели: {at}; оси {} / {}",car.wheels.first().unwrap().0.w_axis.z,car.wheels.last().unwrap().0.w_axis.z);
    }

    #[test]
    fn point_vehicle_steers_right_in_the_direction_of_travel() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let spec = crate::vehicle::build(&game, "Traktor01").unwrap();
        let terrain = Terrain { n: 64, heights: vec![0.0; 64 * 64] };
        for throttle in [1.0, -1.0] {
            let mut p = Physics::new(&terrain);
            let mut car = p.add_car(&spec, Vec3::new(100.0, 2.0, 100.0), Quat::IDENTITY);
            p.refresh_queries(true);
            p.set_body_updating(car.body, false);
            car.pilot = Some(Input { throttle, steer: 0.5, ..Default::default() });
            for _ in 0..60 {
                p.step(&mut [], &mut [&mut car]);
            }
            let nose = p.car_transform(&car).z_axis.truncate();
            assert!(nose.x * throttle > 0.02, "ход {throttle}: нос повернул в неверную сторону: {nose}");
            assert!(p.car_velocity(&car).x > 0.05, "ход {throttle}: машина ушла влево");
        }
    }

    #[test]
    fn point_tractor_keeps_trailer_and_restores_entire_family() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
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
        for _ in 0..180 { p.step(&mut [],&mut [&mut tractor,&mut trailer]); }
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

    fn point_ground(&self, p: Vec3) -> Vec3 {
        // GetGroundPos(pos, false, false): именно ландшафт, без дорог/строений и лучей.
        Vec3::new(p.x, self.ground.height(p.x,p.z), p.z)
    }

    /// _UpdateForceAndVelocity + Update, vehicleupdater.cpp (0x7BFC60/0x7C0C10).
    pub(super) fn update_point_vehicle(&mut self, car: &mut Car, throttle: f32) {
        let body = &self.bodies[car.body];
        let t = body.translation(); let q = body.rotation();
        let pos = Vec3::new(t.x,t.y,t.z);
        let mut rot = Quat::from_xyzw(q.i,q.j,q.k,q.w);
        let ground = self.point_ground(pos);
        let mut velocity = self.own_updates[&car.body].velocity;
        let up = rot * Vec3::Y;
        let dir = rot * Vec3::Z;
        let mass = car.game_mass;
        if mass <= 0.0 { return; }
        let (mu,resistance) = if self.soil_side == 0 { (1.0,0.0) } else { self.soil[self.soil_index(ground.x,ground.z)] };
        let gravity = Vec3::new(self.gravity.x,self.gravity.y,self.gravity.z) * mass;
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
        let next_ground = self.point_ground(next);
        let delta = next_ground-ground;
        if delta.length() > 0.1 {
            let direction = delta.normalize();
            if direction.y.abs() < 0.99000001 { next = ground + direction*next.distance(ground); }
        }
        let final_ground = self.point_ground(next);
        let water = self.water_surface.as_ref().map_or(0.0, |w| w.level_at(next.x,next.z));
        let normal = if water > final_ground.y { Vec3::Y } else { Vec3::new(
            self.point_ground(next-Vec3::X).y-self.point_ground(next+Vec3::X).y,
            2.0,
            self.point_ground(next-Vec3::Z).y-self.point_ground(next+Vec3::Z).y,
        ).normalize() };
        let z = (dir-normal*dir.dot(normal)).normalize_or_zero();
        if z.length_squared() > 0.001 { rot = Quat::from_mat3(&glam::Mat3::from_cols(normal.cross(z),normal,z)); }
        velocity += dv;
        // Последняя проверка у оригинала, напротив, GetGroundPos(newPosition, true, false).
        let solid = |_: ColliderHandle, c: &Collider| c.parent().is_none_or(|b| Some(b) != self.pass_body && self.bodies[b].is_fixed());
        let ray = Ray::new(Point3::new(next.x,3000.0,next.z),-Vector3::y());
        let hit = self.q_cast_ray(&ray,3100.0,true,QueryFilter::default().predicate(&solid)).map_or(final_ground.y, |(_,t)| 3000.0-t);
        let max_velocity = Vec3::new(next.x,hit,next.z).distance(ground)/STEP;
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
        let place = Vec3::new(next.x,final_ground.y.max(water),next.z) + Vec3::Y*car.hover_height().unwrap_or(car.hover_without_wheels);
        let roots = std::iter::once(car.body).chain(self.tows.get(&car.body).copied());
        let previous: Vec<_> = roots.flat_map(|b| std::iter::once(b).chain(self.wheel_bodies(b))).filter_map(|b| self.prev_poses.get(&b).map(|p| (b,*p))).collect();
        self.place_car(car.body,place,Some(rot));
        self.prev_poses.extend(previous);
        self.own_updates.get_mut(&car.body).unwrap().velocity = velocity;
        car.on_ground = car.wheel_props.iter().filter(|w| w.2).count();
    }
}
