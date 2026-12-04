//! Общий водитель ИИ и внешних путей. Оценка коридора по физическому миру, торможение до поворота
//! и ограничение руля по скорости (решение пользователя 04.12.2026).

use crate::formats::xml;
use crate::physics;
use crate::level::Level;
use glam::{Quat, Vec3};
use std::path::Path;

const PLAN_STEPS: u64 = 8;
const BRAKE_DECEL: f32 = 3.0;
const LATERAL_ACCEL: f32 = 2.6;

#[derive(Default)]
pub struct Pilot {
    plan: Option<Route>,
    progress: Option<(Vec3, u64)>,
    reverse_until: u64,
}

pub struct Target {
    pub point: Vec3,
    pub next: Option<Vec3>,
    pub bias: Vec3,
    pub stop: bool,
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
    origin: Vec3,
    ground: f32,
    player: bool,
}

impl Probe<'_> {
    fn trace(&self, direction: Vec3, horizon: f32, reverse: bool) -> Route {
        let mut route = Route {
            origin: self.origin, direction, distance: 0.0, clear: false, reverse, road: 0.0, grade: 0.0,
        };
        let mut from = self.origin.with_y(self.ground);
        let n = (horizon / 7.0).ceil().clamp(1.0, 6.0) as u32;
        let step = horizon / n as f32;
        let rise = step * 0.50 + 0.30;
        let side = Vec3::Y.cross(direction) * (self.size.x * 0.46);
        for _ in 0..n {
            let probe = from + direction * step + Vec3::Y * rise;
            let Some(support) = self.world.pilot_ground(probe, rise * 2.0) else { return route };
            let to = probe.with_y(support.height);
            let grade = (to.y - from.y).abs() / step;
            route.grade = route.grade.max(grade);
            if support.normal.y < 0.86 || grade > 0.53
                || self.level.water.level_at(to.x, to.z) > to.y + self.size.y * 0.65
            {
                return route;
            }
            // У настила или скалы проверяем опору под обеими колеями, включая ничем не ограждённый край.
            let raised = !support.landscape
                && (!support.road || to.y > self.level.terrain.surface(to.x, to.z) + 0.65);
            if raised && [-side, side].into_iter().any(|offset| {
                let reach = 0.35 + self.size.x * 0.28;
                self.world.pilot_ground(to + offset + Vec3::Y * reach, 2.0 * reach)
                    .is_none_or(|s| s.normal.y < 0.82)
            }) {
                return route;
            }
            if self.player && crate::drive::Drive::pass_wall_hit(self.level, to, self.size.x * 0.6) {
                return route;
            }
            let fraction = self.world.pilot_clearance(self.car, from, to, self.size);
            route.distance += step * fraction;
            if fraction < 1.0 {
                return route;
            }
            if support.road {
                route.road += step;
            }
            from = to;
        }
        route.clear = true;
        route
    }
}

impl Pilot {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn drive(&mut self, world: &physics::Physics, level: &Level, car: &physics::Car, size: Vec3, target: Target, tick: u64, key: usize) -> physics::Input {
        let place = world.car_transform(car);
        let pos = place.w_axis.truncate();
        let forward = flat(place.z_axis.truncate()).normalize_or_zero();
        let velocity = flat(world.car_velocity(car));
        let speed = velocity.length();
        let to = flat(target.point - pos);
        let distance = to.length();
        let heading = to.normalize_or_zero();
        let mut input = physics::Input { auto_brake: true, ..Default::default() };
        if forward == Vec3::ZERO || distance < 0.30 {
            self.reset();
            return input;
        }

