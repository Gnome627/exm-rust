//! Езда и бой: машина игрока, чужие машины, турели, выстрелы и урон.
//!
//! Правила взяты из оригинала (retruxxextra): наведение и стрельба — `guns/gun.cpp` и его
//! наследники, попадание снаряда — `DynamicScene::ProcessShellAndBody`, урон —
//! `Vehicle::InflictDamage` и `StaticAutoGun::InflictDamage`, взрывная волна — `blastwave.cpp`,
//! удары — `colliders/vehiclecolliders.cpp`, гибель машины — `Vehicle::_EvaluateToDead`,
//! поведение турелей — `StaticAutoGun::Update`, камера следования — `view32.cpp`.

use crate::game::{self, Blast, Game};
use crate::level::Level;
use crate::render::{self, Renderer};
use crate::vehicle::{self, GunKind, GunSpec, Role, BLAST, ENERGY, PIERCING, WATER};
use crate::physics;
use crate::script::Script;
use crate::world::{self, Command, Kind};
use std::collections::HashSet;
use glam::{Mat3, Mat4, Quat, Vec3};
use std::collections::{HashMap, VecDeque};
use std::f32::consts::{PI, TAU};

/// Дальность луча прицела.
const AIM_REACH: f32 = 600.0;
/// Сколько секунд виден трассер.
const TRACER_LIFE: f32 = 0.06;
/// Сколько шагов хранится след машины игрока: по нему враги целятся с запаздыванием.
const TRAIL_STEPS: usize = 120;
/// Скин обгоревшего остова (`SetSkin(8)` при гибели машины).
const WRECK_SKIN: usize = 8;
/// Обломки и отлетевшие колёса исчезают через минуту (`SetDeadTimer(60000)`).
const DEBRIS_LIFE: f32 = 60.0;
/// Ящик из убитой машины лежит две минуты (`LifeTime` прототипа `vanishingChest`).
const CHEST_PROTOTYPE: &str = "vanishingChest";
/// Ракета, у которой кончилось топливо, падает не дольше этого (`SetDeadTimer(100000)`).
const SHELL_LIFE: f32 = 100.0;
/// Захват цели ракетами срывается, когда цель уходит от прицела дальше этого угла. В оригинале
/// это область экрана `UnlockRegion` (422 из 1024 точек) — здесь её угловой размер.
const UNLOCK_ANGLE: f32 = 0.6;
const GRAVITY: f32 = 9.81;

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

/// Случайное число в [0, 1).
fn uniform(seed: &mut u32) -> f32 {
    random(seed) * 0.5 + 0.5
}

/// Орёл или решка — `2 * rand() / 0x8000 == 1` оригинала.
fn coin(seed: &mut u32) -> bool {
    random(seed) >= 0.0
}

/// Случайное направление не дальше `max_angle` от оси (`GetRandomDeviatedVector`): угол
/// отклонения и поворот вокруг оси равномерны.
fn deviate(axis: Vec3, max_angle: f32, seed: &mut u32) -> Vec3 {
    let (angle, roll) = (uniform(seed) * max_angle, uniform(seed) * TAU);
    let across = axis.any_orthonormal_vector();
    let side = across * roll.cos() + axis.cross(across) * roll.sin();
    (axis * angle.cos() + side * angle.sin()).normalize_or(axis)
}

/// Кто стреляет или в кого попали.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Who {
    Player,
    /// Чужая машина: номер в `Drive::others`.
    Other(usize),
    /// Турель: номер в `Level::targets`.
    Turret(usize),
}

/// Чем нанесён урон: от этого зависит коэффициент (`Vehicle::InflictDamage`).
#[derive(Clone, Copy, PartialEq)]
enum Agent {
    Shell,
    Wave,
    Ram,
    World,
}

/// Орудие на носителе: основание крутится по горизонту, ствол качается по вертикали.
struct Gun {
    spec: GunSpec,
    /// Номера частей носителя — основания и ствола (у турели это номера расстановок уровня).
    base: usize,
    barrel: usize,
    /// Текущие углы: поворот основания и подъём ствола, радианы.
    alpha: f32,
    beta: f32,
    /// Цель лежит в секторе орудия (`CanLookAtTarget`).
    reachable: bool,
    /// Секунд с прошлого выстрела, патронов в обойме, запас, идёт ли перезарядка и сколько уже.
    since_shot: f32,
    shells: u32,
    pool: Option<u32>,
    charging: Option<f32>,
    /// Из какого дула следующий выстрел; счётчик пуль до трассера; сколько ракет залпа осталось.
    muzzle: usize,
    tracer: u32,
    volley: u32,
}

impl Gun {
    fn new(g: &GunSpec, base: usize, barrel: usize) -> Self {
        Gun { spec: g.clone(), base, barrel, alpha: 0.0, beta: 0.0, reachable: true, since_shot: 1e6, shells: g.charge_size, pool: g.pool, charging: None, muzzle: 0, tracer: 0, volley: 0 }
    }

    /// Довернуть орудие к точке мира со своей скоростью; `owner` — положение носителя
    /// (`Gun::_GetOffsetAngles`). Миномёт целится по навесной траектории.
    fn aim_at(&mut self, owner: Mat4, point: Vec3) {
        let g = &self.spec;
        let (left, right, low, high) = (g.left_stop, g.right_stop, g.low_stop, g.high_stop);
        let mut point = point;
        if g.kind == GunKind::Mortar && g.initial_velocity > 0.0 {
            let from = self.barrel(owner).w_axis.truncate();
            let dir = mortar_direction(self.fire_dir(owner), from, point, g.initial_velocity, low, high);
            point = from + dir * 1000.0;
        }
        let to = ((owner * g.mount).inverse().transform_point3(point) - g.barrel_at).normalize_or(Vec3::Z);
        let rate = g.turning_speed * physics::STEP;
        let wished_alpha = to.x.atan2(to.z);
        let wished_beta = to.y.clamp(-1.0, 1.0).asin();
        let full_circle = right - left > 6.283_184_5;
        self.reachable = (full_circle || (left..=right).contains(&wished_alpha)) && (low..=high).contains(&wished_beta);
        if full_circle {
            // Кратчайшей дугой.
            let turn = (wished_alpha - self.alpha + PI).rem_euclid(TAU) - PI;
            self.alpha += turn.clamp(-rate, rate);
        } else {
            let alpha = wished_alpha.clamp(left, right);
            self.alpha = (self.alpha + (alpha - self.alpha).clamp(-rate, rate)).clamp(left, right);
        }
        let beta = wished_beta.clamp(low, high);
        self.beta = (self.beta + (beta - self.beta).clamp(-rate, rate)).clamp(low, high);
    }

    /// Положение основания и ствола в мире.
    fn base_matrix(&self, owner: Mat4) -> Mat4 {
        owner * self.spec.mount * Mat4::from_rotation_y(self.alpha)
    }

    fn barrel(&self, owner: Mat4) -> Mat4 {
        self.base_matrix(owner) * Mat4::from_translation(self.spec.barrel_at) * Mat4::from_rotation_x(-self.beta)
    }

    /// Дуло следующего выстрела в мире: точка и направление.
    fn fire_point(&self, owner: Mat4) -> Vec3 {
        self.barrel(owner).transform_point3(self.spec.muzzles[self.muzzle].0)
    }

    fn fire_dir(&self, owner: Mat4) -> Vec3 {
        self.barrel(owner).transform_vector3(self.spec.muzzles[self.muzzle].1).normalize_or(Vec3::Z)
    }

    /// Направление отдачи (`Gun::DoRecoil`). Оригинал берёт не направление выстрела, а ось
    /// поворота кватерниона дула (`ToAxisAngle`): у орудия, повёрнутого по курсу, она почти
    /// вертикальна, и отдача давит вниз, а не назад. Повторено как есть — от этого зависит, как
    /// стрельба качает машину.
    fn recoil_axis(&self, owner: Mat4) -> Vec3 {
        let barrel = Quat::from_mat4(&self.barrel(owner)).normalize();
        let muzzle = Quat::from_rotation_arc(Vec3::Z, self.spec.muzzles[self.muzzle].1.normalize_or(Vec3::Z));
        let q = quat_from_matrix(Mat3::from_quat(barrel * muzzle));
        let axis = Vec3::new(q[0], q[1], q[2]);
        if axis.length_squared() <= 0.0 { Vec3::X } else { axis.normalize() }
    }

    /// Течение времени: темп и перезарядка (`Gun::Update`).
    fn step(&mut self) {
        self.since_shot += physics::STEP;
        let Some(time) = self.charging.as_mut() else { return };
        *time += physics::STEP;
        if *time > self.spec.recharging_time {
            match self.pool.as_mut() {
                Some(pool) => {
                    let n = (self.spec.charge_size - self.shells).min(*pool);
                    *pool -= n;
                    self.shells += n;
                }
                None => self.shells = self.spec.charge_size,
            }
            self.charging = None;
        }
    }

    /// Можно ли стрелять (`Gun::CanFire`); `durable` — прочность орудия не на нуле.
    fn can_fire(&self, durable: bool) -> bool {
        self.charging.is_none() && self.shells > 0 && (self.spec.ignore_stops || self.reachable) && durable
    }

    /// Выстрел, если подошёл темп (`Gun::_DoFire`): расход обоймы и переход к следующему дулу.
    /// Возвращает дуло, из которого вылетает снаряд: точку и направление.
    fn fire(&mut self, owner: Mat4) -> Option<(Vec3, Vec3)> {
        if 60.0 / self.spec.firing_rate > self.since_shot {
            return None;
        }
        let shot = (self.fire_point(owner), self.fire_dir(owner));
        self.shells -= 1;
        if self.shells == 0 {
            if !self.spec.with_charging {
                self.shells = self.spec.charge_size;
            } else if self.pool.is_none_or(|p| p > 0) {
                self.charging = Some(0.0);
            }
        }
        self.since_shot = 0.0;
        self.muzzle = (self.muzzle + 1) % self.spec.muzzles.len();
        Some(shot)
    }
}

