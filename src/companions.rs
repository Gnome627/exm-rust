//! Спутники игрока (`NPCMotionController` оригинала, `server/objects/npcmotioncontroller.cpp`).
//!
//! Контроллер — объект мира (прототип `someNPCMotionController`), которому скрипт отдаёт машину
//! (`setVehicleUnderControl`): Лиза на `r1m1`–`r4m1`, Друид на `r3m1`. Пока у машины нет роли в бою
//! (`Vehicle::GetRole`), контроллер каждый шаг велит ей ехать в точку рядом с машиной игрока
//! (`SetExternalDestination`). Точка — в осях игрока (x вправо от хода, y вперёд) по одному из восьми
//! стилей, стиль и его числа разыгрываются заново раз в 1–100 с. Машина погибла — контроллер убирается
//! (`GE_OBJECT_DIE`). При переезде контроллер забирает с собой машину или всю её команду
//! (`SetPassedToAnotherMapStatus`), а первую такую машину ставят рядом с игроком (`PassageData`).

use crate::combat::Rand;
use crate::formats::xml::Element;
use glam::{Vec2, Vec3};

/// Стили движения (`MotionStyle`).
pub const WITH_PLAYER: i32 = 0;
pub const CIRCLE: i32 = 1;
pub const PENDULUM_RIGHT: i32 = 2;
pub const PENDULUM_LEFT: i32 = 3;
pub const PENDULUM_TOP: i32 = 4;
pub const PENDULUM_BOTTOM: i32 = 5;
pub const CHIEF: i32 = 6;
pub const CHIEF_PENDULUM: i32 = 7;

/// Состояние контроллера (поля `NPCMotionController`).
#[derive(Clone, Debug)]
pub struct Controller {
    /// `m_vehicleUnderControlId`; -1 — машины нет.
    pub vehicle: i32,
    pub style: i32,
    pub elapsed: f32,
    pub time_for_state: f32,
    pub dist: f32,
    /// `m_characteristicPeriod`: не пишется в сейв и не читается из него (у оригинала тоже).
    pub period: f32,
    /// Последняя заданная точка (`m_lastDesiredPosition`).
    pub last: Vec3,
}

impl Default for Controller {
    fn default() -> Self {
        Controller { vehicle: -1, style: WITH_PLAYER, elapsed: 0.0, time_for_state: 0.0, dist: 10.0, period: 5.0, last: Vec3::ZERO }
    }
}

impl Controller {
    /// `LoadRuntimeValues`: машина, стиль и время стиля из `Runtime` сейва.
    pub fn from_runtime(rt: Option<&Element>) -> Controller {
        let mut c = Controller::default();
        let Some(rt) = rt else { return c };
        let int = |k: &str| rt.attr(k).and_then(|v| v.trim().parse::<i32>().ok());
        c.vehicle = int("VehicleUnderControl").unwrap_or(c.vehicle);
        c.style = int("Style").unwrap_or(c.style);
        c.elapsed = rt.attr_f32("ElapsedStateTime").unwrap_or(c.elapsed);
        c.time_for_state = rt.attr_f32("TimeForState").unwrap_or(c.time_for_state);
        c.dist = rt.attr_f32("CharacteristicDist").unwrap_or(c.dist);
        c
    }

    /// `SaveRuntimeValues`.
    pub fn save(&self, rt: &mut Element) {
        rt.set("VehicleUnderControl", self.vehicle)
            .set("Style", self.style)
            .set("ElapsedStateTime", format!("{:.3}", self.elapsed))
            .set("TimeForState", format!("{:.3}", self.time_for_state))
            .set("CharacteristicDist", format!("{:.3}", self.dist));
    }
}

/// Машина игрока для расчёта: место (`getPhysicObjOrPhysicBodyPosition`), середина корпуса
/// (`GetGeometricCenter`), скорость и направление.
#[derive(Clone, Copy, Debug)]
pub struct PlayerFrame {
    pub pos: Vec3,
    pub center: Vec3,
    pub velocity: Vec3,
    pub direction: Vec3,
}

impl PlayerFrame {
    /// Ось «вперёд» игрока по земле: по ходу, а медленнее 5 м/с — по направлению машины; нулевая — +X.
    fn forward(&self) -> Vec2 {
        let v = if self.velocity.length() < 5.0 { self.direction } else { self.velocity };
        let d = Vec2::new(v.x, v.z).normalize_or_zero();
        if d.length() >= 0.01 { d } else { Vec2::X }
    }

    /// `getCurrentVehiclePosition`: точка мира в осях игрока (x вправо, y вперёд).
    fn local(&self, world: Vec3) -> Vec2 {
        let d = self.forward();
        let (dx, dz) = (world.x - self.pos.x, world.z - self.pos.z);
        Vec2::new(dx * d.y - dz * d.x, dz * d.y + dx * d.x)
    }

