//! Перестройка частей машины ИИ тем же реестром, которым пользуется игрок.
use super::*;

impl Drive {
    /// Игрок пересел в мастерской (`ChangeVehicleByExisting`): прежняя машина ушла на прилавок, а склад прячет её
    /// вместе с прицепом (`GeomRepositoryItem::AddToRepository` → `Vehicle::SetInvisible` → `trailer->SetInvisible()`);
    /// прицеп остаётся её (`m_trailerObjId`) и вернётся с ней. Его машина уходит из боя, объект — живой в реестре.
    /// Новая машина со своим прицепом (выкупленная обратно) получает его в бой, как прицеп скрипта (№333).
    pub(super) fn swap_player_trailers(&mut self, old_body: physics::RigidBodyHandle, new: i32, shared: &std::rc::Rc<std::cell::RefCell<crate::script::Shared>>) {
        for i in 0..self.others.len() {
            if self.others[i].car.towed_by() != Some(old_body) {
                continue;
            }
            let unit = &mut self.others[i];
            for piece in unit.parts.iter_mut().chain(&mut unit.wheels) {
                if piece.attached() {
                    piece.fate = Fate::Gone;
                }
            }
            (unit.dead, unit.gone, unit.vanished) = (true, true, true);
            self.physics.detach_trailer(&mut unit.car);
            self.physics.disable_car(&unit.car);
            if let Some(id) = self.entities.get_mut(i + 1).and_then(Option::take) {
                if let Some(e) = shared.borrow_mut().world.get_mut(id) {
                    e.kind = Kind::Vehicle(None);
                }
            }
        }
        let mut sh = shared.borrow_mut();
        let w = &mut sh.world;
        if let Some(t) = w.trailers.get(&new).copied().filter(|&t| w.get(t).is_some_and(|e| e.alive && e.kind == Kind::Vehicle(None))) {
            w.created.push(t);
            w.new_trailers.insert(t);
        }
    }

    pub(super) fn sync_model_changes(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let ids = std::mem::take(&mut shared.borrow_mut().world.model_changes);
        for id in ids {
            let name = {
                let sh = shared.borrow();
                let Some(e) = sh.world.get(id).filter(|e| e.alive && !matches!(e.kind, Kind::Vehicle(_))) else { continue };
                e.name.clone()
            };
            if let Some(h) = self.placed_models.remove(&id) { renderer.release_dynamic(h); }
            if let Some(k) = self.placed_nodes.remove(&id) { renderer.remove_node(k); }
            if let Some(k) = self.placed_lamps.remove(&id) { renderer.remove_lamp(k); }
            if let Some(cs) = self.placed_solids.remove(&id) { self.physics.remove_colliders(&cs); }
            if let Some((_, cs)) = self.scripted_breakables.remove(&id) { self.physics.remove_colliders(&cs); }
            if let Some(body) = self.moving_solids.remove(&id) { self.physics.remove_body(body); }
            for (p, _) in level.placements.iter().enumerate().filter(|(_, p)| !name.is_empty() && p.object == name) {
                renderer.set_placement(p, Mat4::from_scale(Vec3::ZERO));
                self.physics.remove_placement(p); self.physics.remove_breakable(p);
            }
            self.spawn.retain(|&v| v != id);
            self.spawn.push(id);
        }
        let _ = game;
    }

