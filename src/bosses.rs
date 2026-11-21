//! Боссы (`lib/server/objects/monsters/`). Дирижабль Оракула (`Boss03`, r1m3) — составной объект без физики:
//! его ведёт по воздуху своя логика (`Boss03::Update`), части — `Boss03Part` (бьются, только когда стадия
//! разрешила, и на нуле прочности отлетают). Стадии: сначала выпускает дронов, пока цел отсек выпуска `CAB04`,
//! потом облетает свой путь, пока цело хоть одно крыло, потом гибнет — части разлетаются, объект убирается.
//! Кран (`BossMetalArm`, r1m4) — одна анимированная модель: подхватывает груз (`BossMetalArmLoad`) и бросает его в
//! игрока; убить его можно, только взорвав груз у него в руке.
//! Платформа с рукой (`Boss02`, r2m1) — две модели: платформа ездит по стадиям, рука на ней (`Boss02Arm`, та же логика
//! броска, что у крана) сперва перегораживает дорогу контейнером, потом бросает грузы стадии; взорвали у неё в руке
//! нужное число — следующая стадия.
//! Тарелка пришельцев (`Boss04`, r2m1) — корпус с частями без столкновений и три станции вокруг: бьются только станции
//! (группы мешей); сломана станция — отлетают её части, все — гибель. В бою выпускает дронов (`Boss04Drone`).
//! Здесь — только логика: где босс, куда повёрнут, что велит частям и бою; тело, части и орудия — у
//! `drive::Unit` босса, кран, рука платформы и грузы — `drive::Arm`, `drive::ArmLoad`, платформа — `drive::Platform`.

use crate::cinematic::{CameraPath, PathState};
use crate::combat::Rand;
use glam::{Quat, Vec3};

/// Отсек выпуска дронов, корпус и крылья (`DRONE_SPAWNER_PART_NAME`, `MAIN_PART_NAME`, `WING01/02_PART_NAME`).
pub const DRONE_SPAWNER: &str = "CAB04";
pub const MAIN: &str = "MAIN";
pub const WING01: &str = "WING01";
pub const WING02: &str = "WING02";
/// Части, по прочности которых считается здоровье босса (`GetHealth`, `CalcKeyPartsMaxDurability`).
pub const KEY_PARTS: [&str; 3] = [DRONE_SPAWNER, WING01, WING02];
/// Точка выпуска дрона на модели отсека (`DRONE_LP_NAME`).
pub const DRONE_LP: &str = "LP_LOAD01";

/// Сколько секунд отсек стоит открытым после выпуска (`DRONE_PLACING_TIME`).
const DRONE_PLACING_TIME: f32 = 3.0;
/// Ось тангажа — левая ось модели, `up × forward` (`INITIAL_LEFT_DIRECTION`).
const LEFT: Vec3 = Vec3::NEG_X;

/// Стадия жизни (`Boss03::LiveStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Live {
    PlacingDrones = 0,
    FightingWithWings = 1,
    SmallHelicopter = 2,
    Dead = 3,
    Idle = 4,
}

/// Выпуск дронов (`DroneSpawningStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drone {
    Deciding = 0,
    FlyingToSpawn = 1,
    StartPlacing = 2,
    PlacingNow = 3,
    EndPlacing = 4,
    FlyingToShoot = 5,
    Shooting = 6,
}

/// Перелёт к точке (`PathTrackingStatus`): выровняться, повернуться к цели, наклониться, лететь, выровняться,
/// повернуться как велено.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    Idle = 0,
    HorizontalBefore = 1,
    DirectionToMove = 2,
    Tilting = 3,
    Moving = 4,
    HorizontalAfter = 5,
    FinalDirection = 6,
}

impl Live {
    pub fn from_i32(v: i32) -> Self {
        [Live::PlacingDrones, Live::FightingWithWings, Live::SmallHelicopter, Live::Dead, Live::Idle].get(v as usize).copied().unwrap_or(Live::Idle)
    }
}

impl Drone {
    pub fn from_i32(v: i32) -> Self {
        [Drone::Deciding, Drone::FlyingToSpawn, Drone::StartPlacing, Drone::PlacingNow, Drone::EndPlacing, Drone::FlyingToShoot, Drone::Shooting].get(v as usize).copied().unwrap_or(Drone::Deciding)
    }
}

impl Path {
    pub fn from_i32(v: i32) -> Self {
        [Path::Idle, Path::HorizontalBefore, Path::DirectionToMove, Path::Tilting, Path::Moving, Path::HorizontalAfter, Path::FinalDirection].get(v as usize).copied().unwrap_or(Path::Idle)
    }
}

/// Числа прототипа (`Boss03PrototypeInfo`): углы — в радианах, `PathTrackTiltAngle` в прототипе — в градусах.
#[derive(Clone, Debug)]
pub struct Props {
    pub drones: Vec<String>,
    pub max_drones: usize,
    pub max_health: f32,
    pub max_horiz_ang_vel: f32,
    pub horiz_ang_acc: f32,
    pub max_vert_ang_vel: f32,
    pub vert_ang_acc: f32,
    pub max_lin_vel: f32,
    pub lin_acc: f32,
    pub tilt: f32,
    pub max_shooting_time: f32,
    pub default_hover: f32,
    pub hover_for_drones: f32,
    /// Точка выпуска на модели отсека (`m_droneRelPosition`, `m_droneRelRotation`).
    pub drone_pos: Vec3,
    pub drone_rot: Quat,
}

impl Default for Props {
    /// `Boss03PrototypeInfo::Boss03PrototypeInfo`.
    fn default() -> Self {
        Props {
            drones: Vec::new(),
            max_drones: 1,
            max_health: 1.0,
            max_horiz_ang_vel: 0.0,
            horiz_ang_acc: 0.0,
            max_vert_ang_vel: 0.0,
            vert_ang_acc: 0.0,
            max_lin_vel: 0.0,
            lin_acc: 0.0,
            tilt: 0.0,
            max_shooting_time: 1.0,
            default_hover: 10.0,
            hover_for_drones: 10.0,
            drone_pos: Vec3::ZERO,
            drone_rot: Quat::IDENTITY,
        }
    }
}

/// Что босс видит вокруг на этом шаге.
pub struct Ctx<'a> {
    /// Машина игрока (`GetVehicleControlledByPlayer`).
    pub player: Option<Vec3>,
    /// Часть в гнезде ещё на месте (`_GetBossPartByName`).
    pub has_part: &'a dyn Fn(&str) -> bool,
    /// Машин в команде дронов (`m_droneTeam->GetNumVehicles`).
    pub drones: usize,
    /// Действие, которое сейчас играет отсек выпуска (`GetNodeRealAnimAction`; встала на последнем кадре — нет).
    pub spawner_action: Option<usize>,
    pub rand: &'a mut Rand,
    /// Копия пути камеры по имени (`Cinematic::Load("camera_paths.xml")` + `GetPathByName`).
    pub fly_path: &'a mut dyn FnMut(&str) -> Option<CameraPath>,
}

