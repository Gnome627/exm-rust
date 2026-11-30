//! Пешеходы (`ai::PhysicUnit`, `lib/server/objects/physicunit.cpp`): люди скриптов ходят по путям карты
//! (`external_paths.xml`) — стоят случайное время, поворачиваются к следующей точке, идут к ней по прямой; в
//! конце пути — `GE_TARGET_REACHED` и другой путь. Вдали от машины игрока замирают. Под колёсами, от снаряда и
//! взрыва гибнут (`SetState(DEAD)`: тело становится куклой, пешеход убирается).

use crate::formats::xml::Element;
use glam::{Vec2, Vec3};
use std::collections::BTreeMap;

/// Числа прототипа (`PhysicUnitPrototypeInfo`): скорость ходьбы, м/с; поворота, рад/с (`TurnSpeed` в градусах);
/// наибольшее время стояния, с.
#[derive(Clone, Copy, Debug)]
pub struct Props {
    pub walk_speed: f32,
    pub turn_speed: f32,
    pub max_stand: f32,
}

impl Default for Props {
    fn default() -> Self {
        Props { walk_speed: 1.0, turn_speed: 1.0_f32.to_radians(), max_stand: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkState {
    Stand,
    Turn,
    Walk,
}

impl WalkState {
    pub fn action(self) -> usize {
        match self {
            Self::Stand => crate::anim::STAND1,
            Self::Turn | Self::Walk => crate::anim::MOVE1,
        }
    }
}

/// Пешеход: пути по именам, нынешний путь и точка, состояние.
#[derive(Clone, Debug)]
pub struct Walker {
    pub props: Props,
    pub paths: BTreeMap<String, Vec<Vec2>>,
    pub cur: Option<String>,
    pub waypoint: usize,
    pub prev: Vec3,
    pub state: WalkState,
    /// `m_standTtl` (идёт вниз к нулю), `m_walkTtl` (вверх к 1) и его скорость.
    pub stand_ttl: f32,
    pub walk_t: f32,
    pub walk_rate: f32,
    pub must_change: bool,
    pub must_walk: bool,
    /// Погиб: сколько секунд ещё лежит (`RagDoll::SetDeadTimer(60000)`).
    pub dead: Option<f32>,
}

/// Что вышло из шага: место и курс, новое действие анимации, дошёл ли до конца пути.
#[derive(Default, Debug)]
pub struct Step {
    pub pos: Option<Vec3>,
    pub dir: Option<Vec3>,
    pub action: Option<usize>,
    pub reached: bool,
}

impl Walker {
    pub fn new(props: Props) -> Self {
        Walker { props, paths: BTreeMap::new(), cur: None, waypoint: 0, prev: Vec3::ZERO, state: WalkState::Stand, stand_ttl: 0.0, walk_t: 0.0, walk_rate: 0.0, must_change: false, must_walk: true, dead: None }
    }

    /// `AddWalkPathByName`: путь карты; повтор имени и пустой путь не добавляются.
    pub fn add_path(&mut self, name: &str, path: &[Vec2]) -> bool {
        if self.paths.contains_key(name) || path.is_empty() {
            return false;
        }
        self.paths.insert(name.to_string(), path.to_vec());
        true
    }

    /// `SetWalkPathByName`: путь становится нынешним (не добавленный — добавляется), с первой точки.
    pub fn set_path(&mut self, name: &str, path: &[Vec2]) -> bool {
        if name.is_empty() {
            self.cur = None;
            return false;
        }
        if !self.paths.contains_key(name) && !self.add_path(name, path) {
            return false;
        }
        self.cur = Some(name.to_string());
        self.waypoint = 0;
        true
    }

    /// `_SetWalkState`: стоять — случайную долю наибольшего времени (действие 0), идти и поворачиваться —
    /// одна анимация (действие 2).
    fn set_state(&mut self, s: WalkState, rand01: &mut dyn FnMut() -> f32, out: &mut Step) {
        if self.state == s {
            return;
        }
        self.state = s;
        if s == WalkState::Stand {
            self.stand_ttl = rand01() * self.props.max_stand;
        }
        out.action = Some(s.action());
    }

    /// `OnCollideWithStandingVehicle`: упёрся в стоящую машину — стоит.
    pub fn bump(&mut self, rand01: &mut dyn FnMut() -> f32) -> Option<usize> {
        if self.state == WalkState::Stand {
            return None;
        }
        self.state = WalkState::Stand;
        self.stand_ttl = rand01() * self.props.max_stand;
        Some(crate::anim::STAND1)
    }

    /// Шаг (`PhysicUnit::Update`). `pos`, `dir` — где пешеход и куда смотрит; `player` — машина игрока;
    /// `dist` — расстояния включения и выключения (`DistToTurnOnPhysics`, `DistToTurnOffPhysics`).
    pub fn update(&mut self, dt: f32, pos: Vec3, dir: Vec3, player: Option<Vec3>, dist: (f32, f32), rand01: &mut dyn FnMut() -> f32) -> Step {
        let mut out = Step::default();
        if self.dead.is_some() {
            return out;
        }
        match player {
            None => self.must_walk = true,
            Some(p) => {
                let d = pos.distance(p);
                if dist.0 > d {
                    self.must_walk = true;
                } else if d > dist.1 {
                    self.must_walk = false;
                }
            }
        }
        if !self.must_walk {
            return out;
        }
        let ground = |p: Vec2| Vec3::new(p.x, 0.0, p.y);
        let dist_to_next;
        match self.state {
            WalkState::Stand => {
                if self.paths.is_empty() {
                    return out;
                }
                self.stand_ttl = (self.stand_ttl - dt).max(0.0);
                if self.stand_ttl > 0.0 {
                    return out;
                }
                self.walk_t = 0.0;
                self.prev = pos;
                // Пути сцены (`PathsNames`) без нынешнего: случайный из них (`SetPropertyById(77)`).
                if self.cur.is_none() {
                    let idx = ((self.paths.len() as u32 * (rand01() * 32767.0) as u32) >> 15) as usize;
                    self.cur = self.paths.keys().nth(idx.min(self.paths.len() - 1)).cloned();
                }
                if self.waypoint == 0 {
                    let first = ground(self.path()[0]);
                    if Vec3::new(self.prev.x - first.x, -first.y, self.prev.z - first.z).length() < 0.001 {
                        self.waypoint = 1;
                    }
                    // Путь кончился — другой (не тот же, если есть из чего), случайный.
                    if self.must_change && self.paths.len() > 1 {
                        let names: Vec<String> = self.paths.keys().cloned().collect();
                        let cur = self.cur.clone().unwrap_or_default();
                        let mut idx;
                        loop {
                            idx = ((names.len() as u32 * (rand01() * 32767.0) as u32) >> 15) as usize;
                            idx = idx.min(names.len() - 1);
                            if names[idx] != cur {
                                break;
                            }
                        }
                        self.cur = Some(names[idx].clone());
                        self.waypoint = 0;
                        self.must_change = false;
                    }
                }
                if self.waypoint >= self.path().len() {
                    self.waypoint = 0;
                }
                let next = ground(self.path()[self.waypoint]);
                dist_to_next = Vec2::new(next.x - self.prev.x, next.z - self.prev.z).length();
            }
            WalkState::Walk => {
                // По прямой от прошлой точки: `walk_t` — доля пути.
                self.walk_t = (self.walk_t + self.walk_rate * dt).min(1.0);
                let next = ground(self.path()[self.waypoint]);
                out.pos = Some(self.prev + (next - self.prev) * self.walk_t);
                if self.walk_t < 1.0 {
                    return out;
                }
                let reached = self.waypoint;
                if reached == 0 {
                    if !self.must_change {
                        self.must_change = self.path().len() < 2;
                    }
                    if self.must_change {
                        self.set_state(WalkState::Stand, rand01, &mut out);
                        return out;
                    }
                }
                self.waypoint = reached + 1;
                if self.waypoint >= self.path().len() {
                    self.waypoint = 0;
                    self.must_change = true;
                    out.reached = true;
                }
                self.walk_t = 0.0;
                // `GetPosition()` после `SetPosition` — уже на земле: высота — нынешняя.
                self.prev = out.pos.map_or(pos, |p| Vec3::new(p.x, pos.y, p.z));
                let following = ground(self.path()[self.waypoint]);
                dist_to_next = Vec2::new(following.x - self.prev.x, following.z - self.prev.z).length();
            }
            WalkState::Turn => {
                // Поворот к следующей точке со скоростью поворота; повернулся — идёт.
                let next = ground(self.path()[self.waypoint]);
                let need = Vec2::new(next.x - self.prev.x, next.z - self.prev.z).normalize_or_zero();
                let have = Vec2::new(dir.x, dir.z).normalize_or_zero();
                let cos = have.dot(need).clamp(-0.999_999, 0.999_999);
                let mut angle = self.props.turn_speed * dt;
                let want = cos.acos();
                if angle >= want {
                    angle = want;
                    self.state = WalkState::Walk;
                }
                let sign = if have.perp_dot(need) >= 0.0 { 1.0 } else { -1.0 };
                let (s, c) = (angle * sign).sin_cos();
                let turned = Vec2::new(have.x * c - have.y * s, have.x * s + have.y * c);
                out.dir = Some(Vec3::new(turned.x, 0.0, turned.y));
                return out;
            }
        }
        // Следующий отрезок: `walk_t` идёт от 0 до 1 за его длину.
        self.walk_rate = if dist_to_next <= 0.001 { 1.0 } else { self.props.walk_speed / dist_to_next };
        self.set_state(WalkState::Turn, rand01, &mut out);
        out
    }

    fn path(&self) -> &[Vec2] {
        self.cur.as_ref().and_then(|c| self.paths.get(c)).map_or(&[][..], |p| p.as_slice())
    }

    /// Куда идёт (поворачивается или шагает) — к нынешней точке пути, по земле; стоит — `None`.
    /// Для зазора у машин (`Drive::run_over_walkers`, №318).
    pub fn heading(&self, pos: Vec3) -> Option<Vec2> {
        if self.dead.is_some() || self.state == WalkState::Stand {
            return None;
        }
        let next = *self.path().get(self.waypoint)?;
        let d = next - Vec2::new(pos.x, pos.z);
        (d.length() > 0.001).then(|| d.normalize())
    }

    /// Свойство `PathsNames` (`_GetPropertyInternal(77)`): имена путей через пробел.
    pub fn paths_names(&self) -> String {
        self.paths.keys().filter(|n| !n.is_empty()).cloned().collect::<Vec<_>>().join(" ")
    }

    /// Ход в сейв (`PhysicUnit::SaveRuntimeValues`).
    pub fn save_runtime(&self, rt: &mut Element) {
        let walk = match self.state {
            WalkState::Stand => 0,
            WalkState::Turn => 1,
            WalkState::Walk => 2,
        };
        rt.set("State", self.dead.is_some() as i32)
            .set("CurWayPointNum", self.waypoint)
            .set("CurPathName", self.cur.as_deref().unwrap_or(""))
            .set("WalkState", walk)
            .set("StandTtl", format!("{:.3}", self.stand_ttl))
            .set("WalkTtl", format!("{:.3}", self.walk_t))
            .set("MustWalk", self.must_walk as i32)
            .set("MustChangePath", self.must_change as i32)
            .set("PrevWayPoint", format!("{:.3} {:.3} {:.3}", self.prev.x, self.prev.y, self.prev.z));
    }

    /// Ход из сейва (`PhysicUnit::LoadRuntimeValues`): без известного нынешнего пути — ничего; скорость шага
    /// пересчитывается по отрезку от прошлой точки до нынешней.
    pub fn load_runtime(&mut self, rt: &Element) {
        let name = rt.attr("CurPathName").unwrap_or("").trim().to_string();
        if name.is_empty() || !self.paths.contains_key(&name) {
            return;
        }
        self.cur = Some(name);
        let flag = |k: &str| rt.attr(k).map(|v| matches!(v.trim(), "1" | "true"));
        if let Some(n) = rt.attr("CurWayPointNum").and_then(|v| v.trim().parse::<i64>().ok()).filter(|&n| n >= 0) {
            self.waypoint = (n as usize).min(self.path().len().saturating_sub(1));
        }
        if let Some(s) = rt.attr("WalkState").and_then(|v| v.trim().parse::<i32>().ok()) {
            self.state = match s {
                1 => WalkState::Turn,
                2 => WalkState::Walk,
                _ => WalkState::Stand,
            };
        }
        if let Some(p) = rt.attr_floats("PrevWayPoint").filter(|p| p.len() >= 3) {
            self.prev = Vec3::new(p[0], p[1], p[2]);
        }
        self.must_change = flag("MustChangePath").unwrap_or(self.must_change);
        self.must_walk = flag("MustWalk").unwrap_or(self.must_walk);
        self.stand_ttl = rt.attr_f32("StandTtl").unwrap_or(0.0);
        let next = self.path()[self.waypoint];
        let leg = Vec2::new(next.x - self.prev.x, next.y - self.prev.z).length();
        self.walk_rate = if leg > 0.001 { self.props.walk_speed / leg } else { 1.0 };
        self.walk_t = rt.attr_f32("WalkTtl").unwrap_or(0.0);
    }
}

/// Зазор, м: идущий пешеход встаёт, если столько его пути впереди входит в машину (у оригинала — 0,
/// встаёт касанием). Отступление по просьбе пользователя 19.11.2026, №318.
pub const WALKER_GAP: f32 = 1.5;

/// Отрезок `p → p + d` задевает прямоугольник `|x| ≤ half.x, |y| ≤ half.y` (по плоскостям).
pub fn segment_hits_rect(p: Vec2, d: Vec2, half: Vec2) -> bool {
    let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
    for (p, d, h) in [(p.x, d.x, half.x), (p.y, d.y, half.y)] {
        if d.abs() < 1e-6 {
            if p.abs() > h {
                return false;
            }
            continue;
        }
        let (a, b) = ((-h - p) / d, (h - p) / d);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Пешеход проходит путь из двух точек: стоит, поворачивается, идёт, в конце — `GE_TARGET_REACHED`.
    #[test]
    fn walks_path() {
        let mut w = Walker::new(Props { walk_speed: 2.5, turn_speed: 500.0_f32.to_radians(), max_stand: 0.0 });
        let path = [Vec2::new(0.0, 0.0), Vec2::new(0.0, 10.0)];
        assert!(w.set_path("p", &path));
        assert!(!w.add_path("p", &path), "повтор имени не добавляется");
        let (mut pos, mut dir) = (Vec3::ZERO, Vec3::X);
        let mut rand = || 0.5;
        let mut reached = false;
        for _ in 0..1000 {
            let s = w.update(0.01, pos, dir, None, (600.0, 650.0), &mut rand);
            pos = s.pos.unwrap_or(pos);
            dir = s.dir.unwrap_or(dir);
            reached |= s.reached;
            if reached {
                break;
            }
        }
        assert!(reached, "дошёл до конца пути");
        assert!((pos.z - 10.0).abs() < 0.01 && dir.z > 0.99, "у последней точки, смотрит по пути: {pos:?} {dir:?}");
    }

    /// Зазор у машины (№318): путь в машину — задевает, мимо и от неё — нет; идущий смотрит на точку пути.
    #[test]
    fn walker_gap_sees_car_ahead() {
        let half = Vec2::new(1.0, 2.0);
        let gap = WALKER_GAP;
        assert!(segment_hits_rect(Vec2::new(0.0, -2.0 - gap + 0.1), Vec2::new(0.0, gap), half), "в машину спереди");
        assert!(!segment_hits_rect(Vec2::new(0.0, -2.0 - gap - 0.1), Vec2::new(0.0, gap), half), "дальше зазора");
        assert!(!segment_hits_rect(Vec2::new(0.0, -2.5), Vec2::new(0.0, -gap), half), "уходит от машины");
        assert!(!segment_hits_rect(Vec2::new(1.5, -3.0), Vec2::new(0.0, gap), half), "идёт мимо борта");
        assert!(segment_hits_rect(Vec2::new(-2.0, 0.0), Vec2::new(gap, 0.0), half), "в борт сбоку");
        let mut w = Walker::new(Props { walk_speed: 2.5, turn_speed: 500.0_f32.to_radians(), max_stand: 0.0 });
        w.set_path("p", &[Vec2::new(0.0, 0.0), Vec2::new(0.0, 10.0)]);
        assert_eq!(w.heading(Vec3::ZERO), None, "стоит — пути нет");
        let mut rand = || 0.5;
        let (mut pos, mut dir) = (Vec3::ZERO, Vec3::X);
        for _ in 0..50 {
            let s = w.update(0.01, pos, dir, None, (600.0, 650.0), &mut rand);
            pos = s.pos.unwrap_or(pos);
            dir = s.dir.unwrap_or(dir);
        }
        let h = w.heading(pos).expect("идёт");
        assert!(h.y > 0.99, "к точке пути: {h:?}");
    }
}
