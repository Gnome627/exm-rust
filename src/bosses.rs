//! Боссы (`lib/server/objects/monsters/`). Дирижабль Оракула (`Boss03`, r1m3) — составной объект без физики:
//! его ведёт по воздуху своя логика (`Boss03::Update`), части — `Boss03Part` (бьются, только когда стадия
//! разрешила, и на нуле прочности отлетают). Стадии: сначала выпускает дронов, пока цел отсек выпуска `CAB04`,
//! потом облетает свой путь, пока цело хоть одно крыло, потом гибнет — части разлетаются, объект убирается.
//! Кран (`BossMetalArm`, r1m4) — одна анимированная модель: подхватывает груз (`BossMetalArmLoad`) и бросает его в
//! игрока; убить его можно, только взорвав груз у него в руке.
//! Здесь — только логика: где босс, куда повёрнут, что велит частям и бою; тело, части и орудия — у
//! `drive::Unit` босса, кран и грузы — `drive::Arm`, `drive::ArmLoad`.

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
        let angle = to.y.atan2((to.x * to.x + to.z * to.z).sqrt()).clamp(-self.props.tilt, self.props.tilt);
        self.proceed_vertical(dt, angle);
    }
}

/// Стадия крана (`BossMetalArm::AttackState`).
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
/// держать груз на точке руки.
#[derive(Default, Debug)]
pub struct ArmOut {
    pub action: Option<usize>,
    pub pick_up: Option<String>,
    pub throw_at: Option<Vec3>,
    pub hold: bool,
}

impl MetalArm {
    /// `BossMetalArm::LoadFromXML`: направление покоя — поставленное, по горизонту.
    pub fn new(props: ArmProps, dir: Vec3) -> Self {
        let flat = Vec3::new(dir.x, 0.0, dir.z).normalize_or(Vec3::Z);
        MetalArm { props, dir: flat, rest_dir: flat, state: Attack::Idle, cur_attack: None, load: None, exploded: 0, cur_exploded: false }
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
                if to_player.length() < 100.0 {
                    self.set_state(Attack::NoticedPlayer, ctx, &mut out);
                }
            }
            Attack::NoticedPlayer => {
                self.turn_to(self.rest_dir, dt);
                if ctx.frame as i64 > ctx.frames as i64 - 10 {
                    self.set_state(Attack::Charging, ctx, &mut out);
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
                    self.set_state(Attack::Attacking, ctx, &mut out);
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
                    self.set_state(Attack::Charging, ctx, &mut out);
                }
            }
        }
        out
    }

    /// `_SetAttackState`.
    fn set_state(&mut self, state: Attack, ctx: &mut ArmCtx, out: &mut ArmOut) {
        self.state = state;
        self.cur_attack = None;
        match state {
            Attack::NoticedPlayer => {
                println!("Boss noticed player");
                if !ctx.animated {
                    println!("Error: BossMetalArm has no animation");
                    self.set_state(Attack::Charging, ctx, out);
                }
            }
            Attack::Charging => {
                println!("Boss is charging");
                out.action = Some(crate::anim::STAND2);
                self.cur_exploded = false;
            }
            Attack::Attacking => {
                println!("Boss is attacking");
                let n = ((self.props.attacks.len() as u64 * ctx.rand.next() as u64) >> 15) as usize;
                self.cur_attack = Some(n);
                out.action = self.props.attacks.get(n).map(|a| a.0);
            }
            Attack::Idle => {}
        }
    }

    /// Груз в руке взорвался (`_OnObjectDie`): ещё один; хватит — гибель (`true`).
    pub fn load_exploded(&mut self) -> bool {
        self.exploded += 1;
        self.load = None;
        self.cur_exploded = true;
        self.exploded >= self.props.loads_to_die
    }

    /// `_TurnToDir`: по горизонту к `desired`, не быстрее `TurningSpeed`.
    fn turn_to(&mut self, desired: Vec3, dt: f32) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
