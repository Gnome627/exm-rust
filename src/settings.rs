//! Настройки игрока: то, что оригинал держит в `data/config.cfg` (разрешение, громкости) и в профиле
//! игрока `data/profiles/<профиль>/profile.xml` (сложность, мышь, число реплик в бою, подсказки), и
//! что меняют окна настроек (`OptionsWnd` и вкладки). Начальные значения читаются оттуда, а записывает
//! движок только в свою папку `exm_profile/` в корне игры (в `data` он не пишет): `settings.xml` — эти
//! числа, `keybindings.lua` — раскладка клавиш в записи профиля (`IMPULSES:BindKey…`). При запуске свои
//! файлы перекрывают данные игры.

use crate::formats::xml;
use crate::game::Game;
use std::path::{Path, PathBuf};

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
    /// Гамма (`gammaGamma`, 0…1) и дальность обзора (доля 0…1).
    pub gamma: f32,
    pub far_distance: f32,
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
}

/// Папка записи движка.
pub fn dir(root: &Path) -> PathBuf {
    root.join("exm_profile")
}

/// Файл профиля игрока из данных игры (`pathToProfiles`/`profile`/`profileFileName`).
fn profile_file(game: &Game, name: &str) -> Option<PathBuf> {
    let profile = game.config_str("profile").filter(|p| !p.is_empty())?;
    let profiles = game.config_str("pathToProfiles").unwrap_or("data\\profiles").replace('\\', "/");
    Some(game.root.join(profiles).join(profile).join(name))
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
    /// Настройки при запуске: `config.cfg` и профиль, поверх — свой `exm_profile/settings.xml`.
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
            gamma: num("gammaGamma", 0.5),
            far_distance: num("lsViewDistanceDivider", 1.0).clamp(0.0, 1.0),
            difficulty: game.difficulty.current(),
            mouse_sensitivity: 0.5,
            flip_x: false,
            flip_y: false,
            replies: 1.0,
            autohelp: false,
        };
        if let Some(path) = profile_file(game, game.config_str("profileFileName").unwrap_or("profile.xml")) {
            for (id, v) in profile_params(&path) {
                s.apply_param(&id, &v);
            }
        }
        if let Ok(doc) = xml::load(&dir(&game.root).join("settings.xml")) {
            for (k, v) in &doc.attrs {
                s.apply_param(k, v);
            }
        }
        s.clamp(game);
        s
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
            "gammaGamma" => self.gamma = f.unwrap_or(self.gamma),
            "farDistance" => self.far_distance = f.unwrap_or(self.far_distance),
            "PP_DIFFICULTY_LEVEL" => self.difficulty = f.map_or(self.difficulty, |x| x.max(0.0) as usize),
            "PP_MOUSE_SENSITIVITY" => self.mouse_sensitivity = f.unwrap_or(self.mouse_sensitivity),
            "PP_MOUSE_XAXIS_FLIP" => self.flip_x = b,
            "PP_MOUSE_YAXIS_FLIP" => self.flip_y = b,
            "PP_NUM_RADIO_REPLIES_COEFF" => self.replies = f.unwrap_or(self.replies),
            "PP_AUTOHELP_ENABLED" => self.autohelp = b,
            _ => {}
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
        self.gamma = self.gamma.clamp(0.0, 1.0);
        self.far_distance = self.far_distance.clamp(0.0, 1.0);
        self.width = self.width.max(320);
        self.height = self.height.max(240);
    }

    /// Записать в `exm_profile/settings.xml` (UTF-8, атрибуты с именами `config.cfg` и профиля).
    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let d = dir(root);
        std::fs::create_dir_all(&d)?;
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<settings\n\tr_width=\"{}\"\n\tr_height=\"{}\"\n\tr_fullScreen=\"{}\"\n\tmus_Volume=\"{}\"\n\tsnd_3dVolume=\"{}\"\n\tsnd_2dVolume=\"{}\"\n\tgammaGamma=\"{:.2}\"\n\tfarDistance=\"{:.2}\"\n\tPP_DIFFICULTY_LEVEL=\"{}\"\n\tPP_MOUSE_SENSITIVITY=\"{:.2}\"\n\tPP_MOUSE_XAXIS_FLIP=\"{}\"\n\tPP_MOUSE_YAXIS_FLIP=\"{}\"\n\tPP_NUM_RADIO_REPLIES_COEFF=\"{:.2}\"\n\tPP_AUTOHELP_ENABLED=\"{}\" />\n",
            self.width,
            self.height,
            self.fullscreen,
            self.music,
            self.effects,
            self.speech,
            self.gamma,
            self.far_distance,
            self.difficulty,
            self.mouse_sensitivity,
            self.flip_x as u8,
            self.flip_y as u8,
            self.replies,
            self.autohelp as u8
        );
        std::fs::write(d.join("settings.xml"), text)
    }
}

/// Раскладка клавиш, которую записал движок (`exm_profile/keybindings.lua`), если она есть.
pub fn bindings_file(root: &Path) -> PathBuf {
    dir(root).join("keybindings.lua")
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
        s.clamp(&game);
        assert_eq!((s.difficulty, s.flip_y, s.music), (3, true, 42));
        // Запись и чтение — во временной папке, не в корне игры.
        let tmp = std::env::temp_dir().join(format!("exm_settings_test_{}", std::process::id()));
        s.save(&tmp).expect("запись");
        let doc = xml::load(&dir(&tmp).join("settings.xml")).expect("чтение");
        let mut back = Settings::load(&game);
        for (k, v) in &doc.attrs {
            back.apply_param(k, v);
        }
        back.clamp(&game);
        assert_eq!(back, s);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
