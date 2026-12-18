//! Скины машин (`PhysicObj::SetSkin`, `ComplexPhysicObj::SetSkin`, `Vehicle::SetRandomSkin`, `Vehicle::CheckSkin`,
//! с поправками сообщества retruxxextra).
//!
//! У объекта один номер скина (`m_skinNumber`). Остов у каждой модели — её последний скин (решение пользователя
//! 18.10.2026): он не раскраска и при перекраске не надевается. Части, орудия и колёса берут номер машины, только
//! если у их модели такой скин есть и он не последний (`AnimatedModel::HasPartSkin`): орудие с 8 скинами при
//! раскраске машины в 8-15-й (или 7-й — его остов) остаётся в своём, колесо с двумя скинами — в первом. Остов
//! объекта (`SKIN_WRECK`) — последний скин части с наибольшим числом скинов (`GetWreckSkinNumber`); при гибели
//! каждая часть надевает свой последний. Случайный скин — один из скинов, загруженных картой для модели кабины
//! (`servers.xml`: `params="skins: …;"`), кроме остова.

use crate::combat::Rand;
use crate::game::Game;
use std::collections::HashMap;

/// `m3d::SKIN_WRECK`.
pub const WRECK: i32 = -1;

/// Модели частей машины по гнёздам (порядок `m_vehicleParts` — по именам гнёзд).
pub type PartModels = Vec<(String, String)>;

/// Сколько скинов у модели и какой из них остов: `Game` читает модели, скрипты берут запомненное боем
/// (`SkinCache`).
pub trait Info {
    fn skin_count(&self, model: &str) -> usize;
    fn wreck_skin(&self, model: &str, skins: usize) -> usize;
}

impl Info for Game {
    fn skin_count(&self, model: &str) -> usize {
        Game::skin_count(self, model)
    }
    fn wreck_skin(&self, model: &str, skins: usize) -> usize {
        Game::wreck_skin(self, model, skins)
    }
}

/// Запомненные боем числа скинов и остовы моделей и модели частей машин (для `SetSkin`, `SetRandomSkin` из Lua).
#[derive(Default, Clone)]
pub struct SkinCache {
    pub models: HashMap<String, (usize, usize)>,
    pub vehicles: HashMap<i32, PartModels>,
}

impl SkinCache {
    /// Модели частей машины, если про все известно.
    pub fn parts(&self, id: i32) -> Option<&PartModels> {
        self.vehicles.get(&id).filter(|p| p.iter().all(|(_, m)| self.models.contains_key(m)))
    }

    /// Запомнить модели машины и их скины.
    pub fn remember(&mut self, game: &Game, id: i32, parts: &PartModels) {
        for (_, m) in parts {
            if !self.models.contains_key(m) {
                let n = game.skin_count(m);
                self.models.insert(m.clone(), (n, game.wreck_skin(m, n)));
            }
        }
        if self.vehicles.get(&id) != Some(parts) {
            self.vehicles.insert(id, parts.clone());
        }
    }
}

impl Info for SkinCache {
    fn skin_count(&self, model: &str) -> usize {
        self.models.get(model).map_or(0, |m| m.0)
    }
    fn wreck_skin(&self, model: &str, _: usize) -> usize {
        self.models.get(model).map_or(0, |m| m.1)
    }
}

/// Модели частей прототипа машины с заменами (`refit`: гнездо → прототип).
pub fn proto_parts(game: &Game, vehicle: &str, refit: &[(String, String)]) -> PartModels {
    let mut parts: std::collections::BTreeMap<String, String> = crate::generator::default_parts(game, vehicle).into_iter().map(|(s, p)| (s.to_ascii_uppercase(), p)).collect();
    for (s, p) in refit {
        if p.is_empty() {
            parts.remove(&s.to_ascii_uppercase());
        } else {
            parts.insert(s.to_ascii_uppercase(), p.clone());
        }
    }
    parts.into_iter().filter_map(|(s, p)| Some((s, game.prototype_model(&p)?.to_ascii_lowercase()))).collect()
}

/// Модели частей машины мира.
pub fn world_parts(game: &Game, world: &crate::world::World, vehicle: i32) -> PartModels {
    world
        .parts_of(vehicle)
        .into_iter()
        .filter_map(|(s, o)| Some((s.to_ascii_uppercase(), game.prototype_model(&world.get(o)?.prototype)?.to_ascii_lowercase())))
        .collect()
}

