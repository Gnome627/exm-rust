//! Общий водитель ИИ и внешних путей. Оценка коридора по физическому миру, торможение до поворота
//! и ограничение руля по скорости (решение пользователя 04.12.2026).

use crate::formats::xml;
use crate::physics;
use crate::level::Level;
use glam::{Quat, Vec3};
use std::path::Path;

mod bypass;
use bypass::Bypass;
mod recovery;
pub(crate) use recovery::{RecoveryFrame, RECOVERY_BUDGET};

const PLAN_STEPS: u64 = 8;
const BRAKE_DECEL: f32 = 3.0;
const LATERAL_ACCEL: f32 = 2.6;
const LOCAL_LOOK: f32 = 42.0;

#[derive(Default)]
pub struct Pilot {
    ram_target: Option<rapier3d::prelude::RigidBodyHandle>,
    pub(crate) caravan_player: Option<rapier3d::prelude::RigidBodyHandle>,
    pub(crate) horn_until: u64,
    backing_for_player: bool,
    plan: Option<Route>,
    progress: Option<(Vec3, u64)>,
    reverse_until: u64,
    vehicles: Vec<physics::PilotVehicle>,
    preview: Option<(u64, Vec3, f32)>,
    imminent: Option<Traffic>,
    bypass_stop: Option<f32>,
    bypass: Option<Bypass>,
    recovery: recovery::Recovery,
}

pub struct Target {
    pub point: Vec3,
    pub path_aim: Option<PathAim>,
    pub bias: Vec3,
    pub stop: bool,
    pub cruise: f32,
}

pub struct PathAim {
    point: Vec3,
    corner: f32,
    remaining: f32,
    straight: f32,
    future_cap: f32,
}

/// Проекция на текущий отрезок и взгляд немного вперёд по нему. Угол поворота
/// определяется самим путём и не растёт, если машина объезжает точку сбоку.
pub fn path_aim(pos: Vec3, speed: f32, size: Vec3, points: &[Vec3], index: usize) -> PathAim {
    let point = points[index];
    let next = points[index + 1];
    let previous = index.checked_sub(1).map_or(pos, |i| points[i]);
    let exit = flat(next - point).normalize_or_zero();
    let incoming = flat(point - previous).normalize_or_zero();
    let corner = angle(incoming, exit).abs();
    let along = flat(point - pos).dot(incoming);
    let projected = point - incoming * along;
    let look = (4.0 + speed * 0.45).min(14.0);
    let cross = flat(pos - projected).length();
    // У острого поворота только небольшой упреждающий срез. Если отъехали далеко от
    // маршрута, возвращаемся к отрезку перед поворотом, а не срезаем петлю напрямую.
    let cut = (look - along.max(0.0) - cross * 0.5).clamp(0.0, 4.0 / (1.0 + corner));
    let aim = if along > look { projected + incoming * look } else { point + exit * cut };
    let remaining = along.max(0.0) + cross * 0.35;
    let wheelbase = (size.z * 0.65).max(1.0);
    let mut straight = remaining;
    let mut future_cap = f32::INFINITY;
    let mut distance = remaining;
    let look_distance = 8.0 + speed * 0.50 + speed * speed / (2.0 * BRAKE_DECEL);
    let mut on_straight = corner < 0.23;
    for i in index + 1..points.len().min(index + 7) {
        let segment = flat(points[i] - points[i - 1]);
        distance += segment.length();
        let deviation = flat(points[i] - point);
        if on_straight && incoming.dot(deviation) > 0.0 && incoming.cross(deviation).y.abs() <= size.x {
            straight = distance;
        } else {
            on_straight = false;
        }
        if distance > look_distance + 12.0 {
            break;
        }
        if let Some(after) = points.get(i + 1) {
            let bend = angle(segment, flat(*after - points[i])).abs();
            if bend > 0.23 {
                let corner_speed = (LATERAL_ACCEL * wheelbase * 1.5 / bend).sqrt();
                future_cap = future_cap.min(brake_speed(distance - wheelbase * 0.65, corner_speed));
            }
        } else {
            future_cap = future_cap.min(brake_speed(distance - stop_radius(size), 0.0));
        }
    }
    PathAim { point: aim, corner, remaining, straight, future_cap }
}

pub fn passed_path_point(pos: Vec3, size: Vec3, previous: Option<Vec3>, point: Vec3, next: Vec3) -> bool {
    let offset = flat(pos - point);
    let exit = flat(next - point);
    let direction = exit.normalize_or_zero();
    if direction == Vec3::ZERO {
        return true;
    }
    let width = (size.x * 1.6).clamp(3.5, 8.0);
    let incoming = previous.map_or(direction, |p| flat(point - p).normalize_or_zero());
    let across_corner = (incoming + direction).normalize_or_zero();
    if offset.length_squared() < width * width && offset.dot(across_corner) >= -0.5 {
        return true;
    }
    // Внешний объезд мог провести машину мимо самой точки. Принимаем
    // выход на следующий отрезок только в пределах его коридора.
    let along = offset.dot(direction);
    along > 0.5 && along <= exit.length() && (offset - direction * along).length_squared() < width * width
}

