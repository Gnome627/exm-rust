//! Звук окна игры: звуковая система (`sound.rs`), музыка (`music.rs`) и просьбы к ним от интерфейса, скриптов, боя и
//! города. Живёт только в окне: в прогоне со снимком и в тестах звука нет.

use crate::effects::{Event, Library};
use crate::game::Game;
use crate::music::{Hacked, Music};
use crate::settings::Settings;
use crate::sound::{Sound, GROUP_2D, GROUP_3D};
use crate::ui::UiSound;
use glam::{Mat4, Vec3};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Откуда просьба интерфейса: у каждой станции окон свои номера каналов.
pub const FROM_HUD: u8 = 0;
pub const FROM_MENU: u8 = 1;

pub struct Audio {
    pub sound: Sound,
    pub music: Music,
    /// Звуки схемы интерфейса (`GfxServer::LoadSoundsFromXml`: `SoundInfo` — имя, файл, петля).
    controls: HashMap<String, (PathBuf, bool)>,
    /// Каналы интерфейса: (станция, свой номер) → канал звука. Один голос может держать несколько номеров (`ui_voices`).
    channels: HashMap<(u8, u64), u64>,
    /// Голоса интерфейса: канал → файл, петля и когда начат. Одинаковый звук интерфейса не складывается сам с собой.
    ui_voices: HashMap<u64, (PathBuf, bool, std::time::Instant)>,
    /// Блоки музыки текущей карты (`LevelInfo::m_musicBlockNames`).
    blocks: Vec<String>,
    /// Город, в котором стоит игрок (`SetCurrentTown`).
    town: Option<usize>,
    /// Пауза игры (`PauseSound`: группа трёхмерных звуков) и окна (`PauseAllSounds`); идёт ролик (`StartPlayingVideo`:
    /// `PauseAllSounds(true)`, звук ролика идёт своим потоком).
    paused: bool,
    inactive: bool,
    pub video: bool,
    /// Играет музыка титров.
    credits: bool,
    /// Скрипт главного меню может подменить музыку карты до показа титров.
    menu_track: Option<String>,
    /// Заготовки эффектов и живые узлы звука эффектов: события рендера, разовые эффекты боя, моторы машин.
    effects: Library,
    nodes: HashMap<u64, FxNode>,
    /// Модель → прикреплённые звуковые узлы, включая отпущенные доигрывать.
    children: HashMap<usize, HashSet<u64>>,
    next_once: u64,
    /// `rand()` для вариантов `multi`-эффектов: свой, чтобы звук окна не менял случайности игры.
    seed: u32,
    /// Разовые источники обстановки, что уже отзвучали (без петли звучат один раз).
    world_done: std::collections::HashSet<usize>,
    /// Канал звука перезарядки (`m_soundRechargeChannelId`) и голоса сообщения катсцены.
    recharge: Option<u64>,
    voice: Option<u64>,
    /// Радио (`RadioEngine`).
    radio: crate::radio::Radio,
    /// Время до следующей строки отладки музыки (`EXM_DEBUG_TRIGGERS`).
    debug_clock: f32,
    /// Мир молчит — карта главного меню: в оригинале у неё пуст `<SoundsServer>` (`servers.xml`), и узлы звука
    /// (моторы, выстрелы, обстановка) не звучат, слышна одна музыка. Движок грузит все звуки, поэтому глушит сам.
    mute_world: bool,
}

/// Источник звука узла эффекта (`SgSoundSourceNode`): звук, петля, играющая часть, канал.
struct Src {
    id: String,
    looped: bool,
    part: usize,
    ch: Option<u64>,
}

/// Узел эффекта со звуком: место, множитель частоты (`PROP_SND_PLAYBACK_COEFF`), уходит ли (`CanBeFree`).
struct FxNode {
    effect: String,
    srcs: Vec<Src>,
    at: Vec3,
    freq: f32,
    freeing: bool,
    /// Осталось жить, с (`CreateNode` с TTL): по концу узел убирается сразу.
    ttl: Option<f32>,
    parent: Option<(usize, Mat4)>,
}

