//! Масло и гвозди: спецоружие `LocationPusher` со снарядами `EngineOilLocation` и `NailLocation` (`smallguns.xml`), и
//! мины `MinePusher` — числа их правил.
//!
//! У оригинала (`LocationPusher::_LaunchShells`, `TemporaryLocation`) выстрел ставит позади машины локацию: середина в
//! `радиус + полдлины + 4` от середины машины, через `ActivateTime` она включается и живёт ещё `TTL` секунд.
//! Машина в масле (`EngineOilLocation::OnObjectIn` → `Vehicle::IncOnOilMode`) теряет сцепление колёс совсем
//! (`CollideWheelAndLandscape`: `mu = mu2 = 0`), на гвоздях (`NailLocation` → `IncStoppageMode`) каждый ход обнуляет
//! скорость (`Vehicle::Update`). Касание — шар локации против шара машины (`Location::_CheckIncomingOutgoingObjects`).
//! Мина (`Mine::Update`) падает на землю сама, через `TimeForActivation` взводится, через `TTL` рвётся своей волной, а
//! взведённая рвётся от касания машины (`ProcessShellAndBody`).
//!
//! Отступления (решение пользователя 03.11.2026, issue #69 — у оригинала спецоружие почти бесполезно): радиус масла
//! и гвоздей — `OIL_RADIUS`, `NAILS_RADIUS` вместо `LookRadius` 5 и 10 м; гвозди щадят машины группировки бросившего
//! и её союзников (решение пользователя 25.11.2026, #127); мина взводится за `MINE_ARM` вместо 10 с и рвётся, когда машина чужой группировки ближе
//! `MINE_TRIGGER`. Эффект выпуска оригинала рассчитан на его радиус — зону накрывают его тихие копии (`spots`).

use glam::{Vec2, Vec3};

/// Радиус лужи масла, м (у `engineOilLocation` 5).
pub const OIL_RADIUS: f32 = 25.0;
/// Радиус россыпи гвоздей, м (у `nailLocation` 10).
pub const NAILS_RADIUS: f32 = 25.0;
/// Мина взводится через столько секунд (у прототипа `mine` `TimeForActivation` 10).
pub const MINE_ARM: f32 = 1.0;
/// Взведённая мина рвётся, когда середина машины чужой группировки ближе этого, м.
pub const MINE_TRIGGER: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Oil,
    Nails,
}

/// Зона масла или гвоздей (`TemporaryLocation`).
pub struct Zone {
    pub kind: Kind,
    pub center: Vec3,
    pub radius: f32,
    /// Группировка того, кто бросил.
    pub belong: i32,
    /// `m_TL`: секунд с выпуска, а после включения — с включения.
    t: f32,
    activate: f32,
    ttl: f32,
    active: bool,
}

impl Zone {
    pub fn new(kind: Kind, center: Vec3, belong: i32, activate: f32, ttl: f32) -> Zone {
        let radius = match kind {
            Kind::Oil => OIL_RADIUS,
            Kind::Nails => NAILS_RADIUS,
        };
        Zone { kind, center, radius, belong, t: 0.0, activate, ttl, active: false }
    }

    /// `TemporaryLocation::Update`: включение через `activate`, конец — через `ttl` после него.
    pub fn update(&mut self, dt: f32) {
        self.t += dt;
        if !self.active && self.t > self.activate {
            self.t = 0.0;
            self.active = true;
        }
    }

    pub fn alive(&self) -> bool {
        !self.active || self.t <= self.ttl
    }

    /// Шар машины (середина, радиус) задевает включённую зону.
    pub fn covers(&self, p: Vec3, size: f32) -> bool {
        self.active && self.alive() && p.distance(self.center) < self.radius + size
    }
}

/// Места тихих копий эффекта выпуска (радиус эффекта `spot`), накрывающие круг `radius` с серединой в нуле: сама
/// середина — у эффекта оригинала, копии — подсолнухом (угол Фогеля), по площади круга.
pub fn spots(radius: f32, spot: f32) -> Vec<Vec2> {
    let spot = spot.max(1.0);
    let count = ((radius / spot).powi(2)).round() as usize;
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    (1..count)
        .map(|i| {
            let r = (radius - spot * 0.5).max(0.0) * (i as f32 / (count - 1).max(1) as f32).sqrt();
            let a = i as f32 * golden;
            Vec2::new(a.cos(), a.sin()) * r
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_waits_activation_then_lives_ttl() {
        let mut z = Zone::new(Kind::Oil, Vec3::ZERO, 1, 0.2, 10.0);
        assert!(!z.covers(Vec3::ZERO, 1.0));
        for _ in 0..15 {
            z.update(1.0 / 60.0);
        }
        assert!(z.covers(Vec3::new(OIL_RADIUS, 0.0, 0.0), 1.0));
        assert!(!z.covers(Vec3::new(OIL_RADIUS + 2.0, 0.0, 0.0), 1.0));
        // Включилась на 13-м шаге, отсчёт `TTL` — с нуля: ещё 2 + 597 шагов — 9,98 с.
        for _ in 0..597 {
            z.update(1.0 / 60.0);
        }
        assert!(z.alive());
        for _ in 0..2 {
            z.update(1.0 / 60.0);
        }
        assert!(!z.alive());
    }

    #[test]
    fn spots_cover_the_disc() {
        let s = spots(25.0, 5.0);
        assert_eq!(s.len(), 24);
        assert!(s.iter().all(|p| p.length() <= 22.5 + 0.01));
        // Ни одна точка круга не дальше двух радиусов эффекта от ближайшего места.
        for i in 0..40 {
            let a = i as f32 * 0.7;
            let r = (i % 5) as f32 * 5.0;
            let p = Vec2::new(a.cos(), a.sin()) * r;
            let near = s.iter().chain(std::iter::once(&Vec2::ZERO)).map(|q| q.distance(p)).fold(f32::MAX, f32::min);
            assert!(near < 10.0, "{p} {near}");
        }
    }
}