/// `ComplexPhysicObj::GetWreckSkinNumber`: скин остова модели части с наибольшим числом скинов; -1 — моделей нет.
pub fn wreck_number<I: Info + ?Sized>(game: &I, parts: &PartModels) -> i32 {
    let mut widest: Option<(&str, usize)> = None;
    for (_, m) in parts {
        let n = game.skin_count(m);
        if n > 0 && widest.is_none_or(|(_, w)| n > w) {
            widest = Some((m, n));
        }
    }
    widest.map_or(-1, |(m, n)| game.wreck_skin(m, n) as i32)
}

/// `ComplexPhysicObj::GetSkinCount`: наибольшее число скинов у моделей частей.
pub fn count<I: Info + ?Sized>(game: &I, parts: &PartModels) -> usize {
    parts.iter().map(|(_, m)| game.skin_count(m)).max().unwrap_or(0)
}

/// Сохраняем результат первого CheckSkin, пока скрипт не назначил другой номер.
pub fn refresh_pending(seen: &mut Option<i32>, pending: &mut Option<i32>, current: i32) {
    if seen.is_some_and(|previous| previous != current) {
        *seen = Some(current);
        *pending = Some(current);
    }
}

/// Номер объекта после `SetSkin(skin)`: остов — номер остова объекта.
pub fn set<I: Info + ?Sized>(game: &I, parts: &PartModels, skin: i32) -> i32 {
    let wreck = wreck_number(game, parts);
    if skin == WRECK && wreck >= 0 { wreck } else { skin }
}

/// `ComplexPhysicObj::ToPartSkin`: номер остова объекта частям — как `SKIN_WRECK`.
pub fn part_skin<I: Info + ?Sized>(game: &I, parts: &PartModels, skin: i32) -> i32 {
    let wreck = wreck_number(game, parts);
    if wreck >= 0 && skin == wreck { WRECK } else { skin }
}

/// `AnimatedModel::HasPartSkin`: остов — всегда, раскраска — если она есть у модели и не её остов.
pub fn has_part_skin<I: Info + ?Sized>(game: &I, model: &str, skin: i32) -> bool {
    let n = game.skin_count(model);
    skin == WRECK || (skin >= 0 && (skin as usize) < n && skin as usize != game.wreck_skin(model, n))
}

/// Скины, которые карта грузит модели (`LoadSkins`); `None` — все.
pub fn loaded<'a>(skins_to_load: &'a HashMap<String, Vec<usize>>, model: &str) -> Option<&'a Vec<usize>> {
    skins_to_load.get(&model.to_ascii_lowercase())
}

/// `Vehicle::SetRandomSkin`: случайный из скинов машины, загруженных для модели кабины, кроме остова
/// (`skins.size() * rand() / 0x8000`); нет кабины — скин не меняется (`None`), нет подходящих — 0 без `rand()`.
pub fn random<I: Info + ?Sized>(game: &I, skins_to_load: &HashMap<String, Vec<usize>>, parts: &PartModels, rand: &mut Rand) -> Option<i32> {
    let (_, cabin) = parts.iter().find(|(s, _)| s == "CABIN")?;
    let list = loaded(skins_to_load, cabin);
    let wreck = wreck_number(game, parts);
    let skins: Vec<i32> = (0..count(game, parts) as i32).filter(|&s| s != wreck && list.is_none_or(|l| l.contains(&(s as usize)))).collect();
    let skin = if skins.is_empty() { 0 } else { skins[(skins.len() as u32 * rand.next() / 0x8000) as usize] };
    Some(set(game, parts, skin))
}

/// `Vehicle::CheckSkin`: у чужой машины скин, которого карта не грузит модели кабины, — первый загруженный;
/// машине игрока — любой (он подгружается).
pub fn check<I: Info + ?Sized>(game: &I, skins_to_load: &HashMap<String, Vec<usize>>, parts: &PartModels, skin: i32, player: bool) -> i32 {
    if player {
        return skin;
    }
    let Some((_, cabin)) = parts.iter().find(|(s, _)| s == "CABIN") else { return skin };
    let Some(list) = loaded(skins_to_load, cabin).filter(|l| !l.is_empty()) else { return skin };
    let model_skin = if skin == WRECK { game.wreck_skin(cabin, game.skin_count(cabin)) as i32 } else { skin };
    if model_skin >= 0 && list.contains(&(model_skin as usize)) {
        skin
    } else {
        *list.iter().min().unwrap() as i32
    }
}

