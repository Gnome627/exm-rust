//! Езда и бой: машина игрока, чужие машины, турели, выстрелы и урон.
//!
//! Правила взяты из оригинала (retruxxextra): наведение и стрельба — `guns/gun.cpp`, урон —
//! `Vehicle::InflictDamage` и `StaticAutoGun::InflictDamage`, поведение турелей —
//! `StaticAutoGun::Update`, камера следования — `view32.cpp`.

use crate::game::{self, Game};
use crate::level::Level;
use crate::render::{self, Renderer};
use crate::{physics, vehicle};
use glam::{Mat4, Vec3};

/// Машина игрока: физика плюс её модели в рендере.
pub struct Drive {
    pub physics: physics::Physics,
    pub car: physics::Car,
    /// Номера моделей в рендере: неподвижные части с их местом на корпусе и колёса.
    pub parts: Vec<(usize, Mat4)>,
    pub wheels: Vec<usize>,
    pub guns: Vec<Gun>,
    /// Точка в мире, куда смотрит камера: туда наводятся орудия.
    pub aim: Vec3,
    /// Гашетка нажата.
    pub firing: bool,
    /// Трассеры: от дула до попадания и сколько им ещё светиться.
    pub tracers: Vec<(Vec3, Vec3, f32)>,
    pub shots: u32,
    pub hits: u32,
    pub seed: u32,
    /// Здоровье турелей (по `Level::targets`) и чужих машин.
    pub target_health: Vec<f32>,
    pub parked_health: Vec<CarHealth>,
    pub kills: Vec<Kill>,
    /// Счётчики уничтоженного: турели, машины, объекты.
    pub destroyed: [u32; 3],
    pub turrets: Vec<Turret>,
    /// Группировка игрока, его здоровье и след последних положений.
    pub belong: i32,
    pub health: CarHealth,
    pub dead: bool,
    pub trail: std::collections::VecDeque<Vec3>,
    pub enemy_shots: u32,
    pub enemy_hits: u32,
    /// Попадания по видам: мир, турели, ломаемые объекты, машины.
    pub hit_kinds: [u32; 4],
    /// Чужие машины из сцены: стоят на тормозе, их можно толкать.
    pub parked: Vec<physics::Car>,
    pub parked_models: Vec<(Vec<(usize, Mat4)>, Vec<usize>)>,
    /// Камера следования, как в оригинале: висит на луче взгляда позади точки над машиной,
    /// углы задаёт мышь, дистанцию — колесо.
    pub camera_height: f32,
    pub camera_max_dist: f32,
    pub orbit_yaw: f32,
    pub orbit_pitch: f32,
    /// Текущая дистанция и та, к которой она идёт.
    pub rho: f32,
    pub desired: f32,
}

/// Орудие машины игрока: основание крутится по горизонту, ствол качается по вертикали.
pub struct Gun {
    pub base: Option<usize>,
    pub barrel: Option<usize>,
    pub mount: Mat4,
    pub barrel_at: Vec3,
    pub turning_speed: f32,
    /// Текущие углы: поворот основания и подъём ствола, радианы.
    pub alpha: f32,
    pub beta: f32,
    pub fire_at: Vec3,
    pub fire_dir: Vec3,
    /// Секунд между выстрелами, дальность, разброс в радианах, обойма, время перезарядки.
    pub interval: f32,
    pub range: f32,
    pub spread: f32,
    pub charge: u32,
    pub recharge: f32,
    pub bullets: bool,
    pub damage: f32,
    /// Сколько ждать до следующего выстрела и сколько патронов осталось в обойме.
    pub wait: f32,
    pub shells: u32,
}

/// Состояние чужой машины под огнём, как в `Vehicle::InflictDamage` оригинала.
pub struct CarHealth {
    pub health: f32,
    pub durability: f32,
    pub max_durability: f32,
    pub piercing_coeff: f32,
}

impl CarHealth {
    pub fn new(spec: &vehicle::VehicleSpec) -> Self {
        CarHealth { health: spec.max_health.max(1.0), durability: spec.durability, max_durability: spec.durability, piercing_coeff: spec.piercing_coeff }
    }