/// Что босс велит на этом шаге.
#[derive(Default, Debug)]
pub struct Out {
    /// `SetNodeAction(действие, true)` части в гнезде.
    pub actions: Vec<(&'static str, usize)>,
    /// `SetAnimationStopped` части.
    pub stopped: Vec<(&'static str, bool)>,
    /// Выпустить дрона этого прототипа (`_SpawnDroneNow`).
    pub drone: Option<String>,
    /// Гибель (`_SetLiveStatus(LIVE_DEAD)`): остов, все части разлетаются, объект убирается.
    pub dead: bool,
    /// Навести орудия на игрока и стрелять (`WeaponFirer::AimAndFireFromWeapons`).
    pub aim: bool,
}

/// Дирижабль (`ai::Boss03`).
#[derive(Clone, Debug)]
pub struct Boss03 {
    pub props: Props,
    pub pos: Vec3,
    pub rot: Quat,
    pub health: f32,
    pub lin_vel: Vec3,
    pub rel_ang_vel: Vec3,
    /// Где выпускать дронов и откуда стрелять — над землёй на `HoverForPlacingDrones` и `DefaultHover`.
    pub drone_points: Vec<Vec3>,
    pub shoot_points: Vec<Vec3>,
    pub live: Live,
    pub drone: Drone,
    pub drone_timeout: f32,
    pub shooting_timeout: f32,
    pub path: Path,
    pub destination: Vec3,
    pub direction: Vec3,
    /// Путь облёта с крыльями (`PathNameForFlyingWithWings`) и его копия от нынешнего места.
    pub path_name: String,
    pub fly_path: Option<CameraPath>,
    pub fly_time: f32,
    /// Наибольшая прочность ключевых частей (`m_keyPartsMaxDurability`).
    pub key_max: f32,
    /// Гнёзда частей, которые сейчас бьются (`Boss03Part::m_bIsDamageable`).
    pub damageable: Vec<String>,
}

/// Шаг движения к `destination` с разгоном до `max_velocity`, полётом и торможением ровно на цели
/// (`GetSmoothAcceleratedValue`): дошёл ли, новое место и скорость.
pub fn smooth_accelerated(dt: f32, destination: f32, position: f32, velocity: f32, acceleration: f32, max_velocity: f32) -> (bool, f32, f32) {
    let mut delta = destination - position;
    if delta.abs() < 0.009_999_999_8 {
        return (true, destination, 0.0);
    }
    if max_velocity < 0.001 || acceleration < 0.001 {
        return (false, position, 0.0);
    }
    let (mut velocity, mut position, mut destination) = (velocity, position, destination);
    let mut flipped = false;
    if delta < 0.0 {
        (delta, velocity, position, destination, flipped) = (-delta, -velocity, -position, -destination, true);
    }
    let brake_work = delta * acceleration;
    let reachable = (velocity as f64 * velocity as f64 * 0.5 + brake_work as f64).sqrt() as f32;
    let (mut new_pos, mut new_vel);
    if reachable > velocity - 0.000_099_999_997 || velocity < 0.0 {
        let top = reachable.min(max_velocity);
        let accel_time = dt.min((top - velocity) * (1.0 / acceleration));
        new_pos = (accel_time * acceleration * 0.5 + velocity) * accel_time + position;
        let reached = accel_time * acceleration + velocity;
        new_vel = reached;
        let rest = dt - accel_time;
        let cruise_limit = ((destination - top * top / (acceleration * 2.0)) - new_pos) / top;
        let cruise = rest.min(cruise_limit);
        let cruise_pos = reached * cruise + new_pos;
        let brake = (rest - cruise).min((1.0 / acceleration) * new_vel);
        new_pos = (new_vel - brake * acceleration * 0.5) * brake + cruise_pos;
        new_vel -= brake * acceleration;
    } else {
        let disc = (velocity as f64 * velocity as f64) as f32 - brake_work * 2.0;
        let stop = ((disc.max(0.0) as f64).sqrt() + velocity as f64) / acceleration as f64;
        let brake = if dt as f64 > stop { stop as f32 } else { dt };
        new_pos = (velocity - brake * acceleration * 0.5) * brake + position;
        new_vel = velocity - brake * acceleration;
    }
    let mut arrived = false;
    if (new_pos - destination) * (position - destination) <= 0.0 && new_vel.abs() < 0.009_999_999_8 {
        (new_pos, new_vel, arrived) = (destination, 0.0, true);
    }
    if flipped {
        (new_pos, new_vel) = (-new_pos, -new_vel);
    }
    (arrived, new_pos, new_vel)
}

/// `IntRandom(n)`: `n * rand() / 0x8000`.
fn int_random(rand: &mut Rand, n: usize) -> usize {
    (n as u64 * rand.next() as u64 / 0x8000) as usize
}

fn direction(from: Vec3, to: Vec3) -> Vec3 {
    (to - from).normalize_or_zero()
}

impl Boss03 {
    /// `Boss03::Boss03` + `LoadFromXML`: стоит без дела (`LIVE_IDLE`), ни одна часть не бьётся.
    pub fn new(props: Props, pos: Vec3, rot: Quat, path_name: String, drone_points: Vec<Vec3>, shoot_points: Vec<Vec3>, key_max: f32) -> Self {
        Boss03 {
            health: props.max_health,
            props,
            pos,
            rot,
            lin_vel: Vec3::ZERO,
            rel_ang_vel: Vec3::ZERO,
            drone_points,
            shoot_points,
            live: Live::Idle,
            drone: Drone::Deciding,
            drone_timeout: 0.0,
            shooting_timeout: 0.0,
            path: Path::Idle,
            destination: Vec3::ZERO,
            direction: Vec3::Z,
            path_name,
            fly_path: None,
            fly_time: 0.0,
            key_max,
            damageable: Vec::new(),
        }
    }

    pub fn is_damageable(&self, slot: &str) -> bool {
        self.damageable.iter().any(|s| s.eq_ignore_ascii_case(slot))
    }

    fn set_damageable(&mut self, slot: &str) {
        if !self.is_damageable(slot) {
            self.damageable.push(slot.to_string());
        }
    }

    /// Здоровье для окна босса (`GetHealth`, `GetMaxHealth`): прочность уцелевших ключевых частей и её наибольшее.
    pub fn health_of(&self, durability: &dyn Fn(&str) -> Option<f32>) -> (f32, f32) {
        (KEY_PARTS.iter().filter_map(|s| durability(s)).sum(), self.key_max)
    }

    /// `NoticePlayer` (скрипт после ролика): отсек начинает биться, босс выпускает дронов.
    pub fn notice_player(&mut self) {
        if self.live == Live::Idle {
            self.set_damageable(DRONE_SPAWNER);
            self.live = Live::PlacingDrones;
        }
    }

    /// `StartPlacingDrone`: команда дронов не полна — отсек открывается.
    pub fn start_placing_drone(&mut self, drones: usize, out: &mut Out) -> bool {
        if drones >= self.props.max_drones {
            return false;
        }
        self.set_drone(Drone::StartPlacing, None, out);
        true
    }

    /// `StartMoving`: лететь в точку и встать в направлении.
    pub fn start_moving(&mut self, destination: Vec3, final_direction: Vec3) {
        self.destination = destination;
        self.direction = final_direction;
        self.path = Path::HorizontalBefore;
    }

    /// `Boss03::Update`.
    pub fn update(&mut self, dt: f32, ctx: &mut Ctx) -> Out {
        let mut out = Out::default();
        if dt <= 0.0 {
            return out;
        }
        match self.live {
            Live::PlacingDrones => {
                if (ctx.has_part)(DRONE_SPAWNER) {
                    self.update_placing(dt, ctx, &mut out);
                } else {
                    self.set_live(Live::FightingWithWings, ctx, &mut out);
                }
            }
            Live::FightingWithWings => {
                if !(ctx.has_part)(WING01) && !(ctx.has_part)(WING02) {
                    self.set_live(Live::Dead, ctx, &mut out);
                } else {
                    self.update_fighting(dt, ctx);
                }
            }
            Live::SmallHelicopter => {
                if self.health <= 0.0 {
                    self.set_live(Live::Dead, ctx, &mut out);
                }
            }
            Live::Dead | Live::Idle => {}
        }
        out.aim = !matches!(self.live, Live::Idle | Live::Dead);
        out
    }

    /// `_SetLiveStatus`.
    fn set_live(&mut self, live: Live, ctx: &mut Ctx, out: &mut Out) {
        match live {
            Live::PlacingDrones => self.set_damageable(DRONE_SPAWNER),
            Live::FightingWithWings => {
                out.stopped.push((MAIN, false));
                self.set_damageable(WING01);
                self.set_damageable(WING02);
                self.recalc_fly_path(ctx);
            }
            Live::Dead => out.dead = true,
            Live::SmallHelicopter | Live::Idle => {}
        }
        self.live = live;
    }

    /// Лететь к случайной точке стрельбы, глядя по пути (`DRONE_FLYING_TO_SHOOT`).
    fn fly_to_shoot(&mut self, ctx: &mut Ctx, out: &mut Out) {
        out.stopped.push((MAIN, false));
        if !self.shoot_points.is_empty() {
            let to = self.shoot_points[int_random(ctx.rand, self.shoot_points.len())];
            self.start_moving(to, direction(self.pos, to));
        }
        self.drone = Drone::FlyingToShoot;
    }

    /// `_UpdateLivePlacingDrones`: к случайной точке выпуска, отсек открывается и выпускает дрона, потом — к
    /// случайной точке стрельбы и лицом к игроку на время. Команда полна — только стреляет.
    fn update_placing(&mut self, dt: f32, ctx: &mut Ctx, out: &mut Out) {
        match self.drone {
            Drone::Deciding => {
                if ctx.drones >= self.props.max_drones {
                    self.fly_to_shoot(ctx, out);
                } else {
                    self.set_drone(Drone::FlyingToSpawn, Some(ctx), out);
                }
            }
            Drone::FlyingToSpawn => {
                self.track_path(dt);
                if self.path == Path::Idle {
                    self.set_drone(Drone::StartPlacing, Some(ctx), out);
                }
            }
            Drone::StartPlacing => {
                if ctx.spawner_action != Some(crate::anim::MOVE1) {
                    self.spawn_drone(ctx, out);
                    self.drone_timeout = DRONE_PLACING_TIME;
                    self.drone = Drone::PlacingNow;
                }
            }
            Drone::PlacingNow => {
                self.drone_timeout -= dt;
                if self.drone_timeout < 0.0 {
                    out.actions.push((DRONE_SPAWNER, crate::anim::MOVE2));
                    self.drone = Drone::EndPlacing;
                }
            }
            Drone::EndPlacing => {
                if ctx.spawner_action != Some(crate::anim::MOVE2) {
                    self.fly_to_shoot(ctx, out);
                }
            }
            Drone::FlyingToShoot => {
                self.track_path(dt);
                if self.path == Path::Idle {
                    self.shooting_timeout = (ctx.rand.unit() * 0.3 + 0.699_999_99) * self.props.max_shooting_time;
                    self.drone = Drone::Shooting;
                }
            }
            Drone::Shooting => {
                if let Some(player) = ctx.player {
                    self.proceed_horizontal(dt, Vec3::new(player.x - self.pos.x, 0.0, player.z - self.pos.z));
                    self.shooting_timeout -= dt;
                    if self.shooting_timeout < 0.0 {
                        self.drone = Drone::Deciding;
                    }
                }
            }
        }
    }

    /// `_SetDroneSpawningStatus`. Без `ctx` (из скрипта) случайных точек нет — только то, что от них не зависит.
    fn set_drone(&mut self, status: Drone, ctx: Option<&mut Ctx>, out: &mut Out) {
        match status {
            Drone::FlyingToSpawn => {
                out.stopped.push((MAIN, false));
                if let Some(ctx) = ctx {
                    if !self.drone_points.is_empty() {
                        let to = self.drone_points[int_random(ctx.rand, self.drone_points.len())];
                        self.start_moving(to, direction(self.pos, to));
                    }
                }
            }
            Drone::StartPlacing => {
                out.stopped.push((MAIN, true));
                out.actions.push((DRONE_SPAWNER, crate::anim::MOVE1));
            }
            Drone::EndPlacing => out.actions.push((DRONE_SPAWNER, crate::anim::MOVE2)),
            Drone::Deciding | Drone::PlacingNow | Drone::FlyingToShoot | Drone::Shooting => {}
        }
        self.drone = status;
    }

    /// `_SpawnDroneNow`: случайный прототип дронов, пока команда не полна.
    fn spawn_drone(&mut self, ctx: &mut Ctx, out: &mut Out) {
        if self.props.drones.is_empty() || ctx.drones >= self.props.max_drones {
            return;
        }
        let idx = ((self.props.drones.len() as u64 * ctx.rand.next() as u64) >> 15) as usize;
        out.drone = self.props.drones.get(idx).cloned();
    }

    /// `_UpdateLiveFightingWithWings`: путь облёта снова и снова, лицом к игроку.
    fn update_fighting(&mut self, dt: f32, ctx: &mut Ctx) {
        if self.fly_path.is_none() {
            self.recalc_fly_path(ctx);
        }
        if let Some(p) = self.fly_path.as_ref() {
            if let Some((pos, _, _)) = p.camera_for_time(self.fly_time, 1.0) {
                self.pos = pos;
            }
            self.fly_time += dt;
            if self.fly_time >= p.full_time {
                self.recalc_fly_path(ctx);
            }
        }
        self.look_at_player(dt, ctx.player);
    }

    /// `_RecalcFlyPath`: копия пути от нынешнего места, время — по наибольшей скорости.
    fn recalc_fly_path(&mut self, ctx: &mut Ctx) {
        self.fly_path = (ctx.fly_path)(&self.path_name).map(|mut p| {
            p.insert(0, PathState { point: self.pos, rot: self.rot, zoom: 1.0, speed: 1.0, fly_time: 0.0 });
            p.calc_full_length(1);
            p.full_time = p.full_length / self.props.max_lin_vel;
            p.calc_fly_times(1);
            p
        });
        self.fly_time = 0.0;
    }

    /// `_UpdatePathTracking`.
    fn track_path(&mut self, dt: f32) {
        match self.path {
            Path::Idle => {}
            Path::HorizontalBefore => {
                if self.proceed_vertical(dt, 0.0) {
                    (self.rel_ang_vel, self.path) = (Vec3::ZERO, Path::DirectionToMove);
                }
            }
            Path::DirectionToMove => {
                if self.proceed_horizontal(dt, self.destination - self.pos) {
                    (self.rel_ang_vel, self.path) = (Vec3::ZERO, Path::Tilting);
                }
            }
            Path::Tilting => {
                if self.proceed_vertical(dt, -self.props.tilt) {
                    (self.rel_ang_vel, self.path) = (Vec3::ZERO, Path::Moving);
                }
            }
            Path::Moving => {
                let to = self.destination - self.pos;
                let dist = to.length();
                let dir = to.normalize_or_zero();
                let cur = self.lin_vel.dot(dir);
                let (arrived, step, vel) = smooth_accelerated(dt, dist, 0.0, cur, self.props.lin_acc, self.props.max_lin_vel);
                self.lin_vel = dir * vel;
                self.pos += dir * step;
                if arrived {
                    (self.lin_vel, self.path) = (Vec3::ZERO, Path::HorizontalAfter);
                }
            }
            Path::HorizontalAfter => {
                if self.proceed_vertical(dt, 0.0) {
                    (self.rel_ang_vel, self.path) = (Vec3::ZERO, Path::FinalDirection);
                }
            }
            Path::FinalDirection => {
                if self.proceed_horizontal(dt, self.direction) {
                    (self.rel_ang_vel, self.path) = (Vec3::ZERO, Path::Idle);
                }
            }
        }
    }

    /// `_ProceedSettingVerticalAngle`: тангаж вокруг своей левой оси; дошёл ли до угла.
    fn proceed_vertical(&mut self, dt: f32, desired: f32) -> bool {
        let dir = self.rot * Vec3::Z;
        let angle = (dir.y / dir.length()).asin();
        let p = &self.props;
        let (reached, new_angle, vel) = smooth_accelerated(dt, desired, angle, self.rel_ang_vel.x, p.vert_ang_acc, p.max_vert_ang_vel);
        self.rel_ang_vel.x = vel;
        self.rot = (self.rot * Quat::from_axis_angle(LEFT, new_angle - angle)).normalize();
        reached
    }

    /// `_ProceedSettingHorizontalDirection`: рыск вокруг вертикали мира; смотрит ли уже по `desired`.
    fn proceed_horizontal(&mut self, dt: f32, desired: Vec3) -> bool {
        let dir = self.rot * Vec3::Z;
        let to_local = Quat::from_axis_angle(Vec3::Y, -dir.x.atan2(dir.z));
        let rel = to_local * desired;
        let destination = rel.x.atan2(rel.z);
        let p = &self.props;
        let (reached, new_angle, vel) = smooth_accelerated(dt, destination, 0.0, self.rel_ang_vel.y, p.horiz_ang_acc, p.max_horiz_ang_vel);
        self.rel_ang_vel.y = vel;
        self.rot = (Quat::from_axis_angle(Vec3::Y, new_angle) * self.rot).normalize();
        reached
    }

    /// `_UpdateLookAtPlayer`: к игроку по рыску и тангажу, тангаж — не круче наклона пути.
    fn look_at_player(&mut self, dt: f32, player: Option<Vec3>) {
        let Some(player) = player else { return };
        let to = player - self.pos;
        self.proceed_horizontal(dt, to);
        let angle = to.y.atan2((to.x * to.x + to.z * to.z).sqrt());
        let angle = crate::cpp::clamp(angle, -self.props.tilt, self.props.tilt);
        self.proceed_vertical(dt, angle);
    }
}

/// Стадия крана (`BossMetalArm::AttackState`) и руки платформы (`BossArm::AttackState`: у неё 1 — занята своим
/// действием, `ATTACK_CUSTOM`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attack {
    Idle = 0,
    NoticedPlayer = 1,
    Charging = 2,
    Attacking = 3,
}

impl Attack {
    pub fn from_i32(v: i32) -> Self {
        [Attack::Idle, Attack::NoticedPlayer, Attack::Charging, Attack::Attacking].get(v as usize).copied().unwrap_or(Attack::Idle)
    }
}

/// Числа прототипа крана (`BossMetalArmPrototypeInfo`): поворот, рад/с; кадр подхвата груза; броски — действие и
/// кадр, на котором груз уходит из руки; прототипы грузов; сколько взорванных в руке грузов его убивают.
#[derive(Clone, Debug)]
pub struct ArmProps {
    pub turning_speed: f32,
    pub frame_to_pick_up: usize,
    pub load_point: String,
    pub attacks: Vec<(usize, usize)>,
    pub loads: Vec<String>,
    pub loads_to_die: u32,
    pub explosion_effect: String,
}

/// Кран (`ai::BossMetalArm`, `r1m4`): стоит, пока враждебная машина игрока не подъедет ближе 100 м; замахивается,
/// потом по кругу — к своему направлению покоя, подхват груза на кадре `FrameToPickUpLoad`, поворот к игроку и бросок
/// на кадре `FrameToReleaseLoad` случайного броска. Груз, взорванный у него в руке, — урон; `NumExplodedLoadsToDie`
/// таких — гибель.
#[derive(Clone, Debug)]
pub struct MetalArm {
    pub props: ArmProps,
    /// Куда смотрит (по горизонту) и куда смотрит в покое (`m_dirForCharging`).
    pub dir: Vec3,
    pub rest_dir: Vec3,
    pub state: Attack,
    pub cur_attack: Option<usize>,
    /// Груз в руке (номер объекта), сколько грузов взорвалось в руке, взорвался ли нынешний.
    pub load: Option<i32>,
    pub exploded: u32,
    pub cur_exploded: bool,
    /// Рука платформы (`BossArm`): сама игрока не замечает (её ведёт `Boss02`), направление покоя ставит хозяин,
    /// `loads_to_die` — `CriticalNumExplodedLoads` (дошло — счёт с нуля, хозяину — следующая стадия).
    pub part: bool,
}

/// Что кран видит на этом шаге: игрока (только враждебного), ход своей анимации.
pub struct ArmCtx<'a> {
    pub player: Option<Vec3>,
    pub pos: Vec3,
    /// Действие, которое сейчас играет (встала — `None`), кадр текущей анимации, кадров в ней; есть ли анимация вовсе.
    pub real_action: Option<usize>,
    pub frame: usize,
    pub frames: usize,
    pub animated: bool,
    pub rand: &'a mut Rand,
}

