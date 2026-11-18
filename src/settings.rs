//! Настройки игрока: то, что оригинал держит в `data/config.cfg` (разрешение, громкости) и в профиле
//! игрока `data/profiles/<профиль>/profile.xml` (сложность, мышь, число реплик в бою, подсказки), и
//! что меняют окна настроек (`OptionsWnd` и вкладки). Начальные значения читаются оттуда, а записывает
//! движок только в свою папку `exm_profile/` в корне игры (в `data` он не пишет): `config.xml` — числа
//! `config.cfg`, `profile.txt` — выбранный профиль (`profile`), `profiles/<имя>/settings.xml` — числа
//! профиля, `profiles/<имя>/keybindings.lua` — его раскладка клавиш в записи профиля
//! (`IMPULSES:BindKey…`). Профили — папки `data/profiles` с `profile.xml` и свои папки
//! (`ProfileManager::LoadProfiles`); свои файлы перекрывают данные игры.

use crate::formats::xml;
use crate::game::Game;
use std::path::{Path, PathBuf};

/// Пределы ползунка угла обзора (`Settings::fov`), градусы по горизонтали.
pub const FOV_MIN: f32 = 30.0;
pub const FOV_MAX: f32 = 150.0;
/// Пределы громкости щелчка передач, проценты (№135).
pub const GEAR_VOLUME_MIN: u32 = 10;
pub const GEAR_VOLUME_MAX: u32 = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `r_width`, `r_height`, `r_fullScreen`.
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    /// Громкости 0…100: музыка (`mus_Volume`), эффекты (`snd_3dVolume`), речь (`snd_2dVolume`).
    pub music: i32,
    pub effects: i32,
    pub speech: i32,
    /// Опции графики движка с яркостью (`gammaGamma`) — `graphics.rs`.
    pub graphics: crate::graphics::Graphics,
    /// `PP_DIFFICULTY_LEVEL`: номер уровня в `DifficultyLevels`.
    pub difficulty: usize,
    /// `PP_MOUSE_SENSITIVITY` (в пределах `mouseMinSensitivity…mouseMaxSensitivity`), `PP_MOUSE_XAXIS_FLIP`,
    /// `PP_MOUSE_YAXIS_FLIP`.
    pub mouse_sensitivity: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    /// `PP_NUM_RADIO_REPLIES_COEFF` (0…1) и `PP_AUTOHELP_ENABLED`.
    pub replies: f32,
    pub autohelp: bool,
    /// Экраны, справка которых уже показана (`PP_HELP_ID_*` = 1): имена справки (`HELP_ID_INVENTORY`…).
    pub help_shown: std::collections::BTreeSet<String>,
    /// `PP_WARELIST_MODE`: 0 — список товаров магазина показывает все товары (`MODE_FULL`), 1 — только продаваемые.
    pub ware_full: bool,
    /// «Динамическая смена времени суток» вкладки «Игра» (своё, у оригинала нет; `EXM_DAY_CYCLE`): время суток
    /// сменяется само и плавно по игровому времени, а не ступенью при выезде из города. По умолчанию включена.
    pub day_cycle: bool,
    /// «Постоянная смена времени суток» под ней (issue #72, решение пользователя 03.11.2026; `EXM_DAY_SMOOTH`): переход
    /// растянут на весь цикл — сутки меняются всегда. Действует только при динамической смене; по умолчанию включена
    /// (решение пользователя 18.11.2026, №299; до того — выключена).
    pub day_smooth: bool,
    /// «Смена погоды» под ними (№279, решение пользователя 17.11.2026; `EXM_WEATHER_CHANGE`): на смене времени суток с
    /// шансом другая погода карты — при любом виде смены. По умолчанию включена (решение пользователя 18.11.2026, №299).
    pub weather_change: bool,
    /// Угол обзора камеры игрока по горизонтали, градусы (`exm_fov` в `config.xml`, issue #67, решение пользователя
    /// 02.11.2026: ползунок вкладки «Игра», катсцены не трогает). По умолчанию — `fov` из `config.cfg`, как у оригинала.
    pub fov: f32,
    /// «Деформация машин» вкладки «Игра» (`deform.rs`, решение пользователя 02.11.2026, у оригинала нет): флажок и сила
    /// вмятин в процентах (`exm_deform`, `exm_deform_power` в `config.xml`). По умолчанию включена на половину силы (№132).
    pub deform: bool,
    pub deform_power: u32,
    /// «Звук переключения передач» вкладки «Звук» (`exm_gear_sound` в `config.xml`, решение пользователя 03.11.2026, №135):
    /// щелчок `GearShiftSound` шасси, который оригинал читает, но не играет. По умолчанию выключен, как у оригинала.
    /// Громкость — проценты (`exm_gear_sound_volume`, `GEAR_VOLUME_MIN…MAX`): 100% — щелчок рядом с мотором (`Audio::gear_shifts`).
    pub gear_sound: bool,
    pub gear_sound_volume: u32,
    /// Сетевая игра (пожелания #34, `EXM_COOP_TELEPORT`, `EXM_COOP_TRIGGERS`): гость встаёт к хосту на сюжетных
    /// моментах; у хоста триггеры локаций замечают машины гостей. По умолчанию — оба включены.
    pub coop_teleport: bool,
    pub coop_triggers: bool,
    /// Окно «Новая игра» движка: режим (0 — одиночная) и поля кооператива по `ui::menu::COOP_FIELDS` (ник, IP, порт,
    /// пароль, идентификатор) — своё, у оригинала нет (`EXM_COOP_MODE`, `EXM_COOP_0`…`4` в `settings.xml` профиля).
    pub coop_mode: usize,
    pub coop: [String; 5],
    /// Аватар сетевой игры (`модель:скин:облик`, `EXM_COOP_AVATAR`).
    pub coop_avatar: String,
}

