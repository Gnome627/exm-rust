//! Возрождение гостя (решение пользователя 18.11.2026): прошлая машина с её кабиной, кузовом и шасси, без орудий,
//! гаджетов и груза, 100 монет. Личное чистит `netsave::respawn_player` в своём сейве гостя, но гаджеты правят
//! свойства частей (`gadgets::apply`), и снять их правку можно только в реестре — до записи сейва.

use super::Drive;

impl Drive {
    /// Гость погиб (`game_over`): дальше его ждёт только возрождение — гаджеты машины снимаются в реестре (с правками
    /// частей) и пропадают. Пересборки машины боя нет: остов остаётся остовом до нового мира. Ответ — гость мёртв.
    pub fn net_strip_dead(&self) -> bool {
        if !self.game_over || self.net.as_ref().is_none_or(|n| n.host) {
            return false;
        }
        let Some(script) = self.script.as_ref() else { return true };
        let mut sh = script.shared.borrow_mut();
        let world = &mut sh.world;
        let Some(car) = world.player_vehicle() else { return true };
        for slot in crate::gadgets::of(world, car).into_keys() {
            if let Some(g) = crate::gadgets::remove(world, car, slot) {
                world.remove(g);
            }
        }
        world.parts_changed.remove(&car);
        true
    }
}

impl Drive {
    /// Свёртка личного (№287): деньги, машина, её части по гнёздам, гаджеты, груз, квестовые предметы. Сменилась —
    /// свой сетевой сейв пора записать (`net_chores`), не дожидаясь пятиминутного: иначе вылет или снятый процесс
    /// уносили до пяти минут игры. Прочность и здоровье в свёртку не идут — они меняются каждый шаг.
    pub fn net_personal_digest(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let Some(script) = self.script.as_ref() else { return 0 };
        let sh = script.shared.borrow();
        let w = &sh.world;
        if let Some(p) = w.player.and_then(|p| w.get(p)) {
            p.money.hash(&mut h);
        }
        w.quest_items.hash(&mut h);
        if let Some(car) = w.player_vehicle() {
            w.get(car).map(|e| &e.prototype).hash(&mut h);
            let mut parts: Vec<(String, i32)> = w.parts_of(car).into_iter().collect();
            parts.sort();
            for (slot, obj) in parts {
                (slot, obj, w.get(obj).map(|e| &e.prototype)).hash(&mut h);
            }
            crate::gadgets::of(w, car).hash(&mut h);
            if let Some(r) = w.repos.get(&car) {
                for it in &r.items {
                    (it.obj, it.origin).hash(&mut h);
                }
            }
        }
        h.finish()
    }
}
