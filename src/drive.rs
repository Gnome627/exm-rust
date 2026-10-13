//! Езда и бой: машина игрока, чужие машины, турели, выстрелы и урон.
//!
//! Правила взяты из оригинала (retruxxextra): наведение и стрельба — `guns/gun.cpp`, урон —
//! `Vehicle::InflictDamage` и `StaticAutoGun::InflictDamage`, гибель машины — конец
//! `Vehicle::_OnHealthValueAfterChange`, поведение турелей — `StaticAutoGun::Update`, камера
//! следования — `view32.cpp`.

use crate::game::{self, Game};
use crate::level::Level;
use crate::render::{self, Renderer};
use crate::{physics, vehicle};
use glam::{Mat4, Quat, Vec3};
use std::collections::VecDeque;

/// Дальность луча прицела.
const AIM_REACH: f32 = 600.0;
/// Сколько секунд виден трассер.
const TRACER_LIFE: f32 = 0.06;
/// Сколько шагов хранится след машины игрока: по нему враги целятся с запаздыванием.
const TRAIL_STEPS: usize = 120;
/// Пределы подъёма ствола, пока они не читаются из костей модели (в оригинале — у `LP_GUN`).
const GUN_LOW: f32 = -0.35;
const GUN_HIGH: f32 = 1.05;
/// Скин обгоревшего остова (`SetSkin(8)` при гибели машины).
const WRECK_SKIN: usize = 8;

/// Дистанция камеры по умолчанию и скорость, с которой она меняется (как в оригинале).
const CAMERA_DISTANCE: f32 = 25.0;
const CAMERA_DISTANCE_SPEED: f32 = 20.0;
/// Ближе этого к преграде и к воде камера не подходит.
const CAMERA_RADIUS: f32 = 0.6;
/// Градусов поворота камеры на единицу движения мыши (0.003 рад в оригинале).
pub const MOUSE_SENSITIVITY: f32 = 0.172;

/// Случайное число в [-1, 1): свой простой генератор, чтобы прогоны повторялись.
fn random(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0
}

/// Орёл или решка — `2 * rand() / 0x8000 == 1` оригинала.
fn coin(seed: &mut u32) -> bool {
    random(seed) >= 0.0
}

/// Здоровье машины под огнём, как в `Vehicle::InflictDamage` оригинала.
pub struct CarHealth {
    pub health: f32,
    pub durability: f32,
    pub max_durability: f32,
    piercing_coeff: f32,
}

impl CarHealth {
    fn new(spec: &vehicle::VehicleSpec) -> Self {
        CarHealth { health: spec.max_health.max(1.0), durability: spec.durability, max_durability: spec.durability, piercing_coeff: spec.piercing_coeff }
    }