        if self.plan.is_none_or(|p| flat(pos - p.origin).length_squared() > 64.0)
            || tick % PLAN_STEPS == key as u64 % PLAN_STEPS
        {
            let aim = (heading + flat(target.bias).clamp_length_max(0.45)).normalize_or_zero();
            let recovery = self.reverse_until > tick;
            let close_behind = distance < size.z * 2.2 && forward.dot(aim) < -0.38;
            let reversing = self.plan.is_some_and(|p| p.reverse) && velocity.dot(forward) < -0.8;
            let reverse = recovery || (close_behind && (speed < 2.0 || reversing));
            let nose = if reverse { -forward } else { forward };
            let sector = if speed > 7.0 { 0.58 } else { 1.15 };
            let direct_angle = if recovery { 0.0 } else { angle(nose, aim).clamp(-sector, sector) };
            let horizon = if recovery { 5.0 } else {
                (8.0 + speed * 0.45 + speed * speed / (2.0 * BRAKE_DECEL))
                    .min(42.0).min(distance + 1.0).max(1.5)
            };
            // Луч идёт вниз с высоты шасси, в том числе под сводом.
            let Some(ground) = world.pilot_ground(pos + Vec3::Y * 0.25, size.y.max(1.0) + 2.0) else {
                self.plan = None;
                return input;
            };
            let probe = Probe { world, level, car, size, origin: pos, ground: ground.height, player: key == 0 };
            let direct = probe.trace(Quat::from_rotation_y(direct_angle) * nose, horizon, reverse);
            let mut best = direct;
            // На свободной дороге оставляем прямое направление. В поле проверяем ближайшие
            // альтернативы, при препятствии добавляем более широкие углы объезда.
            if (!direct.clear || direct.road < horizon * 0.60) && horizon >= 5.0 {
                let score = |r: Route| {
                    let course = if recovery { nose } else { aim };
                    let continuity = self.plan.filter(|p| p.reverse == reverse).map_or(0.0, |p| p.direction.dot(r.direction));
                    r.distance * (0.35 + 0.65 * r.direction.dot(course).max(0.0))
                        + 0.24 * r.road + 1.6 * continuity - 2.0 * r.grade
                };
                let offsets: &[f32] = if direct.clear { &[-0.24, 0.24] } else { &[-0.33, 0.33, -0.65, 0.65, -1.0, 1.0] };
                let mut best_score = score(best);
                for &offset in offsets {
                    let yaw = (direct_angle + offset).clamp(-sector, sector);
                    if (yaw - direct_angle).abs() < 0.07 {
                        continue;
                    }
                    let route = probe.trace(Quat::from_rotation_y(yaw) * nose, horizon, reverse);
                    let value = score(route);
                    if value > best_score {
                        best = route;
                        best_score = value;
                    }
                }
            }
            self.plan = Some(best);
        }

        let plan = self.plan.unwrap();
        let nose = if plan.reverse { -forward } else { forward };
        let wheelbase = (size.z * 0.65).max(1.0);
        let slip = if speed > 2.0 && nose.dot(velocity) > 0.0 { angle(nose, velocity).clamp(-0.65, 0.65) } else { 0.0 };
        let error = angle(nose, plan.direction);
        let curvature = 2.0 * (error - 0.70 * slip).sin() / (wheelbase + speed * 0.45);
        let limited = LATERAL_ACCEL / speed.max(1.0).powi(2);
        let steer = (wheelbase * curvature.clamp(-limited, limited)).atan() / physics::FULL_STEER;
        input.steer = (if plan.reverse { -steer } else { steer }).clamp(-1.0, 1.0);

        let turn_speed = (LATERAL_ACCEL / curvature.abs().max(0.001)).sqrt();
        let sensor_speed = brake_speed(40.0 - speed * 0.17, 0.0);
        let mut cap = turn_speed.min(sensor_speed / (1.0 + 1.8 * slip.abs()));
        if let Some(next) = target.next {
            let exit = flat(next - target.point).normalize_or_zero();
            let bend = angle(heading, exit).abs();
            if bend > 0.16 {
                let corner_speed = (LATERAL_ACCEL * wheelbase / bend).sqrt();
                cap = cap.min(brake_speed(distance - wheelbase, corner_speed));
            }
        } else if target.stop {
            let stop_at = (stop_radius(size) - 0.4).max(0.4);
            cap = cap.min(brake_speed(distance - stop_at, 0.0));
        }
        if !plan.clear {
            let remaining = plan.distance - flat(pos - plan.origin).dot(plan.direction).max(0.0);
            cap = cap.min(brake_speed(remaining - 0.85 - speed * 0.17, 0.0));
        }
        if plan.reverse {
            cap = cap.min(3.2);
        }
        // При сбросе газа физика уже включает рабочий тормоз. Зона нечувствительности не даёт
        // чередовать тормоз с полным газом на каждом шаге около расчётной скорости.
        let pedal = if speed > cap + 0.65 || cap < 0.35 { 0.0 } else { ((cap - speed) * 0.5).clamp(0.06, 1.0) };
        input.throttle = if plan.reverse { -pedal } else { pedal };
        if !plan.reverse {
            let (start, since) = *self.progress.get_or_insert((pos, tick));
            if flat(pos - start).length_squared() > 1.2 {
                self.progress = Some((pos, tick));
            } else if tick.saturating_sub(since) >= if pedal > 0.18 { 84 } else { 144 } {
                self.reverse_until = tick + 72;
                self.plan = None;
                self.progress = None;
            }
        } else {
            self.progress = None;
        }
        input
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