/// Папка записи движка.
pub fn dir(root: &Path) -> PathBuf {
    root.join("exm_profile")
}

/// Своя папка профиля.
fn own_dir(root: &Path, profile: &str) -> PathBuf {
    dir(root).join("profiles").join(profile)
}

/// Папка профилей игры (`pathToProfiles`).
fn data_profiles(game: &Game) -> PathBuf {
    game.root.join(game.config_str("pathToProfiles").unwrap_or("data\\profiles").replace('\\', "/"))
}

/// Файл профиля из данных игры (`pathToProfiles`/<профиль>/`profileFileName`).
fn profile_file(game: &Game, profile: &str) -> PathBuf {
    data_profiles(game).join(profile).join(game.config_str("profileFileName").unwrap_or("profile.xml"))
}

/// Выбранный профиль (`GetCurProfile`): свой `profile.txt`, иначе `profile` из `config.cfg`. Такого профиля нет —
/// первый из списка (`ProfileManager::Init`: «last used profile does not exist»); профилей нет вовсе — `None`, и
/// меню просит создать профиль.
pub fn current_profile(game: &Game) -> Option<String> {
    current_profile_in(game, &game.root)
}

/// То же с папкой записи `root`.
pub fn current_profile_in(game: &Game, root: &Path) -> Option<String> {
    let own = std::fs::read_to_string(dir(root).join("profile.txt")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let last = own.or_else(|| game.config_str("profile").filter(|p| !p.is_empty()).map(str::to_string));
    let all = profiles_in(game, root);
    last.filter(|p| all.contains(p)).or_else(|| all.into_iter().next())
}

/// Сделать профиль выбранным (`SetCurProfile`).
pub fn set_current_profile(root: &Path, name: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir(root))?;
    std::fs::write(dir(root).join("profile.txt"), name)
}

/// Имена профилей (`GetProfilesNames`): папки игры с `profile.xml` и свои, по алфавиту.
pub fn profiles(game: &Game) -> Vec<String> {
    profiles_in(game, &game.root)
}

/// То же со своими профилями в папке записи `root`.
pub fn profiles_in(game: &Game, root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let names = |d: PathBuf, file: &str| -> Vec<String> {
        std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.path().join(file).is_file()).filter_map(|e| e.file_name().into_string().ok()).collect()
    };
    out.extend(names(data_profiles(game), game.config_str("profileFileName").unwrap_or("profile.xml")));
    out.extend(names(dir(root).join("profiles"), "settings.xml"));
    out.sort();
    out.dedup();
    out
}

/// Профиль из данных игры: его движок не удаляет (в `data` он не пишет).
pub fn is_data_profile(game: &Game, name: &str) -> bool {
    profile_file(game, name).is_file()
}

/// Удалить свой профиль (`DeleteProfile`).
pub fn delete_profile(root: &Path, name: &str) -> std::io::Result<()> {
    std::fs::remove_dir_all(own_dir(root, name))
}

/// Параметры профиля (`Param Id` → `GAIParam_Value`).
fn profile_params(path: &Path) -> Vec<(String, String)> {
    let Ok(doc) = xml::load(path) else { return Vec::new() };
    let Some(params) = doc.child("Params") else { return Vec::new() };
    params
        .children_named("Param")
        .filter_map(|p| Some((p.attr("Id")?.to_string(), p.child("Value")?.attr("GAIParam_Value")?.to_string())))
        .collect()
}