    /// Попадание пули: прочность кабины и кузова срезает часть урона и сама изнашивается,
    /// остаток снимается со здоровья. Возвращает `true`, если машина погибла.
    fn inflict(&mut self, damage: f32, coeff: f32) -> bool {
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

/// Орудие: основание крутится по горизонту, ствол качается по вертикали.
struct Gun {
    /// Номера частей носителя — основания и ствола (у турели это номера расстановок уровня).
    base: usize,
    barrel: usize,
    mount: Mat4,
    barrel_at: Vec3,
    turning_speed: f32,
    /// Текущие углы: поворот основания и подъём ствола, радианы.
    alpha: f32,
    beta: f32,
    fire_at: Vec3,
    fire_dir: Vec3,
    /// Секунд между выстрелами, дальность, разброс в радианах, обойма, время перезарядки.
    interval: f32,
    range: f32,
    spread: f32,
    charge: u32,
    recharge: f32,
    bullets: bool,
    damage: f32,
    /// Сколько ждать до следующего выстрела и сколько патронов осталось в обойме.
    wait: f32,
    shells: u32,
}

impl Gun {
    fn new(g: &vehicle::GunSpec, base: usize, barrel: usize) -> Self {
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
    fn aim_at(&mut self, owner: Mat4, point: Vec3) {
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
    fn base_matrix(&self, owner: Mat4) -> Mat4 {
        owner * self.mount * Mat4::from_rotation_y(self.alpha)
    }

    fn barrel(&self, owner: Mat4) -> Mat4 {
        self.base_matrix(owner) * Mat4::from_translation(self.barrel_at) * Mat4::from_rotation_x(-self.beta)
    }

    /// Шаг орудия: темп, обойма, перезарядка. Если на этом шаге вылетает пуля — её начало и
    /// направление (ось дула с разбросом в конусе).
    fn shoot(&mut self, firing: bool, owner: Mat4, seed: &mut u32) -> Option<(Vec3, Vec3)> {
        self.wait = (self.wait - physics::STEP).max(0.0);
        if !(firing && self.bullets && self.wait <= 0.0) {
            return None;
        }
        self.shells -= 1;
        self.wait = if self.shells == 0 { self.recharge } else { self.interval };
        if self.shells == 0 {
            self.shells = self.charge;
        }
        let across = self.fire_dir.any_orthonormal_vector();
        let local = self.fire_dir + (across * random(seed) + self.fire_dir.cross(across) * random(seed)) * self.spread.tan();
        let barrel = self.barrel(owner);
        Some((barrel.transform_point3(self.fire_at), barrel.transform_vector3(local).normalize()))
    }
}

/// Что стало с частью или колесом машины.
#[derive(Clone, Copy)]
enum Fate {
    /// На своём месте на корпусе.
    Attached,
    /// Оторвалось и летит своим телом; матрица — место модели относительно этого тела.
    Flying(physics::RigidBodyHandle, Mat4),
    /// Взорвалось, его больше нет.
    Gone,
}

/// Модель части машины или колеса в рендере.
struct Piece {
    model: String,
    handle: Option<usize>,
    /// Место на корпусе (для колёс не используется — их ставит подвеска).
    local: Mat4,
    parent: Option<usize>,
    /// Полуразмеры коробки для обломка.
    half: Vec3,
    fate: Fate,
}

/// Машина в мире: тело, модели, орудия, здоровье. Игрок и чужие машины устроены одинаково.
pub struct Unit {
    pub car: physics::Car,
    parts: Vec<Piece>,
    wheels: Vec<Piece>,
    guns: Vec<Gun>,
    pub health: CarHealth,
    pub belong: i32,
    pub dead: bool,
    /// Часть, в которую пришлось последнее попадание: при гибели отлетает или взрывается она.
    last_hit_part: usize,
    /// После гибели модели надо заменить на обгоревшие — это делает `sync`.
    reskin: bool,
}

impl Unit {
    fn new(game: &Game, renderer: &mut Renderer, physics: &mut physics::Physics, spec: &vehicle::VehicleSpec, pos: Vec3, rot: Quat, belong: i32) -> Self {
        let car = physics.add_car(spec, pos, rot);
        let half_of = |i: usize| spec.hull.iter().find(|h| h.0 == i).map_or(Vec3::splat(0.3), |h| h.2);
        let parts = spec
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| Piece { model: p.model.clone(), handle: renderer.add_dynamic(game, &p.model), local: p.local, parent: p.parent, half: half_of(i), fate: Fate::Attached })
            .collect();
        let wheels = spec
            .wheels
            .iter()
            .map(|w| Piece {
                model: w.model.clone(),
                handle: renderer.add_dynamic(game, &w.model),
                local: w.mount,
                parent: None,
                half: Vec3::new(w.radius * 0.4, w.radius, w.radius),
                fate: Fate::Attached,
            })
            .collect();
        Unit {
            car,
            parts,
            wheels,
            guns: spec.guns.iter().map(|g| Gun::new(g, g.base, g.barrel)).collect(),
            health: CarHealth::new(spec),
            belong,
            dead: false,
            last_hit_part: 0,
            reskin: false,
        }
    }

    /// Попадание пули в часть `part`. Возвращает `true`, если машина от него погибла.
    fn hit(&mut self, part: usize, damage: f32, coeff: f32) -> bool {
        self.last_hit_part = part;
        !self.dead && self.health.inflict(damage, coeff)
    }

    /// Гибель от пуль (`DAMAGE_PIERCING` в оригинале): машину подбрасывает, подбитая часть — если
    /// это не шасси — с равными шансами отлетает или взрывается, каждое колесо с шансом 1/2
    /// отлетает, остальное остаётся обгоревшим остовом.
    fn die(&mut self, game: &Game, physics: &mut physics::Physics, seed: &mut u32) {
        if self.dead {
            return;
        }
        self.dead = true;
        self.reskin = true;
        let chassis = physics.car_transform(&self.car);
        let velocity = physics.car_velocity(&self.car);
        let forward = chassis.transform_vector3(Vec3::Z);
        physics.kill_car(&mut self.car, game.death.throw_coeff);

        let root = self.last_hit_part;
        if root != 0 && root < self.parts.len() {
            // Вместе с частью уходит всё, что на ней стоит (орудия на кабине).
            let group: Vec<usize> = (0..self.parts.len())
                .filter(|&i| std::iter::successors(Some(i), |&j| self.parts[j].parent).any(|j| j == root))
                .collect();
            physics.detach_part(&mut self.car, root);
            if coin(seed) {
                let at = chassis * self.parts[root].local;
                let body = physics.spawn_debris(at, self.parts[root].half, fling(velocity, forward, game.death.flow_part_velocity, seed), spin(seed), 30.0);
                for i in group {
                    let offset = at.inverse() * self.part_matrix(i, chassis);
                    self.parts[i].fate = Fate::Flying(body, offset);
                }
            } else {
                for i in group {
                    self.parts[i].fate = Fate::Gone;
                }
            }
        }
        let places = physics.wheel_transforms(&self.car);
        for (i, wheel) in self.wheels.iter_mut().enumerate() {
            if coin(seed) {
                physics.drop_wheel(&mut self.car, i);
                let body = physics.spawn_debris(places[i], wheel.half, fling(velocity, forward, game.death.flow_wheel_velocity, seed), spin(seed), 10.0);
                wheel.fate = Fate::Flying(body, Mat4::IDENTITY);
            }
        }
    }

    /// Место части на корпусе с учётом поворота орудий.
    fn part_matrix(&self, index: usize, chassis: Mat4) -> Mat4 {
        for gun in &self.guns {
            if gun.base == index {
                return gun.base_matrix(chassis);
            }
            if gun.barrel == index {
                return gun.barrel(chassis);
            }
        }
        chassis * self.parts[index].local
    }

    /// Передать рендеру положения частей и колёс.
    fn sync(&mut self, game: &Game, physics: &physics::Physics, renderer: &mut Renderer) {
        let hidden = Mat4::from_scale(Vec3::ZERO);
        if std::mem::take(&mut self.reskin) {
            // Остов: те же модели с обгоревшим скином. У кого такого скина нет — остаётся прежним.
            for piece in self.parts.iter_mut().chain(&mut self.wheels) {
                if let Some(old) = piece.handle {
                    renderer.set_dynamic(old, hidden);
                }
                piece.handle = renderer.add_dynamic_skin(game, &piece.model, WRECK_SKIN);
            }
        }
        let chassis = physics.car_transform(&self.car);
        for i in 0..self.parts.len() {
            let Some(handle) = self.parts[i].handle else { continue };
            let at = match self.parts[i].fate {
                Fate::Attached => self.part_matrix(i, chassis),
                Fate::Flying(body, offset) => physics.body_transform(body) * offset,
                Fate::Gone => hidden,
            };
            renderer.set_dynamic(handle, at);
        }
        let places = physics.wheel_transforms(&self.car);
        for (wheel, place) in self.wheels.iter().zip(places) {
            let Some(handle) = wheel.handle else { continue };
            let at = match wheel.fate {
                Fate::Attached => place,
                Fate::Flying(body, offset) => physics.body_transform(body) * offset,
                Fate::Gone => hidden,
            };
            renderer.set_dynamic(handle, at);
        }
    }
}

/// Скорость обломка: скорость машины плюс бросок вперёд-вверх со случайным разлётом.
/// В оригинале обломок получает направление машины и среднюю скорость (`_TearOffPart`);
/// точный закон разброса из `_CreateSplinterFromSgNode` ещё не перенесён.
fn fling(base: Vec3, forward: Vec3, speed: f32, seed: &mut u32) -> Vec3 {
    let side = Vec3::new(random(seed), 0.0, random(seed));
    base + (forward + side * 0.6 + Vec3::Y * (0.8 + 0.4 * random(seed))).normalize_or_zero() * speed * (1.0 + 0.3 * random(seed))
}

fn spin(seed: &mut u32) -> Vec3 {
    Vec3::new(random(seed), random(seed), random(seed)) * 4.0
}

/// Турель сцены: цель со здоровьем, которая сама высматривает врага и стреляет.
struct Turret {
    target: usize,
    gun: Gun,
    world: Mat4,
    /// Все расстановки этой турели: свои пули сквозь них проходят.
    own: Vec<usize>,
    belong: i32,
    look_radius: f32,
    /// Секунд до следующего поиска врага.
    timer: f32,
    enemy: bool,
}

/// Что уничтожено выстрелами с прошлой синхронизации — рендеру надо сменить модели.
enum Kill {
    Turret(usize),
    Breakable(usize),
}

/// Езда и бой на карте: физический мир, игрок, чужие машины, турели и камера следования.
pub struct Drive {
    pub physics: physics::Physics,
    pub player: Unit,
    /// Чужие машины из сцены: стоят на тормозе, их можно толкать и расстрелять.
    pub others: Vec<Unit>,
    turrets: Vec<Turret>,
    /// Здоровье турелей (по `Level::targets`).
    target_health: Vec<f32>,
    kills: Vec<Kill>,
    /// Точка в мире, куда смотрит камера: туда наводятся орудия.
    aim: Vec3,
    /// Гашетка нажата.
    pub firing: bool,
    /// Трассеры: от дула до попадания и сколько им ещё светиться.
    tracers: Vec<(Vec3, Vec3, f32)>,
    /// След последних положений игрока.
    trail: VecDeque<Vec3>,
    seed: u32,
    pub shots: u32,
    pub hits: u32,
    /// Счётчики уничтоженного: турели, машины, объекты.
    pub destroyed: [u32; 3],
    pub enemy_shots: u32,
    pub enemy_hits: u32,
    /// Попадания по видам: мир, турели, ломаемые объекты, машины.
    pub hit_kinds: [u32; 4],
    /// Камера следования, как в оригинале: висит на луче взгляда позади точки над машиной,
    /// углы задаёт мышь, дистанцию — колесо.
    camera_height: f32,
    camera_max_dist: f32,
    pub orbit_yaw: f32,
    pub orbit_pitch: f32,
    /// Текущая дистанция и та, к которой она идёт.
    rho: f32,
    desired: f32,
}

impl Drive {
    pub fn new(game: &Game, level: &Level, renderer: &mut Renderer, place: Option<[f32; 3]>) -> Option<Self> {
        let start = level.player.as_ref()?;
        let (start_pos, start_rot) = match place {
            Some([x, z, yaw]) => (Vec3::new(x, f32::MIN, z), Quat::from_rotation_y(yaw.to_radians())),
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
        let grounded = |pos: Vec3| Vec3::new(pos.x, pos.y.max(level.terrain.height(pos.x, pos.z) + 1.2), pos.z);
        let player = Unit::new(game, renderer, &mut physics, &spec, grounded(start_pos), start_rot, start.belong);
        let mut others = Vec::new();
        for other in &level.vehicles {
            match vehicle::build(game, &other.prototype) {
                Ok(spec) => others.push(Unit::new(game, renderer, &mut physics, &spec, grounded(other.pos), other.rot, other.belong)),
                Err(e) => eprintln!("машина {}: {e:#}", other.prototype),
            }
        }
        let turrets = level
            .targets
            .iter()
            .enumerate()
            .filter_map(|(target, t)| {
                let (g, base, barrel) = t.gun.as_ref()?;
                Some(Turret {
                    target,
                    gun: Gun::new(g, *base, *barrel),
                    world: Mat4::from_rotation_translation(t.rot, t.pos),
                    own: level.placements.iter().enumerate().filter(|(_, p)| p.owner == Some(target)).map(|(i, _)| i).collect(),
                    belong: t.belong,
                    look_radius: t.look_radius,
                    timer: 0.1,
                    enemy: false,
                })
            })
            .collect();
        println!("твёрдых тел обстановки: {solids}, чужих машин: {}", others.len());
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
            player,
            others,
            turrets,
            target_health: level.targets.iter().map(|t| t.max_health).collect(),
            kills: Vec::new(),
            aim: grounded(start_pos) + forward * 300.0,
            firing: false,
            tracers: Vec::new(),
            trail: VecDeque::new(),
            seed: 0x2545_f491,
            shots: 0,
            hits: 0,
            destroyed: [0; 3],
            enemy_shots: 0,
            enemy_hits: 0,
            hit_kinds: [0; 4],
            camera_height: spec.camera_height,
            camera_max_dist: spec.camera_max_dist,
            orbit_yaw: forward.x.atan2(forward.z).to_degrees(),
            orbit_pitch: -12.0,
            rho: distance,
            desired: distance,
        })
    }

    pub fn step(&mut self, input: physics::Input, game: &Game, level: &Level) {
        let mut parked: Vec<&mut physics::Car> = self.others.iter_mut().map(|u| &mut u.car).collect();
        self.physics.step(&mut self.player.car, input, &mut parked);
        self.tracers.retain_mut(|t| {
            t.2 -= physics::STEP;
            t.2 > 0.0
        });
        let chassis = self.physics.car_transform(&self.player.car);
        let player_at = chassis.w_axis.truncate();
        self.trail.push_back(player_at);
        if self.trail.len() > TRAIL_STEPS {
            self.trail.pop_front();
        }

        // Орудия игрока: доворот к прицелу и огонь по гашетке.
        for i in 0..self.player.guns.len() {
            let alive = !self.player.dead;
            let gun = &mut self.player.guns[i];
            if alive {
                gun.aim_at(chassis, self.aim);
            }
            let Some((from, dir)) = gun.shoot(self.firing && alive, chassis, &mut self.seed) else { continue };
            let (range, damage) = (gun.range, gun.damage);
            let hit = self.physics.bullet_ray(Some(&self.player.car), &[], from, dir, range);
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
                        if *health > 0.0 && game.tolerance(self.player.belong, level.targets[target].belong) < game::ALLY {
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
                    let belong = self.player.belong;
                    let struck = self.others.iter_mut().find_map(|u| Some((u.car.part_of(collider)?, u)));
                    if let Some((part, unit)) = struck {
                        if game.tolerance(belong, unit.belong) < game::ALLY && unit.hit(part, damage, 1.0) {
                            unit.die(game, &mut self.physics, &mut self.seed);
                            self.destroyed[1] += 1;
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
                turret.timer = 1.25 + random(&mut self.seed) * 0.25;
                let near = player_at.distance(turret.world.w_axis.truncate()) <= turret.look_radius;
                turret.enemy = near && !self.player.dead && game.tolerance(self.player.belong, turret.belong) <= game::ENEMY;
            }
            let mut fire = false;
            if turret.enemy {
                let muzzle = turret.gun.barrel(turret.world).transform_point3(turret.gun.fire_at);
                let to = seen_at - muzzle;
                let distance = to.length();
                // Точка достижима: в пределах дальности, и на пути ничего, кроме самой цели.
                let clear = match self.physics.bullet_ray(None, &turret.own, muzzle, to / distance.max(0.001), distance) {
                    None => true,
                    Some((_, physics::Hit::Car(c))) => self.player.car.part_of(c).is_some(),
                    Some(_) => false,
                };
                if distance <= turret.gun.range && clear {
                    turret.gun.aim_at(turret.world, seen_at);
                    fire = true;
                }
            }
            let Some((from, dir)) = turret.gun.shoot(fire, turret.world, &mut self.seed) else { continue };
            let (range, damage) = (turret.gun.range, turret.gun.damage);
            let hit = self.physics.bullet_ray(None, &turret.own, from, dir, range);
            self.tracers.push((from, from + dir * hit.map_or(range, |h| h.0), TRACER_LIFE));
            self.enemy_shots += 1;
            let Some((_, physics::Hit::Car(collider))) = hit else { continue };
            let Some(part) = self.player.car.part_of(collider) else { continue };
            if self.player.dead {
                continue;
            }
            self.enemy_hits += 1;
            // По игроку оружие врагов бьёт с коэффициентом сложности.
            if self.player.hit(part, damage, game.difficulty.enemy_weapon_coeff) {
                self.player.die(game, &mut self.physics, &mut self.seed);
                println!("машина игрока уничтожена");
            }
        }
    }

    /// Передать рендеру всё, что сдвинулось или сменило вид.
    pub fn sync(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        // У убитой турели пропадает орудие, а дот сменяется обломками (`DestroyedModel`);
        // разрушаемый объект — своими обломками.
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
            };
            if let Some((model, at)) = wreck {
                if let Some(handle) = renderer.add_dynamic(game, model) {
                    renderer.set_dynamic(handle, at);
                }
            }
        }
        self.player.sync(game, &self.physics, renderer);
        for unit in &mut self.others {
            unit.sync(game, &self.physics, renderer);
        }
        renderer.set_tracers(self.tracers.iter().map(|t| (t.0, t.1)));
        for turret in self.turrets.iter().filter(|t| self.target_health[t.target] > 0.0) {
            renderer.set_placement(turret.gun.base, turret.gun.base_matrix(turret.world));
            renderer.set_placement(turret.gun.barrel, turret.gun.barrel(turret.world));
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
        let car = self.physics.car_transform(&self.player.car).w_axis.truncate();
        let target = car + Vec3::Y * self.camera_height;
        let step = CAMERA_DISTANCE_SPEED * dt;
        self.rho += (self.desired - self.rho).clamp(-step, step);
        let back = -render::look_dir(self.orbit_yaw, self.orbit_pitch);
        let clear = match self.physics.ray_distance(&self.player.car, target, back, self.rho + CAMERA_RADIUS) {
            Some(hit) => (hit - CAMERA_RADIUS).max(0.5),
            None => self.rho,
        };
        let mut pos = target + back * clear;
        let water = level.water.level_at(pos.x, pos.z);
        if water > 0.0 {
            pos.y = pos.y.max(water + CAMERA_RADIUS + 0.1);
        }
        // Прицел — то, во что упирается луч взгляда камеры; в небе — точка вдалеке.
        let reach = self.physics.ray_distance(&self.player.car, target, -back, AIM_REACH).unwrap_or(AIM_REACH);
        self.aim = target - back * reach;
        (pos, target)
    }
}