#[derive(Clone, Copy)]
struct Route {
    origin: Vec3,
    direction: Vec3,
    distance: f32,
    clear: bool,
    reverse: bool,
    road: f32,
    grade: f32,
    traffic: Option<Traffic>,
    tick: u64,
    ground: Vec3,
}

#[derive(Clone, Copy, Debug)]
struct Traffic {
    gap: f32,
    speed: f32,
    index: usize,
    parked: bool,
}

fn projected_half(half: Vec3, forward: Vec3, axis: Vec3) -> f32 {
    half.z * forward.dot(axis).abs() + half.x * forward.cross(axis).y.abs()
}

// Для гудка нужен одновременный контакт по всем четырём осям кузовов.
// На коротком горизонте считаем скорости постоянными, без запаса на объезд.
fn collision_imminent(pos: Vec3, forward: Vec3, velocity: Vec3, hull: physics::PilotHull, other: &physics::PilotVehicle) -> bool {
    let side = Vec3::Y.cross(forward);
    let offset = other.center - pos - side * hull.center.x - forward * hull.center.z;
    let relative = other.velocity - velocity;
    let (mut enter, mut exit) = (0.0_f32, 1.2_f32);
    for axis in [forward, side, other.forward, Vec3::Y.cross(other.forward)] {
        let radius = projected_half(hull.half, forward, axis) + projected_half(other.half, other.forward, axis);
        let distance = offset.dot(axis);
        let speed = relative.dot(axis);
        if speed.abs() < 0.001 {
            if distance.abs() >= radius { return false; }
            continue;
        }
        let a = (-radius - distance) / speed;
        let b = (radius - distance) / speed;
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
        if enter >= exit { return false; }
    }
    true
}

fn traffic_ahead(vehicles: &[physics::PilotVehicle], pos: Vec3, direction: Vec3, hull: physics::PilotHull, reverse: bool, speed: f32, horizon: f32) -> Option<Traffic> {
    let side = Vec3::Y.cross(direction);
    let sign = if reverse { -1.0 } else { 1.0 };
    let center = pos + side * (hull.center.x * sign) + direction * (hull.center.z * sign) + Vec3::Y * hull.center.y;
    vehicles.iter().enumerate().filter_map(|(index, car)| {
        let offset = car.center - center;
        if offset.y.abs() > car.half.y + hull.half.y + 1.0 {
            return None;
        }
        let length = projected_half(car.half, car.forward, direction);
        let width = projected_half(car.half, car.forward, side);
        let ahead = offset.dot(direction);
        if ahead < 0.05 || ahead > horizon + length + hull.half.z {
            return None;
        }
        let other_speed = car.velocity.dot(direction);
        let gap = ahead - length - hull.half.z;
        let t = (gap / (speed - other_speed).max(4.0)).clamp(0.0, 1.6);
        let across = offset.dot(side);
        let future_across = across + car.velocity.dot(side) * t;
        let lane = width + hull.half.x + 0.55;
        if across.abs().min(future_across.abs()) >= lane && across * future_across > 0.0 {
            return None;
        }
        Some(Traffic {
            gap: gap + other_speed.min(0.0) * t.min(0.8), speed: other_speed.max(0.0), index,
            parked: flat(car.velocity).length_squared() < 2.25,
        })
    }).min_by(|a, b| (a.gap + a.speed * 1.3).total_cmp(&(b.gap + b.speed * 1.3)))
}

/// Встречные расходятся каждый в свою сторону относительно мира, выбирая
/// одну и ту же сторону относительно носа. Попутных в колонне не обгоняем.
fn passing_angle(vehicles: &[physics::PilotVehicle], pos: Vec3, aim: Vec3, half_width: f32, reach: f32) -> Option<f32> {
    let side = Vec3::Y.cross(aim);
    let mut nearest = reach;
    let mut turn = None;
    for car in vehicles {
        let delta = car.center - pos;
        let ahead = delta.dot(aim);
        if ahead < 5.0 || ahead > nearest || delta.y.abs() > 6.0 {
            continue;
        }
        let parked = flat(car.velocity).length_squared() < 2.25;
        if !parked && car.velocity.dot(aim) >= -1.0 {
            continue;
        }
        let across = delta.dot(side);
        let width = half_width + projected_half(car.half, car.forward, side) + 1.0;
        if across.abs() > width {
            continue;
        }
        let sign = if across > 0.8 { -1.0 } else { 1.0 };
        let shift = (width - across.abs()).min(5.0);
        nearest = ahead;
        turn = Some(sign * (shift / ahead).min(0.22));
    }
    turn
}