/// Что кран велит: действие анимации (`SetNodeAction(…, false)`), завести груз (прототип), бросить его в игрока,
/// держать груз на точке руки, уронить его (`ATTACK_IDLE`: физика, взрыв при касании).
#[derive(Default, Debug)]
pub struct ArmOut {
    pub action: Option<usize>,
    pub pick_up: Option<String>,
    pub throw_at: Option<Vec3>,
    pub hold: bool,
    pub drop: bool,
}

impl MetalArm {
    /// `BossMetalArm::LoadFromXML`: направление покоя — поставленное, по горизонту.
    pub fn new(props: ArmProps, dir: Vec3) -> Self {
        let flat = Vec3::new(dir.x, 0.0, dir.z).normalize_or(Vec3::Z);
        MetalArm { props, dir: flat, rest_dir: flat, state: Attack::Idle, cur_attack: None, load: None, exploded: 0, cur_exploded: false, part: false }
    }

    /// Рука платформы (`BossArm`): смотрит, куда смотрит платформа.
    pub fn part(props: ArmProps, dir: Vec3) -> Self {
        MetalArm { part: true, ..MetalArm::new(props, dir) }
    }

    /// Здоровье для окна босса (`GetHealth`, `GetMaxHealth`): сколько грузов ещё надо взорвать, из скольких.
    pub fn health(&self) -> (f32, f32) {
        let max = self.props.loads_to_die as f32;
        (max - self.exploded as f32, max)
    }