/// Кватернион (x, y, z, w) из матрицы поворота так, как его считает `Quaternion::FromMatrix`
/// оригинала: знак результата зависит от ветки, и от него — направление отдачи.
fn quat_from_matrix(m: Mat3) -> [f32; 4] {
    // Элемент `_rc` оригинала: строка r — r-я ось базиса.
    let e = |r: usize, c: usize| m.col(r)[c];
    let trace = e(0, 0) + e(1, 1) + e(2, 2);
    let mut q = [0.0f32; 4];
    if trace <= 0.0 {
        let mut i = if e(1, 1) > e(0, 0) { 1 } else { 0 };
        if e(2, 2) > e(i, i) {
            i = 2;
        }
        let next = [1, 2, 0];
        let (j, k) = (next[i], next[next[i]]);
        let s = (e(i, i) - (e(k, k) + e(j, j)) + 1.0).sqrt();
        q[i] = s * 0.5;
        q[3] = (e(j, k) - e(k, j)) * (0.5 / s);
        q[j] = (e(j, i) + e(i, j)) * (0.5 / s);
        q[k] = (e(k, i) + e(i, k)) * (0.5 / s);
    } else {
        let s = (trace + 1.0).sqrt();
        q[3] = s * 0.5;
        q[0] = (e(1, 2) - e(2, 1)) * (0.5 / s);
        q[1] = (e(2, 0) - e(0, 2)) * (0.5 / s);
        q[2] = (e(0, 1) - e(1, 0)) * (0.5 / s);
    }
    q
}

/// Куда смотреть миномёту, чтобы мина со скоростью `speed` упала в `to`
/// (`Mortar::GetMortarDirection`): из настильной и навесной траекторий берётся более пологая,
/// до которой ствол достаёт; без решения орудие остаётся как было.
fn mortar_direction(current: Vec3, from: Vec3, to: Vec3, speed: f32, low: f32, high: f32) -> Vec3 {
    let d = to - from;
    let flat = d.x.hypot(d.z);
    let phi = d.x.atan2(d.z);
    let b = d.y * GRAVITY - speed * speed;
    let disc = b * b - d.length_squared() * GRAVITY * GRAVITY;
    if disc < 0.0 {
        return current;
    }
    let dir = |theta: f32| Vec3::new(phi.sin() * theta.cos(), theta.sin(), phi.cos() * theta.cos());
    let miss = |theta: f32, time: f32| {
        let v = dir(theta) * speed;
        (Vec3::new(v.x * time, (v.y - time * GRAVITY * 0.5) * time, v.z * time) - d).length()
    };
    let solve = |time_sq: f32| {
        let time = (time_sq >= 0.0).then(|| time_sq.sqrt())?;
        let cos = flat / (speed * time);
        let mut theta = (cos.abs() <= 1.0).then(|| cos.acos())?;
        if miss(theta, time) > 3.0 {
            theta = -theta;
        }
        (miss(theta, time) <= 5.0).then_some(theta)
    };
    let k = 2.0 / (GRAVITY * GRAVITY);
    let mut angles: Vec<f32> = [solve((disc.sqrt() - b) * k), solve((-b - disc.sqrt()) * k)].into_iter().flatten().collect();
    angles.sort_by(f32::total_cmp);
    match angles.iter().find(|a| (low..=high).contains(*a)).or(angles.first()) {
        Some(theta) => dir(*theta),
        None => current,
    }
}

/// Что стало с частью или колесом машины.
#[derive(Clone, Copy)]
enum Fate {
    /// На своём месте на корпусе.
    Attached,
    /// Оторвалось и летит своим телом; матрица — место модели относительно этого тела, число —
    /// сколько секунд обломку осталось.
    Flying(physics::RigidBodyHandle, Mat4, f32),
    /// Взорвалось, его больше нет.
    Gone,
}

/// Модель части машины или колеса в рендере.
struct Piece {
    model: String,
    prototype: String,
    handle: Option<usize>,
    /// Место на корпусе (для колёс не используется — их ставит подвеска).
    local: Mat4,
    parent: Option<usize>,
    role: Role,
    /// Прочность части сейчас и наибольшая; коэффициенты против видов урона.
    durability: f32,
    max_durability: f32,
    coeffs: [f32; 4],
    mass: f32,
    droppable: bool,
    /// Полуразмеры коробки для обломка.
    half: Vec3,
    fate: Fate,
}

impl Piece {
    fn attached(&self) -> bool {
        matches!(self.fate, Fate::Attached)
    }
}

/// Машина в мире: тело, модели, орудия, здоровье. Игрок и чужие машины устроены одинаково.
pub struct Unit {
    /// Прототип машины.
    pub prototype: String,
    pub car: physics::Car,
    parts: Vec<Piece>,
    wheels: Vec<Piece>,
    guns: Vec<Gun>,
    /// Здоровье машины — `MaxHealth` шасси.
    pub health: f32,
    pub max_health: f32,
    pub belong: i32,
    pub dead: bool,
    /// Часть, в которую пришлось последнее попадание, и вид урона: от них зависит, как машина гибнет.
    last_hit_part: usize,
    last_damage: usize,
    /// После гибели модели надо заменить на обгоревшие — это делает `sync`.
    reskin: bool,
    /// Секунд после гибели и после того, как от остова в последний раз что-то отгорело; сколько
    /// частей уже отгорело (гибель от энергии).
    since_death: f32,
    since_blow: f32,
    blown: usize,
    /// Остова нет: машину разнесло взрывом.
    gone: bool,
    /// Водитель ИИ: разворот, застревание.
    pilot: Pilot,
    /// Габариты корпуса; взрывная волна при гибели; число настоящих частей (без стволов и подвески).
    size: Vec3,
    blast: Option<Blast>,
    real_parts: usize,
}