fn flat(v: Vec3) -> Vec3 {
    v.with_y(0.0)
}

fn angle(forward: Vec3, to: Vec3) -> f32 {
    forward.cross(to).y.atan2(forward.dot(to))
}

fn brake_speed(distance: f32, exit_speed: f32) -> f32 {
    (exit_speed * exit_speed + 2.0 * BRAKE_DECEL * distance.max(0.0)).sqrt()
}

pub fn stop_radius(size: Vec3) -> f32 {
    (size.x * 0.60).clamp(0.9, 3.0)
}

struct Probe<'a> {
    world: &'a physics::Physics,
    level: &'a Level,
    car: &'a physics::Car,
    size: Vec3,
    hull: physics::PilotHull,
    origin: Vec3,
    ground: f32,
    player: bool,
    strict: bool,
}

impl Probe<'_> {
    fn start(&self, direction: Vec3, reverse: bool) -> Route {
        Route {
            origin: self.origin, direction, distance: 0.0, clear: false, reverse, road: 0.0, grade: 0.0, traffic: None, tick: 0,
            ground: self.origin.with_y(self.ground),
        }
    }

    fn trace(&self, direction: Vec3, horizon: f32, reverse: bool) -> Route {
        let mut route = self.start(direction, reverse);
        let n = (horizon / 7.0).ceil().clamp(1.0, 6.0) as u32;
        self.extend(&mut route, horizon / n as f32, n);
        route
    }

    fn extend(&self, route: &mut Route, step: f32, n: u32) {
        route.clear = false;
        // Дальняя проба держится ближе к уровню дороги, чтобы луч не выбирал крышу.
        let rise = (step * 0.50 + 0.30).min(4.0);
        let side = Vec3::Y.cross(route.direction) * (self.size.x * 0.46);
        for _ in 0..n {
            let from = route.ground;
            let probe = from + route.direction * step + Vec3::Y * rise;
            let Some(support) = self.world.pilot_ground(probe, rise * 2.0) else { return };
            let to = probe.with_y(support.height);
            let grade = (to.y - from.y).abs() / step;
            route.grade = route.grade.max(grade);
            // Короткий скос рельса над опорным грунтом не задаёт уклон всего проезда.
            let low_road = support.road && to.y - self.level.terrain.surface(to.x, to.z) <= self.hull.road_step;
            let normal = if low_road && support.normal.y < 0.86 {
                self.world.pilot_terrain_normal(to)
            } else {
                support.normal
            };
            if normal.y < 0.86 || grade > 0.53
                || self.level.water.level_at(to.x, to.z) > to.y + self.size.y * 0.65
            {
                return;
            }
            if step > 7.1 && support.landscape {
                // Между дальними лучами проверяем рельеф дешёвой выборкой сетки.
                let samples = (step / 6.0).ceil() as u32;
                for i in 1..samples {
                    let at = from.lerp(to, i as f32 / samples as f32);
                    let ground = self.level.terrain.surface(at.x, at.z);
                    if (ground - at.y).abs() > 1.5
                        || self.level.water.level_at(at.x, at.z) > ground + self.size.y * 0.65
                    {
                        return;
                    }
                }
            }
            // У настила или скалы проверяем опору под обеими колеями, включая ничем не ограждённый край.
            let raised = !support.landscape && !low_road;
            if raised && [-side, side].into_iter().any(|offset| {
                let reach = 0.35 + self.size.x * 0.28;
                self.world.pilot_ground(to + offset + Vec3::Y * reach, 2.0 * reach)
                    .is_none_or(|s| s.normal.y < 0.82)
            }) {
                return;
            }
            if self.player && crate::drive::Drive::pass_wall_hit(self.level, to, self.size.x * 0.6) {
                return;
            }
            let fraction = self.world.pilot_clearance(self.car, from, to, self.hull, route.reverse, self.strict);
            route.distance += step * fraction;
            if fraction < 1.0 {
                return;
            }
            if support.road {
                route.road += step;
            }
            route.ground = to;
        }
        route.clear = true;
    }
}

impl Pilot {
    pub fn set_ram_target(&mut self, body: Option<rapier3d::prelude::RigidBodyHandle>) {
        if self.ram_target != body {
            self.reset();
            self.ram_target = body;
        }
    }

