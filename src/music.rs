//! Музыка по `CMiracle3d::PlayHackedMusic`, `BlockMusicManager` и `TownMusicManager`.
//!
//! Музыка по имени — из `music.xml` (`snd_pathToMusic`, сервер музыки `m_serverMusic`). Что играть, решает
//! «взломанный» вид музыки (`HackedMusicType`): меню, игра (блоки карты: езда, тревога, бой по состоянию боя
//! игрока), бар (музыка города, `MusicName` прототипа) и своя музыка скриптов (`PlayCustomMusic`). Вид
//! проверяется каждый кадр (`FrameMove` → `PlayHackedMusic`). Шум магазина и мастерской — `TownAmbience.xml`.

use crate::game::Game;
use crate::sound::Sound;
use std::collections::HashMap;
use std::path::PathBuf;

/// `HackedMusicType`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hacked {
    Menu,
    Game,
    Bar,
    Custom,
    /// `HACKMUSIC_LAST`: ещё ничего не выбрано.
    Last,
}

/// Виды музыки блока (`BlockMusicType`): езда, тревога, бой; 3 — ещё не выбран.
pub const DRIVING: u8 = 0;
const NUM_MUSIC_TYPES: u8 = 3;

pub struct Music {
    enabled: bool,
    /// `music.xml`: имя → файл.
    items: HashMap<String, PathBuf>,
    /// `MusicBlocks.xml`: езда, тревога, бой; номер блока по имени.
    blocks: Vec<[String; 3]>,
    block_ids: HashMap<String, usize>,
    cur_block: Option<usize>,
    cur_type: u8,
    must_play_new: bool,
    hacked: Hacked,
    must_start_new: bool,
    /// Имена музыки видов (`m_musicNames`: у меню — `mainmenu`).
    names: [&'static str; 4],
    /// Музыка текущего города (`GetCurrentTown()->m_musicName`).
    pub town_music: Option<String>,
    shop: Vec<PathBuf>,
    workshop: Vec<PathBuf>,
    ambient: Option<u64>,
    /// `rand()` для выбора блока и шума: свой, чтобы музыка окна не меняла случайности игры.
    seed: u32,
}

impl Music {
    pub fn new(game: &Game) -> Music {
        let enabled = game.config_str("mus_Enable").is_none_or(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"));
        let mut items = HashMap::new();
        let path = game.config_str("snd_pathToMusic").unwrap_or("data\\music\\music.xml").to_string();
        if let Ok(doc) = crate::formats::xml::load(&game.resolve(&path)) {
            for m in doc.children_named("model") {
                if let (Some(id), Some(f)) = (m.attr("id"), m.attr("file")) {
                    items.insert(id.trim().to_ascii_lowercase(), game.resolve(f.trim()));
                }
            }
        }
        let (mut blocks, mut block_ids) = (Vec::new(), HashMap::new());
        let path = game.config_str("snd_pathToMusicBlocks").unwrap_or("data\\music\\blocks\\MusicBlocks.xml").to_string();
        if let Ok(doc) = crate::formats::xml::load(&game.resolve(&path)) {
            for b in doc.children_named("Block") {
                let a = |k: &str| b.attr(k).unwrap_or("").trim().to_string();
                block_ids.insert(a("name"), blocks.len());
                blocks.push([a("driving"), a("alarm"), a("battle")]);
            }
        }
        // `TownMusicManager::Init`.
        let (mut shop, mut workshop) = (Vec::new(), Vec::new());
        let path = game.config_str("snd_pathToTownAmbient").unwrap_or("data\\sounds\\ambience\\TownAmbience.xml").to_string();
        if let Ok(doc) = crate::formats::xml::load(&game.resolve(&path)) {
            for s in doc.children_named("Sound") {
                let Some(p) = s.attr("path") else { continue };
                match s.attr("type").map(str::trim) {
                    Some("shop") => shop.push(game.resolve(p.trim())),
                    Some("workshop") => workshop.push(game.resolve(p.trim())),
                    _ => {}
                }
            }
        }
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs() as u32);
        Music {
            enabled,
            items,
            blocks,
            block_ids,
            cur_block: None,
            cur_type: NUM_MUSIC_TYPES,
            must_play_new: false,
            hacked: Hacked::Last,
            must_start_new: false,
            names: ["mainmenu", "", "", ""],
            town_music: None,
            shop,
            workshop,
            ambient: None,
            seed,
        }
    }