impl Unit {
    fn new(game: &Game, renderer: &mut Renderer, physics: &mut physics::Physics, spec: &vehicle::VehicleSpec, pos: Vec3, rot: Quat, belong: i32) -> Self {
        let car = physics.add_car(spec, pos, rot);
        let half_of = |i: usize| spec.hull.iter().find(|h| h.0 == i).map_or(Vec3::splat(0.3), |h| h.2);
        let piece = |model: &str, handle, local, half| Piece {
            model: model.to_string(),
            prototype: String::new(),
            handle,
            local,
            parent: None,
            role: Role::Detail,
            durability: 0.0,
            max_durability: 0.0,
            coeffs: [0.0; 4],
            mass: 10.0,
            droppable: false,
            half,
            fate: Fate::Attached,
        };
        let parts: Vec<Piece> = spec
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| Piece {
                prototype: p.prototype.clone(),
                parent: p.parent,
                role: p.role,
                durability: p.durability,
                max_durability: p.durability,
                coeffs: p.coeffs,
                mass: p.mass.max(1.0),
                droppable: p.droppable,
                ..piece(&p.model, renderer.add_dynamic(game, &p.model), p.local, half_of(i))
            })
            .collect();
        let wheels = spec.wheels.iter().map(|w| piece(&w.model, renderer.add_dynamic(game, &w.model), w.mount, Vec3::new(w.radius * 0.4, w.radius, w.radius))).collect();
        Unit {
            car,
            real_parts: parts.iter().filter(|p| p.role != Role::Detail).count().max(1),
            parts,
            wheels,
            guns: spec.guns.iter().map(|g| Gun::new(g, g.base, g.barrel)).collect(),
            health: spec.max_health.max(1.0),
            max_health: spec.max_health.max(1.0),
            belong,
            dead: false,
            last_hit_part: 0,
            last_damage: PIERCING,
            reskin: false,
            since_death: 0.0,
            since_blow: 0.0,
            blown: 0,
            gone: false,
            prototype: spec.prototype.clone(),
            pilot: Pilot::default(),
            size: spec.size(),
            blast: spec.blast,
        }
    }

    /// Прочность кабины и кузова вместе: сейчас и наибольшая (`GetFullDurability`).
    pub fn durability(&self) -> (f32, f32) {
        let armor = self.parts.iter().filter(|p| p.attached() && matches!(p.role, Role::Cabin | Role::Basket));
        armor.fold((0.0, 0.0), |(now, max), p| (now + p.durability, max + p.max_durability))
    }

    /// Урон `raw` вида `kind` в часть `part` (`Vehicle::InflictDamage`): прочность кабины и кузова
    /// срезает его долю, остаток снимается со здоровья, а прочность задетой части изнашивается.
    /// Возвращает `true`, если машина от этого погибла.
    fn inflict(&mut self, part: usize, raw: f32, kind: usize, coeff: f32) -> bool {
        if self.dead || raw < 0.01 {
            return false;
        }
        let (now, max) = self.durability();
        let special: f32 = self.parts.iter().filter(|p| p.attached() && matches!(p.role, Role::Cabin | Role::Basket)).map(|p| p.coeffs[kind]).sum();
        let soak = if now > 0.0001 { ((max + now) * 0.05 + special) * 0.01 } else { 0.0 };
        let dealt = (1.0 - soak) * coeff * raw;
        if dealt < 0.01 {
            return false;
        }
        // Ствол и подвеска — детали своей части.
        let mut part = if part < self.parts.len() { part } else { 0 };
        while self.parts[part].role == Role::Detail {
            part = self.parts[part].parent.unwrap_or(0);
            if part == 0 {
                break;
            }
        }
        self.last_hit_part = part;
        self.last_damage = kind;
        let piece = &mut self.parts[part];
        piece.durability = (piece.durability - (100.0 - special) * dealt * 0.0005).max(0.0);
        self.health -= dealt;
        self.health <= 0.0
    }

    /// Гибель (`Vehicle::_EvaluateToDead`). От пуль: машину подбрасывает, подбитая часть — если
    /// это не шасси — отлетает или взрывается, каждое колесо с шансом 1/2 отлетает, остальное —
    /// обгоревший остов. От взрыва: подбитая часть взрывается, остальные и все колёса
    /// разлетаются, остова нет. От энергии: подбрасывает и сгорает целиком, потом от остова
    /// отгорают части (`dead_step`). От воды — просто остов.
    fn die(&mut self, game: &Game, physics: &mut physics::Physics, seed: &mut u32) {
        if self.dead {
            return;
        }
        self.dead = true;
        self.reskin = true;
        let chassis = physics.car_transform(&self.car);
        let death = &game.death;
        match self.last_damage {
            BLAST => {
                for i in 0..self.parts.len() {
                    if self.parts[i].role == Role::Detail || !self.parts[i].attached() {
                        continue;
                    }
                    if i == self.last_hit_part {
                        self.shed(physics, i, None, chassis, seed);
                    } else {
                        self.shed(physics, i, Some(death.flow_part_velocity), chassis, seed);
                    }
                }
                for i in 0..self.wheels.len() {
                    self.shed_wheel(physics, i, Some(death.flow_wheel_velocity), chassis, seed);
                }
                physics.vanish_car(&mut self.car);
                self.gone = true;
            }
            PIERCING => {
                physics.kill_car(&mut self.car, death.throw_coeff);
                let root = self.last_hit_part;
                if root != 0 && self.parts[root].attached() {
                    self.shed(physics, root, coin(seed).then_some(death.flow_part_velocity), chassis, seed);
                }
                for i in 0..self.wheels.len() {
                    if coin(seed) {
                        self.shed_wheel(physics, i, Some(death.flow_wheel_velocity), chassis, seed);
                    }
                }
                self.shed_orphans(physics, death.flow_wheel_velocity, chassis, seed);
            }
            ENERGY => physics.kill_car(&mut self.car, death.throw_coeff),
            _ => physics.kill_car(&mut self.car, 0.0),
        }
    }

    /// Остов после гибели: обломки доживают свой срок, а сгоревшая от энергии машина раз в
    /// `EnergyBlowDeltaTime` теряет части и колёса, пока не останется 40% (`_DeadActions`).
    fn dead_step(&mut self, game: &Game, physics: &mut physics::Physics, seed: &mut u32) {
        for piece in self.parts.iter_mut().chain(&mut self.wheels) {
            if let Fate::Flying(body, _, life) = &mut piece.fate {
                *life -= physics::STEP;
                if *life <= 0.0 {
                    physics.remove_body(*body);
                    piece.fate = Fate::Gone;
                }
            }
        }
        // У нескольких моделей одного обломка тело общее: убираем его один раз.
        if !self.dead || self.gone {
            return;
        }
        self.since_death += physics::STEP;
        self.since_blow += physics::STEP;
        let death = &game.death;
        let total = self.real_parts + self.wheels.len();
        if self.last_damage != ENERGY || self.since_death < death.energy_blow_delta * 2.0 || self.since_blow < death.energy_blow_delta || self.blown as f32 > total as f32 * 0.6 {
            return;
        }
        let chassis = physics.car_transform(&self.car);
        let part_chance = 1.0 / (death.energy_part_chance * self.real_parts as f32).max(1.0);
        for i in 1..self.parts.len() {
            if self.parts[i].role != Role::Detail && self.parts[i].attached() && uniform(seed) < part_chance {
                self.shed(physics, i, None, chassis, seed);
                self.blown += 1;
                self.since_blow = 0.0;
            }
        }
        let wheel_chance = 1.0 / (death.energy_wheel_chance * self.wheels.len() as f32).max(1.0);
        for i in 0..self.wheels.len() {
            if self.wheels[i].attached() && uniform(seed) < wheel_chance {
                self.shed_wheel(physics, i, None, chassis, seed);
                self.blown += 1;
                self.since_blow = 0.0;
            }
        }
        self.shed_orphans(physics, death.flow_wheel_velocity, chassis, seed);
    }

    /// Часть `root` вместе со своими деталями (ствол, подвеска) покидает машину: со скоростью
    /// `speed` отлетает обломком (`Flow`), без неё — взрывается и исчезает (`Blow`).
    fn shed(&mut self, physics: &mut physics::Physics, root: usize, speed: Option<f32>, chassis: Mat4, seed: &mut u32) {
        let group: Vec<usize> = (0..self.parts.len())
            .filter(|&i| i == root || (self.parts[i].role == Role::Detail && self.parts[i].attached() && std::iter::successors(Some(i), |&j| self.parts[j].parent.filter(|_| self.parts[j].role == Role::Detail)).any(|j| j == root)))
            .collect();
        physics.detach_part(&mut self.car, root);
        let Some(speed) = speed else {
            for i in group {
                self.parts[i].fate = Fate::Gone;
            }
            return;
        };
        // Закон разлёта — `_CreateSplinterFromSgNode`: от центра машины (а если часть в центре —
        // вверх) с отклонением до радиана, скорость от половины до полутора средних; обломок
        // кувыркается вокруг оси, поперечной полёту и ходу машины, 2–6 рад/с.
        let at = self.part_matrix(root, chassis);
        let away = at.w_axis.truncate() - chassis.w_axis.truncate();
        let fly = deviate(if away.length() < 0.0001 { Vec3::Y } else { away.normalize() }, 1.0, seed);
        let velocity = fly * speed * (0.5 + uniform(seed));
        let forward = chassis.transform_vector3(Vec3::Z);
        let heading = if forward.dot(fly) < 0.0 { -forward } else { forward };
        let spin = fly.cross(heading).normalize_or(Vec3::X) * (2.0 + uniform(seed) * 4.0);
        let body = physics.spawn_debris(at, self.parts[root].half, velocity, spin, self.parts[root].mass);
        for i in group {
            let offset = at.inverse() * self.part_matrix(i, chassis);
            self.parts[i].fate = Fate::Flying(body, offset, DEBRIS_LIFE);
        }
    }

    /// Колесо отлетает (`Vehicle::Flow`: от центра машины, приподнятого на её высоту) или
    /// взрывается (`Vehicle::Blow`).
    fn shed_wheel(&mut self, physics: &mut physics::Physics, index: usize, speed: Option<f32>, chassis: Mat4, seed: &mut u32) {
        if !self.wheels[index].attached() {
            return;
        }
        let place = physics.wheel_transforms(&self.car)[index];
        physics.drop_wheel(&mut self.car, index);
        let Some(speed) = speed else {
            self.wheels[index].fate = Fate::Gone;
            return;
        };
        let away = place.w_axis.truncate() - chassis.w_axis.truncate() + Vec3::Y * self.size.y;
        let velocity = deviate(away.normalize_or(Vec3::Y), 1.0, seed) * speed * (0.5 + uniform(seed));
        let body = physics.spawn_debris(place, self.wheels[index].half, velocity, Vec3::ZERO, 10.0);
        self.wheels[index].fate = Fate::Flying(body, Mat4::IDENTITY, DEBRIS_LIFE);
    }

    /// Части, которым больше не на чем стоять (орудия оторванной кабины), отлетают следом
    /// (`FlowUnattachableParts`).
    fn shed_orphans(&mut self, physics: &mut physics::Physics, speed: f32, chassis: Mat4, seed: &mut u32) {
        for i in 1..self.parts.len() {
            let orphan = self.parts[i].role != Role::Detail && self.parts[i].attached() && std::iter::successors(self.parts[i].parent, |&j| self.parts[j].parent).any(|j| !self.parts[j].attached());
            if orphan {
                self.shed(physics, i, Some(speed), chassis, seed);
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
                Fate::Flying(body, offset, _) => physics.body_transform(body) * offset,
                Fate::Gone => hidden,
            };
            renderer.set_dynamic(handle, at);
        }
        let places = physics.wheel_transforms(&self.car);
        for (wheel, place) in self.wheels.iter().zip(places) {
            let Some(handle) = wheel.handle else { continue };
            let at = match wheel.fate {
                Fate::Attached => place,
                Fate::Flying(body, offset, _) => physics.body_transform(body) * offset,
                Fate::Gone => hidden,
            };
            renderer.set_dynamic(handle, at);
        }
    }
}

/// Водитель ИИ (`Vehicle::_DriveBySteeringForce` и проверка застревания в `_CalcSteeringForce`).
#[derive(Default)]
struct Pilot {
    /// Разворот назад: 0 — ещё не решено, 1 — не нужен, 2 — разгон задом, 3 — торможение.
    turning_back: u8,
    previous_force: Vec3,
    stuck_timer: f32,
    stuck_pos: Vec3,
    was_stuck: bool,
}

/// Угол от носа машины на точку, справа — плюс (`Vehicle::_GetAngleTo`).
fn angle_to(place: Mat4, point: Vec3) -> f32 {
    let to = point - place.w_axis.truncate();
    if to.length() < 0.01 {
        return 0.0;
    }
    let local = place.inverse().transform_vector3(to.normalize());
    let angle = local.z.clamp(-0.999_999, 0.999_999).acos();
    if local.x < 0.0 { -angle } else { angle }
}

impl Pilot {
    /// Газ и руль к силе руления (длина — не больше 1).
    fn drive(&mut self, place: Mat4, velocity: Vec3, force: Vec3) -> physics::Input {
        let forward_moving = place.transform_vector3(Vec3::Z).dot(velocity) > 0.0;
        let angle = angle_to(place, place.w_axis.truncate() + force);
        let mut steer = angle;
        let mut throttle = angle.abs();
        // Разворот: если цель сзади, машина сдаёт назад с вывернутым рулём.
        if throttle < 2.513_274 && forward_moving && velocity.length() > 8.333_334 {
            self.turning_back = 1;
        } else {
            match self.turning_back {
                0 => self.turning_back = if throttle >= std::f32::consts::FRAC_PI_2 { 2 } else { 1 },
                2 if throttle < 0.942_477_9 => self.turning_back = 3,
                3 if velocity.length_squared() < 1.0 => self.turning_back = 1,
                1 if throttle > 1.884_955_8 => self.turning_back = 2,
                _ => {}
            }
        }
        if self.turning_back == 1 {
            if throttle > 0.523_598_8 {
                steer = steer.signum() * 0.523_598_8;
            }
            steer *= 1.909_859_3;
            throttle = force.length() * (4.0 - steer.abs() * 2.7) * 0.25;
        } else if self.turning_back == 2 {
            steer = -(if steer >= 0.0 { 1.0 } else { -1.0 });
            throttle = -1.0;
        } else {
            steer = 0.0;
            throttle = 0.0;
        }
        // Застряв, машина рулит и едет наоборот.
        let flip = if self.was_stuck { -1.0 } else { 1.0 };
        physics::Input { throttle: force.length().clamp(0.0, 1.0) * flip * throttle, steer: steer.clamp(-1.0, 1.0) * flip, handbrake: false }
    }