    /// `BossMetalArm::Update`; `None` у игрока — его нет или он не враг: кран стоит.
    pub fn update(&mut self, dt: f32, ctx: &mut ArmCtx) -> ArmOut {
        let mut out = ArmOut::default();
        let Some(player) = ctx.player else { return out };
        let to_player = player - ctx.pos;
        match self.state {
            Attack::Idle => {
                if !self.part && to_player.length() < 100.0 {
                    self.set_state(Attack::NoticedPlayer, ctx.animated, ctx.rand, &mut out);
                }
            }
            Attack::NoticedPlayer if self.part => {}
            Attack::NoticedPlayer => {
                self.turn_to(self.rest_dir, dt);
                if ctx.frame as i64 > ctx.frames as i64 - 10 {
                    self.set_state(Attack::Charging, ctx.animated, ctx.rand, &mut out);
                }
            }
            Attack::Charging => {
                self.turn_to(self.rest_dir, dt);
                if self.load.is_none() && !self.cur_exploded && ctx.frame > self.props.frame_to_pick_up && !self.props.loads.is_empty() {
                    let idx = (self.props.loads.len() as u64 * ctx.rand.next() as u64 / 0x8000) as usize;
                    out.pick_up = self.props.loads.get(idx).cloned();
                }
                out.hold = self.load.is_some() || out.pick_up.is_some();
                if ctx.real_action != Some(crate::anim::STAND2) {
                    self.set_state(Attack::Attacking, ctx.animated, ctx.rand, &mut out);
                }
            }
            Attack::Attacking => {
                self.turn_to(to_player, dt);
                out.hold = self.load.is_some();
                let release = self.cur_attack.and_then(|a| self.props.attacks.get(a)).map_or(usize::MAX, |a| a.1);
                if self.load.is_some() && ctx.frame > release {
                    out.throw_at = Some(player);
                    self.load = None;
                }
                if ctx.real_action == Some(crate::anim::STAND2) {
                    self.set_state(Attack::Charging, ctx.animated, ctx.rand, &mut out);
                }
            }
        }
        out
    }

