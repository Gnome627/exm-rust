//! Остовы и ящики в сети — без столкновений с машинами (№286, решение пользователя 18.11.2026: только в сети).
//! Остов у каждого игрока падает и катится своей физикой, ящик выпадает из машины в своём месте — их положения у
//! игроков расходятся, и машина билась о то, чего у другого нет, а ящик мог появиться внутри машины игрока. Такое тело
//! касается только неподвижного мира (`Physics::set_passable`): лежит на земле, машины проходят сквозь. Лучи (пули,
//! камера, подбор) их видят по-прежнему. Одиночная игра — как у оригинала.

use super::Drive;

impl Drive {
    /// Шаг сети: новые остовы (своя машина, чужие, призраки) и ящики — проходимы.
    pub(super) fn net_pass_wrecks_and_chests(&mut self) {
        if self.net.is_none() {
            return;
        }
        let bodies: Vec<_> = std::iter::once(&self.player)
            .chain(self.others.iter())
            .filter(|u| u.dead && !u.gone)
            .map(|u| u.car.body())
            .chain(self.chests.iter().filter(|c| !c.gone).map(|c| c.body))
            .filter(|&b| !self.physics.is_passable(b))
            .collect();
        for b in bodies {
            self.physics.set_passable(b);
        }
    }
}
