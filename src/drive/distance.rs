//! Vehicle::_UpdatePhysicsUpdater: гистерезис дальности и возврат из собственного интегратора.
use super::*;

impl Drive {
    pub(super) fn update_distance_physics(&mut self, level: &Level) {
        let Some(script) = &self.script else { return };
        let (limits, vehicles) = {
            let sh = script.shared.borrow();
            let vehicles: Vec<_> = self.entities.iter().skip(1).map(|id| id.and_then(|id| sh.world.get(id)).is_some_and(|e|
                crate::script::api::is_kind_of(&e.class,"Vehicle"))).collect();
            (sh.combat.walk_dist, vehicles)
        };
        // Оригинал меряет от одного игрока. В сети машины ИИ ведёт хост, и мерить только от его машины нельзя: у гостя,
        // отъехавшего от хоста, машины рядом становились кинематикой — ни ударов, ни отскока (№219). У хоста — от
        // ближайшего игрока; гость своих машин ИИ не ведёт (они спрятаны, противники — призраки хоста).
        let mut players = self.net_player_cars();
        players.push(self.physics.car_transform(&self.player.car).w_axis.truncate());
        for i in 0..self.others.len() {
            let u = &self.others[i];
            // Остов режима не меняет: `Vehicle::Update` выходит по `_GetDeadStatus` до `_UpdatePhysicsUpdater`.
            // Погибший упрощённым так и остаётся под `VehicleUpdater`, погибший в ODE спит в ODE (№195: отъезд
            // игрока переводил остовы в кинематику — каждый шаг их ставило «на колёса» по рельефу).
            if !vehicles.get(i).copied().unwrap_or(false) || u.gone || u.dead || u.car.remote.is_some() || u.car.towed_by().is_some() { continue; }
            let body = u.car.body();
            let pos = self.physics.body_transform(body).w_axis.truncate();
            let distance = players.iter().map(|p| p.distance(pos)).fold(f32::INFINITY, f32::min);
            let own = self.physics.own_active(body);
            if distance > limits.1 && !own {
                if std::env::var_os("EXM_DEBUG_DISTANCE").is_some() { println!("дистанционная физика: {} -> упрощённая, {distance:.1} м", u.prototype); }
                self.physics.set_body_updating(body,false);
            } else if distance < limits.0 && own {
                if std::env::var_os("EXM_DEBUG_DISTANCE").is_some() { println!("дистанционная физика: {} -> ODE, {distance:.1} м", u.prototype); }
                // Упрощённая машина уже стоит на своём слое, в том числе на грунте под сводом.
                let hover = u.car.hover_height().unwrap_or(u.size.y * 0.5);
                let support = self.physics.pilot_ground(pos + Vec3::Y * 0.25, hover + 0.7);
                if support.is_some_and(|s| (pos.y - hover - s.height).abs() < 0.25) {
                    let rot = Quat::from_mat4(&self.physics.car_transform(&u.car));
                    if !self.physics.car_hull_blocked(&u.car, pos, rot, 0.0, 0.25) {
                        self.physics.set_body_updating(body, true);
                        continue;
                    }
                }
                // Vehicle::SetUpdatingByODE: при включении найти свободное место и посадить машину.
                let radius = u.radius;
                let taken = {
                    let sh = self.script.as_ref().unwrap().shared.borrow();
                    collect_obstacles(&self.physics,&self.player,&self.others,&self.chests,self.chest_radius,&self.target_obstacles,&self.target_health,&self.static_obstacles,&self.settlements,&sh.world)
                        .into_iter().filter(|o| o.owner != Some(i+1) && !o.owner.and_then(|n| self.unit_by_link(n)).is_some_and(|u| u.car.towed_by()==Some(body))).collect::<Vec<_>>()
                };
                let lifted = pos+Vec3::Y*0.5;
                let free = self.valid_position_obstacles(level,lifted,radius,&taken,false);
                self.physics.set_body_updating(body,true);
                if let Some(free) = free {
                    // Начинаем поиск снизу от прежнего слоя. Луч сверху мог переставить машину на крышу.
                    let support = self.physics.pilot_ground(free, hover + 2.5);
                    if let Some((body, at, rot)) = support.and_then(|s| self.ground_pose(level, i + 1, free, s.height)) {
                        self.physics.place_car(body, at, rot);
                    } else {
                        self.physics.place_car(body, free, None);
                    }
                } else {
                    println!("дистанционная физика: не найдено свободное место при включении ODE");
                    self.physics.place_car(body,lifted,None);
                }
            }
        }
    }
}