    pub fn reset(&mut self) {
        self.ram_target = None;
        self.caravan_player = None;
        self.horn_until = 0;
        self.backing_for_player = false;
        self.plan = None;
        self.progress = None;
        self.reverse_until = 0;
        self.imminent = None;
        self.bypass_stop = None;
        self.bypass = None;
        self.recovery = recovery::Recovery::default();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn drive(&mut self, world: &physics::Physics, level: &Level, car: &physics::Car, size: Vec3, target: Target, tick: u64, key: usize, recovery_frame: Option<RecoveryFrame<'_>>) -> physics::Input {
        let place = world.car_transform(car);
        let pos = place.w_axis.truncate();
        let forward = flat(place.z_axis.truncate()).normalize_or_zero();
        let velocity = flat(world.car_velocity(car));
        let speed = velocity.length();
        let goal = target.point;
        let was_detouring = self.recovery.active();
        let alternative = self.recovery.target(&target, pos, speed, size);
        let detouring = alternative.is_some();
        if was_detouring && !detouring { self.plan = None; }
        let target = alternative.unwrap_or(target);
        let to = flat(target.point - pos);
        let distance = to.length();
        let heading = target.path_aim.as_ref().map_or(to, |a| flat(a.point - pos)).normalize_or_zero();
        let mut input = physics::Input { auto_brake: true, ..Default::default() };
        if target.cruise <= 0.0 || forward == Vec3::ZERO || heading == Vec3::ZERO || (target.stop && distance < 0.30) {
            self.reset();
            return input;
        }

        if let Some(frame) = recovery_frame {
            let traffic = self.plan.and_then(|p| p.traffic);
            let waiting = (self.backing_for_player && speed > 0.8) || distance < stop_radius(size) + 1.0
                || traffic.is_some_and(|t| !t.parked && t.gap < 14.0);
            if !self.recovery.searching() && self.recovery.stalled(pos, target.point, tick, waiting) {
                let parked = traffic.filter(|t| t.parked).and_then(|t| self.vehicles.get(t.index))
                    .map(|v| (v.center, v.half.x.max(v.half.z) + size.x * 0.55));
                self.recovery.begin(pos, forward, goal, parked);
                self.backing_for_player = false;
                self.plan = None;
                self.bypass = None;
                self.bypass_stop = None;
                self.imminent = None;
                self.progress = None;
                self.reverse_until = 0;
            }
            if self.recovery.searching() {
                if speed < 0.8 && frame.budget.get() > 0 {
                    if let Some(ground) = world.pilot_ground(pos + Vec3::Y * 0.25, size.y.max(1.0) + 2.0) {
                        let hull = world.pilot_hull(car, size);
                        let probe = Probe { world, level, car, size, hull, origin: pos, ground: ground.height, player: false, strict: false };
                        self.recovery.search(frame, &probe, goal, tick);
                    } else {
                        self.recovery.cancel(tick);
                    }
                }
                return input;
            }
        }

        if self.bypass.is_some_and(|path| path.finished(pos)) {
            self.bypass = None;
            self.plan = None;
        }
        if self.plan.is_none_or(|p| flat(pos - p.origin).length_squared() > 64.0)
            || tick % PLAN_STEPS == key as u64 % PLAN_STEPS
        {
            let aim = (heading + flat(target.bias).clamp_length_max(0.45)).normalize_or_zero();
            let recovery = self.reverse_until > tick;
            let was_reversing = self.plan.is_some_and(|p| p.reverse);
            let reversing = was_reversing && velocity.dot(forward) < -0.8;
            let reverse_threshold = if detouring && was_reversing { 0.15 } else { -0.38 };
            let close_behind = (detouring || distance < size.z * 2.2) && forward.dot(aim) < reverse_threshold;
            let reverse = self.bypass.is_none() && (recovery || (close_behind && (detouring || speed < 2.0 || reversing)));
            let nose = if reverse { -forward } else { forward };
            let sector = if speed > 7.0 { 0.58 } else { 1.15 };
            let yaw_error = angle(nose, aim);
            let mut direct_angle = if recovery { 0.0 } else { yaw_error.clamp(-sector, sector) };
            let horizon = if recovery { 5.0 } else {
                let braking = 8.0 + speed * 0.50 + speed * speed / (2.0 * BRAKE_DECEL);
                let limit = target.path_aim.as_ref().map_or_else(
                    || if target.stop { distance + 1.0 } else { braking }, |a| a.straight + 4.0,
                );
                braking.min(limit).max(1.5)
            };
            let local = horizon.min(LOCAL_LOOK);
            // Луч идёт вниз с высоты шасси, в том числе под сводом.
            let Some(ground) = world.pilot_ground(pos + Vec3::Y * 0.25, size.y.max(1.0) + 2.0) else {
                self.plan = None;
                return input;
            };
            let hull = world.pilot_hull(car, size);
            let traffic_range = if reverse { horizon } else { horizon.max(34.0) };
            // При отходе назад продолжаем видеть игрока спереди за пределами
            // короткой (5 м) проверки пути за кормой.
            let entry_gap = size.z.max(5.0) + 2.0;
            let maneuver_gap = entry_gap + 4.0;
            let player_range = if self.backing_for_player { traffic_range.max(maneuver_gap) } else { traffic_range };
            let near = player_range + hull.half.z * 2.0 + 14.0;
            // Дальний обзор раз в четыре плана (~0,53 с). Один луч по статике и
            // расширение штатного запроса кузовов. Ближний веер проверяет сдвиг.
            let reach = target.path_aim.as_ref().map_or(if target.stop { distance } else { 150.0 }, |a| a.straight).min(150.0);
            let preview = key != 0 && !reverse && !detouring && self.bypass.is_none()
                && speed > 2.0 && yaw_error.abs() < 0.35 && reach > 5.0;
            if !preview {
                self.preview = None;
            }
            let refresh = preview && self.preview.is_none_or(|(at, dir, _)| tick.saturating_sub(at) >= PLAN_STEPS * 4 || dir.dot(aim) < 0.98);
            world.pilot_vehicles(car, pos, if refresh { near.max(reach) } else { near }, &mut self.vehicles);
            if let Some(target) = self.ram_target {
                self.vehicles.retain(|v| v.body != target);
            }
            // №505. Проверяем исходный курс до уклонения, иначе встречный
            // игрок пропадает из коридора сразу после первого поворота руля.
            let player = self.caravan_player.and_then(|body| {
                let range = if refresh { reach } else { reach.min(player_range) };
                traffic_ahead(&self.vehicles, pos, aim, hull, false, speed, range)
                    .filter(|t| self.vehicles[t.index].body == body)
            });
            let blocked = player.filter(|t| t.parked && t.gap <= player_range);
            let warn = player.is_some_and(|t| {
                let other = &self.vehicles[t.index];
                if t.parked {
                    if reverse || detouring || self.bypass.is_some() { return false; }
                    // Упёрлись в стоящего игрока и уже остановились перед объездом.
                    if speed < 1.0 && t.gap < entry_gap {
                        let side = Vec3::Y.cross(forward);
                        return ((other.center - pos).dot(side) - hull.center.x).abs()
                            < hull.half.x + projected_half(other.half, other.forward, side);
                    }
                } else if other.velocity.dot(aim) >= -1.0 || flat(other.center - pos).dot(other.velocity) >= 0.0 {
                    return false;
                }
                collision_imminent(pos, forward, velocity, hull, other)
            });
            if warn && (self.horn_until == 0 || tick >= self.horn_until + 360) {
                self.horn_until = tick + 42;
            }
            // Оставляем место на вход в объезд и выпрямление. Задний ход
            // проверяет опору, стены и машины тем же веером, что и обычный.
            if self.backing_for_player {
                if !recovery || blocked.is_none_or(|t| t.gap >= maneuver_gap) {
                    self.backing_for_player = false;
                    self.reverse_until = 0;
                }
            } else if !reverse && !detouring && self.bypass.is_none() && speed < 1.0
                && yaw_error.abs() < 0.6 && blocked.is_some_and(|t| t.gap < entry_gap)
                && traffic_ahead(&self.vehicles, pos, -forward, hull, true, speed, 5.0).is_none()
            {
                self.backing_for_player = true;
                self.reverse_until = tick + (maneuver_gap / 2.0 / physics::STEP) as u64;
                self.plan = None;
                return input;
            }
            if refresh {
                let shift = passing_angle(&self.vehicles, pos, aim, hull.half.x, reach).unwrap_or_else(|| {
                    if reach > LOCAL_LOOK && !world.pilot_center_clear(pos, pos + aim * reach) {
                        (hull.half.x + 1.0) / reach
                    } else { 0.0 }
                });
                self.preview = Some((tick, aim, shift));
            }
            if let Some((_, _, shift)) = self.preview {
                if blocked.is_none() { direct_angle += shift; }
            }
            let probe = Probe { world, level, car, size, hull, origin: pos, ground: ground.height, player: key == 0, strict: false };
            let trace = |yaw| {
                let direction = Quat::from_rotation_y(yaw) * nose;
                let mut route = probe.trace(direction, local, reverse);
                route.traffic = traffic_ahead(&self.vehicles, pos, direction, hull, reverse, speed, traffic_range);
                route.tick = tick;
                route
            };
            let trace_bypass = |path: Bypass| {
                let mut route = path.trace(&probe, &self.vehicles, speed, horizon.clamp(18.0, LOCAL_LOOK));
                route.tick = tick;
                route
            };
            let direct = self.bypass.map_or_else(|| trace(direct_angle), trace_bypass);
            let mut best = direct;
            let parked = direct.traffic.filter(|t| t.parked && t.gap < 64.0).map(|t| t.index);
            if self.bypass.is_none() && !reverse && yaw_error.abs() < 0.35 {
                if let Some(index) = parked {
                    self.bypass = Bypass::choose(&probe, direct.direction, &self.vehicles[index], &self.vehicles, speed);
                    if let Some(path) = self.bypass {
                        best = trace_bypass(path);
                    }
                }
            }
            // На свободной дороге оставляем прямое направление. В поле проверяем ближайшие
            // альтернативы, при препятствии добавляем более широкие углы объезда.
            let detour = !direct.clear && parked.is_none();
            let try_road = target.path_aim.is_none() && direct.road < local * 0.60 && direct.traffic.is_none();
            if self.bypass.is_none() && (detour || try_road) && local >= 5.0 {
                let score = |r: Route| {
                    let course = if recovery { nose } else { aim };
                    let continuity = self.plan.filter(|p| p.reverse == reverse).map_or(0.0, |p| p.direction.dot(r.direction));
                    let free = r.traffic.map_or(r.distance, |t| r.distance.min((t.gap + t.speed * 1.5).max(0.0)));
                    free * (0.35 + 0.65 * r.direction.dot(course).max(0.0))
                        + 0.24 * r.road + 1.6 * continuity - 2.0 * r.grade
                };
                let offsets: &[f32] = if detour { &[0.26, -0.26, 0.52, -0.52, 0.86, -0.86] } else { &[-0.24, 0.24] };
                let mut best_score = score(best);
                for &offset in offsets {
                    let yaw = (direct_angle + offset).clamp(-sector, sector);
                    if (yaw - direct_angle).abs() < 0.07 {
                        continue;
                    }
                    let route = trace(yaw);
                    let value = score(route);
                    if value > best_score {
                        best = route;
                        best_score = value;
                    }
                }
            }
            if self.bypass.is_none() && best.clear && horizon > local + 0.1 {
                // За пределами ближнего обзора проверяем только выбранный курс, а не весь веер.
                // Дороги, опоры и коллизии впереди дают дистанцию начала торможения.
                let far = horizon - local;
                let sections = (far / 22.0).ceil().clamp(1.0, 9.0) as u32;
                probe.extend(&mut best, far / sections as f32, sections);
                best.traffic = traffic_ahead(&self.vehicles, pos, best.direction, hull, reverse, speed, traffic_range);
            }
            // Пока корпус доворачивает на объезд, машина ещё движется по старому
            // курсу. Срочное торможение проверяем и по этому направлению.
            self.bypass_stop = if self.bypass.is_some() && speed > 0.8 {
                bypass::collision_distance(&probe, &self.vehicles, forward, velocity)
            } else {
                None
            };
            self.imminent = if self.bypass.is_none() && speed > 2.0 && best.direction.dot(velocity) < speed * 0.98 {
                traffic_ahead(&self.vehicles, pos, velocity / speed, hull, reverse, speed, traffic_range)
                    .filter(|t| t.gap < (speed - t.speed).max(0.0) * 0.75 + 0.65)
            } else {
                None
            };
            self.plan = Some(best);
        }

        let plan = self.plan.unwrap();
        let nose = if plan.reverse { -forward } else { forward };
        let wheelbase = (size.z * 0.65).max(1.0);
        let slip = if speed > 2.0 && nose.dot(velocity) > 0.0 { angle(nose, velocity).clamp(-0.65, 0.65) } else { 0.0 };
        let look = (wheelbase + speed * 0.40).clamp(4.0, 16.0);
        let direction = self.bypass.map_or(plan.direction, |path| path.aim(pos, look));
        let error = angle(nose, direction);
        let curvature = 2.0 * (error - 0.70 * slip).sin() / (wheelbase + speed * 0.45);
        let limited = LATERAL_ACCEL / speed.max(1.0).powi(2);
        let steer = (wheelbase * curvature.clamp(-limited, limited)).atan() / physics::FULL_STEER;
        input.steer = (if plan.reverse { -steer } else { steer }).clamp(-1.0, 1.0);

        let turn_speed = (LATERAL_ACCEL / curvature.abs()).sqrt();
        let mut cap = turn_speed.min(target.cruise / (1.0 + 1.1 * slip.abs()));
        if let Some(path) = self.bypass {
            cap = cap.min(path.speed_limit(pos, look));
        } else {
            let heading_error = angle(nose, heading).abs();
            if heading_error > 0.85 {
                cap = cap.min((LATERAL_ACCEL * wheelbase / heading_error).sqrt().max(2.8));
            }
        }
        if let Some(aim) = target.path_aim {
            cap = cap.min(aim.future_cap);
            if aim.corner > 0.23 {
                let corner_speed = (LATERAL_ACCEL * wheelbase * 1.5 / aim.corner).sqrt();
                cap = cap.min(brake_speed(aim.remaining - wheelbase * 0.65, corner_speed));
            }
        } else if target.stop {
            let stop_at = (stop_radius(size) - 0.4).max(0.4);
            cap = cap.min(brake_speed(distance - stop_at, 0.0));
        }
        if !plan.clear {
            let remaining = plan.distance - flat(pos - plan.origin).dot(plan.direction).max(0.0);
            cap = cap.min(brake_speed(remaining - 0.85 - speed * 0.17, 0.0));
        }
        if let Some(traffic) = plan.traffic {
            let traveled = flat(pos - plan.origin).dot(plan.direction).max(0.0);
            let gap = traffic.gap - traveled + traffic.speed * tick.saturating_sub(plan.tick) as f32 * physics::STEP;
            cap = cap.min(brake_speed(gap - 1.1 - speed * 0.60, traffic.speed));
        }
        if let Some(traffic) = self.imminent {
            cap = cap.min(brake_speed(traffic.gap - 1.1 - speed * 0.40, traffic.speed));
        }
        if let Some(gap) = self.bypass_stop {
            let traveled = flat(pos - plan.origin).length();
            cap = cap.min(brake_speed(gap - traveled - 0.70, 0.0));
        }
        if plan.reverse {
            cap = cap.min(3.2);
        }
        // При сбросе газа физика уже включает рабочий тормоз. Зона нечувствительности не даёт
        // чередовать тормоз с полным газом на каждом шаге около расчётной скорости.
        let pedal = if speed > cap + 0.65 || cap < 0.35 {
            0.0
        } else if !plan.reverse && cap >= target.cruise * 0.99 {
            1.0
        } else {
            ((cap - speed) * 0.5).clamp(0.06, 1.0)
        };
        input.throttle = if plan.reverse { -pedal } else { pedal };
        let room_to_recover = plan.traffic.is_none_or(|t| t.parked && t.gap < wheelbase);
        if !plan.reverse && room_to_recover {
            let (start, since) = *self.progress.get_or_insert((pos, tick));
            if flat(pos - start).length_squared() > 1.2 {
                self.progress = Some((pos, tick));
            } else if tick.saturating_sub(since) >= if pedal > 0.18 { 84 } else { 144 } {
                self.reverse_until = tick + if plan.traffic.is_some() { 96 } else { 72 };
                self.plan = None;
                self.bypass = None;
                self.progress = None;
            }
        } else {
            self.progress = None;
        }
        input
    }
}

/// Внешний путь в катсцене ведётся по сценарию. У оригинала `_CalcSteeringForce`
/// на внешнем пути не добавляет отталкивание. Так сохраняется и прыжок Клопа
/// в первой засаде: позицию в воздухе и начальную скорость задаёт скрипт.
#[derive(Clone, Copy, Default)]
pub enum CinematicPilot {
    #[default]
    Start,
    Forward,
    Reverse,
    Brake,
}

impl CinematicPilot {
    pub fn drive(&mut self, place: glam::Mat4, velocity: Vec3, size: Vec3, points: &[Vec3], index: &mut usize) -> Option<physics::Input> {
        let pos = place.w_axis.truncate();
        while let Some(&point) = points.get(*index) {
            let following = points.get(*index + 1);
            // `_GetNextPathPoint` за последней точкой берёт направление назад по отрезку.
            let next = following.copied().unwrap_or_else(|| {
                let previous = index.checked_sub(1).map_or(point, |i| points[i]);
                point - (point - previous).normalize_or_zero()
            });
            let next = if point.distance_squared(next) < 0.0001 { point + Vec3::ONE } else { next };
            if passed_point(pos, size, point, next, following.is_none()) {
                *index += 1;
                continue;
            }

            // `_CalcSteeringForceToPathPoint`: перед поворотом сбрасываем газ, сохраняя инерцию.
            let to = flat(point - pos);
            let corner = angle(to, flat(next - point)).abs();
            let speed_squared = velocity.length_squared();
            let braking = corner * speed_squared * 0.025_484_2;
            let force = if corner <= 0.157_079_64 || braking <= to.length() {
                to.normalize_or_zero()
            } else {
                Vec3::ZERO
            };
            let local = place.inverse().transform_vector3(force);
            let course = if force == Vec3::ZERO { 0.0 } else { local.z.clamp(-0.999_999, 0.999_999).acos().copysign(local.x) };
            let abs = course.abs();
            let forward = place.z_axis.truncate().dot(velocity);
            *self = if abs < 2.513_274 && forward > 0.0 && speed_squared > 8.333_334_f32.powi(2) {
                Self::Forward
            } else {
                match *self {
                    Self::Start if abs >= std::f32::consts::FRAC_PI_2 => Self::Reverse,
                    Self::Start => Self::Forward,
                    Self::Reverse if abs < 0.942_477_9 => Self::Brake,
                    Self::Brake if speed_squared < 1.0 => Self::Forward,
                    Self::Forward if abs > 1.884_955_8 => Self::Reverse,
                    state => state,
                }
            };
            return Some(self.pedals(course, force));
        }
        None
    }