    /// Проверка застревания: за секунду ровного руления сдвинулась меньше чем на 0,3 м — 2 секунды
    /// ехать наоборот.
    fn check_stuck(&mut self, force: Vec3, pos: Vec3) {
        self.stuck_timer -= physics::STEP;
        if !self.was_stuck && force.dot(self.previous_force) < 0.0 {
            self.stuck_timer = 1.0;
        }
        self.previous_force = force;
        if self.stuck_timer < 0.0 {
            if self.was_stuck {
                self.was_stuck = false;
                self.stuck_timer = 1.0;
            } else if pos.distance_squared(self.stuck_pos) < 0.1 {
                self.was_stuck = true;
                self.stuck_timer = 2.0;
            } else {
                self.stuck_pos = pos;
                self.stuck_timer = 1.0;
            }
        }
    }
}

/// Сила к точке пути (`_CalcSteeringForceToPathPoint`): единичная по земле, ноль — пока машина
/// внутри круга торможения перед крутым поворотом в этой точке.
fn force_to_point(pos: Vec3, speed: f32, point: Vec3, next: Vec3) -> Vec3 {
    let next_angle = turn_angle(pos, point, next);
    let to = Vec3::new(point.x - pos.x, 0.0, point.z - pos.z);
    let braking = next_angle.abs() * speed * speed * 0.025_484_2;
    let scale = if next_angle.abs() <= 0.157_079_64 || braking <= to.length() { 1.0 } else { 0.0 };
    to.normalize_or_zero() * scale
}

/// Угол поворота пути в точке (`GetAngleBetween`): совпадающие точки — разворот (π).
fn turn_angle(pos: Vec3, point: Vec3, next: Vec3) -> f32 {
    if point.distance(next) < 0.01 {
        return std::f32::consts::PI;
    }
    let a = Vec3::new(point.x - pos.x, 0.0, point.z - pos.z).normalize_or_zero();
    let b = Vec3::new(next.x - point.x, 0.0, next.z - point.z).normalize_or_zero();
    a.dot(b).clamp(-1.0, 1.0).acos()
}

/// Точка пройдена (`_bPassedPathPoint`): машина в круге проверки и за линией поперёк пути.
fn passed_point(pos: Vec3, size: Vec3, point: Vec3, next: Vec3, precisely: bool) -> bool {
    let angle = turn_angle(pos, point, next).abs().min(2.513_274);
    let mut radius = ((2.2 - angle * 0.795_774_7) * size.x).max(size.length() * 0.5);
    if !precisely {
        radius *= 3.0;
    }
    let normal = Vec3::new(next.x - point.x, 0.0, next.z - point.z).normalize_or_zero();
    let origin = point - normal * size.x * 0.2;
    Vec3::new(point.x - pos.x, 0.0, point.z - pos.z).length() < radius && pos.x * normal.x + pos.z * normal.z > origin.x * normal.x + origin.z * normal.z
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
    /// Сейчас по врагу есть прямой выстрел.
    firing: bool,
}

/// Что исчезло из мира с прошлой синхронизации — рендеру надо сменить модели.
enum Kill {
    Turret(usize),
    /// Разрушаемый объект: на его месте остаются обломки.
    Breakable(usize),
    /// Объект снесён взрывом без следа.
    Vanish(usize),
}

/// Чей снаряд и что он несёт.
#[derive(Clone, Copy)]
struct Shot {
    who: Who,
    belong: i32,
    damage: f32,
    kind: usize,
    /// Волна орудия в точке попадания и волна самого снаряда.
    gun_blast: Option<Blast>,
    shell_blast: Option<Blast>,
}

/// Как летит снаряд.
enum Flight {
    /// Ракета: сама разгоняется и доворачивает к цели, пока есть топливо (`Rocket::Update`).
    Rocket { target: Option<Who>, radius: f32, launch_dir: Vec3, circles: u32, angle_limit: bool, drift: Vec3 },
    /// Ракета без топлива: просто падает.
    Falling { velocity: Vec3 },
    /// Мина миномёта: дуга из точки пуска (`Mortar::GetMortarShellPosition`).
    Mortar { from: Vec3, velocity: Vec3 },
    /// Плазма: прямо, с разгоном.
    Plasma,
}

/// Летящий снаряд.
struct Projectile {
    shot: Shot,
    flight: Flight,
    pos: Vec3,
    dir: Vec3,
    speed: f32,
    max_speed: f32,
    acceleration: f32,
    /// Секунд в полёте и сколько их отпущено.
    age: f32,
    fly_time: f32,
    model: Option<String>,
    handle: Option<usize>,
}

/// Взрывная волна, которая сработает на следующем шаге (в оригинале — через кадр).
struct Wave {
    at: Vec3,
    blast: Blast,
    attacker: Option<Who>,
}

/// Ящик, выпавший из убитой машины: в нём уцелевшие орудия (прототип и остаток прочности).
pub struct Chest {
    body: physics::RigidBodyHandle,
    handle: Option<usize>,
    life: f32,
    pub guns: Vec<(String, f32)>,
}