    /// `_SetAttackState`; `animated` — есть ли у модели анимация.
    pub fn set_state(&mut self, state: Attack, animated: bool, rand: &mut Rand, out: &mut ArmOut) {
        self.state = state;
        self.cur_attack = None;
        match state {
            Attack::NoticedPlayer if self.part => {}
            Attack::NoticedPlayer => {
                println!("Boss noticed player");
                if !animated {
                    println!("Error: BossMetalArm has no animation");
                    self.set_state(Attack::Charging, animated, rand, out);
                }
            }
            Attack::Charging => {
                println!("Boss is charging");
                out.action = Some(crate::anim::STAND2);
                self.cur_exploded = false;
            }
            Attack::Attacking => {
                println!("Boss is attacking");
                let n = ((self.props.attacks.len() as u64 * rand.next() as u64) >> 15) as usize;
                self.cur_attack = Some(n);
                out.action = self.props.attacks.get(n).map(|a| a.0);
            }
            // Груз из руки — падает и взрывается при касании.
            Attack::Idle => out.drop |= self.load.take().is_some(),
        }
    }

    /// Груз в руке взорвался (`_OnObjectDie`): ещё один; хватит — у крана гибель, у руки платформы — счёт с нуля и
    /// следующая стадия хозяина (`GE_BOSS_CRITICAL_LOADS_EXPLODED`). `true` — хватило.
    pub fn load_exploded(&mut self) -> bool {
        self.exploded += 1;
        self.load = None;
        self.cur_exploded = true;
        let enough = self.exploded >= self.props.loads_to_die;
        if enough && self.part {
            self.exploded = 0;
        }
        enough
    }

    /// `_TurnToDir`: по горизонту к `desired`, не быстрее `TurningSpeed`.
    pub fn turn_to(&mut self, desired: Vec3, dt: f32) {
        let want = Vec3::new(desired.x, 0.0, desired.z).normalize_or_zero();
        let dir = Vec3::new(self.dir.x, 0.0, self.dir.z).normalize_or_zero();
        let turn = dir.cross(want);
        if turn.length_squared() < 0.001 {
            return;
        }
        let angle = dir.dot(want).clamp(-1.0, 1.0).acos().min(self.props.turning_speed * dt);
        self.dir = Quat::from_axis_angle(turn.normalize(), angle) * dir;
    }
}

/// Своё действие руки платформы (`Boss02Arm::CustomState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Custom {
    None = 0,
    Moving = 1,
    Block = 2,
    Dying = 3,
}

impl Custom {
    pub fn from_i32(v: i32) -> Self {
        [Custom::None, Custom::Moving, Custom::Block, Custom::Dying].get(v as usize).copied().unwrap_or(Custom::None)
    }
}

/// Числа платформы и её руки (`Boss02PrototypeInfo`, `Boss02ArmPrototypeInfo`): скорость; стадии — прототипы грузов
/// и куда ехать (в мире); сколько стадий у прототипа (с добавленной пустой — по ним наибольшее здоровье); кадры
/// подхвата и отпускания контейнера — когда рука перегораживает им дорогу и когда гибнет; действия для этого.
#[derive(Clone, Debug)]
pub struct Boss02Props {
    pub speed: f32,
    pub states: Vec<(Vec<String>, Vec3)>,
    pub prototype_states: usize,
    pub pick_block: usize,
    pub release_block: usize,
    pub pick_die: usize,
    pub release_die: usize,
    pub action_block: usize,
    pub action_die: usize,
}

/// Платформа с рукой (`ai::Boss02`, `r2m1`, Париж): ждёт игрока ближе 100 м, рука ставит контейнер поперёк дороги;
/// дальше по стадиям — едет к точке стадии и бросает оттуда её грузы, пока у руки не взорвут
/// `CriticalNumExplodedLoads` грузов; за последней стадией (пустой) — гибель: рука швыряет контейнер с размаха.
/// Рука — `MetalArm` с `part` (`Boss02Arm` поверх `BossArm`), её ведёт эта логика.
#[derive(Clone, Debug)]
pub struct Boss02 {
    pub props: Boss02Props,
    /// −2 — ждёт игрока, −1 — перегораживает дорогу, дальше — номер стадии.
    pub num_state: i32,
    pub moving: bool,
    pub velocity: Vec3,
    pub custom: Custom,
    /// Контейнер (номер объекта) и включены ли эффекты руки (`m_bEffectsEnabled`: после гибели — нет).
    pub container: Option<i32>,
    pub effects: bool,
}

/// Что видит платформа: машину игрока (любую — `GetVehicleControlledByPlayer`), своё место и поворот, кадр анимации
/// руки.
pub struct Boss02Ctx<'a> {
    pub player: Option<Vec3>,
    pub pos: Vec3,
    pub rot: Quat,
    pub frame: usize,
    pub rand: &'a mut Rand,
}

/// Что платформа велит: руке (её `ArmOut`: действие, бросить груз), себе — действие (`SetNodeAction(…, true)`) и
/// куда встать (по горизонту), контейнеру — в руку (твёрдым, `COLLIDE_NORMAL`, без физики), держать на точке руки,
/// оставить где есть (перегородил), бросить с размаха (`EnablePhysics`); руке — эффекты выключить (`DEATH2`) и
/// прыгнуть на кадр; гибель (`_SetDeadStatus`).
#[derive(Default, Debug)]
pub struct Boss02Out {
    pub arm: ArmOut,
    pub platform_action: Option<usize>,
    pub step_to: Option<Vec3>,
    pub pick_container: bool,
    pub hold_container: bool,
    pub leave_container: bool,
    pub throw_container: bool,
    pub effects_off: bool,
    pub arm_frame: Option<usize>,
    pub dead: bool,
}

impl Boss02 {
    pub fn new(props: Boss02Props) -> Self {
        Boss02 { props, num_state: -2, moving: false, velocity: Vec3::ZERO, custom: Custom::None, container: None, effects: true }
    }

    /// Здоровье для окна (`GetHealth`, `GetMaxHealth`): каждая стадия стоит `CriticalNumExplodedLoads` взорванных
    /// грузов; наибольшее — по стадиям прототипа (с добавленной пустой).
    pub fn health(&self, arm: &MetalArm) -> (f32, f32) {
        let critical = arm.props.loads_to_die as i32;
        let max = (self.props.prototype_states as i32 * critical) as f32;
        (max - (arm.exploded as i32 + critical * self.num_state) as f32, max)
    }

    /// `Boss02::Update`: ждёт игрока ближе 100 м; едет к точке стадии, пока не проедет её.
    pub fn update(&mut self, dt: f32, arm: &mut MetalArm, ctx: &mut Boss02Ctx) -> Boss02Out {
        let mut out = Boss02Out::default();
        let Some(player) = ctx.player else { return out };
        if self.num_state == -2 && player.distance(ctx.pos) < 100.0 {
            self.next_state(arm, ctx.pos, ctx.rand, &mut out);
            return out;
        }
        if !self.moving {
            return out;
        }
        let new = ctx.pos + self.velocity * dt;
        out.step_to = Some(new);
        // Проехал точку — она между старым и новым местом (по горизонту).
        let target = self.props.states.get(self.num_state as usize).map_or(new, |s| s.1);
        if (new.z - target.z) * (ctx.pos.z - target.z) + (new.x - target.x) * (ctx.pos.x - target.x) <= 0.0 {
            self.arrive(arm, new, ctx.rand, &mut out);
        }
        out
    }

    /// `Boss02Arm::Update` поверх `BossArm::Update`, пока рука занята своим (`ATTACK_CUSTOM`): едет — смотрит вперёд;
    /// перегораживает — на кадре `FrameToPickUpContainerForBlock` берёт контейнер, на `FrameToReleaseContainerForBlock`
    /// оставляет его где есть; гибнет — так же, но бросает его с размаха и гасит эффекты. Конец действия — следующая
    /// стадия (`GE_BOSS_ARM_ACTION_FINISHED`).
    pub fn update_arm(&mut self, dt: f32, arm: &mut MetalArm, ctx: &mut Boss02Ctx, out: &mut Boss02Out) {
        if arm.state != Attack::NoticedPlayer {
            return;
        }
        let forward = ctx.rot * Vec3::Z;
        let (pick, release) = match self.custom {
            Custom::None => return,
            Custom::Moving => {
                arm.turn_to(forward, dt);
                return;
            }
            Custom::Block => (self.props.pick_block, self.props.release_block),
            Custom::Dying => (self.props.pick_die, self.props.release_die),
        };
        arm.turn_to(forward, dt);
        if arm.load.is_none() && ctx.frame > pick {
            arm.load = self.container;
            out.pick_container = arm.load.is_some();
        }
        if arm.load.is_some() {
            out.hold_container = true;
            if ctx.frame > release {
                arm.load = None;
                let dying = self.custom == Custom::Dying;
                if dying {
                    out.throw_container = true;
                } else {
                    out.leave_container = true;
                }
                self.set_custom(Custom::None, arm, ctx.rand, out);
                if dying {
                    self.effects = false;
                    out.effects_off = true;
                }
                self.next_state(arm, ctx.pos, ctx.rand, out);
            }
        }
    }

