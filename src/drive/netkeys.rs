//! Сетевые номера турелей и ломаемых объектов расстановки (№221).
//!
//! Турели (`Level::targets`) и ломаемые (`Level::placements`) бой знает по индексу в списках уровня, но у хоста и у
//! гостя эти списки разные: хост собрал карту из `dynamicscene.xml` и бросил кубик баррикад (`Probability`) — выпавшие
//! остались в его списках мёртвыми, а гость грузит мир хоста снимком (сейв), где их нет вовсе; то же с сейвом хоста,
//! снятым после разрушения. На r1m1 после старта турели гостя сдвигались на 2, ломаемые — на 6: гибель турели и поломка
//! мешков баррикады доходили до чужих объектов, а свои у гостя стояли целыми.
//!
//! Поэтому по сети идёт номер ключа объекта — имени в сцене (у безымянного — прототип или модель с местом, у
//! повторов имени — порядковый `#n`), свёрнутого в 30 бит (`TURRET_KEY` занимает 31-й). Каждая сторона переводит его
//! в свой индекс по своему уровню.

use crate::level::Level;
use std::collections::HashMap;

/// Ключи объектов уровня и их сетевые номера.
#[derive(Default, Debug)]
pub struct NetKeys {
    /// Индекс турели — номер; номер — индекс.
    targets: Vec<u32>,
    target_of: HashMap<u32, usize>,
    /// Индекс ломаемой расстановки — номер; номер — индекс.
    places: HashMap<usize, u32>,
    place_of: HashMap<u32, usize>,
}

/// Номер ключа: FNV-1a, 30 бит.
pub fn number(key: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in key.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h & (crate::net::TURRET_KEY - 1)
}

/// Ключи по порядку: повтор имени — с порядковым `#n`.
fn keys(bases: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    bases
        .map(|b| {
            let n = seen.entry(b.clone()).or_insert(0);
            *n += 1;
            if *n == 1 { b } else { format!("{b}#{}", *n - 1) }
        })
        .collect()
}

impl NetKeys {
    pub fn new(level: &Level) -> NetKeys {
        let target_keys = keys(level.targets.iter().map(|t| if t.name.is_empty() { format!("{}@{:.0},{:.0}", t.prototype, t.pos.x, t.pos.z) } else { t.name.clone() }));
        let breakable: Vec<usize> = (0..level.placements.len()).filter(|&i| level.placements[i].breakable.is_some()).collect();
        let place_keys = keys(breakable.iter().map(|&i| {
            let p = &level.placements[i];
            if p.object.is_empty() { format!("{}@{:.0},{:.0},{:.0}", p.model, p.pos.x, p.pos.y, p.pos.z) } else { p.object.clone() }
        }));
        let mut k = NetKeys::default();
        for key in &target_keys {
            k.add_target(key);
        }
        for (&i, key) in breakable.iter().zip(&place_keys) {
            let n = number(key);
            k.places.insert(i, n);
            if k.place_of.contains_key(&n) {
                eprintln!("сеть: номер ломаемого {key} совпал с другим — он по сети не ходит");
                continue;
            }
            k.place_of.insert(n, i);
        }
        k
    }

    pub fn add_target(&mut self, key: &str) {
        let n = number(key);
        let index = self.targets.len();
        self.targets.push(n);
        if self.target_of.insert(n, index).is_some() {
            eprintln!("сеть: номер турели {key} совпал с другой");
        }
    }

    /// Сетевой номер турели по индексу `Level::targets`.
    pub fn target(&self, index: usize) -> u32 {
        self.targets.get(index).copied().unwrap_or(u32::MAX)
    }

    /// Индекс турели по сетевому номеру.
    pub fn target_index(&self, number: u32) -> Option<usize> {
        self.target_of.get(&number).copied()
    }

    /// Сетевой номер ломаемого по индексу расстановки.
    pub fn placement(&self, index: usize) -> Option<u32> {
        self.places.get(&index).copied()
    }

    /// Индекс расстановки по сетевому номеру ломаемого.
    pub fn placement_index(&self, number: u32) -> Option<usize> {
        self.place_of.get(&number).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Повторы имени различаются порядком; номер — в 30 битах.
    #[test]
    fn repeated_names_get_ordinals() {
        let k = keys(["a", "b", "a", "a"].iter().map(|s| s.to_string()));
        assert_eq!(k, ["a", "b", "a#1", "a#2"]);
        assert!(number("barricade8_wwwC3_Child4") < crate::net::TURRET_KEY);
        assert_ne!(number("a#1"), number("a#2"));
    }

    /// №221: у хоста r1m1 — свежая сцена с выпавшими баррикадами, у гостя — тот же мир из сейва хоста, где их нет.
    /// Номера одинаковых турелей и ломаемых совпадают, индексы — нет.
    #[test]
    fn fresh_and_saved_level_agree() {
        let game = crate::game::Game::open(crate::game::Game::locate(None).unwrap()).unwrap();
        let fresh = Level::load(&game, "r1m1").unwrap();
        let host = NetKeys::new(&fresh);
        // Сейв без баррикады `barricade6_wGw42` (её турель и стены — у хоста мёртвые).
        let mut saved = Level::load(&game, "r1m1").unwrap();
        let gone = |name: &str| name.starts_with("barricade6_wGw42");
        saved.targets.retain(|t| !gone(&t.name));
        saved.placements.retain(|p| !gone(&p.object));
        let guest = NetKeys::new(&saved);
        let mut checked = 0;
        for (i, t) in fresh.targets.iter().enumerate().filter(|(_, t)| !gone(&t.name)) {
            let j = guest.target_index(host.target(i)).expect("турель гостя по номеру хоста");
            assert_eq!(saved.targets[j].name, t.name);
            checked += 1;
        }
        for (i, p) in fresh.placements.iter().enumerate().filter(|(_, p)| p.breakable.is_some() && !gone(&p.object)) {
            let j = guest.placement_index(host.placement(i).unwrap()).expect("ломаемый гостя по номеру хоста");
            assert_eq!((saved.placements[j].object.as_str(), saved.placements[j].pos), (p.object.as_str(), p.pos));
            checked += 1;
        }
        assert!(checked > 100, "проверено {checked}");
    }
}
