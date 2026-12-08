//! Поиск объезда после длительного отсутствия продвижения (решение пользователя 09.12.2026).
use super::*;
use crate::squad::PassMap;
use glam::{IVec2, Vec2};
use std::{cell::Cell, cmp::Reverse, collections::{BinaryHeap, HashMap}};

const GRID: f32 = 8.0;
const GEOMETRY_RANGE: f32 = 64.0;
const STALLED_TICKS: u64 = 360;
const RETRY_TICKS: u64 = 300;
const SEARCH_LIMIT: usize = 6000;
const DIRECTIONS: [IVec2; 8] = [
    IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y,
    IVec2::new(1, 1), IVec2::new(-1, 1), IVec2::new(-1, -1), IVec2::new(1, -1),
];

pub(crate) struct RecoveryFrame<'a> {
    pub map: Option<&'a PassMap>,
    pub budget: &'a Cell<u32>,
}

// Общий на шаг мира бюджет: до двух раскрытий с запросами физики или до 32 по passmap.
pub(crate) const RECOVERY_BUDGET: u32 = 32;

#[derive(Default)]
pub(super) struct Recovery {
    progress: Option<Progress>,
    search: Option<Search>,
    path: Vec<Vec3>,
    next: usize,
    goal: Vec3,
    retry: u64,
}

struct Progress {
    pos: Vec3,
    goal: Vec3,
    best: f32,
    since: u64,
}

impl Recovery {
    pub(super) fn active(&self) -> bool { !self.path.is_empty() }

    pub(super) fn target(&mut self, original: &Target, pos: Vec3, speed: f32, size: Vec3) -> Option<Target> {
        if !self.active() { return None; }
        if flat(original.point - self.goal).length_squared() > 32.0_f32.powi(2) {
            self.path.clear();
            self.progress = None;
            return None;
        }
        while let Some(&next) = self.path.get(self.next + 1) {
            let point = self.path[self.next];
            let previous = self.path[self.next - 1];
            let incoming = flat(point - previous).normalize_or_zero();
            let offset = flat(pos - point);
            // На крутом углу важно принять точку и при проходе её поперечной плоскости.
            // Иначе водитель начинает кружить, пытаясь подвести ось машины к вершине.
            let crossed = offset.dot(incoming) >= 0.0 && offset.length_squared() < 4.5_f32.powi(2);
            if !crossed && !passed_path_point(pos, size, Some(previous), point, next) {
                return Some(Target {
                    point,
                    path_aim: Some(path_aim(pos, speed, size, &self.path, self.next)),
                    bias: Vec3::ZERO,
                    stop: false,
                    cruise: original.cruise.min(9.0),
                });
            }
            self.next += 1;
            self.progress = None;
        }
        if flat(self.goal - pos).length_squared() > (stop_radius(size) + 0.4).powi(2) {
            return Some(Target { point: self.goal, path_aim: None, bias: Vec3::ZERO, stop: true, cruise: original.cruise.min(9.0) });
        }
        self.path.clear();
        self.progress = None;
        None
    }

    pub(super) fn stalled(&mut self, pos: Vec3, goal: Vec3, tick: u64, waiting: bool) -> bool {
        if tick < self.retry || waiting { self.progress = None; return false; }
        let distance = flat(goal - pos).length();
        let p = self.progress.get_or_insert(Progress { pos, goal, best: distance, since: tick });
        if flat(goal - p.goal).length_squared() > 24.0_f32.powi(2) || flat(p.goal - pos).length() + 2.5 < p.best
            || flat(pos - p.pos).length_squared() > 18.0_f32.powi(2)
        {
            *p = Progress { pos, goal, best: distance, since: tick };
        }
        tick.saturating_sub(p.since) >= STALLED_TICKS
    }

    pub(super) fn begin(&mut self, pos: Vec3, forward: Vec3, goal: Vec3, parked: Option<(Vec3, f32)>) {
        self.path.clear();
        self.progress = None;
        self.goal = goal;
        self.search = Some(Search::new(pos, forward, goal, parked));
    }

    pub(super) fn searching(&self) -> bool { self.search.is_some() }

    pub(super) fn cancel(&mut self, tick: u64) {
        self.search = None;
        self.retry = tick + RETRY_TICKS;
    }