impl Settings {
    /// Настройки при запуске: `config.cfg` и свой `config.xml`, числа выбранного профиля.
    pub fn load(game: &Game) -> Settings {
        let num = |name: &str, default: f32| game.config_f32(name, default);
        let flag = |name: &str, default: bool| game.config_str(name).map_or(default, |v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "1"));
        let mut s = Settings {
            width: num("r_width", 1600.0) as u32,
            height: num("r_height", 900.0) as u32,
            fullscreen: flag("r_fullScreen", false),
            music: num("mus_Volume", 100.0) as i32,
            effects: num("snd_3dVolume", 100.0) as i32,
            speech: num("snd_2dVolume", 100.0) as i32,
            graphics: crate::graphics::Graphics { brightness: num("gammaGamma", 0.5).clamp(0.0, 1.0), bloom: num("g_postEffectBloom", 2.0).clamp(0.0, 2.0) as u32, ..Default::default() },
            difficulty: 1,
            mouse_sensitivity: 0.5,
            flip_x: false,
            flip_y: false,
            replies: 1.0,
            autohelp: false,
            help_shown: Default::default(),
            ware_full: false,
            day_cycle: true,
            day_smooth: true,
            weather_change: true,
            fov: num("fov", 90.0),
            deform: true,
            deform_power: crate::deform::POWER_DEFAULT,
            gear_sound: false,
            gear_sound_volume: 100,
            coop_teleport: true,
            coop_triggers: true,
            coop_mode: 0,
            coop: Default::default(),
            coop_avatar: String::new(),
        };
        if let Some(doc) = load_own(&dir(&game.root).join("config.xml")) {
            for (k, v) in &doc.attrs {
                s.apply_param(k, v);
            }
        }
        if let Some(p) = current_profile(game) {
            s.load_profile(game, &game.root, &p);
        }
        s.clamp(game);
        s
    }

    /// Числа профиля (`Profile::LoadFromXml`): по умолчанию — как у нового профиля
    /// (`cp_defaultDifficulty` 1, чувствительность 0,5…), поверх — профиль игры и свой.
    pub fn load_profile(&mut self, game: &Game, root: &Path, profile: &str) {
        (self.difficulty, self.mouse_sensitivity, self.flip_x, self.flip_y, self.replies, self.autohelp) = (1, 0.5, false, false, 1.0, false);
        self.help_shown.clear();
        self.ware_full = false;
        self.day_cycle = true;
        self.day_smooth = true;
        self.weather_change = true;
        (self.coop_teleport, self.coop_triggers) = (true, true);
        (self.coop_mode, self.coop, self.coop_avatar) = (0, Default::default(), String::new());
        for (id, v) in profile_params(&profile_file(game, profile)) {
            self.apply_param(&id, &v);
        }
        if let Some(doc) = load_own(&own_dir(root, profile).join("settings.xml")) {
            for (k, v) in &doc.attrs {
                self.apply_param(k, v);
            }
        }
        self.clamp(game);
    }

    /// Одна запись: параметр профиля (`PP_…`) или имя `config.cfg`.
    fn apply_param(&mut self, id: &str, v: &str) {
        let v = v.trim();
        let f = v.trim_end_matches(['f', 'F']).parse::<f32>().ok();
        let b = matches!(v.to_ascii_lowercase().as_str(), "true" | "yes" | "1");
        match id {
            "r_width" => self.width = f.map_or(self.width, |x| x as u32),
            "r_height" => self.height = f.map_or(self.height, |x| x as u32),
            "r_fullScreen" => self.fullscreen = b,
            "mus_Volume" => self.music = f.map_or(self.music, |x| x as i32),
            "snd_3dVolume" => self.effects = f.map_or(self.effects, |x| x as i32),
            "snd_2dVolume" => self.speech = f.map_or(self.speech, |x| x as i32),
            "PP_DIFFICULTY_LEVEL" => self.difficulty = f.map_or(self.difficulty, |x| x.max(0.0) as usize),
            "PP_MOUSE_SENSITIVITY" => self.mouse_sensitivity = f.unwrap_or(self.mouse_sensitivity),
            "PP_MOUSE_XAXIS_FLIP" => self.flip_x = b,
            "PP_MOUSE_YAXIS_FLIP" => self.flip_y = b,
            "PP_NUM_RADIO_REPLIES_COEFF" => self.replies = f.unwrap_or(self.replies),
            "PP_AUTOHELP_ENABLED" => self.autohelp = b,
            "PP_WARELIST_MODE" => self.ware_full = v == "0",
            "EXM_DAY_CYCLE" => self.day_cycle = b,
            "EXM_DAY_SMOOTH" => self.day_smooth = b,
            "EXM_WEATHER_CHANGE" => self.weather_change = b,
            "exm_fov" => self.fov = f.unwrap_or(self.fov),
            "exm_deform" => self.deform = b,
            "exm_deform_power" => self.deform_power = f.map_or(self.deform_power, |x| x.max(0.0) as u32),
            "exm_gear_sound" => self.gear_sound = b,
            "exm_gear_sound_volume" => self.gear_sound_volume = f.map_or(self.gear_sound_volume, |x| x.max(0.0) as u32),
            "EXM_COOP_TELEPORT" => self.coop_teleport = b,
            "EXM_COOP_TRIGGERS" => self.coop_triggers = b,
            "EXM_COOP_MODE" => self.coop_mode = f.map_or(0, |x| x.max(0.0) as usize),
            "EXM_COOP_AVATAR" => self.coop_avatar = v.to_string(),
            _ if id.starts_with("EXM_COOP_") => {
                if let Some(slot) = id["EXM_COOP_".len()..].parse::<usize>().ok().and_then(|i| self.coop.get_mut(i)) {
                    *slot = v.to_string();
                }
            }
            _ => {
                if self.graphics.apply_param(id, v) {
                    return;
                }
                if let Some(h) = id.strip_prefix("PP_") {
                    if h.starts_with("HELP_ID_") {
                        if b {
                            self.help_shown.insert(h.to_string());
                        } else {
                            self.help_shown.remove(h);
                        }
                    }
                }
            }
        }
    }

    /// Пределы, как у окон настроек: чувствительность — `mouseMinSensitivity…mouseMaxSensitivity`
    /// (`SetMouseSensitivity`), громкости — 0…100, уровень — из списка.
    fn clamp(&mut self, game: &Game) {
        let (lo, hi) = (game.config_f32("mouseMinSensitivity", 0.5), game.config_f32("mouseMaxSensitivity", 3.0));
        self.mouse_sensitivity = self.mouse_sensitivity.clamp(lo, hi.max(lo));
        for v in [&mut self.music, &mut self.effects, &mut self.speech] {
            *v = (*v).clamp(0, 100);
        }
        self.difficulty = self.difficulty.min(game.difficulty.levels.len().saturating_sub(1));
        self.replies = self.replies.clamp(0.0, 1.0);
        self.fov = self.fov.round().clamp(FOV_MIN, FOV_MAX);
        self.deform_power = self.deform_power.clamp(crate::deform::POWER_MIN, crate::deform::POWER_MAX);
        self.gear_sound_volume = self.gear_sound_volume.clamp(GEAR_VOLUME_MIN, GEAR_VOLUME_MAX);
        self.width = self.width.max(320);
        self.height = self.height.max(240);
    }

    /// Записать: числа `config.cfg` — в `exm_profile/config.xml`, числа профиля — в его
    /// `settings.xml` (UTF-8, атрибуты с именами `config.cfg` и профиля).
    pub fn save(&self, root: &Path, profile: Option<&str>) -> std::io::Result<()> {
        let d = dir(root);
        std::fs::create_dir_all(&d)?;
        let config = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<config\n\tr_width=\"{}\"\n\tr_height=\"{}\"\n\tr_fullScreen=\"{}\"\n\tmus_Volume=\"{}\"\n\tsnd_3dVolume=\"{}\"\n\tsnd_2dVolume=\"{}\"\n\texm_fov=\"{}\"\n\texm_deform=\"{}\"\n\texm_deform_power=\"{}\"\n\texm_gear_sound=\"{}\"\n\texm_gear_sound_volume=\"{}\"{} />\n",
            self.width,
            self.height,
            self.fullscreen,
            self.music,
            self.effects,
            self.speech,
            self.fov,
            self.deform as u8,
            self.deform_power,
            self.gear_sound as u8,
            self.gear_sound_volume,
            self.graphics.attrs()
        );
        std::fs::write(d.join("config.xml"), config)?;
        if let Some(p) = profile {
            self.save_profile(root, p)?;
        }
        Ok(())
    }

    /// Числа профиля — в `exm_profile/profiles/<профиль>/settings.xml` (`SaveProfile`).
    pub fn save_profile(&self, root: &Path, profile: &str) -> std::io::Result<()> {
        let d = own_dir(root, profile);
        std::fs::create_dir_all(&d)?;
        let mut shown: String = self.help_shown.iter().map(|h| format!("\n\tPP_{h}=\"1\"")).collect();
        shown += &format!("\n\tEXM_DAY_CYCLE=\"{}\"\n\tEXM_DAY_SMOOTH=\"{}\"\n\tEXM_WEATHER_CHANGE=\"{}\"", self.day_cycle as u8, self.day_smooth as u8, self.weather_change as u8);
        shown += &format!("\n\tEXM_COOP_TELEPORT=\"{}\"\n\tEXM_COOP_TRIGGERS=\"{}\"", self.coop_teleport as u8, self.coop_triggers as u8);
        shown += &format!("\n\tEXM_COOP_MODE=\"{}\"\n\tEXM_COOP_AVATAR=\"{}\"", self.coop_mode, self.coop_avatar.replace('"', ""));
        for (i, v) in self.coop.iter().enumerate() {
            // Ник и пароль набирает игрок — экранировать.
            let v = v.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
            shown += &format!("\n\tEXM_COOP_{i}=\"{v}\"");
        }
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<profile\n\tPP_DIFFICULTY_LEVEL=\"{}\"\n\tPP_MOUSE_SENSITIVITY=\"{:.2}\"\n\tPP_MOUSE_XAXIS_FLIP=\"{}\"\n\tPP_MOUSE_YAXIS_FLIP=\"{}\"\n\tPP_NUM_RADIO_REPLIES_COEFF=\"{:.2}\"\n\tPP_AUTOHELP_ENABLED=\"{}\"\n\tPP_WARELIST_MODE=\"{}\"{shown} />\n",
            self.difficulty,
            self.mouse_sensitivity,
            self.flip_x as u8,
            self.flip_y as u8,
            self.replies,
            self.autohelp as u8,
            if self.ware_full { 0 } else { 1 }
        );
        std::fs::write(d.join("settings.xml"), text)
    }
}

