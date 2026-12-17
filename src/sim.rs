//! Шаг мира одним местом. Окно (`App::update`), прогон `--shot` и стенд `EXM_BENCH` ведут мир через `step` и `advance`.

use crate::drive::Drive;
use crate::game::Game;
use crate::level::Level;
use crate::physics;
use crate::weapongroups::GROUPS;

/// Ввод игрока одной структурой: что он нажимает на этом шаге. Пишут `App::update` (раскладка клавиш и мыши) и режим
/// `--shot` (аргументы), читает шаг мира.
#[derive(Clone, Copy, Default)]
pub struct PlayerInput {
    /// Педали, руль и ручник (`Vehicle::Update` игрока).
    pub pedals: physics::Input,
    /// Нажаты ли импульсы групп оружия (`IM_CAR_FIRE_0`…`4` или `IM_CAR_FIRE_ALL`).
    pub fire_groups: [bool; GROUPS],
    /// Гашетка нажата.
    pub firing: bool,
}

/// Один шаг мира (`physics::STEP`) с педалями `pedals`.
pub fn step(drive: &mut Drive, pedals: physics::Input, game: &Game, level: &Level) {
    drive.input.pedals = pedals;
    drive.step(game, level);
}

/// Шаги мира, пока накопленного времени `pending` хватает на шаг; остаток остаётся в `pending`. Сколько шагов
/// сделано — рендеру (`Renderer::stepped`, №146: в кадре с шагом он откладывает дальние каскады теней).
pub fn advance(drive: &mut Drive, pending: &mut f32, pedals: physics::Input, game: &Game, level: &Level) -> u32 {
    let mut steps = 0;
    while *pending >= physics::STEP {
        step(drive, pedals, game, level);
        *pending -= physics::STEP;
        steps += 1;
    }
    steps
}