    /// `rand()` MSVC.
    fn rand(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(214013).wrapping_add(2531011);
        (self.seed >> 16) & 0x7fff
    }

    /// `Application::StartPlayingMusic`: неизвестное имя — ошибка (пока музыка включена) и `false`.
    pub fn start(&mut self, snd: &mut Sound, name: &str, looped: bool, immediate: bool) -> bool {
        let Some(path) = self.items.get(&name.trim().to_ascii_lowercase()).cloned() else {
            if self.enabled {
                eprintln!("музыка: неизвестное имя '{name}'");
            }
            return false;
        };
        snd.play_music(&path, looped, immediate);
        true
    }

    /// `BlockMusicManager::Reset`: блок — случайный из блоков карты, иначе первый.
    pub fn reset(&mut self, level_blocks: &[String]) {
        if self.blocks.is_empty() {
            self.cur_block = None;
            return;
        }
        let mut block = 0;
        if !level_blocks.is_empty() {
            let name = &level_blocks[self.rand() as usize % level_blocks.len()];
            match self.block_ids.get(name) {
                Some(&b) => block = b,
                None => eprintln!("музыка: неизвестный блок {name}"),
            }
        }
        self.cur_block = Some(block);
        self.must_play_new = true;
    }

    /// `BlockMusicManager::SetMusicType` (сообщение 66555 — смена боя игрока).
    pub fn set_music_type(&mut self, kind: u8, level_blocks: &[String]) {
        if kind >= NUM_MUSIC_TYPES || kind == self.cur_type {
            return;
        }
        if kind == DRIVING {
            self.reset(level_blocks);
        }
        self.cur_type = kind;
        self.must_play_new = true;
    }

    /// `BlockMusicManager::PlayCurrentMusic`; конец трека (`_MusicEndCallback`) играет его заново.
    fn play_current(&mut self, snd: &mut Sound) {
        if !snd.music_playing() && !snd.music_pending() {
            self.must_play_new = true;
        }
        if !self.must_play_new || !self.enabled {
            return;
        }
        let (Some(b), true) = (self.cur_block, self.cur_type < NUM_MUSIC_TYPES) else { return };
        let name = self.blocks[b][self.cur_type as usize].clone();
        self.start(snd, &name, true, self.cur_type != DRIVING);
        self.must_play_new = false;
    }

    /// `CMiracle3d::SetCurHackedMusicType`.
    pub fn set_hacked(&mut self, kind: Hacked, level_blocks: &[String]) {
        if self.hacked != kind {
            self.must_start_new = true;
            self.hacked = kind;
            if kind == Hacked::Game {
                self.reset(level_blocks);
            }
        }
    }

    /// Прямая запись вида без сброса блока (`LoadLevel`, титры: `m_hackedMusicType = …`, `m_bMustStartNewMusic`).
    pub fn force_hacked(&mut self, kind: Hacked) {
        if self.hacked != kind {
            self.must_start_new = true;
            self.hacked = kind;
        }
    }

    pub fn hacked(&self) -> Hacked {
        self.hacked
    }