    pub(super) fn search(&mut self, frame: RecoveryFrame<'_>, probe: &Probe<'_>, goal: Vec3, tick: u64) {
        let Some(search) = &mut self.search else { return };
        let answer = if flat(goal - search.goal).length_squared() > 32.0_f32.powi(2) {
            Some(Vec::new())
        } else {
            search.advance(frame, probe)
        };
        if let Some(path) = answer {
            if crate::drive::debug_ai() {
                let points: Vec<_> = path.iter().map(|p| (p.x, p.z)).collect();
                println!("  ИИ: резервный маршрут, {:.1} {:.1} → {:.1} {:.1}, точки {points:?}",
                    search.origin.x, search.origin.z, search.goal.x, search.goal.z);
            }
            self.search = None;
            self.next = 1;
            self.retry = if path.is_empty() { tick + RETRY_TICKS } else { tick };
            self.path = path;
        }
    }
}

struct Node {
    cost: u32,
    prev: IVec2,
    ground: f32,
}

struct Search {
    origin: Vec3,
    goal: Vec3,
    forward: Vec3,
    end_point: Vec3,
    approach_pending: bool,
    end: IVec2,
    parked: Option<(Vec3, f32)>,
    open: BinaryHeap<Reverse<(u32, u32, i32, i32)>>,
    nodes: HashMap<IVec2, Node>,
}

impl Search {
    fn new(origin: Vec3, forward: Vec3, goal: Vec3, parked: Option<(Vec3, f32)>) -> Self {
        let offset = (goal - origin) / GRID;
        let end = IVec2::new(offset.x.round() as i32, offset.z.round() as i32);
        Self {
            origin, goal, forward, end_point: goal, approach_pending: true, end, parked,
            open: BinaryHeap::from([Reverse((0, 0, 0, 0))]),
            nodes: HashMap::from([(IVec2::ZERO, Node { cost: 0, prev: IVec2::ZERO, ground: origin.y })]),
        }
    }

    fn at(&self, k: IVec2) -> Vec3 {
        if k == self.end && k != IVec2::ZERO { return self.end_point; }
        self.origin + Vec3::new(k.x as f32 * GRID, 0.0, k.y as f32 * GRID)
    }