/// Чем заменить машину игрока и её части в проверочном прогоне (`--vehicle`, `--part`).
#[derive(Default, Clone)]
pub struct Outfit {
    pub vehicle: Option<String>,
    /// Гнездо и прототип части, которую в него поставить.
    pub parts: Vec<(String, String)>,
    /// Прицеп машины игрока (`AttachTrailer` из скриптов, например `MolokovozTrailer`).
    pub trailer: Option<String>,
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
    projectiles: Vec<Projectile>,
    waves: Vec<Wave>,
    pub chests: Vec<Chest>,
    /// Модели снарядов, отлетавших своё: их место в рендере занимают следующие.
    spare: HashMap<String, Vec<usize>>,
    retired: Vec<(String, usize)>,
    chest_model: Option<String>,
    chest_life: f32,
    /// Точка в мире, куда смотрит камера (туда наводятся орудия), и сам луч взгляда.
    aim: Vec3,
    look_from: Vec3,
    look_dir: Vec3,
    /// Захват цели ракетами (`_UpdateLockedObj`): кого держим на прицеле и сколько, кто захвачен.
    seen: Option<Who>,
    seen_for: f32,
    pub locked: Option<Who>,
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
    /// Сколько здоровья игрок потерял от ударов и от воды; сколько взрывных волн прошло.
    pub crash_damage: f32,
    pub water_damage: f32,
    pub wave_count: u32,
    /// Машина игрока погибла — игра окончена (в оригинале постэффект `Dead` и скрипт `PlayerDead`).
    pub game_over: bool,
    /// Скрипты игры и триггеры карты; объект реестра у игрока (0) и у чужих машин (`i + 1`).
    pub script: Option<Script>,
    entities: Vec<Option<i32>>,
    /// Машины, погибшие на этом шаге, — для событий триггеров.
    deaths: Vec<Who>,
    inside: HashSet<(i32, i32)>,
    /// Машины и постройки, созданные скриптами: появятся в мире при ближайшей синхронизации.
    spawn: Vec<i32>,
    /// Сколько построек и машин скрипты поставили в мир.
    pub placed: u32,
    pub spawned_cars: u32,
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
    pub fn new(game: &Game, level: &Level, renderer: &mut Renderer, place: Option<[f32; 3]>, outfit: &Outfit) -> Option<Self> {
        let start = level.player.as_ref()?;
        let (start_pos, start_rot) = match place {
            Some([x, z, yaw]) => (Vec3::new(x, f32::MIN, z), Quat::from_rotation_y(yaw.to_radians())),
            None => (start.pos, start.rot),
        };
        let spec = match vehicle::build_with(game, outfit.vehicle.as_deref().unwrap_or(&start.prototype), &outfit.parts) {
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
        // Прицеп встаёт за машиной игрока и цепляется к ней (`Vehicle::AttachTrailer`).
        if let Some(name) = &outfit.trailer {
            match vehicle::build(game, name) {
                Ok(trailer) => {
                    let mut unit = Unit::new(game, renderer, &mut physics, &trailer, grounded(start_pos) - start_rot * Vec3::Z * 10.0, start_rot, start.belong);
                    let on_tractor = spec.hitch_basket.or(spec.hitch_chassis).unwrap_or(Vec3::new(0.0, 1.0, -spec.size().z * 0.5));
                    let on_trailer = trailer.hitch_chassis.unwrap_or(Vec3::new(0.0, 1.0, trailer.size().z * 0.5));
                    physics.attach_trailer(&player.car, &mut unit.car, on_tractor, on_trailer);
                    println!("прицеп {name}: сцепка на тягаче {on_tractor:.2}, на прицепе {on_trailer:.2}");
                    others.push(unit);
                }
                Err(e) => eprintln!("прицеп {name}: {e:#}"),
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
                    firing: false,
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
        for g in &spec.guns {
            println!(
                "  орудие {}: сектор {:.0}..{:.0}°, подъём {:.0}..{:.0}°, дул {}, урон {:.0}, темп {:.0}/мин, обойма {}",
                spec.parts[g.base].prototype,
                g.left_stop.to_degrees(),
                g.right_stop.to_degrees(),
                g.low_stop.to_degrees(),
                g.high_stop.to_degrees(),
                g.muzzles.len(),
                g.damage * g.pellets as f32,
                g.firing_rate,
                g.charge_size
            );
        }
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
            projectiles: Vec::new(),
            waves: Vec::new(),
            chests: Vec::new(),
            spare: HashMap::new(),
            retired: Vec::new(),
            chest_model: game.prototype_model(CHEST_PROTOTYPE).filter(|m| game.model_file(m).is_some()).map(str::to_ascii_lowercase),
            chest_life: game.prototype_f32(CHEST_PROTOTYPE, "LifeTime").unwrap_or(120.0),
            aim: grounded(start_pos) + forward * 300.0,
            look_from: grounded(start_pos),
            look_dir: forward,
            seen: None,
            seen_for: 0.0,
            locked: None,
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
            crash_damage: 0.0,
            water_damage: 0.0,
            wave_count: 0,
            game_over: false,
            script: None,
            entities: Vec::new(),
            deaths: Vec::new(),
            inside: HashSet::new(),
            spawn: Vec::new(),
            placed: 0,
            spawned_cars: 0,
            camera_height: spec.camera_height,
            camera_max_dist: spec.camera_max_dist,
            orbit_yaw: forward.x.atan2(forward.z).to_degrees(),
            orbit_pitch: -12.0,
            rho: distance,
            desired: distance,
        })
    }

    fn unit(&self, who: Who) -> Option<&Unit> {
        match who {
            Who::Player => Some(&self.player),
            Who::Other(i) => self.others.get(i),
            Who::Turret(_) => None,
        }
    }

    fn unit_mut(&mut self, who: Who) -> Option<&mut Unit> {
        match who {
            Who::Player => Some(&mut self.player),
            Who::Other(i) => self.others.get_mut(i),
            Who::Turret(_) => None,
        }
    }

    /// Чья это часть корпуса: машина и номер части.
    fn owner_of(&self, collider: physics::ColliderHandle) -> Option<(Who, usize)> {
        if let Some(part) = self.player.car.part_of(collider) {
            return Some((Who::Player, part));
        }
        self.others.iter().enumerate().find_map(|(i, u)| Some((Who::Other(i), u.car.part_of(collider)?)))
    }

    fn belong(&self, who: Who, level: &Level) -> i32 {
        match who {
            Who::Turret(t) => level.targets[t].belong,
            _ => self.unit(who).map_or(-1, |u| u.belong),
        }
    }

    fn alive(&self, who: Who) -> bool {
        match who {
            Who::Turret(t) => self.target_health[t] > 0.0,
            _ => self.unit(who).is_some_and(|u| !u.dead),
        }
    }

    /// Середина цели в мире.
    fn center(&self, who: Who, level: &Level) -> Vec3 {
        match who {
            Who::Turret(t) => level.targets[t].pos + Vec3::Y,
            _ => self.unit(who).map_or(Vec3::ZERO, |u| self.physics.car_transform(&u.car).transform_point3(Vec3::Y * u.size.y * 0.5)),
        }
    }

    /// Живые враги не дальше `radius`, ближние первыми (`GetEnemiesInNeighborhood`): машины и турели.
    fn enemies_near(&self, of: Who, radius: f32, game: &Game, level: &Level) -> Vec<Who> {
        let (mine, from) = (self.belong(of, level), self.center(of, level));
        let all = std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)).chain(self.turrets.iter().map(|t| Who::Turret(t.target)));
        let mut found: Vec<(f32, Who)> = all
            .filter(|&w| w != of && self.alive(w) && game.tolerance(mine, self.belong(w, level)) <= game::ENEMY)
            .map(|w| (self.center(w, level).distance(from), w))
            .filter(|(d, _)| *d < radius)
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().map(|(_, w)| w).collect()
    }

    /// Путь снаряда стрелка `who`: его собственный корпус и расстановки не в счёт.
    fn ray(&self, who: Who, from: Vec3, dir: Vec3, max: f32) -> Option<(f32, physics::Hit)> {
        match who {
            Who::Turret(t) => {
                let own = self.turrets.iter().find(|x| x.target == t).map_or(&[][..], |x| &x.own[..]);
                self.physics.bullet_ray(None, own, from, dir, max)
            }
            _ => self.physics.bullet_ray(self.unit(who).map(|u| &u.car), &[], from, dir, max),
        }
    }

    /// Урон машине (`Vehicle::InflictDamage`): по своим и союзникам он не идёт, если удар не
    /// «бьёт всех» (`friends`); по игроку снаряды и волны бьют с коэффициентом сложности, таран
    /// игрока по чужим — со своим.
    fn hurt_unit(&mut self, game: &Game, level: &Level, victim: Who, part: usize, raw: f32, kind: usize, attacker: Option<Who>, agent: Agent, friends: bool) -> f32 {
        if let (false, Some(a)) = (friends, attacker) {
            if game.tolerance(self.belong(a, level), self.belong(victim, level)) >= game::ALLY {
                return 0.0;
            }
        }
        let coeff = match (victim, agent) {
            (Who::Player, Agent::Shell | Agent::Wave) => game.difficulty.enemy_weapon_coeff,
            (Who::Other(_), Agent::Ram) if attacker == Some(Who::Player) => game.config_f32("ai_enemies_ramming_damage_coeff", 1.0),
            _ => 1.0,
        };
        let Some(unit) = self.unit_mut(victim) else { return 0.0 };
        let before = unit.health;
        let died = unit.inflict(part, raw, kind, coeff);
        let lost = before - unit.health;
        if died {
            self.kill_unit(game, victim);
        }
        lost
    }

    /// Гибель машины: взрывная волна, ящик с уцелевшими орудиями, разлёт частей.
    fn kill_unit(&mut self, game: &Game, victim: Who) {
        let mut seed = self.seed;
        let (physics, unit) = match victim {
            Who::Player => (&mut self.physics, &mut self.player),
            Who::Other(i) => (&mut self.physics, &mut self.others[i]),
            Who::Turret(_) => return,
        };
        let chassis = physics.car_transform(&unit.car);
        if let Some(blast) = unit.blast {
            self.waves.push(Wave { at: chassis.w_axis.truncate(), blast, attacker: None });
        }
        // `_DropChests`: каждое орудие из энциклопедии с шансом попадает в ящик, потрёпанное до
        // 20–50% прочности; ящик вылетает позади остова. Груза у машин пока нет.
        if game.death.drop_chests {
            let mut guns = Vec::new();
            for i in 0..unit.parts.len() {
                if unit.parts[i].droppable && unit.parts[i].attached() && game.death.drop_gun_probability > uniform(&mut seed) * 0.99 {
                    guns.push((unit.parts[i].prototype.clone(), (uniform(&mut seed) * 0.3 + 0.2) * unit.parts[i].max_durability));
                    unit.shed(physics, i, None, chassis, &mut seed);
                }
            }
            if !guns.is_empty() {
                let back = chassis.transform_vector3(Vec3::Z) * (unit.size.z * 0.6 + 1.0);
                let at = Mat4::from_translation(chassis.w_axis.truncate() - back + Vec3::Y);
                let velocity = deviate(Vec3::Y, PI * 0.5, &mut seed) * (uniform(&mut seed) * 5.0 + 2.0);
                let body = physics.spawn_debris(at, Vec3::splat(0.6), velocity, Vec3::ZERO, 15.0);
                self.chests.push(Chest { body, handle: None, life: self.chest_life, guns });
            }
        }
        unit.die(game, physics, &mut seed);
        self.seed = seed;
        self.deaths.push(victim);
        match victim {
            Who::Player => {
                self.game_over = true;
                println!("машина игрока уничтожена");
            }
            _ => self.destroyed[1] += 1,
        }
    }

    /// Урон турели (`StaticAutoGun::InflictDamage`): весь идёт в здоровье.
    fn hurt_turret(&mut self, game: &Game, level: &Level, target: usize, raw: f32, attacker: Option<Who>, friends: bool) {
        if let (false, Some(a)) = (friends, attacker) {
            if game.tolerance(self.belong(a, level), level.targets[target].belong) >= game::ALLY {
                return;
            }
        }
        let health = &mut self.target_health[target];
        if *health > 0.0 {
            *health -= raw;
            if *health <= 0.0 {
                self.kills.push(Kill::Turret(target));
            }
        }
    }

    /// Снаряд во что-то попал (`ProcessShellAndBody`): волна орудия и волна снаряда в точке
    /// попадания, прямой урон — чужим (другой группировки) машинам и турелям.
    fn shell_hit(&mut self, game: &Game, level: &Level, shot: Shot, at: Vec3, hit: physics::Hit) {
        for blast in [shot.shell_blast, shot.gun_blast].into_iter().flatten() {
            self.waves.push(Wave { at, blast, attacker: Some(shot.who) });
        }
        if shot.who == Who::Player {
            self.hits += 1;
            self.hit_kinds[match hit {
                physics::Hit::World => 0,
                physics::Hit::Placement(_) => 1,
                physics::Hit::Breakable(_) => 2,
                physics::Hit::Car(_) => 3,
            }] += 1;
        }
        match hit {
            physics::Hit::Placement(index) => {
                if let Some(target) = level.placements[index].owner {
                    if shot.who != Who::Turret(target) && level.targets[target].belong != shot.belong {
                        self.hurt_turret(game, level, target, shot.damage, Some(shot.who), false);
                    }
                }
            }
            // Разрушаемый объект снаряд уничтожает; остальным не вредит.
            physics::Hit::Breakable(index) => {
                if level.placements[index].breakable.is_some_and(|b| b.destroyable) {
                    self.physics.remove_breakable(index);
                    self.kills.push(Kill::Breakable(index));
                }
            }
            physics::Hit::Car(collider) => {
                let Some((victim, part)) = self.owner_of(collider) else { return };
                if victim == shot.who || self.belong(victim, level) == shot.belong {
                    return;
                }
                if victim == Who::Player && matches!(shot.who, Who::Turret(_)) {
                    self.enemy_hits += 1;
                }
                self.hurt_unit(game, level, victim, part, shot.damage, shot.kind, Some(shot.who), Agent::Shell, false);
            }
            physics::Hit::World => {}
        }
    }

    /// Взрывная волна (`BlastWave::CollideBlastWaveAndPhysicObj`): каждой задетой части машины —
    /// урон и толчок, ослабленные расстоянием и поделённые на число частей; ломаемые объекты
    /// сносит, если толчок сильнее их порога. Бьёт и своих.
    fn blast(&mut self, game: &Game, level: &Level, wave: Wave) {
        self.wave_count += 1;
        let Wave { at, blast, attacker } = wave;
        for hit in self.physics.sphere_hits(at, blast.radius) {
            match hit {
                physics::Hit::Car(collider) => {
                    let Some((victim, part)) = self.owner_of(collider) else { continue };
                    let Some(unit) = self.unit(victim) else { continue };
                    let center = unit.part_matrix(part, self.physics.car_transform(&unit.car)).w_axis.truncate();
                    let (dist, parts) = (center.distance(at), unit.real_parts as f32);
                    let push = ((center - at).normalize_or_zero() + Vec3::Y * 0.1).normalize_or(Vec3::Y) * blast.force_at(dist) / parts;
                    let body = unit.car.body();
                    self.physics.push_car(body, push);
                    self.hurt_unit(game, level, victim, part, blast.damage_at(dist) / parts, BLAST, attacker, Agent::Wave, true);
                }
                physics::Hit::Breakable(index) => {
                    let Some(threshold) = self.physics.breakable_threshold(index) else { continue };
                    let force = blast.force_at(level.placements[index].pos.distance(at));
                    if threshold < 0.0 || force <= game.config_f32("ai_bo_activate_coeff", 0.01) * threshold {
                        continue;
                    }
                    self.physics.remove_breakable(index);
                    let destroyable = level.placements[index].breakable.is_some_and(|b| b.destroyable);
                    self.kills.push(if destroyable { Kill::Breakable(index) } else { Kill::Vanish(index) });
                }
                physics::Hit::Placement(index) => {
                    let Some(target) = level.placements[index].owner else { continue };
                    let parts = level.placements.iter().filter(|p| p.owner == Some(target)).count().max(1) as f32;
                    let dist = level.placements[index].pos.distance(at);
                    self.hurt_turret(game, level, target, blast.damage_at(dist) / parts, attacker, true);
                }
                physics::Hit::World => {}
            }
        }
    }

    /// Орудия стрелка `who`: доворот к `aim`, перезарядка и, если `firing`, выстрелы.
    fn work_guns(&mut self, game: &Game, level: &Level, who: Who, owner: Mat4, aim: Option<Vec3>, firing: bool) {
        let count = match who {
            Who::Turret(_) => 1,
            _ => self.unit(who).map_or(0, |u| u.guns.len()),
        };
        let belong = self.belong(who, level);
        for index in 0..count {
            // Прочность орудия на нуле — оно молчит (`IsDurabilityEnoughForFiring`).
            let durable = self.unit(who).is_none_or(|u| {
                let p = &u.parts[u.guns[index].base];
                p.attached() && (p.max_durability <= 0.0 || p.durability > 0.0)
            });
            let action_dist = self.gun(who, index).spec.action_dist;
            let kind = self.gun(who, index).spec.kind;
            // Залповая установка и молния сами ищут врагов вокруг.
            let enemies = match kind {
                GunKind::Rocket { volley: true } | GunKind::Thunderbolt if firing || self.gun(who, index).volley > 0 => self.enemies_near(who, action_dist, game, level),
                _ => Vec::new(),
            };
            let locked = if who == Who::Player { self.locked } else { Some(Who::Player).filter(|_| matches!(who, Who::Turret(_))) };
            let gun = self.gun_mut(who, index);
            gun.step();
            if let Some(point) = aim {
                gun.aim_at(owner, point);
            }
            let mut trigger = firing;
            match kind {
                GunKind::Idle => trigger = false,
                GunKind::Rocket { volley: true } => {
                    // Залп: по ракете на дуло, пока хватает обоймы; без врагов рядом не начинается.
                    if gun.volley == 0 && firing && !enemies.is_empty() {
                        gun.volley = gun.shells.min(gun.spec.muzzles.len() as u32);
                    }
                    trigger = gun.volley > 0 && !enemies.is_empty();
                    if enemies.is_empty() {
                        gun.volley = 0;
                    }
                }
                GunKind::Thunderbolt => trigger = firing && !enemies.is_empty(),
                _ => {}
            }
            if !(trigger && gun.can_fire(durable)) {
                continue;
            }
            let recoil_axis = gun.recoil_axis(owner);
            let Some((from, dir)) = gun.fire(owner) else { continue };
            gun.volley = gun.volley.saturating_sub(1);
            gun.tracer += 1;
            let traced = gun.tracer >= gun.spec.tracer_range;
            if traced {
                gun.tracer = 0;
            }
            let spec = gun.spec.clone();
            let salvo_index = gun.volley as usize;
            let shot = Shot { who, belong, damage: spec.damage, kind: spec.damage_type, gun_blast: spec.blast, shell_blast: spec.shell.blast };
            match who {
                Who::Player => self.shots += 1,
                Who::Turret(_) => self.enemy_shots += 1,
                _ => {}
            }
            // Отдача (`Gun::DoRecoil`): сила против оси дула и чуть вниз, в месте орудия.
            if let (true, Some(body)) = (spec.recoil > 0.0, self.unit(who).map(|u| u.car.body())) {
                let force = -recoil_axis * spec.recoil - Vec3::Y * spec.recoil * 0.3;
                self.physics.force_car_at(body, force, spec.mount.w_axis.truncate());
            }
            let owner_velocity = self.unit(who).map_or(Vec3::ZERO, |u| self.physics.car_velocity(&u.car));
            let flying = |flight: Flight, speed: f32, fly_time: f32| Projectile {
                shot,
                flight,
                pos: from,
                dir,
                speed,
                max_speed: spec.shell.velocity,
                acceleration: spec.shell.acceleration,
                age: 0.0,
                fly_time,
                model: spec.shell.model.clone(),
                handle: None,
            };
            match kind {
                GunKind::Bullet => {
                    for _ in 0..spec.pellets {
                        let way = deviate(dir, spec.grouping_angle, &mut self.seed);
                        let hit = self.ray(who, from, way, spec.firing_range);
                        if traced {
                            self.tracers.push((from, from + way * hit.map_or(spec.firing_range, |h| h.0), TRACER_LIFE));
                        }
                        if let Some((distance, what)) = hit {
                            self.shell_hit(game, level, shot, from + way * distance, what);
                        }
                    }
                }
                GunKind::Rocket { volley } => {
                    let target = if volley { enemies.get(salvo_index % enemies.len().max(1)).copied() } else { locked };
                    let drift = owner_velocity;
                    self.projectiles.push(flying(Flight::Rocket { target, radius: spec.shell.turning_radius, launch_dir: dir, circles: 0, angle_limit: spec.angle_limit, drift }, 0.0, spec.shell.fly_time));
                }
                GunKind::Mortar => self.projectiles.push(flying(Flight::Mortar { from, velocity: dir * spec.initial_velocity }, spec.initial_velocity, spec.shell.fly_time)),
                // Сгусток стартует со скоростью машины и разгоняется сам.
                GunKind::Plasma => self.projectiles.push(flying(Flight::Plasma, owner_velocity.length(), spec.shell.fly_time)),
                GunKind::Thunderbolt => {
                    // Молния бьёт по всем врагам с той стороны машины, где стоит орудие.
                    let side = owner.transform_vector3(Vec3::X);
                    let muzzle_side = (from - owner.w_axis.truncate()).dot(side);
                    for enemy in enemies {
                        let at = self.center(enemy, level);
                        if (at - owner.w_axis.truncate()).dot(side) * muzzle_side <= 0.0 {
                            continue;
                        }
                        self.tracers.push((from, at, TRACER_LIFE * 4.0));
                        match enemy {
                            Who::Turret(t) => self.hurt_turret(game, level, t, spec.shell.damage, Some(who), false),
                            _ => {
                                self.hurt_unit(game, level, enemy, 0, spec.shell.damage, ENERGY, Some(who), Agent::Shell, false);
                            }
                        }
                    }
                }
                GunKind::Idle => {}
            }
        }
    }

    fn gun(&self, who: Who, index: usize) -> &Gun {
        match who {
            Who::Player => &self.player.guns[index],
            Who::Other(i) => &self.others[i].guns[index],
            Who::Turret(t) => &self.turrets.iter().find(|x| x.target == t).expect("турель").gun,
        }
    }

    fn gun_mut(&mut self, who: Who, index: usize) -> &mut Gun {
        match who {
            Who::Player => &mut self.player.guns[index],
            Who::Other(i) => &mut self.others[i].guns[index],
            Who::Turret(t) => &mut self.turrets.iter_mut().find(|x| x.target == t).expect("турель").gun,
        }
    }

    /// Полёт снарядов: ракеты, мины, плазма. Путь за шаг проверяется лучом — снаряд не
    /// проскочит сквозь тонкую преграду.
    fn fly(&mut self, game: &Game, level: &Level) {
        let dt = physics::STEP;
        let mut flying = std::mem::take(&mut self.projectiles);
        flying.retain_mut(|p| {
            p.age += dt;
            let mut next = p.pos;
            let mut burnt_out = false;
            match &mut p.flight {
                Flight::Rocket { target, radius, launch_dir, circles, angle_limit, drift } => {
                    if p.age >= p.fly_time {
                        burnt_out = true;
                    } else {
                        p.speed = (p.speed + p.acceleration * dt).min(p.max_speed);
                        // Скорость носителя гаснет после первой секунды полёта.
                        if p.age > 1.0 {
                            let left = (drift.length() - dt * 20.0).max(0.0);
                            *drift = drift.normalize_or_zero() * left;
                        }
                        let before = p.dir;
                        if let Some(who) = *target {
                            let alive = self.alive(who);
                            let to = self.center(who, level) - p.pos;
                            if !alive {
                                *target = None;
                            } else if to.length_squared() > 0.01 {
                                let to = to.normalize();
                                let angle = p.dir.dot(to).clamp(-0.999_999, 0.999_999).acos();
                                if angle > 0.02 && p.speed > 0.000_001 {
                                    // Разворот по окружности наименьшего радиуса, сколько успевает за шаг.
                                    let axis = p.dir.cross(to).try_normalize().unwrap_or(p.dir.any_orthonormal_vector());
                                    p.dir = (Quat::from_axis_angle(axis, angle.min(p.speed / *radius * dt)) * p.dir).normalize();
                                }
                            }
                        }
                        next = p.pos + p.dir * p.speed * dt + *drift * dt;
                        // Цель брошена, если ракета развернулась от пуска больше чем на ~143° (когда
                        // угол ограничен) или сделала два круга.
                        let (new, old) = (launch_dir.dot(p.dir), launch_dir.dot(before));
                        if new < -0.8 && old >= -0.8 {
                            *circles += 1;
                        }
                        if (*angle_limit && new < -0.8) || *circles >= 2 {
                            *target = None;
                        }
                    }
                }
                Flight::Falling { velocity } => {
                    velocity.y -= GRAVITY * dt;
                    next = p.pos + *velocity * dt;
                    p.dir = velocity.normalize_or(p.dir);
                    if p.age > p.fly_time + SHELL_LIFE {
                        self.retire(p);
                        return false;
                    }
                }
                Flight::Mortar { from, velocity } => {
                    if p.age >= p.fly_time {
                        self.retire(p);
                        return false;
                    }
                    next = *from + Vec3::new(velocity.x * p.age, (velocity.y - p.age * GRAVITY * 0.5) * p.age, velocity.z * p.age);
                    p.dir = (next - p.pos).normalize_or(p.dir);
                }
                Flight::Plasma => {
                    if p.age >= p.fly_time {
                        self.retire(p);
                        return false;
                    }
                    p.speed = (p.speed + p.acceleration * dt).min(p.max_speed);
                    next = p.pos + p.dir * p.speed * dt;
                }
            }
            if burnt_out {
                // Топливо кончилось: дальше ракета летит как брошенное тело.
                p.flight = Flight::Falling { velocity: p.dir * p.speed };
                return true;
            }
            let step = next - p.pos;
            let length = step.length();
            if length > 0.0001 {
                if let Some((distance, what)) = self.ray(p.shot.who, p.pos, step / length, length) {
                    let at = p.pos + step / length * distance;
                    self.shell_hit(game, level, p.shot, at, what);
                    self.retire(p);
                    return false;
                }
            }
            p.pos = next;
            // В воде снаряд гаснет (`CollideShellAndWater`).
            let water = level.water.level_at(p.pos.x, p.pos.z);
            if water > 0.0 && p.pos.y < water {
                self.retire(p);
                return false;
            }
            true
        });
        flying.append(&mut self.projectiles);
        self.projectiles = flying;
    }

    /// Снаряд отлетал: его модель освобождается для следующего.
    fn retire(&mut self, p: &mut Projectile) {
        if let (Some(model), Some(handle)) = (p.model.take(), p.handle.take()) {
            self.retired.push((model, handle));
        }
    }

    /// Захват цели ракетами (`Vehicle::_UpdateLockedObj`): враг, которого держат на прицеле
    /// `LockTimeout` секунд, захвачен, пока не уйдёт далеко от прицела или не погибнет.
    fn update_lock(&mut self, game: &Game, level: &Level) {
        if !self.player.guns.iter().any(|g| matches!(g.spec.kind, GunKind::Rocket { .. })) || self.player.dead {
            (self.seen, self.seen_for, self.locked) = (None, 0.0, None);
            return;
        }
        let seen = match self.physics.bullet_ray(Some(&self.player.car), &[], self.look_from, self.look_dir, AIM_REACH).map(|h| h.1) {
            Some(physics::Hit::Car(c)) => self.owner_of(c).map(|o| o.0),
            Some(physics::Hit::Placement(p)) => level.placements[p].owner.map(Who::Turret),
            _ => None,
        }
        .filter(|&w| self.alive(w));
        match seen {
            Some(who) if Some(who) != self.locked => {
                if self.seen != seen {
                    (self.seen, self.seen_for) = (seen, 0.0);
                }
                if self.seen_for >= game.death.lock_timeout {
                    (self.locked, self.seen, self.seen_for) = (seen, None, 0.0);
                    println!("ракеты захватили цель: {who:?}");
                } else {
                    self.seen_for += physics::STEP;
                }
            }
            _ => (self.seen, self.seen_for) = (None, 0.0),
        }
        if let Some(who) = self.locked {
            let to = (self.center(who, level) - self.look_from).normalize_or(self.look_dir);
            if !self.alive(who) || to.dot(self.look_dir) < UNLOCK_ANGLE.cos() {
                self.locked = None;
            }
        }
    }

    /// Подключить скрипты: реестр объектов сцены, `core.lua` и `server.lua`, триггеры карты.
    /// Машины мира связываются с объектами реестра по именам из сцены.
    pub fn start_scripts(&mut self, game: &Game, level: &Level) {
        let map_dir = game.root.join("data/maps").join(&level.name);
        let mut w = world::World::load(game, &map_dir, &level.name, level.terrain.world_size());
        w.pass_cell = level.keys.get("PASSMAPCELLSIZE").and_then(|v| v.trim().parse().ok()).unwrap_or(16.0);
        let mut entities = vec![w.player_vehicle()];
        entities.extend(level.vehicles.iter().map(|v| w.find(&v.name).filter(|_| !v.name.is_empty())));
        for (n, id) in entities.iter().enumerate() {
            if let Some(e) = id.and_then(|id| w.get_mut(id)) {
                e.kind = Kind::Vehicle(Some(n));
            }
        }
        self.entities = entities;
        let started = std::time::Instant::now();
        match Script::new(&game.root, w, &map_dir) {
            Ok(script) => {
                let sh = script.shared.borrow();
                println!(
                    "скрипты: файлов {}, триггеров {}, объектов сцены {}, за {:.2} с",
                    sh.report.files.len(),
                    sh.triggers.len(),
                    sh.world.entities.len(),
                    started.elapsed().as_secs_f32()
                );
                drop(sh);
                self.script = Some(script);
            }
            Err(e) => eprintln!("скрипты не загрузились: {e:#}"),
        }
    }

    /// Машина по номеру связи с реестром: 0 — игрок, `i + 1` — чужая.
    fn unit_by_link(&self, n: usize) -> Option<&Unit> {
        if n == 0 { Some(&self.player) } else { self.others.get(n - 1) }
    }

    /// Шаг скриптов: реестр узнаёт, где машины и кто погиб, триггеры срабатывают, просьбы
    /// скриптов исполняются.
    fn run_scripts(&mut self) {
        let Some(script) = self.script.as_mut() else { return };
        let mut deaths = Vec::new();
        {
            let mut sh = script.shared.borrow_mut();
            for (n, id) in self.entities.iter().enumerate() {
                let (Some(id), Some(unit)) = (*id, if n == 0 { Some(&self.player) } else { self.others.get(n - 1) }) else { continue };
                let place = self.physics.car_transform(&unit.car);
                let Some(e) = sh.world.get_mut(id) else { continue };
                e.pos = place.w_axis.truncate();
                e.rot = Quat::from_mat4(&place);
                e.health = Some((unit.health.max(0.0), unit.max_health));
                e.size = unit.size;
                let who = if n == 0 { Who::Player } else { Who::Other(n - 1) };
                if self.deaths.contains(&who) {
                    deaths.push(e.name.clone());
                }
            }
        }
        self.deaths.clear();
        script.update(physics::STEP, &deaths, &mut self.inside);
        // Машины ИИ едут к своему месту назначения (`MOVE_MOVING_BY_STEERING_FORCE`).
        {
            let mut sh = script.shared.borrow_mut();
            for (n, id) in self.entities.iter().enumerate().skip(1) {
                let (Some(id), Some(unit)) = (*id, self.others.get_mut(n - 1)) else { continue };
                let Some(e) = sh.world.get_mut(id) else { continue };
                let Some((point, dir, formation_moving)) = e.destination.filter(|_| !unit.dead) else {
                    unit.car.pilot = None;
                    continue;
                };
                let place = self.physics.car_transform(&unit.car);
                let pos = place.w_axis.truncate();
                let velocity = self.physics.car_velocity(&unit.car);
                // Строй стоит, а машина на месте — ехать некуда.
                if !formation_moving && passed_point(pos, unit.size, point, point + dir, true) {
                    e.moving = false;
                    e.destination = None;
                    unit.car.pilot = None;
                    continue;
                }
                let force = force_to_point(pos, velocity.length(), point, point).clamp_length_max(1.0);
                unit.pilot.check_stuck(force, pos);
                unit.car.pilot = Some(unit.pilot.drive(place, velocity, force));
                unit.car.cruise = unit.car.cruise.min(13.888_889);
            }
        }
        let (commands, created) = {
            let mut sh = script.shared.borrow_mut();
            (std::mem::take(&mut sh.world.commands), std::mem::take(&mut sh.world.created))
        };
        self.spawn.extend(created);
        for command in commands {
            match command {
                Command::SetPosition(id, _) | Command::SetRotation(id, _) if self.entities.iter().any(|e| *e == Some(id)) => {
                    let n = self.entities.iter().position(|e| *e == Some(id)).unwrap_or(0);
                    let rot = match command {
                        Command::SetRotation(_, r) => Some(r),
                        _ => None,
                    };
                    let pos = match command {
                        Command::SetPosition(_, p) => Some(p),
                        _ => None,
                    };
                    if let Some(body) = self.unit_by_link(n).map(|u| u.car.body()) {
                        let at = pos.unwrap_or(self.physics.body_transform(body).w_axis.truncate());
                        self.physics.place_car(body, at, rot);
                    }
                }
                _ => {}
            }
        }
    }

    /// Машины, которые создали скрипты (`CreateNewObject` + `SetGamePositionOnGround`): как только
    /// у них есть место, они встают в мир — пока на тормозе, без водителя.
    fn spawn_scripted(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        let Some(script) = self.script.as_ref() else { return };
        let mut waiting = Vec::new();
        for id in std::mem::take(&mut self.spawn) {
            let (proto, pos, rot, belong, kind) = {
                let sh = script.shared.borrow();
                let Some(e) = sh.world.get(id) else { continue };
                (e.prototype.clone(), e.pos, e.rot, e.belong, e.kind)
            };
            if pos == Vec3::ZERO {
                waiting.push(id);
                continue;
            }
            // Пустышка или узел с моделью (`DummyObject`, `SgNodeObject`) и ломаемый объект из
            // скрипта: модель встаёт в мир неподвижной и твёрдой.
            if kind != Kind::Vehicle(None) {
                let (model, scale) = {
                    let sh = script.shared.borrow();
                    let e = sh.world.get(id);
                    (e.and_then(|e| e.model.clone()).or_else(|| game.prototype_model(&proto).map(str::to_ascii_lowercase)), e.map_or(1.0, |e| e.scale))
                };
                let Some(model) = model.filter(|m| game.model_file(m).is_some()) else { continue };
                if let Some(handle) = renderer.add_dynamic(game, &model) {
                    renderer.set_dynamic(handle, Mat4::from_scale_rotation_translation(Vec3::splat(scale), rot, pos));
                }
                self.physics.add_solid(game, &model, pos, rot, Vec3::splat(scale));
                self.placed += 1;
                continue;
            }
            match vehicle::build(game, &proto) {
                Ok(spec) => {
                    let at = Vec3::new(pos.x, pos.y.max(level.terrain.height(pos.x, pos.z) + 1.2), pos.z);
                    let unit = Unit::new(game, renderer, &mut self.physics, &spec, at, rot, belong);
                    self.others.push(unit);
                    self.entities.push(Some(id));
                    self.spawned_cars += 1;
                    if let Some(e) = script.shared.borrow_mut().world.get_mut(id) {
                        e.kind = Kind::Vehicle(Some(self.others.len()));
                    }
                }
                Err(e) => eprintln!("машина скрипта {proto}: {e:#}"),
            }
        }
        self.spawn = waiting;
    }

    pub fn step(&mut self, input: physics::Input, game: &Game, level: &Level) {
        // Волны, поднятые на прошлом шаге.
        for wave in std::mem::take(&mut self.waves) {
            self.blast(game, level, wave);
        }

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

        self.crash(game, level);
        self.water(game, level);
        self.update_lock(game, level);

        // Орудия игрока: доворот к прицелу и огонь по гашетке.
        let alive = !self.player.dead;
        self.work_guns(game, level, Who::Player, chassis, alive.then_some(self.aim), self.firing && alive);

        // Турели (`StaticAutoGun::Update`): раз в 1–1,5 с высматривают врага в радиусе обзора,
        // между проверками целятся туда, где он был `EnemyShootingDelay` секунд назад, и
        // стреляют, пока до этой точки есть прямой выстрел.
        let delayed = (game.difficulty.enemy_shooting_delay / physics::STEP) as usize;
        let seen_at = self.trail[self.trail.len().saturating_sub(1 + delayed)];
        for i in 0..self.turrets.len() {
            let turret = &mut self.turrets[i];
            let target = turret.target;
            if self.target_health[target] <= 0.0 {
                continue;
            }
            turret.timer -= physics::STEP;
            if turret.timer <= 0.0 {
                turret.timer = 1.25 + random(&mut self.seed) * 0.25;
                let near = player_at.distance(turret.world.w_axis.truncate()) <= turret.look_radius;
                turret.enemy = near && !self.player.dead && game.tolerance(self.player.belong, turret.belong) <= game::ENEMY;
            }
            let (world, range, enemy) = (turret.world, turret.gun.spec.firing_range, turret.enemy);
            let mut clear = false;
            if enemy {
                let muzzle = turret.gun.fire_point(world);
                let to = seen_at - muzzle;
                let distance = to.length();
                // Точка достижима: в пределах дальности, и на пути ничего, кроме самой цели.
                clear = distance <= range
                    && match self.physics.bullet_ray(None, &turret.own, muzzle, to / distance.max(0.001), distance) {
                        None => true,
                        Some((_, physics::Hit::Car(c))) => self.player.car.part_of(c).is_some(),
                        Some(_) => false,
                    };
            }
            self.turrets[i].firing = clear;
            self.work_guns(game, level, Who::Turret(target), world, clear.then_some(seen_at), clear);
        }

        self.fly(game, level);

        // Остовы и обломки доживают своё; ящики исчезают.
        let mut seed = self.seed;
        for unit in std::iter::once(&mut self.player).chain(&mut self.others) {
            unit.dead_step(game, &mut self.physics, &mut seed);
        }
        self.seed = seed;
        self.run_scripts();
        for chest in &mut self.chests {
            chest.life -= physics::STEP;
            if chest.life <= 0.0 && chest.life + physics::STEP > 0.0 {
                self.physics.remove_body(chest.body);
            }
        }
    }

    /// Урон от ударов (`CalcDamageToVehicles`): масса × коэффициент × квадрат скорости сближения
    /// сверх порога; две машины делят удар через приведённую массу. Вид урона — взрыв.
    fn crash(&mut self, game: &Game, level: &Level) {
        let floor = game.config_f32("ai_min_hit_velocity", 40.0) / 3.6;
        // В оригинале коэффициент растёт на коротких кадрах: удар приходится на один кадр.
        let coeff = game.config_f32("ai_min_frame_time", 0.05) / physics::STEP * game.config_f32("ai_clash_coeff", 0.01);
        for impact in std::mem::take(&mut self.physics.impacts) {
            let over = (impact.speed - floor).max(0.0);
            let Some((victim, part)) = self.owner_of(impact.collider).filter(|_| over > 0.0) else { continue };
            let Some(mass) = self.unit(victim).map(|u| self.physics.car_mass(&u.car)) else { continue };
            let shared = |other: f32| mass * other / (mass + other);
            let (weight, attacker) = match impact.obstacle {
                physics::Obstacle::Fixed => (mass, None),
                physics::Obstacle::Car(c) => match self.owner_of(c) {
                    Some((other, _)) => (shared(self.unit(other).map_or(mass, |u| self.physics.car_mass(&u.car))), Some(other)),
                    None => (mass, None),
                },
                physics::Obstacle::Loose(other, halved) => (shared(other) * if halved { 0.5 } else { 1.0 }, None),
            };
            let agent = if attacker.is_some() { Agent::Ram } else { Agent::World };
            let lost = self.hurt_unit(game, level, victim, part, weight * coeff * over * over, BLAST, attacker, agent, false);
            if victim == Who::Player {
                self.crash_damage += lost;
            }
        }
    }

    /// Вода (`CollideVehicleAndWater`, `_TakeWaterIntoAccount`): тормозит машину, а ушедшую под
    /// воду целиком топит — пятая часть здоровья шасси в секунду.
    fn water(&mut self, game: &Game, level: &Level) {
        for who in std::iter::once(Who::Player).chain((0..self.others.len()).map(Who::Other)) {
            let Some(unit) = self.unit(who).filter(|u| !u.dead) else { continue };
            let at = self.physics.car_transform(&unit.car).w_axis.truncate();
            let surface = level.water.level_at(at.x, at.z);
            if surface <= at.y {
                continue;
            }
            let (size, drowning, body) = (unit.size, unit.max_health * physics::STEP * 0.2, unit.car.body());
            self.physics.drag_car(body, size.x * size.y);
            if surface > at.y + size.y {
                let lost = self.hurt_unit(game, level, who, 0, drowning, WATER, None, Agent::World, false);
                if who == Who::Player {
                    self.water_damage += lost;
                }
            }
        }
    }

    /// Передать рендеру всё, что сдвинулось или сменило вид.
    pub fn sync(&mut self, game: &Game, level: &Level, renderer: &mut Renderer) {
        self.spawn_scripted(game, level, renderer);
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
                Kill::Vanish(index) => {
                    self.destroyed[2] += 1;
                    renderer.set_placement(index, hidden);
                    None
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
        // Снаряды: модель носом по полёту.
        for (model, handle) in self.retired.drain(..) {
            renderer.set_dynamic(handle, hidden);
            self.spare.entry(model).or_default().push(handle);
        }
        for p in &mut self.projectiles {
            let Some(model) = &p.model else { continue };
            if p.handle.is_none() {
                p.handle = self.spare.get_mut(model).and_then(Vec::pop).or_else(|| renderer.add_dynamic(game, model));
            }
            if let Some(handle) = p.handle {
                renderer.set_dynamic(handle, Mat4::from_rotation_translation(Quat::from_rotation_arc(Vec3::Z, p.dir), p.pos));
            }
        }
        for chest in &mut self.chests {
            if chest.life <= 0.0 {
                if let Some(handle) = chest.handle.take() {
                    renderer.set_dynamic(handle, hidden);
                }
                continue;
            }
            if chest.handle.is_none() {
                chest.handle = self.chest_model.as_ref().and_then(|m| renderer.add_dynamic(game, m));
            }
            if let Some(handle) = chest.handle {
                renderer.set_dynamic(handle, self.physics.body_transform(chest.body));
            }
        }
        self.chests.retain(|c| c.life > 0.0);
        renderer.set_tracers(self.tracers.iter().map(|t| (t.0, t.1)));
        for turret in self.turrets.iter().filter(|t| self.target_health[t.target] > 0.0) {
            renderer.set_placement(turret.gun.base, turret.gun.base_matrix(turret.world));
            renderer.set_placement(turret.gun.barrel, turret.gun.barrel(turret.world));
        }
        for (placement, transform) in self.physics.moving_breakables() {
            renderer.set_placement(placement, transform);
        }
    }

    /// Сколько снарядов сейчас в полёте.
    pub fn flying(&self) -> usize {
        self.projectiles.len()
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
        (self.look_from, self.look_dir) = (target, -back);
        (pos, target)
    }
}