    /// Попадание пули: прочность кабины и кузова срезает часть урона и сама изнашивается,
    /// остаток снимается со здоровья. Возвращает `true`, если машина погибла.
    pub fn inflict(&mut self, damage: f32, coeff: f32) -> bool {
        let soak = if self.durability > 0.0001 { ((self.max_durability + self.durability) * 0.05 + self.piercing_coeff) * 0.01 } else { 0.0 };
        let dealt = (1.0 - soak) * coeff * damage;
        if dealt < 0.01 || self.health <= 0.0 {
            return false;
        }
        self.durability = (self.durability - (100.0 - self.piercing_coeff) * dealt * 0.0005).max(0.0);
        self.health -= dealt;
        self.health <= 0.0
    }
}

/// Что уничтожено выстрелами с прошлой синхронизации — рендеру надо сменить модели.
pub enum Kill {
    Turret(usize),
    Car(usize),
    Breakable(usize),
}

/// Дальность луча прицела.
const AIM_REACH: f32 = 600.0;
/// Сколько секунд виден трассер.
const TRACER_LIFE: f32 = 0.06;

impl Gun {
    pub fn new(g: &vehicle::GunSpec, base: Option<usize>, barrel: Option<usize>) -> Self {
        Gun {
            base,
            barrel,
            mount: g.mount,
            barrel_at: g.barrel_at,
            turning_speed: g.turning_speed,
            alpha: 0.0,
            beta: 0.0,
            fire_at: g.fire_at,
            fire_dir: g.fire_dir,
            interval: 60.0 / g.firing_rate,
            range: g.firing_range,
            spread: g.grouping_angle.to_radians(),
            charge: g.charge_size,
            recharge: g.recharging_time,
            bullets: g.bullets,
            damage: g.damage,
            wait: 0.0,
            shells: g.charge_size,
        }
    }