/// `SkinSwitcher::GetMaxSkinCount`: без кабины — 0, иначе наибольшее число скинов у частей.
fn switch_count<I: Info + ?Sized>(info: &I, parts: &PartModels) -> usize {
    if parts.iter().any(|(s, _)| s == "CABIN") { count(info, parts) } else { 0 }
}

/// `SkinSwitcher::IsSkinAvailable`: скин есть у машины и это не её остов.
pub fn available<I: Info + ?Sized>(info: &I, parts: &PartModels, skin: i32) -> bool {
    skin >= 0 && (skin as usize) < switch_count(info, parts) && skin != wreck_number(info, parts)
}

/// `SkinSwitcher::IsSkinApplicable`: доступен и загружен картой для модели кабины.
pub fn applicable<I: Info + ?Sized>(info: &I, skins_to_load: &HashMap<String, Vec<usize>>, parts: &PartModels, skin: i32) -> bool {
    let Some((_, cabin)) = parts.iter().find(|(s, _)| s == "CABIN") else { return false };
    available(info, parts, skin) && loaded(skins_to_load, cabin).is_none_or(|l| l.contains(&(skin as usize)))
}

/// `SkinSwitcher::GetNextSkin` (`forward`) и `GetPrevSkin`: ближайший применимый скин за текущим.
pub fn step<I: Info + ?Sized>(info: &I, skins_to_load: &HashMap<String, Vec<usize>>, parts: &PartModels, cur: i32, forward: bool) -> Option<i32> {
    let n = switch_count(info, parts) as i32;
    if forward {
        (cur.max(-1) + 1..n).find(|&s| applicable(info, skins_to_load, parts, s))
    } else {
        if cur - 1 < 0 {
            return None;
        }
        (0..=(cur - 1).min(n - 1)).rev().find(|&s| applicable(info, skins_to_load, parts, s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intro_set_skin_before_first_render() {
        let (mut seen, mut pending) = (Some(0), Some(0));
        refresh_pending(&mut seen, &mut pending, 3);
        assert_eq!(pending.take(), Some(3));
        refresh_pending(&mut seen, &mut pending, 3);
        assert_eq!(pending, None);
        refresh_pending(&mut seen, &mut pending, 0);
        assert_eq!(pending, Some(0));
    }

    #[test]
    fn preserve_first_check_skin() {
        let (mut seen, mut pending) = (None, None);
        refresh_pending(&mut seen, &mut pending, 6);
        assert_eq!((seen, pending), (None, None));
        seen = Some(6);
        pending = Some(2);
        refresh_pending(&mut seen, &mut pending, 6);
        assert_eq!(pending, Some(2));
    }

    /// Кабина с 16 скинами, орудие с 8, колесо с 2: остов — последний у каждой, раскраска не надевает чужой остов.
    #[test]
    fn last_skin_is_wreck() {
        let mut c = SkinCache::default();
        for (m, n) in [("cab", 16), ("gun", 8), ("wheel", 2)] {
            c.models.insert(m.into(), (n, n - 1));
        }
        let parts: PartModels = vec![("CABIN".into(), "cab".into()), ("CABIN_SMALL_GUN".into(), "gun".into())];
        assert_eq!(wreck_number(&c, &parts), 15);
        assert_eq!(set(&c, &parts, WRECK), 15);
        assert_eq!(part_skin(&c, &parts, 15), WRECK);
        // Раскраска 9: кабина берёт, орудие (8 скинов) и колесо — нет.
        assert!(has_part_skin(&c, "cab", 9));
        assert!(!has_part_skin(&c, "gun", 9));
        assert!(!has_part_skin(&c, "wheel", 1));
        // 7 — остов орудия: орудие его не надевает, кабина — да.
        assert!(!has_part_skin(&c, "gun", 7));
        assert!(has_part_skin(&c, "cab", 7));
        // Остов — всем.
        assert!(has_part_skin(&c, "gun", WRECK) && has_part_skin(&c, "wheel", WRECK));
        // Случайный — не остов объекта.
        let mut r = Rand::new(1);
        for _ in 0..200 {
            assert_ne!(random(&c, &HashMap::new(), &parts, &mut r), Some(15));
        }
    }
}
