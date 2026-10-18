//! Звук окна игры: звуковая система (`sound.rs`), музыка (`music.rs`) и просьбы к ним от интерфейса, скриптов, боя и
//! города. Живёт только в окне: в прогоне со снимком и в тестах звука нет.

use crate::game::Game;
use crate::music::{Hacked, Music};
use crate::settings::Settings;
use crate::sound::{Sound, GROUP_2D, GROUP_3D};
use crate::ui::UiSound;
use glam::Vec3;
use std::collections::HashMap;
use std::path::PathBuf;

/// Откуда просьба интерфейса: у каждой станции окон свои номера каналов.
pub const FROM_HUD: u8 = 0;
pub const FROM_MENU: u8 = 1;

pub struct Audio {
    pub sound: Sound,
    pub music: Music,
    /// Звуки схемы интерфейса (`GfxServer::LoadSoundsFromXml`: `SoundInfo` — имя, файл, петля).
    controls: HashMap<String, (PathBuf, bool)>,
    /// Каналы интерфейса: (станция, свой номер) → канал звука.
    channels: HashMap<(u8, u64), u64>,
    /// Блоки музыки текущей карты (`LevelInfo::m_musicBlockNames`).
    blocks: Vec<String>,
    /// Город, в котором стоит игрок (`SetCurrentTown`).
    town: Option<usize>,
    /// Пауза игры (`PauseSound`: группа трёхмерных звуков) и окна (`PauseAllSounds`).
    paused: bool,
    inactive: bool,
    /// Играет музыка титров.
    credits: bool,
}

impl Audio {
    pub fn new(game: &Game, settings: &Settings) -> Audio {
        let mut controls = HashMap::new();
        if let Ok(doc) = crate::formats::xml::load(&game.root.join("data/if/frames/uiSchema2.xml")) {
            let schema = doc.child("schema").unwrap_or(&doc);
            for s in schema.children_named("Sounds").flat_map(|n| n.children_named("SoundInfo")) {
                let (Some(name), Some(file)) = (s.attr("Name").map(str::trim).filter(|v| !v.is_empty()), s.attr("File").map(str::trim).filter(|v| !v.is_empty())) else { continue };
                let looped = s.attr("Looped").is_some_and(|v| matches!(v.trim(), "1" | "true"));
                controls.entry(name.to_string()).or_insert((game.resolve(file), looped));
            }
        }
        let mut a = Audio { sound: Sound::new(game, true), music: Music::new(game), controls, channels: HashMap::new(), blocks: Vec::new(), town: None, paused: false, inactive: false, credits: false };
        a.apply_volumes(game, settings);
        a
    }

    /// Громкости из настроек (`CMiracle3d::Init`, `SoundOptionsWnd::Apply*Volume`): ползунок 0…100 — громкость группы как есть.
    pub fn apply_volumes(&mut self, game: &Game, s: &Settings) {
        if game.config_str("mus_Enable").is_none_or(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1")) {
            self.sound.set_music_volume(s.music);
        }
        self.sound.set_group_volume(GROUP_2D, s.speech);
        self.sound.set_group_volume(GROUP_3D, s.effects);
    }

    /// Просьбы станции окон к звуку.
    pub fn ui(&mut self, game: &Game, from: u8, sounds: Vec<UiSound>) {
        for s in sounds {
            match s {
                UiSound::Control { key, name, looped } => {
                    let Some((file, own)) = self.controls.get(&name).cloned() else { continue };
                    if let Some(ch) = self.sound.play_file(&file, GROUP_2D, None, looped.unwrap_or(own)) {
                        self.channels.insert((from, key), ch);
                    }
                }
                UiSound::File { key, path, looped } => {
                    let file = game.resolve(&path);
                    if let Some(ch) = self.sound.play_file(&file, GROUP_2D, None, looped) {
                        self.channels.insert((from, key), ch);
                    }
                }
                UiSound::Stop(key) => {
                    if let Some(ch) = self.channels.remove(&(from, key)) {
                        self.sound.stop(ch);
                    }
                }
            }
        }
        // Кончившиеся каналы забываются.
        let sound = &self.sound;
        self.channels.retain(|_, ch| sound.is_playing(*ch));
    }

    /// `LoadLevel`: вид музыки — игра (`m_bMustStartNewMusic`), блок — случайный из блоков карты (`BlockMusicManager::Reset`).
    pub fn level_started(&mut self, blocks: Vec<String>) {
        self.blocks = blocks;
        self.town = None;
        self.music.force_hacked(Hacked::Game);
        self.music.reset(&self.blocks);
    }

    /// Смены боя игрока (сообщение 66555).
    pub fn fight(&mut self, events: impl IntoIterator<Item = u8>) {
        for e in events {
            self.music.set_music_type(e, &self.blocks);
        }
    }

    /// Просьбы скриптов: `PlayCustomMusic`, `StopPlayingCustomMusic`.
    pub fn script_music(&mut self, requests: impl IntoIterator<Item = Option<String>>) {
        for r in requests {
            match r {
                Some(name) => {
                    self.music.play_custom(&mut self.sound, &name, &self.blocks);
                }
                None => self.music.set_hacked(Hacked::Game, &self.blocks),
            }
        }
    }

    /// Город: въезд (`SetCurrentTown` → `BAR`, музыка — `MusicName` города) и выезд (`LeaveTown` → `GAME`).
    pub fn town(&mut self, town: Option<usize>, music: Option<String>) {
        if town == self.town {
            return;
        }
        self.town = town;
        if town.is_some() {
            self.music.town_music = music;
            self.music.set_hacked(Hacked::Bar, &self.blocks);
        } else {
            self.music.stop_ambient(&mut self.sound);
            self.music.set_hacked(Hacked::Game, &self.blocks);
        }
    }

    /// Шум магазина и мастерской (`LaunchAmbientShop`, `LaunchAmbientWorkshop`, `StopAmbient`).
    pub fn ambient(&mut self, changes: impl IntoIterator<Item = Option<bool>>) {
        for c in changes {
            match c {
                Some(workshop) => self.music.launch_ambient(&mut self.sound, workshop),
                None => self.music.stop_ambient(&mut self.sound),
            }
        }
    }

    /// Музыка титров: `CreditsWnd::PlayMusic` (свой файл сразу, вид — `CUSTOM`) и `StopMusic` (снова игра, блок заново).
    pub fn credits(&mut self, game: &Game, requests: impl IntoIterator<Item = Option<String>>) {
        for r in requests {
            match r {
                Some(path) => {
                    let file = game.resolve(&path);
                    self.sound.play_music(&file, true, true);
                    self.credits = true;
                    self.music.force_hacked(Hacked::Custom);
                }
                None if self.credits => {
                    self.credits = false;
                    self.sound.stop_music();
                    if self.music.hacked() != Hacked::Game {
                        self.music.force_hacked(Hacked::Game);
                        self.music.reset(&self.blocks);
                    }
                }
                None => {}
            }
        }
    }

    /// Кадр: пауза игры и окна, слушатель — камера, вид музыки (`PlayHackedMusic`), угасание смены музыки.
    pub fn frame(&mut self, dt: f32, camera: (Vec3, Vec3, Vec3), paused: bool, inactive: bool) {
        if paused != self.paused {
            self.paused = paused;
            self.sound.pause_group(GROUP_3D, paused);
        }
        if inactive != self.inactive {
            self.inactive = inactive;
            self.sound.pause_all(inactive);
        }
        self.sound.set_listener(camera.0, camera.1, camera.2);
        self.music.frame(&mut self.sound);
        self.sound.update(dt);
    }
}
