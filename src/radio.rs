//! Радио (`m3d::RadioEngine`): реплики группировок по событиям рядом с игроком. Бой копит сообщения
//! (`RadioManager::ReadyMessage` → `SM_SOUND_MESSAGE`: группировка, вид, имя реплики), радио складывает их в очередь
//! и по одному играет: вид — не чаще раза в 10 с и только в обычном режиме игры, с вероятностью реплики (× «частота
//! реплик» профиля) — случайный образец её группы, двумерно, с текстом в сообщениях.

use crate::game::Game;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

/// Виды сообщений (`RadioManager::RM_ENUM`).
pub const RM_OBJECT_DIE: u8 = 0;
pub const RM_NOTICE: u8 = 1;
pub const RM_PART_BROKEN: u8 = 2;
pub const RM_UNDER_ATTACK: u8 = 3;
pub const RM_RELATION_CHANGED: u8 = 4;
const RM_MAX: usize = 5;

/// Реплика группы: вероятность, %, и номера образцов (`SCurId`).
struct Reply {
    probability: i32,
    samples: Vec<i32>,
}

pub struct Radio {
    /// Образцы: текст и звук (`RadioSamples.xml`).
    samples: HashMap<i32, (String, PathBuf)>,
    /// `<группа>_<enemy|neutral>_<реплика>` → реплика (`RadioSounds.xml`) и группа по группировке.
    replies: HashMap<String, Reply>,
    groups: HashMap<i32, String>,
    queue: VecDeque<(String, u8)>,
    /// Когда вид звучал в последний раз, мс часов радио.
    last: [f64; RM_MAX],
    now_ms: f64,
    pub channel: Option<u64>,
    seed: u32,
}

impl Radio {
    pub fn new(game: &Game) -> Radio {
        let mut samples = HashMap::new();
        let path = game.config_str("snd_pathToRadioSamples").unwrap_or("data\\sounds\\radio\\RadioSamples.xml").to_string();
        if let Ok(doc) = crate::formats::xml::load(&game.resolve(&path)) {
            for s in doc.children_named("Sample") {
                let Some(id) = s.attr("id").and_then(|v| v.trim().parse::<i32>().ok()).filter(|&i| i != -1) else { continue };
                samples.insert(id, (s.attr("text").unwrap_or("").to_string(), game.resolve(s.attr("sound").unwrap_or("").trim())));
            }
        }
        let (mut replies, mut groups) = (HashMap::new(), HashMap::new());
        let path = game.config_str("snd_pathToRadioSounds").unwrap_or("data\\sounds\\radio\\RadioSounds.xml").to_string();
        if let Ok(doc) = crate::formats::xml::load(&game.resolve(&path)) {
            for g in doc.children_named("Group") {
                let name = g.attr("name").unwrap_or("").to_string();
                for b in g.attr("belongs").unwrap_or("").split_whitespace().filter_map(|v| v.parse::<i32>().ok()) {
                    groups.insert(b, name.clone());
                }
                for (side, tag) in [("Enemy", "enemy"), ("Neutral", "neutral")] {
                    for s in g.children_named(side).flat_map(|n| n.children_named("Sound")) {
                        let id = s.attr("id").unwrap_or("");
                        let probability = s.attr("probability").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                        let samples = s.attr("samples").unwrap_or("").split_whitespace().filter_map(|v| v.parse().ok()).collect();
                        // `multimap::insert`: при повторе находится первая.
                        replies.entry(format!("{name}_{tag}_{id}")).or_insert(Reply { probability, samples });
                    }
                }
            }
        }
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs() as u32);
        Radio { samples, replies, groups, queue: VecDeque::new(), last: [-1e9; RM_MAX], now_ms: 0.0, channel: None, seed }
    }

    fn rand(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(214013).wrapping_add(2531011);
        (self.seed >> 16) & 0x7fff
    }

    /// `PlaySoundMessage`: группировка без группы радио молчит; `-1` — только перезапуск часов вида.
    pub fn message(&mut self, belong: i32, kind: u8, sound: &str) {
        if belong == -1 {
            if let Some(t) = self.last.get_mut(kind as usize) {
                *t = self.now_ms;
            }
        } else if let Some(g) = self.groups.get(&belong) {
            self.queue.push_back((format!("{g}_{sound}"), kind));
        }
    }

    /// `PlayNextSoundMessage` (каждый кадр): пока играет реплика — ждать; иначе следующая из очереди. `playing` — звучит
    /// ли текущий канал; `normal` — обычный режим игры (`GetCurGameMode() == 0`); `coeff` — «частота реплик» профиля.
    /// Ответ — что сыграть: файл и текст для сообщения.
    pub fn next(&mut self, dt: f32, playing: bool, normal: bool, coeff: f32) -> Option<(PathBuf, String)> {
        self.now_ms += dt as f64 * 1000.0;
        if self.channel.is_some() {
            if playing {
                return None;
            }
            self.channel = None;
        }
        let (sound, kind) = self.queue.pop_front()?;
        // Ползунок «Количество реплик в бою» на нуле — радио молчит (решение пользователя 03.11.2026, #83): у оригинала
        // вероятность 0 всё равно пропускает выпавший 0 (`rand() % 100 > 0`) — каждая сотая реплика звучала.
        if self.now_ms - self.last[kind as usize] < 10000.0 || !normal || coeff <= 0.0 {
            return None;
        }
        let (probability, count) = {
            let r = self.replies.get(&sound)?;
            (r.probability, r.samples.len())
        };
        let probability = (coeff * probability as f32).round_ties_even() as i32;
        if (self.rand() % 100) as i32 > probability || count == 0 {
            return None;
        }
        let i = self.rand() as usize % count;
        let sample = self.replies[&sound].samples[i];
        let (text, file) = self.samples.get(&sample).cloned().unwrap_or_default();
        self.last[kind as usize] = self.now_ms;
        Some((file, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn replies_by_group() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut r = Radio::new(&game);
        assert_eq!(r.groups.get(&1002).map(String::as_str), Some("bandits"));
        assert!(r.replies.contains_key("bandits_enemy_first_see_other"));
        // Вероятность 1 — реплика звучит всегда, второй раз того же вида — не раньше 10 с.
        r.message(1002, RM_NOTICE, "enemy_first_see_other");
        r.replies.get_mut("bandits_enemy_first_see_other").unwrap().probability = 100;
        let (file, text) = r.next(0.0, false, true, 1.0).expect("реплика");
        assert!(file.exists() && !text.is_empty());
        r.message(1002, RM_NOTICE, "enemy_first_see_other");
        assert!(r.next(5.0, false, true, 1.0).is_none());
    }

    /// #83: «частота реплик» 0 — ни одной реплики, даже когда `rand() % 100` выпадает 0.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn zero_coeff_is_silent() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut r = Radio::new(&game);
        for i in 0..1000 {
            r.message(1002, RM_NOTICE, "enemy_first_see_other");
            assert!(r.next(11.0, false, true, 0.0).is_none(), "реплика на шаге {i}");
        }
    }
}