    pub(super) fn rebuild_other_parts(&mut self, game: &Game, renderer: &mut Renderer) {
        let Some(shared) = self.script.as_ref().map(|s| s.shared.clone()) else { return };
        let pending: Vec<_> = shared.borrow().world.parts_changed.iter().filter_map(|&id|
            self.entities.iter().skip(1).position(|e| *e == Some(id)).map(|i| (id, i))).collect();
        for (id, index) in pending {
            let (proto, parts, spec) = {
                let sh = shared.borrow(); let w = &sh.world;
                let Some(entity) = w.get(id) else { continue };
                let proto = entity.prototype.clone();
                let parts = w.parts_of(id);
                let refit: Vec<_> = generator::slots(game, &proto).iter()
                    .map(|s| (s.id.clone(), parts.get(&s.id).and_then(|&p| w.get(p)).map_or(String::new(), |e| e.prototype.clone()))).collect();
                let Ok(mut spec) = vehicle::build_with(game, &proto, &refit) else { continue };
                apply_part_props(game, &mut spec, w, &parts);
                (proto, parts, spec)
            };
            let old = &mut self.others[index];
            let at = self.physics.car_transform(&old.car);
            let (_, rot, pos) = at.to_scale_rotation_translation();
            let motion = self.physics.motion(&old.car);
            let old_body = old.car.body();
            let old_towing = old.car.towed_by();
            let mut fresh = Unit::new(game, renderer, &mut self.physics, &spec, pos, rot, old.belong);
            self.physics.set_motion(&mut fresh.car, &motion, true);
            fresh.car.pilot = old.car.pilot;
            fresh.car.fuel = old.car.fuel.min(fresh.car.max_fuel());
            fresh.set_headlights(old.headlights());
            {
                let sh = shared.borrow(); let w = &sh.world;
                for piece in &mut fresh.parts {
                    if let Some((now, max)) = parts.get(&piece.slot).and_then(|&p| w.get(p)).and_then(|p| p.health) {
                        let halves = if piece.compound.is_empty() { 1.0 } else { 2.0 };
                        piece.durability = now / halves; piece.max_durability = max / halves;
                    }
                    if let Some(previous) = old.parts.iter().find(|p| p.slot == piece.slot && p.prototype == piece.prototype && p.model == piece.model) {
                        piece.decals = previous.decals.clone(); piece.groups = previous.groups.clone();
                        piece.dents = previous.dents.clone(); piece.dents_dirty = true;
                        if let (Some(from), Some(to)) = (previous.handle, piece.handle) {
                            for (key, local) in renderer.take_attached(from) { renderer.reattach(to, key, local); }
                            piece.jaded_keys = previous.jaded_keys.clone();
                        }
                    }
                }
                for gun in &mut fresh.guns {
                    if let Some(p) = parts.get(&gun.spec.slot).and_then(|p| w.props.get(p)) {
                        if let Some((pool, charge)) = p.shells {
                            gun.shells = charge.min(gun.spec.charge_size);
                            if gun.pool.is_some() { gun.pool = Some(pool); }
                        }
                        gun.charging = p.charging;
                        if let Some((state, elapsed)) = p.gun_state {
                            gun.saved_charge_time = elapsed; gun.set_script_state(world::GunProperty::State, state);
                        }
                    }
                }
            }
            self.physics.remove_car(&old.car);
            for piece in old.parts.iter().chain(&old.wheels) { if let Some(h) = piece.handle { renderer.release_dynamic(h); } }
            // Поля поведения (водитель, цель, очередь выстрелов, смерть, сеть) остаются у того же Unit.
            old.car = fresh.car; old.parts = fresh.parts; old.wheels = fresh.wheels; old.guns = fresh.guns;
            old.suspensions = fresh.suspensions; old.hitch = fresh.hitch; old.camera = fresh.camera;
            old.base_speed = fresh.base_speed; old.base_torque = fresh.base_torque; old.max_speed = fresh.max_speed;
            old.size = fresh.size; old.radius = fresh.radius; old.look_radius = fresh.look_radius;
            old.bumper = fresh.bumper; old.blast = fresh.blast; old.real_parts = fresh.real_parts;
            old.engine_sound = fresh.engine_sound; old.gear_sound = fresh.gear_sound;
            old.look = fresh.look; old.look_dirty = true; old.hull0.clear(); old.hull_dirty = true;
            old.place_children(); old.frozen = false;
            self.physics.set_car_solid(&old.car, !old.script_hidden);
            let mut sh = shared.borrow_mut();
            sh.world.parts_changed.remove(&id);
            if let Some((now, max)) = sh.world.get(id).and_then(|e| e.health) { old.health = now; old.max_health = max; }
            drop(sh);
            // Связи прицепов ссылаются на тело; после смены корпуса восстанавливаются по номерам объектов.
            let trailers: Vec<_> = self.others.iter().enumerate().filter(|(_, u)| u.car.towed_by() == Some(old_body)).map(|(i, _)| i).collect();
            for trailer in trailers { self.hitch_trailer(id, trailer, false); }
            if old_towing.is_some() {
                let tractor = shared.borrow().world.trailers.iter().find(|(_, trailer)| **trailer == id).map(|(&t, _)| t);
                if let Some(tractor) = tractor { self.hitch_trailer(tractor, index, false); }
            }
            println!("машина ИИ {id} ({proto}) пересобрана: частей {}, орудий {}", spec.parts.len(), spec.guns.len());
        }
    }
}

pub(super) fn restore_registry_parts(unit: &mut Unit, world: &world::World, id: i32) {
    let parts = world.parts_of(id);
    for piece in unit.parts.iter_mut().filter(|p| p.role != Role::Detail) {
        if let Some((now,max)) = parts.get(&piece.slot).and_then(|p| world.get(*p)).and_then(|p| p.health) {
            let halves = if piece.compound.is_empty() {1.0} else {2.0};
            piece.durability = now/halves; piece.max_durability = max/halves;
        }
    }
    for gun in &mut unit.guns {
        if let Some(p) = parts.get(&gun.spec.slot).and_then(|p| world.props.get(p)) {
            if let Some((pool,charge)) = p.shells { gun.shells=charge.min(gun.spec.charge_size); if gun.pool.is_some() { gun.pool=Some(pool); } }
            gun.charging=p.charging;
            if let Some((state,time))=p.gun_state { gun.saved_charge_time=time; gun.set_script_state(world::GunProperty::State,state); }
        }
    }
}
