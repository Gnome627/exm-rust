//! Зоны заражения (`InfectionZone`, `InfectionTeam` оригинала): пока игрок внутри многоугольника
//! зоны и её прошлая волна кончилась, раз в `DropOutTimeOut` секунд из точки высадки, которую игрок
//! не видит, выезжает новая банда группировки зоны — если враги рядом с игроком слабее половины
//! его самого — и сразу нападает на него. Сила банды — сила игрока за вычетом врагов рядом
//! (`Schwarz`), её собирает генератор машин. Банда, ушедшая дальше `BlindTeamDist` дольше
//! `BlindTeamTime`, бросает погоню; дальше `CriticalTeamDist` дольше `CriticalTeamTime` — исчезает.
//!
//! Здесь — состояние зон и правила; машины ставит, ищет точки и меряет силу `drive.rs`.

use crate::formats::xml;
use crate::game::Game;
use crate::meridian::infection;
use glam::{Vec2, Vec3};
use std::path::Path;

/// Числа зон из `globalproperties.xml` (`InfectionZones`).
#[derive(Clone, Copy)]
pub struct Props {
    /// Во сколько раз дольше ждать следующую волну (`ZoneRespawnTimeOutIncreaseCoeff`).
    pub respawn_increase: f32,
    pub shares: Option<infection::Shares>,
}

impl Props {
    pub fn load(path: &Path) -> Self {
        let mut p = Props { respawn_increase: 1.0, shares: None };
        if let Ok(doc) = xml::load(path) {
            p.shares = infection::Shares::read(&doc);
            if let Some(z) = doc.child("InfectionZones") {
                p.respawn_increase = z.attr_f32("ZoneRespawnTimeOutIncreaseCoeff").unwrap_or(p.respawn_increase);
            }
        }
        p
    }
}

pub struct Zone {
    pub name: String,
    pub belong: i32,
    polygon: Vec<Vec2>,
    pub drops: Vec<Vec2>,
    /// Прототип банды (`InfectionTeamPrototypeName`).
    pub team_proto: String,
    pub limits: Option<infection::Limits>,
    pub min_dist: f32,
    pub critical: (f32, f32),
    pub blind: (f32, f32),
    /// Косинус половины сектора высадки впереди игрока (`DropOutSegmentAngle`).
    pub drop_cos: f32,
    base_timeout: f32,
    timeout: f32,
    time: f32,
    inside: bool,
    /// Банда зоны (номер в реестре) и сколько она уже за пределами дистанций.
    pub team: Option<i32>,
    beyond_critical: f32,
    beyond_blind: f32,
    /// Новая волна стоит, но ещё не появилась в мире: напасть, когда появится.
    pub pending_attack: bool,
}

/// Что зона просит сделать на этом шаге.
pub enum Ask {
    /// Выпустить банду силы `rest` (`_TryDropOut`).
    DropOut { rest: f32 },
    /// Банда ушла слишком далеко: бросить погоню (`PutCommand(3)`).
    Stop,
    /// Банда ушла слишком далеко слишком надолго: убрать её машины.
    Remove,
}