    /// Довернуть орудие к точке мира со своей скоростью; `owner` — положение носителя.
    pub fn aim_at(&mut self, owner: Mat4, point: Vec3) {
        let to = (owner * self.mount).inverse().transform_point3(point) - self.barrel_at;
        let alpha = to.x.atan2(to.z);
        let beta = to.y.atan2(to.x.hypot(to.z)).clamp(GUN_LOW, GUN_HIGH);
        let rate = self.turning_speed * physics::STEP;
        // По горизонту — кратчайшей дугой.
        let turn = (alpha - self.alpha + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        self.alpha += turn.clamp(-rate, rate);
        self.beta += (beta - self.beta).clamp(-rate, rate);
    }

    /// Положение основания и ствола в мире.
    pub fn base_matrix(&self, owner: Mat4) -> Mat4 {
        owner * self.mount * Mat4::from_rotation_y(self.alpha)
    }

    pub fn barrel(&self, owner: Mat4) -> Mat4 {
        self.base_matrix(owner) * Mat4::from_translation(self.barrel_at) * Mat4::from_rotation_x(-self.beta)
    }

    /// Шаг орудия: темп, обойма, перезарядка. Если на этом шаге вылетает пуля — её начало и
    /// направление (ось дула с разбросом в конусе).
    pub fn shoot(&mut self, firing: bool, owner: Mat4, seed: &mut u32) -> Option<(Vec3, Vec3)> {
        self.wait = (self.wait - physics::STEP).max(0.0);
        if !(firing && self.bullets && self.wait <= 0.0) {
            return None;
        }
        self.shells -= 1;
        self.wait = if self.shells == 0 { self.recharge } else { self.interval };
        if self.shells == 0 {
            self.shells = self.charge;
        }
        let mut random = || {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (*seed >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0
        };
        let across = self.fire_dir.any_orthonormal_vector();
        let local = self.fire_dir + (across * random() + self.fire_dir.cross(across) * random()) * self.spread.tan();
        let barrel = self.barrel(owner);
        Some((barrel.transform_point3(self.fire_at), barrel.transform_vector3(local).normalize()))
    }
}

/// Турель сцены: цель со здоровьем, которая сама высматривает врага и стреляет.
pub struct Turret {
    pub target: usize,
    pub gun: Gun,
    /// Номера расстановок основания и ствола — их двигает рендер.
    pub base: usize,
    pub barrel: usize,
    pub world: Mat4,
    /// Все расстановки этой турели: свои пули сквозь них проходят.
    pub own: Vec<usize>,
    pub belong: i32,
    pub look_radius: f32,
    /// Секунд до следующего поиска врага.
    pub timer: f32,
    pub enemy: bool,
}

/// Сколько шагов хранится след машины игрока: по нему враги целятся с запаздыванием.
const TRAIL_STEPS: usize = 120;

/// Пределы подъёма ствола, пока они не читаются из костей модели (в оригинале — у `LP_GUN`).
const GUN_LOW: f32 = -0.35;
const GUN_HIGH: f32 = 1.05;

/// Дистанция камеры по умолчанию и скорость, с которой она меняется (как в оригинале).
const CAMERA_DISTANCE: f32 = 25.0;
const CAMERA_DISTANCE_SPEED: f32 = 20.0;
/// Ближе этого к преграде и к воде камера не подходит.
const CAMERA_RADIUS: f32 = 0.6;
/// Градусов поворота камеры на единицу движения мыши (0.003 рад в оригинале).
pub const MOUSE_SENSITIVITY: f32 = 0.172;

impl Drive {
    pub fn new(game: &Game, level: &Level, renderer: &mut Renderer, place: Option<[f32; 3]>) -> Option<Self> {
        let start = level.player.as_ref()?;
        let (start_pos, start_rot) = match place {
            Some([x, z, yaw]) => (Vec3::new(x, f32::MIN, z), glam::Quat::from_rotation_y(yaw.to_radians())),
            None => (start.pos, start.rot),
        };
        let spec = match vehicle::build(game, &start.prototype) {
            Ok(spec) => spec,
            Err(e) => {
                eprintln!("машина игрока: {e:#}");
                return None;
            }
        };
        let mut physics = physics::Physics::new(&level.terrain);
        let solids = physics.add_statics(game, level);
        // Сцена хранит высоту машины приблизительно; ставим её над землёй, дальше сядет сама.
        let ground = level.terrain.height(start_pos.x, start_pos.z);
        let pos = Vec3::new(start_pos.x, start_pos.y.max(ground + 1.2), start_pos.z);
        let car = physics.add_car(&spec, pos, start_rot);
        let handles: Vec<Option<usize>> = spec.parts.iter().map(|p| renderer.add_dynamic(game, &p.model)).collect();
        let guns: Vec<Gun> = spec.guns.iter().map(|g| Gun::new(g, handles[g.base], handles[g.barrel])).collect();
        let turrets = level
            .targets
            .iter()
            .enumerate()
            .filter_map(|(target, t)| {
                let (g, base, barrel) = t.gun.as_ref()?;
                Some(Turret {
                    target,
                    gun: Gun::new(g, None, None),
                    base: *base,
                    barrel: *barrel,
                    world: Mat4::from_rotation_translation(t.rot, t.pos),
                    own: level.placements.iter().enumerate().filter(|(_, p)| p.owner == Some(target)).map(|(i, _)| i).collect(),
                    belong: t.belong,
                    look_radius: t.look_radius,
                    timer: 0.1,
                    enemy: false,
                })
            })
            .collect();
        // Части орудий двигаются сами, остальные жёстко стоят на корпусе.
        let moving: Vec<usize> = spec.guns.iter().flat_map(|g| [g.base, g.barrel]).collect();
        let parts = spec.parts.iter().zip(&handles).enumerate().filter(|(i, _)| !moving.contains(i)).filter_map(|(_, (p, h))| Some(((*h)?, p.local))).collect();
        let wheels = spec.wheels.iter().filter_map(|w| renderer.add_dynamic(game, &w.model)).collect();
        let (mut parked, mut parked_models) = (Vec::new(), Vec::new());
        let mut parked_health = Vec::new();
        for other in &level.vehicles {
            match vehicle::build(game, &other.prototype) {
                Ok(spec) => {
                    let ground = level.terrain.height(other.pos.x, other.pos.z);
                    let pos = Vec3::new(other.pos.x, other.pos.y.max(ground + 1.2), other.pos.z);
                    parked.push(physics.add_car(&spec, pos, other.rot));
                    parked_health.push(CarHealth::new(&spec));
                    parked_models.push((
                        spec.parts.iter().filter_map(|p| Some((renderer.add_dynamic(game, &p.model)?, p.local))).collect(),
                        spec.wheels.iter().filter_map(|w| renderer.add_dynamic(game, &w.model)).collect(),
                    ));
                }
                Err(e) => eprintln!("машина {}: {e:#}", other.prototype),
            }
        }
        println!("твёрдых тел обстановки: {solids}, чужих машин: {}", parked.len());
        println!(
            "машина {}: частей {}, колёс {}, масса {:.0}, предел {:.0} км/ч",
            spec.prototype,
            spec.parts.len(),
            spec.wheels.len(),
            spec.mass,
            spec.max_speed
        );
        // Сначала камера смотрит вдоль машины, чуть сверху.
        let forward = start_rot * Vec3::Z;
        let distance = CAMERA_DISTANCE.min(spec.camera_max_dist);
        Some(Self {
            physics,
            car,
            parts,
            wheels,
            guns,
            aim: start_pos + forward * 300.0,
            firing: false,
            tracers: Vec::new(),
            shots: 0,
            hits: 0,
            seed: 0x2545_f491,
            target_health: level.targets.iter().map(|t| t.max_health).collect(),
            parked_health,
            kills: Vec::new(),
            destroyed: [0; 3],
            turrets,
            belong: start.belong,
            health: CarHealth::new(&spec),
            dead: false,
            trail: std::collections::VecDeque::new(),
            enemy_shots: 0,
            enemy_hits: 0,
            hit_kinds: [0; 4],
            parked,
            parked_models,
            camera_height: spec.camera_height,
            camera_max_dist: spec.camera_max_dist,
            orbit_yaw: forward.x.atan2(forward.z).to_degrees(),
            orbit_pitch: -12.0,
            rho: distance,
            desired: distance,
        })
    }

    pub fn step(&mut self, input: physics::Input, game: &Game, level: &Level) {
        // Уничтоженная машина игрока не едет и не стреляет.
        let input = if self.dead { physics::Input { handbrake: true, ..Default::default() } } else { input };
        self.physics.step(&mut self.car, input, &mut self.parked);
        self.tracers.retain_mut(|t| {
            t.2 -= physics::STEP;
            t.2 > 0.0
        });
        let chassis = self.physics.car_transform(&self.car);
        let player_at = chassis.w_axis.truncate();
        self.trail.push_back(player_at);
        if self.trail.len() > TRAIL_STEPS {
            self.trail.pop_front();
        }

        // Орудия игрока: доворот к прицелу и огонь по гашетке.
        for i in 0..self.guns.len() {
            let gun = &mut self.guns[i];
            gun.aim_at(chassis, self.aim);
            let Some((from, dir)) = gun.shoot(self.firing && !self.dead, chassis, &mut self.seed) else { continue };
            let (range, damage) = (gun.range, gun.damage);
            let hit = self.physics.bullet_ray(Some(&self.car), &[], from, dir, range);
            self.shots += 1;
            self.hits += hit.is_some() as u32;
            self.tracers.push((from, from + dir * hit.map_or(range, |h| h.0), TRACER_LIFE));
            if let Some((_, kind)) = hit {
                self.hit_kinds[match kind {
                    physics::Hit::World => 0,
                    physics::Hit::Placement(_) => 1,
                    physics::Hit::Breakable(_) => 2,
                    physics::Hit::Car(_) => 3,
                }] += 1;
            }
            match hit.map(|h| h.1) {
                // Турель: весь урон идёт в здоровье (`StaticAutoGun::InflictDamage`); по своим и
                // союзникам урон не проходит.
                Some(physics::Hit::Placement(index)) => {
                    if let Some(target) = level.placements[index].owner {
                        let health = &mut self.target_health[target];
                        if *health > 0.0 && game.tolerance(self.belong, level.targets[target].belong) < game::ALLY {
                            *health -= damage;
                            if *health <= 0.0 {
                                self.kills.push(Kill::Turret(target));
                            }
                        }
                    }
                }
                // Разрушаемый объект снаряд уничтожает; остальным пуля не вредит.
                Some(physics::Hit::Breakable(index)) => {
                    if level.placements[index].breakable.is_some_and(|b| b.destroyable) {
                        self.physics.remove_breakable(index);
                        self.kills.push(Kill::Breakable(index));
                    }
                }
                Some(physics::Hit::Car(collider)) => {
                    if let Some(k) = self.parked.iter().position(|c| c.collider() == collider && !c.dead) {
                        if game.tolerance(self.belong, level.vehicles[k].belong) < game::ALLY && self.parked_health[k].inflict(damage, 1.0) {
                            self.physics.remove_car(&mut self.parked[k]);
                            self.kills.push(Kill::Car(k));
                        }
                    }
                }
                _ => {}
            }
        }

        // Турели (`StaticAutoGun::Update`): раз в 1–1,5 с высматривают врага в радиусе обзора,
        // между проверками целятся туда, где он был `EnemyShootingDelay` секунд назад, и
        // стреляют, пока до этой точки есть прямой выстрел.
        let delayed = (game.difficulty.enemy_shooting_delay / physics::STEP) as usize;
        let seen_at = self.trail[self.trail.len().saturating_sub(1 + delayed)];
        for i in 0..self.turrets.len() {
            let turret = &mut self.turrets[i];
            if self.target_health[turret.target] <= 0.0 {
                continue;
            }
            turret.timer -= physics::STEP;
            if turret.timer <= 0.0 {
                self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                turret.timer = 1.0 + (self.seed >> 8) as f32 / 16_777_216.0 * 0.5;
                let near = player_at.distance(turret.world.w_axis.truncate()) <= turret.look_radius;
                turret.enemy = near && !self.dead && game.tolerance(self.belong, turret.belong) <= game::ENEMY;
            }
            let mut fire = false;
            if turret.enemy {
                let muzzle = turret.gun.barrel(turret.world).transform_point3(turret.gun.fire_at);
                let to = seen_at - muzzle;
                let distance = to.length();
                // Точка достижима: в пределах дальности, и на пути ничего, кроме самой цели.
                let clear = match self.physics.bullet_ray(None, &turret.own, muzzle, to / distance.max(0.001), distance) {
                    None => true,
                    Some((_, physics::Hit::Car(c))) => c == self.car.collider(),
                    Some(_) => false,
                };
                if distance <= turret.gun.range && clear {
                    turret.gun.aim_at(turret.world, seen_at);
                    fire = true;
                }
            }
            let Some((from, dir)) = turret.gun.shoot(fire, turret.world, &mut self.seed) else { continue };
            let (range, damage) = (turret.gun.range, turret.gun.damage);
            let hit = self.physics.bullet_ray(None, &self.turrets[i].own, from, dir, range);
            self.tracers.push((from, from + dir * hit.map_or(range, |h| h.0), TRACER_LIFE));
            self.enemy_shots += 1;
            if matches!(hit, Some((_, physics::Hit::Car(c))) if c == self.car.collider()) && !self.dead {
                self.enemy_hits += 1;
                // По игроку оружие врагов бьёт с коэффициентом сложности.
                if self.health.inflict(damage, game.difficulty.enemy_weapon_coeff) {
                    self.dead = true;
                    println!("машина игрока уничтожена");
                }
            }
        }
    }

    /// Передать рендеру текущие положения корпуса и колёс.
    pub fn sync(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        // Уничтоженное меняет вид: у турели пропадает орудие, а дот сменяется обломками
        // (`DestroyedModel`); разрушаемый объект — своими обломками; машина пока просто исчезает.
        let hidden = Mat4::from_scale(Vec3::ZERO);
        for kill in self.kills.drain(..) {
            let wreck = match kill {
                Kill::Turret(target) => {
                    self.destroyed[0] += 1;
                    for (index, _) in level.placements.iter().enumerate().filter(|(_, p)| p.owner == Some(target)) {
                        renderer.set_placement(index, hidden);
                    }
                    let t = &level.targets[target];
                    t.wreck.as_ref().map(|m| (m, Mat4::from_rotation_translation(t.rot, t.pos)))
                }
                Kill::Breakable(index) => {
                    self.destroyed[2] += 1;
                    renderer.set_placement(index, hidden);
                    let p = &level.placements[index];
                    p.wreck.as_ref().map(|m| (m, Mat4::from_rotation_translation(p.rot, p.pos)))
                }
                Kill::Car(k) => {
                    self.destroyed[1] += 1;
                    let (parts, wheels) = &self.parked_models[k];
                    for handle in parts.iter().map(|p| p.0).chain(wheels.iter().copied()) {
                        renderer.set_dynamic(handle, hidden);
                    }
                    None
                }
            };
            if let Some((model, at)) = wreck {
                if let Some(handle) = renderer.add_dynamic(game, model) {
                    renderer.set_dynamic(handle, at);
                }
            }
        }
        let chassis = self.physics.car_transform(&self.car);
        for (handle, local) in &self.parts {
            renderer.set_dynamic(*handle, chassis * *local);
        }
        for (handle, transform) in self.wheels.iter().zip(self.physics.wheel_transforms(&self.car)) {
            renderer.set_dynamic(*handle, transform);
        }
        renderer.set_tracers(self.tracers.iter().map(|t| (t.0, t.1)));
        for gun in &self.guns {
            if let Some(handle) = gun.base {
                renderer.set_dynamic(handle, gun.base_matrix(chassis));
            }
            if let Some(handle) = gun.barrel {
                renderer.set_dynamic(handle, gun.barrel(chassis));
            }
        }
        for turret in self.turrets.iter().filter(|t| self.target_health[t.target] > 0.0) {
            renderer.set_placement(turret.base, turret.gun.base_matrix(turret.world));
            renderer.set_placement(turret.barrel, turret.gun.barrel(turret.world));
        }
        for (car, (parts, wheels)) in self.parked.iter().zip(&self.parked_models).filter(|(c, _)| !c.dead) {
            let chassis = self.physics.car_transform(car);
            for (handle, local) in parts {
                renderer.set_dynamic(*handle, chassis * *local);
            }
            for (handle, transform) in wheels.iter().zip(self.physics.wheel_transforms(car)) {
                renderer.set_dynamic(*handle, transform);
            }
        }
        for (placement, transform) in self.physics.moving_breakables() {
            renderer.set_placement(placement, transform);
        }
    }

    pub fn turn_camera(&mut self, dx: f32, dy: f32) {
        self.orbit_yaw = (self.orbit_yaw + dx * MOUSE_SENSITIVITY).rem_euclid(360.0);
        self.orbit_pitch = (self.orbit_pitch - dy * MOUSE_SENSITIVITY).clamp(-80.0, 35.0);
    }

    pub fn zoom_camera(&mut self, steps: f32) {
        self.desired = (self.desired - steps * 2.0).clamp(3.0, self.camera_max_dist);
    }

    /// Куда встать камере следования и куда смотреть. Камера стоит на луче взгляда позади
    /// точки над машиной; если между ними преграда — подтягивается к машине, в воду не уходит.
    pub fn chase(&mut self, dt: f32, level: &Level) -> (Vec3, Vec3) {
        let car = self.physics.car_transform(&self.car).w_axis.truncate();
        let target = car + Vec3::Y * self.camera_height;
        let step = CAMERA_DISTANCE_SPEED * dt;
        self.rho += (self.desired - self.rho).clamp(-step, step);
        let back = -render::look_dir(self.orbit_yaw, self.orbit_pitch);
        let clear = match self.physics.ray_distance(&self.car, target, back, self.rho + CAMERA_RADIUS) {
            Some(hit) => (hit - CAMERA_RADIUS).max(0.5),
            None => self.rho,
        };
        let mut pos = target + back * clear;
        let water = level.water.level_at(pos.x, pos.z);
        if water > 0.0 {
            pos.y = pos.y.max(water + CAMERA_RADIUS + 0.1);
        }
        // Прицел — то, во что упирается луч взгляда камеры; в небе — точка вдалеке.
        let reach = self.physics.ray_distance(&self.car, target, -back, AIM_REACH).unwrap_or(AIM_REACH);
        self.aim = target - back * reach;
        (pos, target)
    }
}