    /// `NextState`: −1 — перегородить дорогу, дальше — к точке стадии; за последней — гибель руки, ещё дальше —
    /// гибель босса.
    pub fn next_state(&mut self, arm: &mut MetalArm, pos: Vec3, rand: &mut Rand, out: &mut Boss02Out) {
        self.num_state += 1;
        let n = self.num_state;
        if n == -1 {
            self.set_custom(Custom::Block, arm, rand, out);
            return;
        }
        let len = self.props.states.len() as i32;
        if n == len {
            self.set_custom(Custom::Dying, arm, rand, out);
        } else if n < len {
            if n >= 0 {
                let target = self.props.states[n as usize].1;
                self.set_move_position(target, pos, arm, rand, out);
            }
        } else {
            out.dead = true;
        }
    }

    /// `SetJustMovedContainerToBlock` (конец ролика): анимация перегораживания — за 100 кадров до отпускания
    /// контейнера; не начатое — начать.
    pub fn just_moved_to_block(&mut self, arm: &mut MetalArm, frame: usize, pos: Vec3, rand: &mut Rand, out: &mut Boss02Out) {
        if self.num_state > -1 {
            return;
        }
        let to = self.props.release_block.saturating_sub(100);
        if self.num_state == -1 && frame >= to {
            return;
        }
        if self.num_state < -1 {
            self.next_state(arm, pos, rand, out);
        }
        out.arm_frame = Some(to);
    }

    /// `_SetMovePosition`: к точке со скоростью `Speed`; ближе ~0,3 м — не едет (и ничто его дальше не сдвинет).
    fn set_move_position(&mut self, target: Vec3, pos: Vec3, arm: &mut MetalArm, rand: &mut Rand, out: &mut Boss02Out) {
        let to = Vec3::new(target.x - pos.x, 0.0, target.z - pos.z);
        if to.length_squared() <= 0.1 {
            return;
        }
        self.velocity = to.normalize() * self.props.speed;
        self.moving = true;
        self.stop_attack(arm, rand, out);
        self.set_custom(Custom::Moving, arm, rand, out);
        out.platform_action = Some(crate::anim::MOVE1);
    }

    /// `_SetMoveState(MOVE_IDLE)`: встать; на стадии — бросать её грузы, на последней — дальше.
    fn arrive(&mut self, arm: &mut MetalArm, pos: Vec3, rand: &mut Rand, out: &mut Boss02Out) {
        self.moving = false;
        self.velocity = Vec3::ZERO;
        out.platform_action = Some(crate::anim::STAND1);
        if self.num_state < 0 {
            return;
        }
        if self.num_state >= self.props.states.len() as i32 - 1 {
            self.next_state(arm, pos, rand, out);
        } else {
            // `BeginAttack`: грузы стадии, своё действие снято, бросок.
            arm.props.loads = self.props.states[self.num_state as usize].0.clone();
            self.set_custom(Custom::None, arm, rand, out);
            arm.set_state(Attack::Attacking, true, rand, &mut out.arm);
        }
    }

    /// `StopAttack`: грузов нет, своё действие снято, рука роняет груз (`ATTACK_IDLE`).
    fn stop_attack(&mut self, arm: &mut MetalArm, rand: &mut Rand, out: &mut Boss02Out) {
        arm.props.loads.clear();
        self.set_custom(Custom::None, arm, rand, out);
        arm.set_state(Attack::Idle, true, rand, &mut out.arm);
    }

    /// `_SetCustomState`: своё действие — рука занята им (`ATTACK_CUSTOM`) и играет его анимацию.
    fn set_custom(&mut self, custom: Custom, arm: &mut MetalArm, rand: &mut Rand, out: &mut Boss02Out) {
        self.custom = custom;
        if custom != Custom::None {
            arm.set_state(Attack::NoticedPlayer, true, rand, &mut out.arm);
        }
        out.arm.action = match custom {
            Custom::None => return,
            Custom::Moving => {
                println!("Boss begins moving");
                Some(crate::anim::ATTACK2)
            }
            Custom::Block => {
                println!("Boss begins moving container for block");
                Some(self.props.action_block)
            }
            Custom::Dying => {
                println!("Boss begins dying");
                Some(self.props.action_die)
            }
        };
    }
}

/// Стадия тарелки (`Boss04::Boss04State`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ufo {
    Waiting = 0,
    Action = 1,
    Dead = 2,
}

impl Ufo {
    pub fn from_i32(v: i32) -> Self {
        [Ufo::Waiting, Ufo::Action, Ufo::Dead].get(v as usize).copied().unwrap_or(Ufo::Waiting)
    }
}

/// Числа тарелки (`Boss04PrototypeInfo`): прототип дрона, через сколько секунд следующий (от и до), сколько их
/// наибольшее; точки выпуска на модели корпуса (`DroneSpawningLps`); части, что отлетают со сломанной станцией (по
/// порядку станций); пути дронов объекта сцены (`PathNamesForDrones`).
#[derive(Clone, Debug, Default)]
pub struct Boss04Props {
    pub drone: String,
    pub time_between: (f32, f32),
    pub max_drones: usize,
    pub drone_points: Vec<(Vec3, Quat)>,
    pub bindings: Vec<Vec<String>>,
    pub paths: Vec<String>,
}

/// Тарелка пришельцев (`ai::Boss04`, `r2m1`): корпус с частями и три станции вокруг. Ждёт скрипта (`NextState`),
/// потом выпускает дронов, пока их меньше `MaxDrones`; сломана станция — отлетают её части, сломаны все — гибель
/// (станции отпущены, дроны сбиты). Станции и дроны — свои объекты (`Boss04Station`, `Boss04Drone`).
#[derive(Clone, Debug)]
pub struct Boss04 {
    pub props: Boss04Props,
    pub state: Ufo,
    /// `SetTimeOut`: до следующего дрона.
    pub timeout: f32,
}

/// Что велит тарелка: выпустить дрона (точка выпуска в осях корпуса и путь), гибель.
#[derive(Default, Debug)]
pub struct Boss04Out {
    pub drone: Option<(Vec3, Quat, String)>,
    pub dead: bool,
}

impl Boss04 {
    pub fn new(props: Boss04Props) -> Self {
        Boss04 { props, state: Ufo::Waiting, timeout: 0.0 }
    }

    /// `CVector2::randomValue` времени между дронами.
    fn next_timeout(&self, rand: &mut Rand) -> f32 {
        let (a, b) = self.props.time_between;
        rand.next() as f32 * (a.max(b) - a.min(b)) * 0.000_030_518_509 + a.min(b)
    }

    /// `Boss04::Update`: в бою по таймеру — дрон, если их меньше наибольшего (`TimeOutFinished`: таймер тикает, пока
    /// он больше нуля).
    pub fn update(&mut self, dt: f32, drones: usize, rand: &mut Rand) -> Boss04Out {
        let mut out = Boss04Out::default();
        if self.state != Ufo::Action {
            return out;
        }
        if self.timeout > 0.0 {
            self.timeout -= dt;
            return out;
        }
        if drones < self.props.max_drones {
            out.drone = self.spawn(rand);
        }
        self.timeout = self.next_timeout(rand);
        out
    }