/// Номера узлов: эффекты рендера — свои (с 1), разовые эффекты боя и моторы — отсюда вверх.
const ONCE_KEYS: u64 = 1 << 60;
const ENGINE_KEYS: u64 = 1 << 61;
const HORN_KEY: u64 = (1 << 61) - 1;
const WORLD_KEYS: u64 = 1 << 59;
/// Разовый звук интерфейса, начатый раньше этого, не держит новую просьбу того же файла: щелчки подряд звучат каждый.
const UI_SAME_SOUND: std::time::Duration = std::time::Duration::from_millis(60);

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
        let mut a = Audio { sound: Sound::new(game, Some(&settings.audio_device)), music: Music::new(game), controls, channels: HashMap::new(), ui_voices: HashMap::new(), blocks: Vec::new(), town: None, paused: false, inactive: false, video: false, credits: false, menu_track: None, effects: Library::load(game), nodes: HashMap::new(), children: HashMap::new(), next_once: ONCE_KEYS, seed: 1, recharge: None, voice: None, world_done: Default::default(), radio: crate::radio::Radio::new(game), debug_clock: 0.0, mute_world: false };
        a.apply_volumes(game, settings);
        a
    }

    /// Громкости из настроек (`CMiracle3d::Init`, `SoundOptionsWnd::Apply*Volume`): ползунок 0…100 — громкость группы как есть.
    pub fn apply_volumes(&mut self, game: &Game, s: &Settings) {
        // Устройство вывода (№322): сменилось — новый поток на том же микшере, иначе ничего.
        self.sound.set_device(&s.audio_device);
        if game.config_str("mus_Enable").is_none_or(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1")) {
            self.sound.set_music_volume(s.music);
        }
        self.sound.set_group_volume(GROUP_2D, s.speech);
        self.sound.set_group_volume(GROUP_3D, s.effects);
    }

    /// Просьбы станции окон к звуку.
    /// Одинаковые звуки не складываются: окна, едущие разом (уход интерфейса езды при въезде в город — десяток окон,
    /// смена вкладок), просят каждое свой `CONTROL_SOUND_ANIMATION_MOVE_DEFAULT`, и десять копий одного файла в фазе
    /// громче одной раз в десять (жалоба тестировщика 24.10.2026). Звучащая петля того же файла принимает новый номер
    /// на свой голос, разовый — если начат не раньше `UI_SAME_SOUND`; голос глохнет, когда его отпустят все номера.
    pub fn ui(&mut self, game: &Game, from: u8, sounds: Vec<UiSound>) {
        for s in sounds {
            let (key, file, looped) = match s {
                UiSound::Control { key, name, looped } => {
                    let Some((file, own)) = self.controls.get(&name).cloned() else { continue };
                    (key, file, looped.unwrap_or(own))
                }
                UiSound::File { key, path, looped } => (key, game.resolve(&path), looped),
                UiSound::Stop(key) => {
                    if let Some(ch) = self.channels.remove(&(from, key)) {
                        if !self.channels.values().any(|&c| c == ch) {
                            self.sound.stop(ch);
                            self.ui_voices.remove(&ch);
                        }
                    }
                    continue;
                }
            };
            let sound = &self.sound;
            let same = self.ui_voices.iter().find(|(&ch, (f, l, at))| *f == file && *l == looped && (looped || at.elapsed() < UI_SAME_SOUND) && sound.is_playing(ch)).map(|(&ch, _)| ch);
            let ch = same.or_else(|| self.sound.play_file(&file, GROUP_2D, None, looped));
            if let Some(ch) = ch {
                self.channels.insert((from, key), ch);
                self.ui_voices.entry(ch).or_insert((file, looped, std::time::Instant::now()));
            }
        }
        // Кончившиеся каналы забываются.
        let sound = &self.sound;
        self.channels.retain(|_, ch| sound.is_playing(*ch));
        self.ui_voices.retain(|ch, _| sound.is_playing(*ch));
    }

    /// `LoadLevel`: вид музыки — игра (`m_bMustStartNewMusic`), блок — случайный из блоков карты (`BlockMusicManager::Reset`);
    /// на карте главного меню мир молчит (`mute_world`).
    pub fn level_started(&mut self, blocks: Vec<String>, main_menu: bool) {
        self.blocks = blocks;
        self.mute_world = main_menu;
        self.menu_track = None;
        self.credits = false;
        self.town = None;
        self.world_done.clear();
        // Узлы прежней карты уходят с ней.
        for key in self.nodes.keys().copied().collect::<Vec<_>>() {
            self.stop_node(key, true);
        }
        if let Some(ch) = self.voice.take() {
            self.sound.stop(ch);
        }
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
            if self.mute_world && self.credits {
                self.menu_track = r;
                continue;
            }
            match r {
                Some(name) => {
                    let ok = self.music.play_custom(&mut self.sound, &name, &self.blocks);
                    if ok && self.mute_world {
                        self.menu_track = Some(name.clone());
                    }
                    if std::env::var_os("EXM_DEBUG_TRIGGERS").is_some() {
                        println!("музыка скрипта {name}: {}", if ok { "играет" } else { "не найдена" });
                    }
                }
                None => {
                    self.menu_track = None;
                    self.music.set_hacked(Hacked::Game, &self.blocks);
                }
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
                    if let Some(name) = &self.menu_track {
                        if self.music.play_custom(&mut self.sound, name, &self.blocks) {
                            continue;
                        }
                    }
                    if self.music.hacked() != Hacked::Game {
                        self.music.force_hacked(Hacked::Game);
                        self.music.reset(&self.blocks);
                    }
                }
                None => {}
            }
        }
    }

    /// `Sound3DServer::RenderItem`: часть звука в месте узла, петля — узла.
    fn play_src(sound: &mut Sound, src: &mut Src, at: Vec3, freq: f32) {
        if let Some(ch) = src.ch.take() {
            sound.stop(ch);
        }
        src.ch = sound.play(&src.id, src.part, Some(at), src.looped);
        if let (Some(ch), true) = (src.ch, freq != 1.0) {
            sound.set_frequency(ch, freq);
        }
    }

    fn start_node(&mut self, key: u64, effect: &str, at: Vec3, freq: f32) -> bool {
        if self.mute_world {
            return false;
        }
        self.seed = self.seed.wrapping_mul(214013).wrapping_add(2531011);
        let r = (self.seed >> 16) & 0x7fff;
        let Some(p) = self.effects.prefab(effect) else { return false };
        let sounds = p.sounds(r);
        if sounds.is_empty() {
            return false;
        }
        let mut node = FxNode { effect: effect.to_string(), srcs: sounds.iter().map(|s| Src { id: s.id.clone(), looped: s.looped, part: 0, ch: None }).collect(), at, freq, freeing: false, ttl: None, parent: None };
        for s in &mut node.srcs {
            Self::play_src(&mut self.sound, s, at, freq);
        }
        self.stop_node(key, true);
        self.nodes.insert(key, node);
        true
    }

    fn unlink_child(&mut self, owner: usize, key: u64) {
        if let Some(keys) = self.children.get_mut(&owner) {
            keys.remove(&key);
            if keys.is_empty() {
                self.children.remove(&owner);
            }
        }
    }

    /// `DeleteEffectNode`: сразу — каналы стихают; иначе `SgSoundSourceNode::CanBeFree` — тройной звук переходит на
    /// последнюю часть, двойной — на вторую, прочие доигрывают без петли.
    fn stop_node(&mut self, key: u64, immediate: bool) {
        if immediate {
            if let Some(n) = self.nodes.remove(&key) {
                if let Some((owner, _)) = n.parent {
                    self.unlink_child(owner, key);
                }
                for ch in n.srcs.iter().filter_map(|s| s.ch) {
                    self.sound.stop(ch);
                }
            }
            return;
        }
        let Some(n) = self.nodes.get_mut(&key) else { return };
        n.freeing = true;
        let (at, freq) = (n.at, n.freq);
        for s in &mut n.srcs {
            let parts = self.sound.parts(&s.id);
            if (parts == 3 && s.part < 2) || (parts == 2 && s.part < 1) {
                s.part = parts - 1;
                s.looped = false;
                Self::play_src(&mut self.sound, s, at, freq);
            } else {
                s.looped = false;
                if let Some(ch) = s.ch {
                    self.sound.set_looped(ch, false);
                }
            }
        }
    }

    /// События эффектов рендера (эффекты точек действий моделей: выстрелы орудий).
    pub fn node_is_playing(&self, key: u64) -> bool {
        self.nodes.get(&key).is_some_and(|n| n.srcs.iter().any(|s| s.ch.is_some_and(|c| self.sound.is_playing(c))))
    }

    pub fn effect_events(&mut self, events: Vec<Event>) {
        for e in events {
            match e {
                Event::Start { key, effect, at } => {
                    self.start_node(key, &effect, at, 1.0);
                }
                Event::Move { key, at } => {
                    if let Some(n) = self.nodes.get_mut(&key) {
                        n.at = at;
                        for ch in n.srcs.iter().filter_map(|s| s.ch) {
                            self.sound.set_position(ch, at);
                        }
                    }
                }
                Event::Restart { key } => {
                    if let Some(n) = self.nodes.get_mut(&key) {
                        let (at, freq) = (n.at, n.freq);
                        for s in &mut n.srcs {
                            Self::play_src(&mut self.sound, s, at, freq);
                        }
                    }
                }
                Event::Stop { key, immediate } => self.stop_node(key, immediate),
                Event::Volume { key, volume } => {
                    for ch in self.nodes.get(&key).into_iter().flat_map(|n| n.srcs.iter().filter_map(|s| s.ch)) {
                        self.sound.set_volume(ch, volume);
                    }
                }
                Event::Attach { key, owner, local } => {
                    if let Some(n) = self.nodes.get_mut(&key) {
                        let old = n.parent.replace((owner, local)).map(|(handle, _)| handle);
                        if old != Some(owner) {
                            if let Some(old) = old {
                                self.unlink_child(old, key);
                            }
                            self.children.entry(owner).or_default().insert(key);
                        }
                    }
                }
                Event::Parent { owner, world } => {
                    for key in self.children.get(&owner).into_iter().flatten() {
                        let n = self.nodes.get_mut(key).unwrap();
                        if let Some(world) = world {
                            let (_, local) = n.parent.unwrap();
                            n.at = (world * local).w_axis.truncate();
                            for ch in n.srcs.iter().filter_map(|s| s.ch) {
                                self.sound.set_position(ch, n.at);
                            }
                        } else {
                            n.parent = None;
                        }
                    }
                    if world.is_none() {
                        self.children.remove(&owner);
                    }
                }
            }
        }
    }

    /// Разовые эффекты боя (`PhysicBody::CreateEffectNode`: взрывы, искры, всплески): звучат и уходят сами.
    pub fn once(&mut self, effects: impl IntoIterator<Item = (String, Vec3)>) {
        for (effect, at) in effects {
            let key = self.next_once;
            self.next_once += 1;
            if self.start_node(key, &effect, at, 1.0) {
                self.stop_node(key, false);
            }
        }
    }

    /// Эффекты скриптов: со временем жизни — живут столько, потом убираются; без него — отыграв.
    pub fn script_effects(&mut self, effects: Vec<(String, Vec3, Option<f32>)>) {
        for (effect, at, ttl) in effects {
            let key = self.next_once;
            self.next_once += 1;
            if !self.start_node(key, &effect, at, 1.0) {
                continue;
            }
            match ttl {
                Some(t) => {
                    if let Some(n) = self.nodes.get_mut(&key) {
                        n.ttl = Some(t);
                    }
                }
                None => self.stop_node(key, false),
            }
        }
    }

    /// Моторы машин (`m_engineHighSoundNode` на шасси): номер машины, заготовка, место, множитель частоты по оборотам.
    /// Машины, которых нет в списке (погибли, пропали), умолкают.
    pub fn engines(&mut self, list: Vec<(u64, String, Vec3, f32)>) {
        let alive: std::collections::HashSet<u64> = list.iter().map(|e| ENGINE_KEYS + e.0).collect();
        let gone: Vec<u64> = self.nodes.keys().copied().filter(|&k| k >= ENGINE_KEYS && !alive.contains(&k)).collect();
        for k in gone {
            self.stop_node(k, true);
        }
        for (id, effect, at, freq) in list {
            let key = ENGINE_KEYS + id;
            // Другая кабина — другой мотор.
            if self.nodes.get(&key).is_some_and(|n| n.effect != effect) {
                self.stop_node(key, true);
            }
            match self.nodes.get_mut(&key) {
                Some(n) => {
                    n.at = at;
                    n.freq = freq;
                    for s in &mut n.srcs {
                        match s.ch.filter(|&c| self.sound.is_playing(c)) {
                            Some(ch) => {
                                self.sound.set_position(ch, at);
                                self.sound.set_frequency(ch, freq);
                            }
                            // Петля без канала (отнят) — заново (`RenderItem`).
                            None if s.looped => Self::play_src(&mut self.sound, s, at, freq),
                            None => {}
                        }
                    }
                }
                None => {
                    self.start_node(key, &effect, at, freq);
                }
            }
        }
    }

    /// Гудок: узел с петлёй, пока держится; отпущен — убран сразу (`RemoveNode`).
    pub fn horn(&mut self, horn: Option<(String, Vec3)>) {
        self.horn_keyed(HORN_KEY, horn);
    }

    pub fn caravan_horn(&mut self, horn: Option<(String, Vec3)>) {
        self.horn_keyed(HORN_KEY - 1, horn);
    }

    fn horn_keyed(&mut self, key: u64, horn: Option<(String, Vec3)>) {
        match horn {
            Some((effect, at)) => {
                if self.nodes.get(&key).is_some_and(|n| n.effect != effect) {
                    self.stop_node(key, true);
                }
                if let Some(n) = self.nodes.get_mut(&key) {
                    n.at = at;
                    for ch in n.srcs.iter().filter_map(|s| s.ch) {
                        self.sound.set_position(ch, at);
                    }
                } else if self.start_node(key, &effect, at, 1.0) {
                    // `SetProperty(PROP_SND_LOOPED, 1)`: гудок всегда с петлёй.
                    if let Some(n) = self.nodes.get_mut(&key) {
                        for s in &mut n.srcs {
                            s.looped = true;
                            if let Some(ch) = s.ch {
                                self.sound.set_looped(ch, true);
                            }
                        }
                    }
                }
            }
            None => self.stop_node(key, true),
        }
    }

    /// Щелчки передач (№135, у оригинала молчат): звук эффекта `GearShiftSound` — в группе мотора `ENGINE` (затухание и
    /// громкость эффектов — как у мотора) с усилением ×4 на 100% опции. В `sounds.xml` у `S_GEAR_SHIFT01` группы нет (общая
    /// 3D, множитель 100 против 150 у мотора), а пик файла 2905 против 16–31 тысяч у `*_engine_noise_high`: без этого щелчок
    /// на 20–25 дБ тише мотора и не слышен.
    pub fn gear_shifts(&mut self, shifts: Vec<(String, Vec3)>, percent: u32) {
        if self.mute_world {
            return;
        }
        let group = self.sound.group("ENGINE").unwrap_or(crate::sound::GROUP_3D);
        let gain = 4.0 * percent as f32 / 100.0;
        for (effect, at) in shifts {
            let Some(p) = self.effects.prefab(&effect) else { continue };
            let ids: Vec<String> = p.sounds(0).iter().map(|s| s.id.clone()).collect();
            for id in ids {
                self.sound.play_gained(&id, group, Some(at), gain);
            }
        }
    }

    /// В отличие от Vehicle::PlaySoundOnRechargeWeapon, перезапускаем звук даже до конца
    /// предыдущего (решение пользователя 17.12.2026, №494): у storm02 перезарядка короче звука.
    pub fn recharge(&mut self) {
        if let Some(ch) = self.recharge.take() {
            self.sound.stop(ch);
        }
        self.recharge = self.sound.play("S_RECHARGE_WEAPON", 0, None, false);
    }

    /// Источники звука обстановки карты (`world.xml`): играют, пока слушатель ближе `maxDist` их группы (дальше их не
    /// слышно); с петлёй — по кругу, без неё — один раз.
    pub fn world_sounds(&mut self, sounds: &[(String, Vec3, bool)], listener: Vec3, hidden: &std::collections::HashSet<usize>) {
        if self.mute_world {
            return;
        }
        for (i, (id, at, looped)) in sounds.iter().enumerate() {
            let key = WORLD_KEYS + i as u64;
            if hidden.contains(&i) { self.stop_node(key, true); continue }
            let Some(max) = self.sound.max_dist(id) else { continue };
            let near = at.distance(listener) < max;
            let playing = self.nodes.contains_key(&key);
            if near && !playing && !self.world_done.contains(&i) {
                let mut src = Src { id: id.clone(), looped: *looped, part: 0, ch: None };
                Self::play_src(&mut self.sound, &mut src, *at, 1.0);
                if !looped {
                    self.world_done.insert(i);
                }
                self.nodes.insert(key, FxNode { effect: id.clone(), srcs: vec![src], at: *at, freq: 1.0, freeing: !looped, ttl: None, parent: None });
            } else if !near && playing && *looped {
                self.stop_node(key, true);
            } else if near && *looped {
                // `Sound3DServer::RenderItem`: петля, чей канал умолк (отнят, оборван), играет заново — иначе ветер
                // пропадал до загрузки сейва.
                if let Some(n) = self.nodes.get_mut(&key) {
                    let at = n.at;
                    for src in &mut n.srcs {
                        if !src.ch.is_some_and(|c| self.sound.is_playing(c)) {
                            Self::play_src(&mut self.sound, src, at, 1.0);
                        }
                    }
                }
            }
        }
    }

    /// Радио: сообщения боя в очередь (`PlaySoundMessage`), следующая реплика (`PlayNextSoundMessage`); ответ — её текст
    /// для сообщений интерфейса (`AddFadingMsg`).
    pub fn radio(&mut self, messages: Vec<(i32, u8, String)>, dt: f32, normal: bool, coeff: f32) -> Option<String> {
        for (belong, kind, sound) in messages {
            self.radio.message(belong, kind, &sound);
        }
        let playing = self.radio.channel.is_some_and(|c| self.sound.is_playing(c));
        let (file, text) = self.radio.next(dt, playing, normal, coeff)?;
        self.radio.channel = self.sound.play_file(&file, GROUP_2D, None, false);
        Some(text)
    }

    /// Голос сообщения катсцены (`CinemaPanel::SetupSound`: файл двумерно, без петли; `StopSound`). Ответ — звучит ли он.
    pub fn voice(&mut self, game: &Game, events: Vec<Option<String>>) -> bool {
        for e in events {
            if let Some(ch) = self.voice.take() {
                self.sound.stop(ch);
            }
            if let Some(file) = e {
                self.voice = self.sound.play_file(&game.resolve(&file), GROUP_2D, None, false);
            }
        }
        self.voice.is_some_and(|c| self.sound.is_playing(c))
    }

    /// Ушедшие узлы, чьи каналы доиграли, забываются.
    fn free_nodes(&mut self, dt: f32) {
        let sound = &self.sound;
        let expired: Vec<u64> = self
            .nodes
            .iter_mut()
            .filter_map(|(k, n)| {
                let expired = n.ttl.as_mut().is_some_and(|t| {
                    *t -= dt;
                    *t <= 0.0
                });
                let finished = n.freeing && !n.srcs.iter().any(|s| s.ch.is_some_and(|c| sound.is_playing(c)));
                (expired || finished).then_some(*k)
            })
            .collect();
        for k in expired {
            self.stop_node(k, true);
        }
    }

    /// Счётчики для `exm_perf.log`: узлы эффектов, каналы интерфейса и голоса микшера.
    pub fn diag(&self) -> String {
        format!("узлов {}, каналов {}, голосов {}", self.nodes.len(), self.channels.len(), self.sound.voice_count())
    }

    /// Кадр: пауза игры и окна, слушатель — камера, вид музыки (`PlayHackedMusic`), угасание смены музыки.
    pub fn frame(&mut self, dt: f32, camera: (Vec3, Vec3, Vec3), paused: bool, inactive: bool) {
        if paused != self.paused {
            self.paused = paused;
            self.sound.pause_group(GROUP_3D, paused);
        }
        if inactive != self.inactive {
            self.inactive = inactive;
        }
        self.sound.pause_all(self.inactive || self.video);
        self.sound.set_listener(camera.0, camera.1, camera.2);
        self.free_nodes(dt);
        self.music.frame(&mut self.sound);
        self.sound.update(dt);
        if std::env::var_os("EXM_DEBUG_TRIGGERS").is_some() {
            self.debug_clock += dt;
            if self.debug_clock >= 2.0 {
                self.debug_clock = 0.0;
                println!("музыка: {:?}, играет {}, ждёт {}, {}", self.music.hacked(), self.sound.music_playing(), self.sound.music_pending(), self.sound.debug_state());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn credits_restore_main_menu_script_music() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut a = Audio::new(&game, &Settings::load(&game));
        a.sound = Sound::with_test_mixer(&game);
        a.level_started(vec![], true);
        a.script_music([Some("Battle02".into())]);
        let advance = |a: &mut Audio| {
            for _ in 0..90 {
                a.music.frame(&mut a.sound);
                a.sound.update(1.0 / 30.0);
            }
            a.sound.music_file().expect("трек")
        };
        let before = advance(&mut a);
        a.credits(&game, [Some("data/music/credits.ogg".into())]);
        assert_ne!(advance(&mut a), before);
        a.credits(&game, [None]);
        assert_eq!(advance(&mut a), before);
        a.level_started(vec![], false);
        assert!(a.menu_track.is_none());
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn attached_sound_follows_parent_until_detached_or_finished() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut audio = Audio::new(&game, &Settings::load(&game));
        for key in 1..=3 {
            audio.nodes.insert(key, FxNode { effect: String::new(), srcs: Vec::new(), at: Vec3::ZERO, freq: 1.0, freeing: false, ttl: None, parent: None });
        }
        let attach = |key, owner| Event::Attach { key, owner, local: Mat4::from_translation(Vec3::Y) };
        let move_parent = |owner, at| Event::Parent { owner, world: Some(Mat4::from_translation(at)) };
        audio.effect_events(vec![attach(1, 10), attach(2, 10), attach(3, 10), attach(2, 20)]);
        audio.effect_events(vec![move_parent(10, Vec3::X), move_parent(20, Vec3::Z)]);
        assert_eq!(audio.nodes[&1].at, Vec3::X + Vec3::Y);
        assert_eq!(audio.nodes[&2].at, Vec3::Z + Vec3::Y);
        audio.stop_node(1, false);
        audio.effect_events(vec![move_parent(10, Vec3::Z)]);
        assert_eq!(audio.nodes[&1].at, Vec3::Z + Vec3::Y);
        audio.nodes.get_mut(&3).unwrap().ttl = Some(0.1);
        audio.free_nodes(0.2);
        assert!(!audio.children.contains_key(&10));
        assert_eq!(audio.nodes.len(), 1);
        audio.effect_events(vec![Event::Parent { owner: 20, world: None }, move_parent(20, Vec3::X)]);
        assert!(audio.children.is_empty());
        assert!(audio.nodes[&2].parent.is_none());
        assert_eq!(audio.nodes[&2].at, Vec3::Z + Vec3::Y);
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn recharge_restarts_unfinished_sound() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut a = Audio::new(&game, &Settings::load(&game));
        a.sound = Sound::with_test_mixer(&game);
        a.recharge();
        let first = a.recharge.unwrap();
        assert!(a.sound.is_playing(first));
        a.recharge();
        assert!(!a.sound.is_playing(first));
        assert!(a.sound.is_playing(a.recharge.unwrap()));
        assert_eq!(a.sound.voice_count(), 1);
    }

    /// Окна, едущие разом, не складывают свои звуки движения: десять просьб одной петли — один голос; он звучит, пока
    /// его держит хоть одно окно. Разовые щелчки подряд (позже `UI_SAME_SOUND`) звучат каждый.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn same_ui_sounds_do_not_stack() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut a = Audio::new(&game, &Settings::load(&game));
        a.sound = Sound::with_test_mixer(&game);
        let moves: Vec<UiSound> = (1..=10).map(|key| UiSound::Control { key, name: "CONTROL_SOUND_ANIMATION_MOVE_DEFAULT".into(), looped: None }).collect();
        a.ui(&game, 0, moves);
        assert_eq!(a.sound.voice_count(), 1);
        a.ui(&game, 0, (1..=9).map(UiSound::Stop).collect());
        assert_eq!(a.sound.voice_count(), 1, "десятое окно ещё едет");
        a.ui(&game, 0, vec![UiSound::Stop(10)]);
        assert_eq!(a.sound.voice_count(), 0);
        let click = |key| UiSound::Control { key, name: "CONTROL_SOUND_BUTTON_CLICK_DEFAULT".into(), looped: None };
        a.ui(&game, 0, vec![click(20)]);
        std::thread::sleep(UI_SAME_SOUND * 2);
        a.ui(&game, 0, vec![click(21)]);
        assert_eq!(a.sound.voice_count(), 2);
    }
}