/// Свой файл движка (`config.xml`, `settings.xml`): пишется в UTF-8, а `xml::load` читает cp1251, как файлы игры —
/// ник кооператива по-русски выходил кракозябрами.
pub(crate) fn load_own(path: &Path) -> Option<xml::Element> {
    let bytes = std::fs::read(path).ok()?;
    xml::parse(&String::from_utf8_lossy(&bytes)).ok()
}

/// Раскладка клавиш профиля, которую записал движок, если она есть.
pub fn bindings_file(root: &Path, profile: &str) -> PathBuf {
    own_dir(root, profile).join("keybindings.lua")
}

/// Раскладка профиля из данных игры.
pub fn data_bindings_file(game: &Game, profile: &str) -> PathBuf {
    data_profiles(game).join(profile).join("keybindings.lua")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_and_save_roundtrip() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let mut s = Settings::load(&game);
        assert!(s.width > 0 && s.height > 0);
        s.apply_param("PP_DIFFICULTY_LEVEL", "3");
        s.apply_param("PP_MOUSE_YAXIS_FLIP", "1");
        s.apply_param("mus_Volume", "42");
        s.apply_param("exm_lighting", "1");
        s.apply_param("gammaGamma", "0.63");
        s.apply_param("PP_WARELIST_MODE", "0");
        s.clamp(&game);
        assert_eq!((s.difficulty, s.flip_y, s.music, s.ware_full), (3, true, 42, true));
        assert_eq!(s.graphics.lighting, crate::graphics::Lighting::Enhanced);
        // Запись и чтение — во временной папке, не в корне игры.
        let tmp = std::env::temp_dir().join(format!("exm_settings_test_{}", std::process::id()));
        // Поля кооператива: кириллица и кавычки в нике и пароле переживают запись (файл — UTF-8).
        s.coop_mode = 2;
        // Смена времени суток (динамическая и постоянная) и смена погоды по умолчанию включены (№299); выключенные
        // переживают запись.
        assert!(s.day_cycle && s.day_smooth && s.weather_change);
        (s.day_cycle, s.day_smooth, s.weather_change) = (false, false, false);
        s.coop =["Игрок \"2\"".into(), "10.0.0.5".into(), "27500".into(), "п<&>".into(), "AB12".into()];
        s.save(&tmp, Some("Тест")).expect("запись");
        let mut back = Settings::load(&game);
        for file in [dir(&tmp).join("config.xml"), own_dir(&tmp, "Тест").join("settings.xml")] {
            let doc = load_own(&file).expect("чтение");
            for (k, v) in &doc.attrs {
                back.apply_param(k, v);
            }
        }
        back.clamp(&game);
        assert_eq!(back, s);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