/// Точка внутри многоугольника на плоскости x/z (чётность пересечений).
fn inside(polygon: &[Vec2], p: Vec2) -> bool {
    let mut odd = false;
    let n = polygon.len();
    for i in 0..n {
        let (a, b) = (polygon[i], polygon[(i + n - 1) % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            odd = !odd;
        }
    }
    odd
}

/// Зоны карты из `dynamicscene.xml`: объекты класса `InfectionZone` на любой глубине.
pub fn load(game: &Game, map_dir: &Path) -> Vec<Zone> {
    fn points(el: &xml::Element, list: &str) -> Vec<Vec2> {
        // Точка без `x` или `y` берёт значение прошлой (`InfectionZone::LoadFromXML`).
        let (mut x, mut y) = (0.0, 0.0);
        el.child(list).map_or(Vec::new(), |l| {
            l.children_named("Point")
                .map(|p| {
                    x = p.attr_f32("x").unwrap_or(x);
                    y = p.attr_f32("y").unwrap_or(y);
                    Vec2::new(x, y)
                })
                .collect()
        })
    }
    fn walk(game: &Game, el: &xml::Element, out: &mut Vec<Zone>) {
        for o in el.children_named("Object") {
            let proto = o.attr("Prototype").unwrap_or("");
            if game.prototype_attr(proto, "Class") == Some("InfectionZone") {
                let num = |a: &str, d: f32| game.prototype_f32(proto, a).unwrap_or(d);
                // Время между волнами берётся из объекта сцены; у прототипа оно читается, но в
                // оригинале не используется — без записи в сцене 30 с.
                let timeout = o.attr_f32("DropOutTimeOut").unwrap_or(30.0);
                let rt = o.child("Runtime");
                let angle = game.prototype_attr(proto, "DropOutSegmentAngle").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(180);
                out.push(Zone {
                    name: o.attr("Name").unwrap_or("").to_string(),
                    belong: o.attr("Belong").and_then(|b| b.trim().parse().ok()).unwrap_or(-1),
                    polygon: points(o, "Polygon"),
                    drops: points(o, "DropOut"),
                    team_proto: o.attr("InfectionTeamPrototypeName").unwrap_or("").to_string(),
                    limits: infection::Limits::read(o),
                    min_dist: num("MinDistToPlayer", 100.0),
                    critical: (num("CriticalTeamDist", 1_000_000.0), num("CriticalTeamTime", 0.0)),
                    blind: (num("BlindTeamDist", 1_000_000.0), num("BlindTeamTime", 0.0)),
                    drop_cos: ((angle / 2) as f32).to_radians().cos(),
                    base_timeout: timeout,
                    // Сейв (`InfectionZone::LoadRuntimeValues`): нынешний таймаут волны, сколько прошло, был ли игрок.
                    timeout: rt.and_then(|r| r.attr_f32("CurrentDropOutTimeOut")).unwrap_or(timeout),
                    time: rt.and_then(|r| r.attr_f32("DropOutTime")).unwrap_or(0.0),
                    inside: rt.and_then(|r| r.attr("HadPlayerInside")).or(o.attr("HadPlayerInside")).is_some_and(|v| v.trim() == "1"),
                    team: None,
                    beyond_critical: 0.0,
                    beyond_blind: 0.0,
                    pending_attack: false,
                });
            }
            walk(game, o, out);
        }
    }
    let mut out = Vec::new();
    if let Ok(doc) = crate::level::read_scene(game, &crate::level::map_file(map_dir, "dynamicscene.xml")) {
        walk(game, &doc, &mut out);
    }
    out
}

impl Zone {
    /// Шаг зоны (`InfectionZone::Update`): отсчёт ведётся, пока игрок внутри и нет активной волны.
    pub fn update(&mut self, dt: f32, player: Vec3, wave_active: bool, strength: impl FnOnce() -> (f32, f32)) -> Option<Ask> {
        let now = inside(&self.polygon, Vec2::new(player.x, player.z));
        if now != self.inside {
            self.timeout = self.base_timeout;
            // #150: при новом входе ждём весь DropOutTimeOut, включая первую волну.
            self.time = 0.0;
            self.inside = now;
        }
        if !self.inside {
            return None;
        }
        // `_WatchRespawn`: отсчёт идёт, только пока прошлой волны нет.
        if wave_active {
            self.time = 0.0;
            return None;
        }
        if self.time < self.timeout {
            self.time += dt;
            return None;
        }
        let (player_power, enemies) = strength();
        // Целые, как в оригинале: враги слабее половины игрока (`playerSchwarz >> 1`).
        let (p, e) = (player_power as u32, enemies as u32);
        (e < p >> 1).then(|| Ask::DropOut { rest: (p - e) as f32 })
    }

    /// Игрок в многоугольнике зоны.
    /// Ход зоны для сейва (`InfectionZone::SaveRuntimeValues`): таймаут волны, сколько прошло, был ли игрок внутри.
    pub fn runtime(&self) -> (f32, f32, bool) {
        (self.timeout, self.time, self.inside)
    }

    /// `InfectionZone::ResetTimeOut`: отсчёт до волны закончен (`m_timeForRespawn = m_timeoutForRespawn`).
    pub fn set_property(&mut self, id: u8, value: &str) {
        let number = value.parse().unwrap_or(0.0);
        match id {
            70 => self.min_dist = number, 71 => self.critical.0 = number, 72 => self.critical.1 = number,
            73 => self.team_proto = value.into(), 74 => { self.base_timeout = number; self.timeout = number; }
            _ => {}
        }
    }

    pub fn reset_timeout(&mut self) {
        self.time = self.timeout;
    }

    pub fn contains(&self, p: Vec3) -> bool {
        inside(&self.polygon, Vec2::new(p.x, p.z))
    }

    /// Отсчёт до волны — для отладки.
    pub fn timer(&self) -> String {
        format!("отсчёт {:.1} из {:.1}", self.time, self.timeout)
    }

    /// Волна вышла: следующую ждать дольше (`ZoneRespawnTimeOutIncreaseCoeff`).
    pub fn dropped(&mut self, props: Props) {
        self.timeout *= props.respawn_increase;
        self.time = 0.0;
    }

    /// Шаг банды (`InfectionTeam::_TeamUpdate`): `dist` — от ближайшей её машины до игрока (нет
    /// машин — `None`).
    pub fn watch_team(&mut self, dt: f32, dist: Option<f32>) -> Option<Ask> {
        let far = |limit: f32| dist.is_some_and(|d| d >= limit);
        self.beyond_blind = if far(self.blind.0) { self.beyond_blind + dt } else { 0.0 };
        let mut ask = None;
        if self.beyond_blind > self.blind.1 {
            ask = Some(Ask::Stop);
            // Далеко вниз, чтобы команда не повторялась, пока банда далеко.
            self.beyond_blind = -100_000_000.0;
        }
        self.beyond_critical = if far(self.critical.0) { self.beyond_critical + dt } else { 0.0 };
        // Сравнение нестрогое, и вблизи отсчёт сбрасывается в 0: при `CriticalTeamTime` 0 банда
        // исчезала бы на каждом шаге, как бы близко ни была, — так и в оригинале.
        if self.beyond_critical >= self.critical.1 && dist.is_some() {
            ask = Some(Ask::Remove);
            self.beyond_critical = 0.0;
        }
        ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> Zone {
        Zone {
            name: "z".into(),
            belong: 1002,
            polygon: vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0), Vec2::new(100.0, 100.0), Vec2::new(0.0, 100.0)],
            drops: Vec::new(),
            team_proto: String::new(),
            limits: None,
            min_dist: 200.0,
            critical: (800.0, 5.0),
            blind: (200.0, 20.0),
            drop_cos: 0.0,
            base_timeout: 20.0,
            timeout: 20.0,
            time: 0.0,
            inside: false,
            team: None,
            beyond_critical: 0.0,
            beyond_blind: 0.0,
            pending_attack: false,
        }
    }

    #[test]
    fn waves_come_while_player_inside() {
        let mut z = zone();
        let at = Vec3::new(50.0, 0.0, 50.0);
        let outside = Vec3::new(500.0, 0.0, 500.0);
        let weak_enemies = || (1000.0, 100.0);
        assert!(z.update(1.0, outside, false, weak_enemies).is_none());
        assert!(z.update(1.0, at, false, weak_enemies).is_none());
        assert_eq!(z.runtime(), (20.0, 1.0, true));
        assert!(z.update(19.0, at, false, weak_enemies).is_none());
        // Враги рядом сильнее половины игрока — волны нет.
        assert!(z.update(0.1, at, false, || (1000.0, 600.0)).is_none());
        assert!(matches!(z.update(0.1, at, false, weak_enemies), Some(Ask::DropOut { rest }) if rest == 900.0));
        z.dropped(Props { respawn_increase: 1.5, shares: None });
        assert!(z.update(35.0, at, true, weak_enemies).is_none());
        assert_eq!(z.runtime(), (30.0, 0.0, true));
        assert!(z.update(30.0, at, false, weak_enemies).is_none());
        assert!(matches!(z.update(0.1, at, false, weak_enemies), Some(Ask::DropOut { .. })));
        assert!(z.update(1.0, outside, false, weak_enemies).is_none());
        assert!(z.update(1.0, at, true, weak_enemies).is_none());
        assert_eq!(z.runtime(), (20.0, 0.0, true));
    }

    #[test]
    fn far_gang_stops_then_vanishes() {
        let mut z = zone();
        assert!(z.watch_team(1.0, Some(100.0)).is_none());
        let mut asks = Vec::new();
        for _ in 0..25 {
            if let Some(a) = z.watch_team(1.0, Some(900.0)) {
                asks.push(matches!(a, Ask::Remove));
            }
        }
        assert!(asks.contains(&true));
    }
}
