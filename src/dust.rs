//! Пыль из-под колёс при обычной езде по грунту (№257, решение пользователя 20.11.2026, #108; у оригинала эффект грунта
//! под колесом — только при пробуксовке, `CollideWheelAndLandscape` с `skidDeltaSpeed`).
//!
//! Пыль — светлый дым брызг земли (`ET_PS_<тип колеса>GROUNDSPLASH` → `PS_*GROUNDSPLASH_SMOKE`, `Renderer::start_dust`)
//! без звука заноса, частицы крупнее (`SIZE`), доля рождения — от скорости колеса и грунта под ним (`soil`): песок
//! пылит больше, трава меньше. Клубы освещены с тенью солнца (`particles.wgsl`, виды пыли). Дым брызг травы данных — тёмно-оливковый (вырванный дёрн), шлейфом он лежит грязным
//! пятном, поэтому у всех грунтов один дым. Узел свой на колесо и живёт, пока колесо хоть раз в `HOLD` секунд пылит:
//! на подскоке и в заносе он не пересоздаётся (новый узел начинает с пустого шлейфа), а только перестаёт рождать
//! частицы. Дорога и вода не пылят, мокрая земля (`Weather::wet`) — тоже.
//! `EXM_WHEEL_DUST=0` — без пыли (сверка), `EXM_DEBUG_DUST=1` — узлы и их частицы раз в полсекунды.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use crate::game::Game;
use crate::physics::RigidBodyHandle;
use crate::render::Renderer;

/// Скорость колеса (м/с), с которой пыль появляется, и с которой она полная.
const FROM: f32 = 3.0;
const FULL: f32 = 15.0;
/// Наибольшая доля рождения частиц системы на земле (у брызг заноса — 1): клубы редкие на просвет (`ALPHA`), и густоту
/// шлейфа набирает число частиц.
const MAX: f32 = 1.0;
/// Множитель размера частиц: системы брызг сделаны для выброса из-под буксующего колеса (у малых колёс пятна 0,4–0,6 м),
/// шлейф пыли из них на глаз не виден. У больших колёс частицы в данных крупнее (`ScaleParts` 0,7 против 0,3) — свой
/// множитель, иначе грузовик ехал бы в стене пыли. Клубы крупные и долгие, но редкие на просвет (пользователь
/// 20.11.2026, 0.0.14.14: «объёмнее, но прозрачнее»): альфа данных (183–211 из 255) — плотный выброс заноса.
fn size(wheel_type: &str) -> f32 {
    if wheel_type.starts_with("BIG") { 2.8 } else { 5.5 }
}
/// Множитель альфы и жизни частиц (жизнь в данных 1–2 с).
const ALPHA: f32 = 0.5;
const LIFE: f32 = 1.6;
/// Сколько секунд узел ждёт своё колесо, прежде чем уйти доигрывать.
const HOLD: f32 = 1.0;

struct Node {
    effect: String,
    size: f32,
    at: Vec3,
    density: f32,
    idle: f32,
    key: Option<u64>,
}

#[derive(Default)]
pub struct Dust {
    nodes: HashMap<(RigidBodyHandle, usize), Node>,
    free: Vec<u64>,
    steps: u32,
    debug_due: bool,
}

/// Сколько пылит грунт с брызгами `splash` (`Physics::splash_at`) против земли.
fn soil(splash: &str) -> f32 {
    match splash {
        "SAND" => 1.3,
        "GRASS" => 0.5,
        "ROCK" => 0.7,
        _ => 1.0,
    }
}

/// Доля рождения частиц пыли колеса со скоростью `speed` (м/с, по земле) на грунте `splash`, мокром на `wet` (0…1).
pub fn density(speed: f32, splash: &str, wet: f32) -> f32 {
    let k = ((speed - FROM) / (FULL - FROM)).clamp(0.0, 1.0);
    MAX * soil(splash) * k * k * (3.0 - 2.0 * k) * (1.0 - wet).clamp(0.0, 1.0)
}

pub fn enabled() -> bool {
    std::env::var_os("EXM_WHEEL_DUST").is_none_or(|v| v != "0")
}

impl Dust {
    /// Начало шага: ни одно колесо ещё не пылит.
    pub fn begin(&mut self) {
        for n in self.nodes.values_mut() {
            n.density = 0.0;
        }
    }

    /// Колесо `wheel` (тип колеса для эффектов `wheel_type`) машины `body` пылит в точке `at` с долей `density`.
    pub fn hold(&mut self, body: RigidBodyHandle, wheel: usize, wheel_type: &str, at: Vec3, density: f32) {
        if density <= 0.0 {
            return;
        }
        let n = self.nodes.entry((body, wheel)).or_insert_with(|| Node {
            effect: format!("ET_PS_{wheel_type}GROUNDSPLASH"),
            size: size(wheel_type),
            at,
            density: 0.0,
            idle: 0.0,
            key: None,
        });
        (n.at, n.density, n.idle) = (at, density, 0.0);
    }

    /// Конец шага `dt`: узлы, давно не нужные своему колесу, уходят доигрывать.
    pub fn end(&mut self, dt: f32) {
        self.steps = self.steps.wrapping_add(1);
        self.debug_due |= self.steps % 30 == 0;
        let mut gone = Vec::new();
        for (id, n) in &mut self.nodes {
            if n.density <= 0.0 {
                n.idle += dt;
                if n.idle > HOLD {
                    gone.push(*id);
                }
            }
        }
        for id in gone {
            if let Some(key) = self.nodes.remove(&id).and_then(|n| n.key) {
                self.free.push(key);
            }
        }
    }

    /// Узлы рендеру (в `Drive::sync_effects`): отпущенные доигрывают, новые рождаются, живые едут за колесом.
    pub fn sync(&mut self, game: &Game, renderer: &mut Renderer) {
        for key in self.free.drain(..) {
            renderer.free_node(key);
        }
        for n in self.nodes.values_mut() {
            let at = Mat4::from_translation(n.at);
            let key = match n.key {
                Some(key) => {
                    renderer.move_node(key, at);
                    key
                }
                None if n.density > 0.0 => {
                    let key = *n.key.insert(renderer.start_dust(game, &n.effect, at));
                    renderer.particles.set_scale(key, n.size, ALPHA, LIFE);
                    key
                }
                None => continue,
            };
            renderer.particles.set_density(key, n.density);
        }
        if std::mem::take(&mut self.debug_due) && std::env::var_os("EXM_DEBUG_DUST").is_some() {
            let mut lines: Vec<String> = self
                .nodes
                .iter()
                .filter_map(|((_, wheel), n)| {
                    let key = n.key?;
                    Some(format!("колесо {wheel} доля {:.2} частиц {}", n.density, renderer.particles.node_particles(key)))
                })
                .collect();
            lines.sort();
            println!("пыль: узлов {} — {}", self.nodes.len(), lines.join("; "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_grows_with_speed_and_dries_up_in_rain() {
        assert_eq!(density(FROM, "GROUND", 0.0), 0.0);
        assert_eq!(density(FULL, "GROUND", 0.0), MAX);
        assert!(density(9.0, "GROUND", 0.0) > 0.0 && density(9.0, "GROUND", 0.0) < MAX);
        assert!(density(FULL, "GRASS", 0.0) < density(FULL, "SAND", 0.0));
        assert_eq!(density(FULL, "GROUND", 1.0), 0.0);
    }
}