    /// `_SpawnDrone`: случайная точка выпуска, случайный путь.
    fn spawn(&self, rand: &mut Rand) -> Option<(Vec3, Quat, String)> {
        if self.props.drone_points.is_empty() {
            println!("Error: no drone spawning loadpoints for boss04");
            return None;
        }
        let (pos, rot) = self.props.drone_points[((self.props.drone_points.len() as u64 * rand.next() as u64) >> 15) as usize];
        let path = self.props.paths.get(((self.props.paths.len() as u64 * rand.next() as u64) >> 15) as usize).cloned().unwrap_or_default();
        Some((pos, rot, path))
    }

    /// `NextState`: ждёт → бой → гибель.
    pub fn next_state(&mut self, rand: &mut Rand) -> Boss04Out {
        let mut out = Boss04Out::default();
        match self.state {
            Ufo::Waiting => {
                self.state = Ufo::Action;
                self.timeout = self.next_timeout(rand);
            }
            Ufo::Action => {
                self.state = Ufo::Dead;
                out.dead = true;
            }
            Ufo::Dead => println!("Warning: setting DEAD state for Boss04 twice"),
        }
        out
    }

    /// `_OnBoss04StationDestroyed`: станция `index` сломана — части её привязки отлетают; сломаны все — гибель.
    pub fn station_destroyed(&mut self, index: usize, all: bool) -> (Vec<String>, bool) {
        let parts = self.props.bindings.get(index).cloned().unwrap_or_default();
        let dead = all && self.state != Ufo::Dead;
        if dead {
            self.state = Ufo::Dead;
        }
        (parts, dead)
    }
}

/// Дрон тарелки (`ai::Boss04Drone`): снова и снова летит свой путь (`camera_paths.xml`, копия от нынешнего места,
/// время — длина / `MaxLinearVelocity`), смотрит на игрока и стреляет в него; под рукой скрипта (`SetCustomControl`)
/// — стоит.
#[derive(Clone, Debug)]
pub struct Boss04Drone {
    pub path_name: String,
    pub fly_path: Option<CameraPath>,
    pub fly_time: f32,
    pub custom: bool,
    pub max_lin_vel: f32,
}

impl Boss04Drone {
    pub fn new(path_name: String, max_lin_vel: f32) -> Self {
        Boss04Drone { path_name, fly_path: None, fly_time: 0.0, custom: false, max_lin_vel }
    }

    /// `Boss04Drone::Update` (без гибели): место на пути, направление на игрока; `None` — под рукой скрипта.
    pub fn update(&mut self, dt: f32, pos: Vec3, rot: Quat, player: Option<Vec3>, fly_path: &mut dyn FnMut(&str) -> Option<CameraPath>) -> Option<(Vec3, Option<Vec3>)> {
        if self.custom {
            return None;
        }
        if self.fly_path.is_none() {
            self.recalc(pos, rot, fly_path);
        }
        let mut at = pos;
        if let Some(p) = self.fly_path.as_ref() {
            if let Some((p, _, _)) = p.camera_for_time(self.fly_time, 1.0) {
                at = p;
            }
        }
        self.fly_time += dt;
        if self.fly_path.as_ref().is_some_and(|p| self.fly_time >= p.full_time) {
            self.recalc(at, rot, fly_path);
        }
        Some((at, player.map(|p| (p - at).normalize_or_zero())))
    }

