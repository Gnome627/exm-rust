//! Боссы (`lib/server/objects/monsters/`). Дирижабль Оракула (`Boss03`, r1m3) — составной объект без физики:
//! его ведёт по воздуху своя логика (`Boss03::Update`), части — `Boss03Part` (бьются, только когда стадия
//! разрешила, и на нуле прочности отлетают). Стадии: сначала выпускает дронов, пока цел отсек выпуска `CAB04`,
//! потом облетает свой путь, пока цело хоть одно крыло, потом гибнет — части разлетаются, объект убирается.
//! Здесь — только логика: где босс, куда повёрнут, что велит частям и бою; тело, части и орудия — у
//! `drive::Unit` босса.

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
