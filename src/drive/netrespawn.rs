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