    /// `_RecalcFlyPath` (`SetFlyPathName` тоже): копия пути от нынешнего места.
    pub fn recalc(&mut self, pos: Vec3, rot: Quat, fly_path: &mut dyn FnMut(&str) -> Option<CameraPath>) {
        let v = self.max_lin_vel;
        self.fly_path = fly_path(&self.path_name).map(|mut p| {
            p.insert(0, PathState { point: pos, rot, zoom: 1.0, speed: 1.0, fly_time: 0.0 });
            p.calc_full_length(1);
            p.full_time = p.full_length / v;
            p.calc_fly_times(1);
            p
        });
        self.fly_time = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ufo(max_drones: usize) -> Boss04 {
        Boss04::new(Boss04Props {
            drone: "boss04drone".into(),
            time_between: (2.0, 4.0),
            max_drones,
            drone_points: vec![(Vec3::X, Quat::IDENTITY), (Vec3::Z, Quat::IDENTITY)],
            bindings: vec![vec!["PART01".into()], vec!["PART02".into()], vec!["PART03".into()]],
            paths: vec!["DroneA".into(), "DroneB".into()],
        })
    }

    /// Тарелка ждёт скрипта; в бою дрон выходит по таймеру 2–4 с и только пока их меньше `MaxDrones`.
    #[test]
    fn ufo_releases_drones_by_timer() {
        let mut rand = Rand::new(7);
        let mut b = ufo(2);
        assert!(b.update(10.0, 0, &mut rand).drone.is_none());
        b.next_state(&mut rand);
        assert_eq!(b.state, Ufo::Action);
        assert!((2.0..=4.0).contains(&b.timeout));
        let (mut t, mut released) = (0.0, Vec::new());
        while t < 20.0 {
            if let Some(d) = b.update(0.1, released.len(), &mut rand).drone {
                released.push((t, d));
            }
            t += 0.1;
        }
        assert_eq!(released.len(), 2);
        assert!(released[0].0 >= 2.0 && released[1].0 - released[0].0 >= 2.0);
        assert!(released.iter().all(|(_, (_, _, path))| path == "DroneA" || path == "DroneB"));
    }

    /// Сломана станция — отлетают её части; сломаны все — гибель один раз.
    #[test]
    fn ufo_dies_with_last_station() {
        let mut rand = Rand::new(1);
        let mut b = ufo(3);
        b.next_state(&mut rand);
        assert_eq!(b.station_destroyed(1, false), (vec!["PART02".to_string()], false));
        assert_eq!(b.station_destroyed(0, true), (vec!["PART01".to_string()], true));
        assert_eq!(b.state, Ufo::Dead);
        assert!(!b.station_destroyed(2, true).1);
        assert!(b.update(10.0, 0, &mut rand).drone.is_none());
    }

    /// Разгон, полёт и торможение доводят ровно до цели и с нулевой скоростью.
    #[test]
    fn smooth_reaches_destination() {
        let (mut pos, mut vel) = (0.0, 0.0);
        let mut arrived = false;
        for _ in 0..2000 {
            let (a, p, v) = smooth_accelerated(1.0 / 60.0, 100.0, pos, vel, 10.0, 40.0);
            (pos, vel, arrived) = (p, v, a);
            assert!(vel <= 40.0 + 1e-3, "не быстрее предела: {vel}");
            if arrived {
                break;
            }
        }
        assert!(arrived && (pos - 100.0).abs() < 1e-3 && vel == 0.0, "{pos} {vel}");
    }

    /// Кран: замечает игрока ближе 100 м, на конце анимации замахивается, подхватывает груз после кадра подхвата,
    /// на конце замаха бросает его в игрока на кадре броска и снова замахивается.
    #[test]
    fn arm_cycle() {
        let props = ArmProps { turning_speed: 0.5, frame_to_pick_up: 27, load_point: "LP_LOAD01".into(), attacks: vec![(crate::anim::ATTACK1, 91)], loads: vec!["load".into()], loads_to_die: 4, explosion_effect: String::new() };
        let mut arm = MetalArm::new(props, Vec3::Z);
        let mut rand = Rand::new(1);
        let mut step = |arm: &mut MetalArm, player: Vec3, real: Option<usize>, frame: usize, frames: usize| {
            let mut ctx = ArmCtx { player: Some(player), pos: Vec3::ZERO, real_action: real, frame, frames, animated: true, rand: &mut rand };
            arm.update(1.0 / 60.0, &mut ctx)
        };
        step(&mut arm, Vec3::new(0.0, 0.0, 150.0), Some(crate::anim::STAND1), 0, 1001);
        assert_eq!(arm.state, Attack::Idle, "дальше 100 м — стоит");
        step(&mut arm, Vec3::new(0.0, 0.0, -60.0), Some(crate::anim::STAND1), 500, 1001);
        assert_eq!(arm.state, Attack::NoticedPlayer);
        let out = step(&mut arm, Vec3::new(0.0, 0.0, -60.0), Some(crate::anim::STAND1), 995, 1001);
        assert_eq!((arm.state, out.action), (Attack::Charging, Some(crate::anim::STAND2)));
        let out = step(&mut arm, Vec3::new(0.0, 0.0, -60.0), Some(crate::anim::STAND2), 30, 173);
        assert_eq!(out.pick_up.as_deref(), Some("load"));
        arm.load = Some(7);
        let out = step(&mut arm, Vec3::new(0.0, 0.0, -60.0), None, 172, 173);
        assert_eq!((arm.state, out.action), (Attack::Attacking, Some(crate::anim::ATTACK1)));
        let out = step(&mut arm, Vec3::new(0.0, 0.0, -60.0), Some(crate::anim::ATTACK1), 95, 221);
        assert!(out.throw_at.is_some() && arm.load.is_none(), "бросок на кадре броска");
        step(&mut arm, Vec3::new(0.0, 0.0, -60.0), Some(crate::anim::STAND2), 0, 173);
        assert_eq!(arm.state, Attack::Charging);
        assert!(!arm.load_exploded() && !arm.load_exploded() && !arm.load_exploded() && arm.load_exploded(), "четвёртый взрыв в руке — гибель");
    }

    /// Тарелка: ждёт, потом дроны по таймеру до наибольшего; станции — части и гибель.
    #[test]
    fn ufo_cycle() {
        let props = Boss04Props {
            drone: "drone".into(),
            time_between: (5.0, 10.0),
            max_drones: 2,
            drone_points: vec![(Vec3::Y, Quat::IDENTITY)],
            bindings: vec![vec!["PART01".into()], vec!["PART07".into()], vec!["PART14".into()]],
            paths: vec!["dron1".into()],
        };
        let mut b = Boss04::new(props);
        let mut rand = Rand::new(1);
        assert!(b.update(1.0, 0, &mut rand).drone.is_none(), "ждёт");
        b.next_state(&mut rand);
        assert!(b.state == Ufo::Action && (5.0..=10.0).contains(&b.timeout));
        let mut spawned = 0;
        for _ in 0..60 * 30 {
            if b.update(1.0 / 60.0, spawned, &mut rand).drone.is_some() {
                spawned += 1;
            }
        }
        assert_eq!(spawned, 2, "не больше MaxDrones");
        assert_eq!(b.station_destroyed(1, false), (vec!["PART07".to_string()], false));
        assert_eq!(b.station_destroyed(0, true), (vec!["PART01".to_string()], true));
        assert_eq!(b.state, Ufo::Dead);
    }

    /// Платформа: перегородить дорогу, стадии, гибель руки и босса.
    #[test]
    fn platform_cycle() {
        let arm_props = ArmProps { turning_speed: 5.0, frame_to_pick_up: 70, load_point: "LP_LOAD01".into(), attacks: vec![(crate::anim::ATTACK1, 78)], loads: Vec::new(), loads_to_die: 2, explosion_effect: String::new() };
        let mut arm = MetalArm::part(arm_props, Vec3::Z);
        let a = Vec3::new(0.0, 0.0, 100.0);
        let props = Boss02Props {
            speed: 20.0,
            states: vec![(vec!["l1".into()], a), (vec!["l2".into()], a), (Vec::new(), Vec3::ZERO)],
            prototype_states: 3,
            pick_block: 157,
            release_block: 341,
            pick_die: 27,
            release_die: 441,
            action_block: crate::anim::STAND1,
            action_die: 10,
        };
        let mut b = Boss02::new(props);
        b.container = Some(9);
        let mut rand = Rand::new(1);
        let mut pos = Vec3::ZERO;
        let mut step = |b: &mut Boss02, arm: &mut MetalArm, pos: &mut Vec3, frame: usize| {
            let mut ctx = Boss02Ctx { player: Some(Vec3::new(0.0, 0.0, 50.0)), pos: *pos, rot: Quat::IDENTITY, frame, rand: &mut rand };
            let mut out = b.update(1.0 / 60.0, arm, &mut ctx);
            b.update_arm(1.0 / 60.0, arm, &mut ctx, &mut out);
            if let Some(p) = out.step_to {
                *pos = p;
            }
            out
        };
        assert_eq!(b.health(&arm), (10.0, 6.0), "до боя — больше наибольшего, как у оригинала");
        let out = step(&mut b, &mut arm, &mut pos, 0);
        assert_eq!((b.num_state, b.custom, out.arm.action), (-1, Custom::Block, Some(crate::anim::STAND1)), "игрок ближе 100 м — перегородить");
        let out = step(&mut b, &mut arm, &mut pos, 200);
        assert!(out.pick_container && arm.load == Some(9));
        let out = step(&mut b, &mut arm, &mut pos, 342);
        assert!(out.leave_container && arm.load.is_none());
        assert_eq!((b.num_state, b.custom, b.moving, out.platform_action), (0, Custom::Moving, true, Some(crate::anim::MOVE1)));
        let mut arrived = None;
        for _ in 0..60 * 10 {
            let out = step(&mut b, &mut arm, &mut pos, 0);
            if out.platform_action == Some(crate::anim::STAND1) {
                arrived = Some(out);
                break;
            }
        }
        let out = arrived.expect("доехал");
        assert!(pos.distance(a) < 0.5, "{pos:?}");
        assert_eq!((arm.state, arm.props.loads.clone(), out.arm.action), (Attack::Attacking, vec!["l1".to_string()], Some(crate::anim::ATTACK1)));
        assert!(!arm.load_exploded() && arm.load_exploded() && arm.exploded == 0, "второй взрыв — стадия, счёт с нуля");
        let mut out = Boss02Out::default();
        b.props.states[1].1 = pos;
        b.next_state(&mut arm, pos, &mut Rand::new(2), &mut out);
        assert_eq!((b.num_state, b.moving), (1, false), "та же точка — не едет");
        assert_eq!(b.health(&arm), (4.0, 6.0));
        b.next_state(&mut arm, pos, &mut Rand::new(2), &mut out);
        assert!(b.moving && b.num_state == 2);
        for _ in 0..60 * 10 {
            step(&mut b, &mut arm, &mut pos, 0);
            if b.custom == Custom::Dying {
                break;
            }
        }
        assert_eq!(b.num_state, 3, "последняя стадия — гибель руки");
        step(&mut b, &mut arm, &mut pos, 30);
        let out = step(&mut b, &mut arm, &mut pos, 442);
        assert!(out.throw_container && out.effects_off && out.dead && !b.effects);
    }

    /// Перелёт: выровняться, повернуться к цели, долететь, повернуться как велено.
    #[test]
    fn flies_to_point() {
        let props = Props { max_horiz_ang_vel: 2.0, horiz_ang_acc: 2.0, max_vert_ang_vel: 1.0, vert_ang_acc: 1.0, max_lin_vel: 40.0, lin_acc: 10.0, tilt: 20f32.to_radians(), ..Props::default() };
        let mut b = Boss03::new(props, Vec3::new(0.0, 50.0, 0.0), Quat::IDENTITY, String::new(), Vec::new(), Vec::new(), 0.0);
        b.start_moving(Vec3::new(100.0, 50.0, 0.0), Vec3::new(0.0, 0.0, -1.0));
        for _ in 0..60 * 60 {
            b.track_path(1.0 / 60.0);
            if b.path == Path::Idle {
                break;
            }
        }
        assert_eq!(b.path, Path::Idle);
        assert!(b.pos.distance(Vec3::new(100.0, 50.0, 0.0)) < 0.05, "{:?}", b.pos);
        let dir = b.rot * Vec3::Z;
        assert!(dir.z < -0.99, "смотрит, куда велено: {dir:?}");
    }
}