    /// `CMiracle3d::PlayHackedMusic(m_hackedMusicType, false)` — каждый кадр.
    pub fn frame(&mut self, snd: &mut Sound) {
        if !self.enabled {
            return;
        }
        let kind = self.hacked;
        match kind {
            Hacked::Game => {
                self.play_current(snd);
                self.must_start_new = false;
            }
            Hacked::Bar if self.must_start_new => {
                // `TownMusicManager::Activate`.
                if let Some(name) = self.town_music.clone() {
                    self.start(snd, &name, true, true);
                }
                self.must_start_new = false;
            }
            _ => {
                let index = match kind {
                    Hacked::Menu => 0,
                    Hacked::Game => 1,
                    Hacked::Bar => 2,
                    Hacked::Custom | Hacked::Last => 4,
                };
                if kind != Hacked::Custom && self.must_start_new && index < self.names.len() {
                    let name = self.names[index];
                    self.start(snd, name, true, true);
                }
                self.must_start_new = false;
            }
        }
    }

    /// Lua `PlayCustomMusic(name)`: своя музыка сразу, вид — `CUSTOM`.
    pub fn play_custom(&mut self, snd: &mut Sound, name: &str, level_blocks: &[String]) -> bool {
        if !self.start(snd, name, true, false) {
            return false;
        }
        self.set_hacked(Hacked::Custom, level_blocks);
        true
    }

    /// `TownMusicManager::LaunchAmbientShop`, `LaunchAmbientWorkshop`: случайный шум по кругу.
    pub fn launch_ambient(&mut self, snd: &mut Sound, workshop: bool) {
        if !self.enabled {
            return;
        }
        self.stop_ambient(snd);
        let n = if workshop { self.workshop.len() } else { self.shop.len() };
        if n > 0 {
            let i = self.rand() as usize % n;
            let path = if workshop { self.workshop[i].clone() } else { self.shop[i].clone() };
            self.ambient = snd.play_file(&path, crate::sound::GROUP_2D, None, true);
        }
    }

    /// `TownMusicManager::StopAmbient`.
    pub fn stop_ambient(&mut self, snd: &mut Sound) {
        if let Some(ch) = self.ambient.take() {
            snd.stop(ch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Своя музыка катсцены и `StopPlayingCustomMusic`: через смену (2 с) снова играет музыка езды блока карты.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn custom_music_stops() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut snd = Sound::with_test_mixer(&game);
        let mut m = Music::new(&game);
        let blocks = vec!["block0".to_string()];
        m.force_hacked(Hacked::Game);
        m.reset(&blocks);
        m.set_music_type(DRIVING, &blocks);
        let run = |m: &mut Music, snd: &mut Sound, secs: f32| {
            for _ in 0..(secs * 30.0) as usize {
                m.frame(snd);
                snd.update(1.0 / 30.0);
            }
        };
        run(&mut m, &mut snd, 1.0);
        let driving = snd.music_file().expect("музыка езды");
        assert!(m.play_custom(&mut snd, "Battle02", &blocks));
        run(&mut m, &mut snd, 3.0);
        let custom = snd.music_file().expect("своя музыка");
        assert_ne!(custom, driving, "своя музыка не заиграла");
        m.set_hacked(Hacked::Game, &blocks);
        run(&mut m, &mut snd, 3.0);
        assert_eq!(snd.music_file(), Some(driving), "после StopPlayingCustomMusic музыка не вернулась");
    }

    /// Блоки карты, смена вида по бою и имена музыки — по файлам игры.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn blocks_and_types() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut m = Music::new(&game);
        assert!(m.items.contains_key("mainmenu"));
        assert!(m.items.contains_key("bar"));
        let menu = vec!["block_menu".to_string()];
        m.set_hacked(Hacked::Game, &menu);
        assert_eq!(m.blocks[m.cur_block.unwrap()][0], "mainmenu");
        m.set_music_type(2, &menu);
        assert_eq!(m.cur_type, 2);
        assert!(m.must_play_new);
        // Каждое имя блоков есть в `music.xml`.
        for b in &m.blocks {
            for name in b {
                assert!(m.items.contains_key(&name.to_ascii_lowercase()), "{name}");
            }
        }
    }
}