    fn pedals(&self, course: f32, force: Vec3) -> physics::Input {
        let (throttle, steer) = match self {
            Self::Forward => {
                let steer = (course / std::f32::consts::FRAC_PI_6).clamp(-1.0, 1.0);
                (force.length_squared() * (1.0 - steer.abs() * 0.675), steer)
            }
            Self::Reverse => (-force.length(), -1.0_f32.copysign(course)),
            _ => (0.0, 0.0),
        };
        physics::Input { throttle, steer, auto_brake: true, ..Default::default() }
    }
}

/// Точка пройдена (`_bPassedPathPoint`): машина в круге проверки и за линией поперёк пути.
pub fn passed_point(pos: Vec3, size: Vec3, point: Vec3, next: Vec3, precisely: bool) -> bool {
    let angle = if point.distance_squared(next) < 0.0001 {
        2.513_274
    } else {
        let incoming = flat(point - pos).normalize_or_zero();
        let outgoing = flat(next - point).normalize_or_zero();
        incoming.dot(outgoing).clamp(-1.0, 1.0).acos().min(2.513_274)
    };
    let mut radius = ((2.2 - angle * 0.795_774_7) * size.x).max(size.length() * 0.5);
    if !precisely {
        radius *= 3.0;
    }
    let normal = Vec3::new(next.x - point.x, 0.0, next.z - point.z).normalize_or_zero();
    let origin = point - normal * size.x * 0.2;
    Vec3::new(point.x - pos.x, 0.0, point.z - pos.z).length() < radius && pos.x * normal.x + pos.z * normal.z > origin.x * normal.x + origin.z * normal.z
}

/// Препятствие (`ai::Obstacle`): шар объекта с `IntersectionRadius` или коробка статики из
/// `static_obstacles.xml` с шаром вокруг неё.
#[derive(Clone, Copy)]
pub struct Obstacle {
    pub pos: Vec3,
    pub radius: f32,
    /// Половины размеров и поворот коробки; у шара — `None`.
    pub cuboid: Option<(Vec3, Quat)>,
    /// Чья это машина (номер связи: 0 — игрок, `i + 1` — чужая): своя себе не помеха.
    pub owner: Option<usize>,
}

/// Коробки статических препятствий карты (`CWorld::LoadStaticObstacles`). Как в оригинале, центр
/// коробки — в `origin`, а не посередине между `min` и `max`.
pub fn load_static(path: &Path) -> Vec<Obstacle> {
    let Ok(doc) = xml::load(path) else { return Vec::new() };
    doc.children_named("Box")
        .filter_map(|b| {
            let v = |n: &str| b.attr_floats(n).filter(|v| v.len() >= 3).map(|v| Vec3::new(v[0], v[1], v[2]));
            let size = v("max")? - v("min")?;
            let rot = b.attr_floats("rotation").filter(|q| q.len() >= 4).map_or(Quat::IDENTITY, |q| Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize());
            Some(Obstacle { pos: v("origin")?, radius: size.length() * 0.5, cuboid: Some((size.abs() * 0.5, rot)), owner: None })
        })
        .collect()
}

/// Задевает ли шар `(p, r)` препятствие, как `IntersectionManager::_GetIntersectedObjectsCustom` с `bCheckBoxes`:
/// шары пересекаются, а у препятствия с коробкой (`static_obstacles.xml`) шар задевает и саму коробку — шар такого
/// препятствия описан вокруг всей коробки (у пирса r1m4 — 100 м) и один ничего не говорит.
pub fn sphere_hits(ob: &Obstacle, p: Vec3, r: f32) -> bool {
    if ob.pos.distance_squared(p) >= (ob.radius + r).powi(2) {
        return false;
    }
    let Some((half, rot)) = ob.cuboid else { return true };
    let local = rot.inverse() * (p - ob.pos);
    local.distance_squared(local.clamp(-half, half)) < r * r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_aim_is_stable_when_offset_from_the_corner() {
        let point = Vec3::Z * 40.0;
        let exit = point + Vec3::X * 25.0;
        let pos = Vec3::new(-3.0, 0.0, 39.0);
        let aim = path_aim(pos, 10.0, Vec3::splat(2.0), &[Vec3::ZERO, point, exit], 1);
        assert!((aim.corner - std::f32::consts::FRAC_PI_2).abs() < 0.001);
        assert!(aim.point.x > 0.0 && aim.point.x < 2.0);
        assert!(!passed_path_point(pos - Vec3::Z * 5.0, Vec3::splat(2.0), Some(Vec3::ZERO), point, exit));
        assert!(passed_path_point(point + Vec3::new(8.0, 0.0, 2.0), Vec3::splat(2.0), Some(Vec3::ZERO), point, exit));
    }
}