    /// `setDesiredVehiclePosition`: точка в осях игрока — в мир, от середины его корпуса и на её высоте.
    fn world(&self, p: Vec2) -> Vec3 {
        let d = self.forward();
        Vec3::new(p.y * d.x + p.x * d.y + self.center.x, self.center.y, -d.x * p.x + p.y * d.y + self.center.z)
    }
}

/// Шаг контроллера (`NPCMotionController::Update`): куда ехать машине. `None` — ничего не задавать
/// (машины или игрока нет, у машины роль в бою). `vehicle_pos` — место машины под управлением.
pub fn step(c: &mut Controller, dt: f32, has_role: bool, vehicle_pos: Vec3, player: Option<&PlayerFrame>, rand: &mut Rand) -> Option<Vec3> {
    if has_role {
        return None;
    }
    c.elapsed += dt;
    if c.elapsed > c.time_for_state {
        c.time_for_state = rand.unit() * 99.0 + 1.0;
        c.elapsed = 0.0;
        c.style = (rand.next() & 7) as i32;
        c.dist = rand.unit() * 40.0 + 10.0;
        c.period = rand.unit() * 8.0 + 2.0;
    }
    let player = player?;
    let phase = c.elapsed / c.period;
    let dist = c.dist;
    let desired = match c.style {
        WITH_PLAYER => Vec2::ZERO,
        CIRCLE => {
            // Кружить: на 30° дальше по кругу от того, где машина сейчас.
            let cur = player.local(vehicle_pos);
            let (s, k) = 30f32.to_radians().sin_cos();
            let mut d = Vec2::new(k * cur.x - s * cur.y, s * cur.x + k * cur.y);
            if d.length() < 0.000_01 {
                d = Vec2::X;
            }
            d.normalize() * dist
        }
        PENDULUM_RIGHT => Vec2::new(-dist, phase.sin() * dist),
        PENDULUM_LEFT => Vec2::new(dist, phase.sin() * dist),
        PENDULUM_TOP => Vec2::new(phase.sin() * dist, dist),
        PENDULUM_BOTTOM => Vec2::new(phase.sin() * dist, -dist),
        CHIEF => Vec2::new(0.0, dist),
        CHIEF_PENDULUM => Vec2::new(phase.sin() * dist * 0.333_333_34, dist),
        _ => return None,
    };
    c.last = player.world(desired);
    Some(c.last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> PlayerFrame {
        // Игрок в (100, 0, 200) едет на север (+Z) 10 м/с.
        PlayerFrame { pos: Vec3::new(100.0, 0.0, 200.0), center: Vec3::new(100.0, 1.0, 200.0), velocity: Vec3::new(0.0, 0.0, 10.0), direction: Vec3::Z }
    }

    #[test]
    fn styles_in_player_frame() {
        let f = frame();
        let mut rand = Rand::new(1);
        // «Вожак» — впереди на свою дистанцию.
        let mut c = Controller { style: CHIEF, dist: 20.0, time_for_state: 1e9, ..Default::default() };
        assert_eq!(step(&mut c, 0.0, false, Vec3::ZERO, Some(&f), &mut rand), Some(Vec3::new(100.0, 1.0, 220.0)));
        // Маятник справа: x = −dist в осях оригинала — это запад при ходе на север (ось x — `dir.y, −dir.x`).
        c.style = PENDULUM_RIGHT;
        let p = step(&mut c, 0.0, false, Vec3::ZERO, Some(&f), &mut rand).unwrap();
        assert!((p - Vec3::new(80.0, 1.0, 200.0)).length() < 1e-4, "{p}");
        // Своя точка в осях игрока и обратно сходятся.
        let w = f.world(Vec2::new(3.0, 7.0));
        assert!((f.local(w) - Vec2::new(3.0, 7.0)).length() < 1e-4);
    }

    #[test]
    fn role_and_reroll() {
        let f = frame();
        let mut rand = Rand::new(7);
        let mut c = Controller::default();
        // Машина в бою — контроллер молчит и время стиля не идёт.
        assert_eq!(step(&mut c, 1.0, true, Vec3::ZERO, Some(&f), &mut rand), None);
        assert_eq!(c.elapsed, 0.0);
        // Первый шаг разыгрывает стиль: время 1…100 с, дистанция 10…50 м, период 2…10 с.
        step(&mut c, 0.1, false, Vec3::new(110.0, 0.0, 200.0), Some(&f), &mut rand);
        assert!((1.0..=100.0).contains(&c.time_for_state) && (10.0..=50.0).contains(&c.dist) && (2.0..=10.0).contains(&c.period));
        assert!((0..8).contains(&c.style));
    }
}
