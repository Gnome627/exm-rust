//! Группы оружия (`WeaponGroupManager`, `WeaponGroup` — `uimisc/weapongroup.cpp`): пять групп орудий машины
//! игрока по гнёздам. Группа стреляет, пока нажат её импульс (`IM_CAR_FIRE_0`…`4`) или `IM_CAR_FIRE_ALL`
//! (`WeaponGroup::CanFire`); орудие вне групп не стреляет. Новое орудие встаёт в группу по своему типу
//! (`GetDefaultWeaponGroupIdForWeapon`), снятое уходит из групп (`ValidateWeaponGroups`). Скрипты запоминают
//! группы перед тем, как отнять машину, и возвращают после (`SaveWeaponGroups`, `RestoreWeaponGroups`). Группы
//! пишутся в раздел `GUI` сейва (`WeaponGroupManager`: `CurrentWeaponGroups`, `SavedWeaponGroups`).

use crate::formats::xml::Element;
use std::collections::BTreeSet;

/// Групп всего (`GetWeaponGroupsMaxCount`).
pub const GROUPS: usize = 5;

/// Импульсы групп (`WeaponGroup::GetImpulseByGroupId`).
pub const IMPULSES: [&str; GROUPS] = ["IM_CAR_FIRE_0", "IM_CAR_FIRE_1", "IM_CAR_FIRE_2", "IM_CAR_FIRE_3", "IM_CAR_FIRE_4"];

#[derive(Clone, Debug, Default)]
pub struct WeaponGroups {
    /// Гнёзда орудий в каждой группе (`m_gunPartNames`, упорядочены по имени, как `std::set`).
    pub groups: [BTreeSet<String>; GROUPS],
    /// Запомненные скриптом группы (`m_savedWeaponGroups`).
    pub saved: Option<[BTreeSet<String>; GROUPS]>,
    /// Растёт с каждой сменой (`UM_WEAPONGROUP_CHANGED`): окна перерисовывают подписи.
    pub version: u64,
}

impl WeaponGroups {
    /// `GetWeaponGroupIdForWeapon`.
    pub fn group_of(&self, slot: &str) -> Option<usize> {
        if slot.is_empty() {
            return None;
        }
        self.groups.iter().position(|g| g.contains(slot))
    }

    /// `GetDefaultWeaponGroupIdForWeapon`: по типу ресурса гнезда — малые, большие, огромные, боковые, особые;
    /// орудие без подтипа — во вторую; не орудие — никуда.
    pub fn default_group(catalog: &crate::repository::Catalog, slot: &str) -> Option<usize> {
        let res = catalog.part_resource(slot)?;
        let r = &catalog.resources;
        if !r.kind_of(res, "GUN") {
            return None;
        }
        Some(["SMALL_GUN", "BIG_GUN", "GIANT_GUN", "SIDE_GUN", "SPECIAL_WEAPON"].iter().position(|g| r.kind_of(res, g)).unwrap_or(1))
    }

    /// `AddWeaponToWeaponGroup`: в группу `group` (`None` — по типу); уже в той же — ничего, в другой — переезжает.
    /// Орудия в гнезде машины игрока нет (`WeaponGroup::AddWeapon`) — не встаёт.
    pub fn add(&mut self, catalog: &crate::repository::Catalog, slot: &str, group: Option<usize>, has_gun: bool) -> bool {
        let Some(target) = group.or_else(|| Self::default_group(catalog, slot)).filter(|&g| g < GROUPS) else { return false };
        if let Some(cur) = self.group_of(slot) {
            // Сравнение с просимой группой, а не с разрешённой: добавленное по типу снимается и встаёт снова.
            if Some(cur) == group {
                return true;
            }
            self.remove(slot);
        }
        if !has_gun {
            return false;
        }
        if self.groups[target].insert(slot.to_string()) {
            self.version += 1;
        }
        true
    }

    /// `RemoveWeaponFromWeaponGroup`.
    pub fn remove(&mut self, slot: &str) -> bool {
        let Some(g) = self.group_of(slot) else { return false };
        self.groups[g].remove(slot);
        self.version += 1;
        true
    }

    /// `ValidateWeaponGroups`: снятые орудия уходят из групп, новые — в группу по типу. `guns` — гнёзда с орудиями
    /// машины игрока.
    pub fn validate(&mut self, catalog: &crate::repository::Catalog, guns: &[String]) {
        let all: Vec<String> = self.groups.iter().flatten().cloned().collect();
        for w in all {
            if !guns.contains(&w) {
                self.remove(&w);
            }
        }
        for g in guns {
            if self.group_of(g).is_none() {
                self.add(catalog, g, None, true);
            }
        }
    }

    /// `SaveWeaponGroups`.
    pub fn save(&mut self) {
        self.saved = Some(self.groups.clone());
    }

    /// `RestoreWeaponGroups`: запомненные встают на место текущих, потом проверка по машине.
    pub fn restore(&mut self, catalog: &crate::repository::Catalog, guns: &[String]) {
        let Some(saved) = self.saved.clone() else { return };
        self.groups = saved;
        self.version += 1;
        self.validate(catalog, guns);
    }

    /// `WeaponGroupManager::SaveToXml`.
    pub fn save_xml(&self) -> Element {
        let mut m = Element::new("WeaponGroupManager");
        let groups = |name: &str, list: &[BTreeSet<String>; GROUPS]| {
            let mut e = Element::new(name);
            for (i, g) in list.iter().enumerate() {
                let w = e.add(Element::new("WeaponGroup"));
                w.set("groupId", i as i32).set("weaponParts", g.iter().cloned().collect::<Vec<_>>().join(" "));
            }
            e
        };
        m.children.push(groups("CurrentWeaponGroups", &self.groups));
        if let Some(s) = &self.saved {
            m.children.push(groups("SavedWeaponGroups", s));
        }
        m
    }

    /// `WeaponGroupManager::LoadFromXml`.
    pub fn load_xml(e: &Element) -> WeaponGroups {
        let read = |name: &str| -> Option<[BTreeSet<String>; GROUPS]> {
            let node = e.child(name)?;
            let mut out: [BTreeSet<String>; GROUPS] = Default::default();
            for w in node.children_named("WeaponGroup") {
                let Some(id) = w.attr("groupId").and_then(|v| v.trim().parse::<usize>().ok()).filter(|&i| i < GROUPS) else { continue };
                out[id] = w.attr("weaponParts").unwrap_or("").split_whitespace().map(str::to_string).collect();
            }
            Some(out)
        };
        WeaponGroups { groups: read("CurrentWeaponGroups").unwrap_or_default(), saved: read("SavedWeaponGroups"), version: 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Сейв: текущие и запомненные группы — туда и обратно.
    #[test]
    fn xml_round_trip() {
        let mut g = WeaponGroups::default();
        g.groups[0].insert("CABIN_SMALL_GUN".into());
        g.groups[3].insert("BASKET_SIDE_GUN_L".into());
        g.save();
        g.groups[0].clear();
        let back = WeaponGroups::load_xml(&g.save_xml());
        assert!(back.groups[0].is_empty());
        assert!(back.groups[3].contains("BASKET_SIDE_GUN_L"));
        assert!(back.saved.as_ref().unwrap()[0].contains("CABIN_SMALL_GUN"));
    }
}