    fn advance(&mut self, frame: RecoveryFrame<'_>, probe: &Probe<'_>) -> Option<Vec<Vec3>> {
        let mut allowance = frame.budget.get().min(16);
        let world_edge = probe.level.terrain.world_size() - crate::level::CELL;
        let cost_at = |p: Vec3| {
            if !(0.0..=world_edge).contains(&p.x) || !(0.0..=world_edge).contains(&p.z) {
                return None;
            }
            frame.map.map_or(Some(0), |map| map.navigation_cost(Vec2::new(p.x, p.z)))
        };
        if self.approach_pending {
            let room = (probe.size.z * 4.0).clamp(16.0, 42.0);
            if flat(self.goal - self.origin).length_squared() < (room * 0.65).powi(2) {
                if allowance < 16 { return None; }
                frame.budget.set(frame.budget.get() - 16);
                self.approach_pending = false;
                // Близкую точку легко снова проехать сбоку. Отъезжаем вдоль курса на место,
                // откуда к ней есть длинный прямой заход передним или задним ходом.
                let side = if flat(self.origin - self.goal).dot(self.forward) < 0.0 { -1.0 } else { 1.0 };
                let forward = self.forward * side;
                let directions = [0, 4, 1, -1, 2, -2, 3, -3];
                for turn in directions {
                    let direction = Quat::from_rotation_y(turn as f32 * std::f32::consts::FRAC_PI_4) * forward;
                    let staging = self.goal + direction * room;
                    if cost_at(staging).is_none() { continue; }
                    let Some(ground) = probe.world.pilot_ground(staging.with_y(probe.ground + 4.0), 8.0) else { continue; };
                    let from = staging.with_y(ground.height);
                    let edge = Probe { origin: from, ground: from.y, strict: true, ..*probe };
                    let checked = edge.trace(-direction, room, false);
                    if checked.clear && probe.world.pilot_center_clear(from, checked.ground) {
                        self.end_point = staging;
                        let offset = (staging - self.origin) / GRID;
                        self.end = IVec2::new(offset.x.round() as i32, offset.z.round() as i32);
                        break;
                    }
                }
                return None;
            }
            self.approach_pending = false;
        }
        while let Some(&Reverse((_, cost, x, z))) = self.open.peek() {
            let k = IVec2::new(x, z);
            let from = self.at(k).with_y(if k == IVec2::ZERO { probe.ground } else { self.nodes[&k].ground });
            let local = flat(from - self.origin).length_squared() <= GEOMETRY_RANGE * GEOMETRY_RANGE;
            let work = if local { 16 } else { 1 };
            if allowance < work { return None; }
            allowance -= work;
            frame.budget.set(frame.budget.get() - work);
            self.open.pop();
            if self.nodes[&k].cost != cost { continue; }
            if k != IVec2::ZERO {
                if k == self.end { return Some(self.route(k)); }
                if self.end == IVec2::ZERO && local {
                    let delta = flat(self.goal - from);
                    let edge = Probe { origin: from, ground: from.y, strict: true, ..*probe };
                    if delta.length_squared() > 1.0 {
                        let checked = edge.trace(delta.normalize(), delta.length(), false);
                        if checked.clear && probe.world.pilot_center_clear(from, checked.ground) {
                            return Some(self.route(k));
                        }
                    }
                }
            }
            if self.nodes.len() >= SEARCH_LIMIT { break; }
            for step in DIRECTIONS {
                let next = k + step;
                let point = self.at(next);
                let diagonal = step.x != 0 && step.y != 0;
                let Some(weight) = cost_at(point) else { continue };
                if diagonal && (cost_at(self.at(k + IVec2::new(step.x, 0))).is_none()
                    || cost_at(self.at(k + IVec2::new(0, step.y))).is_none())
                { continue; }
                let new_cost = cost + if diagonal { 14 } else { 10 } + u32::from(weight) / 8;
                if self.nodes.get(&next).is_some_and(|node| node.cost <= new_cost) { continue; }
                let delta = flat(point - from);
                if self.parked.is_some_and(|(center, radius)| {
                    let offset = flat(center - from);
                    let t = (offset.dot(delta) / delta.length_squared()).clamp(0.0, 1.0);
                    (offset - delta * t).length_squared() < radius * radius
                        && offset.dot(delta) > 0.0
                }) { continue; }
                let mut ground = probe.level.terrain.surface(point.x, point.z);
                if local {
                    let mut hull = probe.hull;
                    // Нужен запас на переход между прямыми рёбрами, в особенности у торца стены.
                    hull.half += Vec3::new(probe.size.x * 0.40, 0.0, probe.size.z * 0.20);
                    let edge = Probe { origin: from, ground: from.y, hull, strict: k != IVec2::ZERO, ..*probe };
                    let checked = edge.trace(delta.normalize(), delta.length(), false);
                    if !checked.clear || !probe.world.pilot_center_clear(from, checked.ground) { continue; }
                    ground = checked.ground.y;
                } else if probe.level.water.level_at(point.x, point.z) > ground + probe.size.y * 0.65 {
                    // Вне зоны подробной проверки сохраняем проезжие клетки моста из passmap.
                    if frame.map.is_none() || weight > 0 { continue; }
                }
                let d = (self.end - next).abs();
                let heuristic = (10 * d.max_element() + 4 * d.min_element()) as u32;
                self.nodes.insert(next, Node { cost: new_cost, prev: k, ground });
                self.open.push(Reverse((new_cost + heuristic, new_cost, next.x, next.y)));
            }
        }
        if self.end_point != self.goal {
            // До площадки для захода тоже может не быть проезда. Возвращаемся к поиску к самой цели.
            *self = Self::new(self.origin, self.forward, self.goal, self.parked);
            self.approach_pending = false;
            return None;
        }
        Some(Vec::new())
    }

    fn route(&self, mut k: IVec2) -> Vec<Vec3> {
        let mut points = Vec::new();
        if self.end == IVec2::ZERO || self.end_point != self.goal { points.push(self.goal); }
        let mut direction = IVec2::ZERO;
        while k != IVec2::ZERO {
            let prev = self.nodes[&k].prev;
            if k - prev != direction { points.push(self.at(k)); }
            // Последняя точка лежит в своей ячейке, но может быть смещена с оси ребра.
            if k == self.end { direction = IVec2::ZERO; } else { direction = k - prev; }
            k = prev;
        }
        points.push(self.origin);
        points.reverse();
        points
    }
}
