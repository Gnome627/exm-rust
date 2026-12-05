//! Настройки игрока: то, что оригинал держит в `data/config.cfg` (разрешение, громкости, выбранный профиль) и в
//! профиле игрока `data/profiles/<профиль>/profile.xml` (сложность, мышь, число реплик в бою, подсказки), и что
//! меняют окна настроек (`OptionsWnd` и вкладки).
//!
//! Пишет движок туда же, куда оригинал (решение пользователя 21.11.2026, №321; до того — своя папка `exm_profile/`
//! в корне игры): в `config.cfg` — правкой своих строк (`patch_config`, остальное в файле не трогается), в
//! `profile.xml` — правкой своих параметров (`set_params`); раскладка профиля — `keybindings.lua` в его папке, сейвы —
//! её `saves`. Профили — папки `pathToProfiles` с `profileFileName` (`ProfileManager::LoadProfiles`); удаление
//! профиля — вся его папка (`DeleteProfile`).
//!
//! Опций движка (`exm_*`, `EXM_*`) у оригинала нет, а `config.cfg` и `profile.xml` он при выходе пишет заново только
//! своими переменными — чужие строки в них не пережили бы запуска `hta.exe`. Поэтому они лежат рядом своими файлами
//! в UTF-8: `data/exm_config.xml` и `exm_settings.xml` в папке профиля (уходит вместе с профилем).
//!
//! Старая папка `exm_profile/` переносится сюда один раз при запуске (`migrate`) и переименовывается в
//! `exm_profile_old`.

use crate::formats::xml;
use crate::game::Game;
use crate::physics::Gravity;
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
    /// `EXM_GRAVITY`: ускорение свободного падения, выбор в настройках игры.
    pub gravity: Gravity,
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
    /// Угол обзора камеры игрока по горизонтали, градусы (`exm_fov` в `exm_config.xml`, issue #67, решение пользователя
    /// 02.11.2026: ползунок вкладки «Игра», катсцены не трогает). По умолчанию — `fov` из `config.cfg`, как у оригинала.
    pub fov: f32,
    /// «Деформация машин» вкладки «Игра» (`deform.rs`, решение пользователя 02.11.2026, у оригинала нет): флажок и сила
    /// вмятин в процентах (`exm_deform`, `exm_deform_power`). По умолчанию включена на половину силы (№132).
    pub deform: bool,
    pub deform_power: u32,
    /// «Звук переключения передач» вкладки «Звук» (`exm_gear_sound`, решение пользователя 03.11.2026, №135):
    /// щелчок `GearShiftSound` шасси, который оригинал читает, но не играет. По умолчанию выключен, как у оригинала.
    /// Громкость — проценты (`exm_gear_sound_volume`, `GEAR_VOLUME_MIN…MAX`): 100% — щелчок рядом с мотором (`Audio::gear_shifts`).
    pub gear_sound: bool,
    pub gear_sound_volume: u32,
    /// Устройство вывода звука вкладки «Звук» (`exm_audio_device`, просьба пользователя 21.11.2026, №322; у FMOD 3
    /// оригинала выбора нет): имя устройства, пусто — системное по умолчанию.
    pub audio_device: String,
    /// Сетевая игра (пожелания #34, `EXM_COOP_TELEPORT`, `EXM_COOP_TRIGGERS`): гость встаёт к хосту на сюжетных
    /// моментах; у хоста триггеры локаций замечают машины гостей. По умолчанию — оба включены.
    pub coop_teleport: bool,
    pub coop_triggers: bool,
    /// Окно «Новая игра» движка: режим (0 — одиночная) и поля кооператива по `ui::menu::COOP_FIELDS` (ник, IP, порт,
    /// пароль, идентификатор) — своё, у оригинала нет (`EXM_COOP_MODE`, `EXM_COOP_0`…`4` в `exm_settings.xml` профиля).
    pub coop_mode: usize,
    pub coop: [String; 5],
    /// Аватар сетевой игры (`модель:скин:облик`, `EXM_COOP_AVATAR`).
    pub coop_avatar: String,
}

// ------------------------------------------------------------------ где что лежит

/// `config.cfg` оригинала (`CMiracle3d`: `data\config.cfg` от папки запуска).
pub fn config_file(root: &Path) -> PathBuf {
    root.join("data/config.cfg")
}

/// Опции движка, которых нет в `config.cfg` (UTF-8).
fn engine_config(root: &Path) -> PathBuf {
    root.join("data/exm_config.xml")
}

/// Переменная `config.cfg` в `root` как она записана сейчас (пусто — по умолчанию).
fn config_value(root: &Path, name: &str, default: &str) -> String {
    crate::game::read_config(root).get(&name.to_ascii_lowercase()).cloned().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
}

/// Папка профилей (`pathToProfiles`, по умолчанию `data\profiles`).
pub fn profiles_dir(root: &Path) -> PathBuf {
    root.join(config_value(root, "pathToProfiles", "data\\profiles").replace('\\', "/"))
}

/// Папка профиля (`GetProfileFolderName`: имя папки — имя профиля).
pub fn profile_dir(root: &Path, profile: &str) -> PathBuf {
    profiles_dir(root).join(profile)
}

/// Файл профиля (`profileFileName`, по умолчанию `profile.xml`).
fn profile_file(root: &Path, profile: &str) -> PathBuf {
    profile_dir(root, profile).join(config_value(root, "profileFileName", "profile.xml"))
}

/// Опции движка профиля (UTF-8), рядом с `profile.xml`.
fn engine_profile_file(root: &Path, profile: &str) -> PathBuf {
    profile_dir(root, profile).join("exm_settings.xml")
}

/// Раскладка клавиш профиля (`GameImpulse::SaveToProfile`: `keybindings.lua` в папке профиля).
pub fn bindings_file(root: &Path, profile: &str) -> PathBuf {
    profile_dir(root, profile).join("keybindings.lua")
}

/// Раскладка по умолчанию (`pathToDefaultKeyBindings`; туда пишет `SaveToDefaults`).
pub fn default_bindings_file(root: &Path) -> PathBuf {
    root.join(config_value(root, "pathToDefaultKeyBindings", "data\\scripts\\defaultkeybindings.lua").replace('\\', "/"))
}

// ------------------------------------------------------------------ профили

/// Выбранный профиль (`GetCurProfile`): `profile` из `config.cfg`. Такого профиля нет — первый из списка
/// (`ProfileManager::Init`: «last used profile does not exist»); профилей нет вовсе — `None`, и меню просит создать
/// профиль.
pub fn current_profile(game: &Game) -> Option<String> {
    current_profile_in(&game.root)
}

/// То же в корне `root`.
pub fn current_profile_in(root: &Path) -> Option<String> {
    let last = crate::game::read_config(root).get("profile").cloned().filter(|p| !p.is_empty());
    let all = profiles_in(root);
    last.filter(|p| all.contains(p)).or_else(|| all.into_iter().next())
}

/// Сделать профиль выбранным (`SetCurProfile`: `M3D_ENGINE_CFG.m_profile`, уходит в `config.cfg`).
pub fn set_current_profile(root: &Path, name: &str) -> std::io::Result<()> {
    patch_config(root, &[("profile", name.to_string())])
}

/// Имена профилей (`GetProfilesNames`): папки с файлом профиля, по алфавиту.
pub fn profiles_in(root: &Path) -> Vec<String> {
    let file = config_value(root, "profileFileName", "profile.xml");
    let mut out: Vec<String> = std::fs::read_dir(profiles_dir(root)).into_iter().flatten().flatten().filter(|e| e.path().join(&file).is_file()).filter_map(|e| e.file_name().into_string().ok()).collect();
    out.sort();
    out
}

/// Удалить профиль (`DeleteProfile`: `DeleteWindowsDir` его папки — с раскладкой и сейвами).
pub fn delete_profile(root: &Path, name: &str) -> std::io::Result<()> {
    if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err(std::io::Error::other("имя профиля"));
    }
    std::fs::remove_dir_all(profile_dir(root, name))
}

/// Параметры профиля оригинала в порядке номеров (`l_paramName2Id`, `m_params` — по номеру) и значения нового профиля
/// (`Profile::SetParamsDefault`); `PP_DIFFICULTY_LEVEL` — `cp_defaultDifficulty`.
const PARAMS: [(&str, &str); 44] = [
    ("PP_SAVE_SORT_ARG", "1"),
    ("PP_SAVE_SORT_DIR", "1"),
    ("PP_NEXT_SAVE_FOLDER_NUM", "0"),
    ("PP_QUESTS_FILTER", "7"),
    ("PP_MOUSE_SENSITIVITY", "1.000"),
    ("PP_MOUSE_YAXIS_FLIP", "0"),
    ("PP_MOUSE_XAXIS_FLIP", "0"),
    ("PP_WARELIST_MODE", "1"),
    ("PP_INPUT_LANGUAGE", "0"),
    ("PP_NUM_RADIO_REPLIES_COEFF", "1.000"),
    ("PP_MINIMAP_ENABLE_OBJECT_NAMES", "1"),
    ("PP_MOTION_BLUR", "no"),
    ("PP_MOTION_BLUR_ALPHA", "0.000"),
    ("PP_BLOOM", "no"),
    ("PP_AUTOHELP_ENABLED", "1"),
    ("PP_DIFFICULTY_LEVEL", "1"),
    ("PP_HELP_ID_MAIN_GAME_INTERFACE", "0"),
    ("PP_HELP_ID_INVENTORY", "0"),
    ("PP_HELP_ID_VEHICLE_CHARACTERISTICS", "0"),
    ("PP_HELP_ID_QUESTLOG_QUESTS", "0"),
    ("PP_HELP_ID_QUESTLOG_QUEST_ITEMS", "0"),
    ("PP_HELP_ID_LOCAL_MAP", "0"),
    ("PP_HELP_ID_GLOBAL_MAP", "0"),
    ("PP_HELP_ID_HISTORY", "0"),
    ("PP_HELP_ID_BOOKS", "0"),
    ("PP_HELP_ID_RELATIONS", "0"),
    ("PP_HELP_ID_STATS", "0"),
    ("PP_HELP_ID_ENCYCLOPAEDIA", "0"),
    ("PP_HELP_ID_SHOP_GUNS", "0"),
    ("PP_HELP_ID_SHOP_GOODS", "0"),
    ("PP_HELP_ID_WORKSHOP", "0"),
    ("PP_HELP_ID_WORKSHOP_CABINS", "0"),
    ("PP_HELP_ID_WORKSHOP_BASKETS", "0"),
    ("PP_HELP_ID_WORKSHOP_VEHICLE", "0"),
    ("PP_HELP_ID_WORKSHOP_SKIN", "0"),
    ("PP_HELP_ID_WORKSHOP_REFUEL", "0"),
    ("PP_HELP_ID_WORKSHOP_REPAIR", "0"),
    ("PP_HELP_ID_WORKSHOP_RECHARGE", "0"),
    ("PP_HELP_ID_BUY_CABIN", "0"),
    ("PP_HELP_ID_BUY_BASKET", "0"),
    ("PP_HELP_ID_BUY_VEHICLE", "0"),
    ("PP_HELP_ID_TOWN", "0"),
    ("PP_HELP_ID_BAR", "0"),
    ("PP_HELP_ID_TALK_WITH_NPC", "0"),
];

/// Тип значения параметра, как его пишет `AIParam::SaveToXML` по значению `SetParamsDefault`.
fn param_type(id: &str) -> &'static str {
    match id {
        "PP_MOUSE_SENSITIVITY" | "PP_NUM_RADIO_REPLIES_COEFF" | "PP_MOTION_BLUR_ALPHA" => "AIPARAM_FLOAT",
        "PP_MOTION_BLUR" | "PP_BLOOM" => "AIPARAM_STRING",
        _ => "AIPARAM_ID",
    }
}

/// Новый профиль (`CreateNewProfile` → `SaveProfile`): все параметры по умолчанию.
fn new_profile_doc(root: &Path, name: &str) -> xml::Element {
    let mut doc = xml::Element::new("Profile");
    doc.set("Name", name);
    let difficulty = config_value(root, "cp_defaultDifficulty", "1");
    let params: Vec<(&str, String)> = PARAMS.iter().map(|&(id, v)| (id, if id == "PP_DIFFICULTY_LEVEL" { difficulty.clone() } else { v.to_string() })).collect();
    set_params(&mut doc, &params);
    doc
}

/// Поставить параметры профиля (`Profile::SetParam`): есть — новое значение, нет — новый `Param` с типом оригинала.
fn set_params(doc: &mut xml::Element, params: &[(&str, String)]) {
    let list = doc.child_or_add("Params");
    for (id, v) in params {
        match list.children.iter_mut().find(|p| p.name.eq_ignore_ascii_case("Param") && p.attr("Id") == Some(id)) {
            Some(p) => {
                p.child_or_add("Value").set("GAIParam_Value", v);
            }
            None => {
                let p = list.add(xml::Element::new("Param"));
                p.set("Id", id);
                p.add(xml::Element::new("Value")).set("GAIParam_Type", param_type(id)).set("GAIParam_Value", v);
            }
        }
    }
}

/// Записать параметры в `profile.xml` профиля (нет файла — новый профиль).
fn write_params(root: &Path, profile: &str, params: &[(&str, String)]) -> std::io::Result<()> {
    let file = profile_file(root, profile);
    let mut doc = xml::load(&file).ok().filter(|d| d.name.eq_ignore_ascii_case("Profile")).unwrap_or_else(|| new_profile_doc(root, profile));
    set_params(&mut doc, params);
    xml::save(&doc, &file).map_err(std::io::Error::other)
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

/// Параметр профиля оригинала (`Profile::GetParam`), а нет его — значение нового профиля.
pub fn profile_param(root: &Path, profile: &str, id: &str) -> Option<String> {
    profile_params(&profile_file(root, profile)).into_iter().find(|(k, _)| k == id).map(|(_, v)| v).or_else(|| PARAMS.iter().find(|p| p.0 == id).map(|p| p.1.to_string()))
}

/// Поставить параметр профиля оригинала и записать профиль (`Profile::SetParam` + `SaveProfile`).
pub fn set_profile_param(root: &Path, profile: &str, id: &str, value: &str) -> std::io::Result<()> {
    write_params(root, profile, &[(id, value.to_string())])
}

// ------------------------------------------------------------------ запись файлов

/// Поправить строки `config.cfg` (имя — без учёта регистра, как `CVar`), остальное в файле как было. Файла нет —
/// новый с этими строками. Запись — во временный файл и переименованием, как `WriteXmlFile`.
pub fn patch_config(root: &Path, pairs: &[(&str, String)]) -> std::io::Result<()> {
    let path = config_file(root);
    let text = std::fs::read(&path).map(|b| encoding_rs::WINDOWS_1251.decode(&b).0.into_owned()).unwrap_or_default();
    let text = patch_attrs(&text, pairs);
    let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode(&text);
    write_replacing(&path, &bytes)
}

/// Текст `<config …/>` с новыми значениями атрибутов: значение заменяется на месте, новый атрибут — своей строкой
/// перед строкой с `/>`. Атрибут на строку держать обязательно: `config.cfg` движок читает построчно (`read_config`),
/// и значение в одной строке с ` />` пришло бы с хвостом.
fn patch_attrs(text: &str, pairs: &[(&str, String)]) -> String {
    let mut text = if text.contains("<config") { text.to_string() } else { "<?xml version=\"1.0\" encoding=\"windows-1251\" standalone=\"yes\" ?>\r\n<config\r\n/>\r\n".to_string() };
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    for (key, value) in pairs {
        // Кавычку в значении `read_config` не разберёт; в именах профилей её не пускает окно (`ServiceSymbolsUsed`).
        let value = value.replace('"', "");
        match find_attr(&text, key) {
            Some((from, to)) => text.replace_range(from..to, &value),
            None => {
                let Some(start) = text.find("<config") else { continue };
                let Some(end) = text[start..].find("/>").map(|e| start + e) else { continue };
                let line = text[..end].rfind('\n').map_or(0, |i| i + 1);
                if line <= start {
                    // `<config />` одной строкой: атрибут — после имени.
                    let at = start + "<config".len();
                    text.replace_range(at..end, &format!("{nl}\t{key}=\"{value}\"{nl}"));
                } else {
                    text.insert_str(line, &format!("\t{key}=\"{value}\"{nl}"));
                }
            }
        }
    }
    text
}

/// Где в тексте значение атрибута `key="…"` (без кавычек): имя — целым словом, без учёта регистра.
fn find_attr(text: &str, key: &str) -> Option<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let pat = format!("{}=\"", key.to_ascii_lowercase());
    let mut from = 0;
    while let Some(i) = lower[from..].find(&pat).map(|i| from + i) {
        if i > 0 && lower.as_bytes()[i - 1].is_ascii_whitespace() {
            let start = i + pat.len();
            let end = start + text[start..].find('"')?;
            return Some((start, end));
        }
        from = i + 1;
    }
    None
}

/// Записать файл через временный рядом и переименование: прерванная запись не оставит файл пустым.
fn write_replacing(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("exm_tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Свой файл движка: один элемент с атрибутами, UTF-8, атрибут на строку.
fn write_own(path: &Path, name: &str, attrs: &[(String, String)]) -> std::io::Result<()> {
    let esc = |v: &str| v.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
    let body: String = attrs.iter().map(|(k, v)| format!("\n\t{k}=\"{}\"", esc(v))).collect();
    write_replacing(path, format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<{name}{body} />\n").as_bytes())
}

/// Свой файл движка (`exm_config.xml`, `exm_settings.xml`): пишется в UTF-8, а `xml::load` читает cp1251, как файлы
/// игры — ник кооператива по-русски выходил кракозябрами.
pub(crate) fn load_own(path: &Path) -> Option<xml::Element> {
    let bytes = std::fs::read(path).ok()?;
    xml::parse(&String::from_utf8_lossy(&bytes)).ok()
}

/// Переменные `config.cfg`, которые пишет движок: остальные числа настроек — его опции (`exm_config.xml`).
const CONFIG_KEYS: [&str; 8] = ["r_width", "r_height", "r_fullScreen", "mus_Volume", "snd_3dVolume", "snd_2dVolume", "gammaGamma", "g_postEffectBloom"];

impl Settings {
    /// Настройки при запуске: `config.cfg` (`Game::config`) и `exm_config.xml`, числа выбранного профиля.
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
            gravity: Gravity::default(),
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
            audio_device: String::new(),
            coop_teleport: true,
            coop_triggers: true,
            coop_mode: 0,
            coop: Default::default(),
            coop_avatar: String::new(),
        };
        if let Some(doc) = load_own(&engine_config(&game.root)) {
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
    /// (`cp_defaultDifficulty` 1, чувствительность 0,5…), поверх — `profile.xml` и опции движка профиля.
    pub fn load_profile(&mut self, game: &Game, root: &Path, profile: &str) {
        (self.difficulty, self.mouse_sensitivity, self.flip_x, self.flip_y, self.replies, self.autohelp) = (1, 0.5, false, false, 1.0, false);
        self.help_shown.clear();
        self.ware_full = false;
        self.day_cycle = true;
        self.day_smooth = true;
        self.weather_change = true;
        self.gravity = Gravity::default();
        (self.coop_teleport, self.coop_triggers) = (true, true);
        (self.coop_mode, self.coop, self.coop_avatar) = (0, Default::default(), String::new());
        for (id, v) in profile_params(&profile_file(root, profile)) {
            self.apply_param(&id, &v);
        }
        if let Some(doc) = load_own(&engine_profile_file(root, profile)) {
            for (k, v) in &doc.attrs {
                self.apply_param(k, v);
            }
        }
        self.clamp(game);
    }

    /// Одна запись: параметр профиля (`PP_…`), имя `config.cfg` или опция движка.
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
            "g_postEffectBloom" => self.graphics.bloom = f.map_or(self.graphics.bloom, |x| x.clamp(0.0, 2.0) as u32),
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
            "EXM_GRAVITY" => self.gravity = if v.trim().eq_ignore_ascii_case("original") { Gravity::Original } else { Gravity::ComRem },
            "exm_fov" => self.fov = f.unwrap_or(self.fov),
            "exm_deform" => self.deform = b,
            "exm_deform_power" => self.deform_power = f.map_or(self.deform_power, |x| x.max(0.0) as u32),
            "exm_gear_sound" => self.gear_sound = b,
            "exm_gear_sound_volume" => self.gear_sound_volume = f.map_or(self.gear_sound_volume, |x| x.max(0.0) as u32),
            "exm_audio_device" => self.audio_device = v.to_string(),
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

    /// Записать: переменные оригинала — в `config.cfg` (как `CVar` с `CVAR_ARCHIVE`), опции движка — в
    /// `exm_config.xml`, числа профиля — в его папку.
    pub fn save(&self, root: &Path, profile: Option<&str>) -> std::io::Result<()> {
        let values = [
            self.width.to_string(),
            self.height.to_string(),
            self.fullscreen.to_string(),
            self.music.to_string(),
            self.effects.to_string(),
            self.speech.to_string(),
            format!("{:.2}", self.graphics.brightness),
            self.graphics.bloom.min(2).to_string(),
        ];
        let pairs: Vec<(&str, String)> = CONFIG_KEYS.iter().copied().zip(values).collect();
        patch_config(root, &pairs)?;
        let mut own: Vec<(String, String)> = vec![
            ("exm_fov".into(), self.fov.to_string()),
            ("exm_deform".into(), (self.deform as u8).to_string()),
            ("exm_deform_power".into(), self.deform_power.to_string()),
            ("exm_gear_sound".into(), (self.gear_sound as u8).to_string()),
            ("exm_gear_sound_volume".into(), self.gear_sound_volume.to_string()),
            ("exm_audio_device".into(), self.audio_device.clone()),
        ];
        // Яркость и блум — переменные `config.cfg` (`gammaGamma`, `g_postEffectBloom`), не опции движка.
        own.extend(attr_pairs(&self.graphics.attrs()).into_iter().filter(|(k, _)| k != "gammaGamma" && k != "exm_bloom"));
        write_own(&engine_config(root), "config", &own)?;
        if let Some(p) = profile {
            self.save_profile(root, p)?;
        }
        Ok(())
    }

    /// Числа профиля (`SaveProfile`): параметры оригинала — в `profile.xml` (нет его — новый профиль), опции движка —
    /// в `exm_settings.xml` рядом.
    pub fn save_profile(&self, root: &Path, profile: &str) -> std::io::Result<()> {
        let mut params: Vec<(&str, String)> = vec![
            ("PP_DIFFICULTY_LEVEL", self.difficulty.to_string()),
            ("PP_MOUSE_SENSITIVITY", format!("{:.3}", self.mouse_sensitivity)),
            ("PP_MOUSE_XAXIS_FLIP", (self.flip_x as u8).to_string()),
            ("PP_MOUSE_YAXIS_FLIP", (self.flip_y as u8).to_string()),
            ("PP_NUM_RADIO_REPLIES_COEFF", format!("{:.3}", self.replies)),
            ("PP_AUTOHELP_ENABLED", (self.autohelp as u8).to_string()),
            ("PP_WARELIST_MODE", if self.ware_full { "0" } else { "1" }.to_string()),
        ];
        for (id, _) in PARAMS.iter().filter(|p| p.0.starts_with("PP_HELP_ID_")) {
            params.push((id, (self.help_shown.contains(&id["PP_".len()..]) as u8).to_string()));
        }
        write_params(root, profile, &params)?;
        let mut own: Vec<(String, String)> = vec![
            ("EXM_DAY_CYCLE".into(), (self.day_cycle as u8).to_string()),
            ("EXM_DAY_SMOOTH".into(), (self.day_smooth as u8).to_string()),
            ("EXM_WEATHER_CHANGE".into(), (self.weather_change as u8).to_string()),
            ("EXM_GRAVITY".into(), match self.gravity { Gravity::ComRem => "comrem", Gravity::Original => "original" }.into()),
            ("EXM_COOP_TELEPORT".into(), (self.coop_teleport as u8).to_string()),
            ("EXM_COOP_TRIGGERS".into(), (self.coop_triggers as u8).to_string()),
            ("EXM_COOP_MODE".into(), self.coop_mode.to_string()),
            ("EXM_COOP_AVATAR".into(), self.coop_avatar.clone()),
        ];
        own.extend(self.coop.iter().enumerate().map(|(i, v)| (format!("EXM_COOP_{i}"), v.clone())));
        write_own(&engine_profile_file(root, profile), "profile", &own)
    }
}

/// Атрибуты из текста вида `\n\tимя="значение"` (`Graphics::attrs`).
fn attr_pairs(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|l| l.trim().split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string())).collect()
}

// ------------------------------------------------------------------ перенос из exm_profile

/// Перенести записи движка из старой папки `exm_profile/` (до №321) туда, где их держит оригинал, и переименовать
/// её в `exm_profile_old`: числа `config.xml` — в `config.cfg` и `exm_config.xml`, выбранный профиль
/// (`profile.txt`) — в `config.cfg`, у каждого профиля числа `settings.xml` и `legacy_lua.xml` — в `profile.xml`
/// (нет — новый профиль) и `exm_settings.xml`, раскладка — в его папку, сейвы — в его `saves` (занятое имя папки —
/// первым свободным номером, как `GetNewSaveFolderName`). Зовётся до `Game::open`: тот читает `config.cfg`.
pub fn migrate(root: &Path) {
    let old = root.join("exm_profile");
    if !old.is_dir() {
        return;
    }
    let mut problems = Vec::new();
    let mut note = |what: String, r: std::io::Result<()>| {
        if let Err(e) = r {
            problems.push(format!("{what}: {e}"));
        }
    };
    if let Some(doc) = load_own(&old.join("config.xml")) {
        let mut cfg: Vec<(&str, String)> = Vec::new();
        let mut own: Vec<(String, String)> = load_own(&engine_config(root)).map(|d| d.attrs).unwrap_or_default();
        for (k, v) in &doc.attrs {
            if let Some(key) = CONFIG_KEYS.iter().find(|c| c.eq_ignore_ascii_case(k)) {
                cfg.push((key, v.clone()));
            } else if k == "exm_bloom" {
                cfg.push(("g_postEffectBloom", v.clone()));
            } else {
                own.retain(|(o, _)| o != k);
                own.push((k.clone(), v.clone()));
            }
        }
        note("config.cfg".into(), patch_config(root, &cfg));
        note("exm_config.xml".into(), write_own(&engine_config(root), "config", &own));
    }
    for e in std::fs::read_dir(old.join("profiles")).into_iter().flatten().flatten() {
        let Ok(name) = e.file_name().into_string() else { continue };
        let from = e.path();
        let mut params: Vec<(String, String)> = Vec::new();
        let mut own: Vec<(String, String)> = load_own(&engine_profile_file(root, &name)).map(|d| d.attrs).unwrap_or_default();
        for file in ["settings.xml", "legacy_lua.xml"] {
            for (k, v) in load_own(&from.join(file)).map(|d| d.attrs).unwrap_or_default() {
                if k.starts_with("PP_") {
                    params.push((k, v));
                } else {
                    own.retain(|(o, _)| *o != k);
                    own.push((k, v));
                }
            }
        }
        let params: Vec<(&str, String)> = params.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        note(format!("{name}/profile.xml"), write_params(root, &name, &params));
        if !own.is_empty() {
            note(format!("{name}/exm_settings.xml"), write_own(&engine_profile_file(root, &name), "profile", &own));
        }
        // Своя раскладка у движка была главнее раскладки профиля игры — она и остаётся.
        if from.join("keybindings.lua").is_file() {
            note(format!("{name}/keybindings.lua"), std::fs::copy(from.join("keybindings.lua"), bindings_file(root, &name)).map(|_| ()));
        }
        let saves = profile_dir(root, &name).join("saves");
        for s in std::fs::read_dir(from.join("saves")).into_iter().flatten().flatten() {
            let folder = s.file_name().to_string_lossy().to_string();
            let target = if saves.join(&folder).exists() { (0u32..).map(|i| format!("{i:08}")).find(|n| !saves.join(n).exists()).unwrap() } else { folder.clone() };
            let r = std::fs::create_dir_all(&saves).and_then(|_| std::fs::rename(s.path(), saves.join(&target)));
            note(format!("{name}/saves/{folder}"), r);
        }
    }
    if let Some(p) = std::fs::read_to_string(old.join("profile.txt")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        note("profile".into(), set_current_profile(root, &p));
    }
    if old.join("defaultkeybindings.lua").is_file() {
        note("defaultkeybindings.lua".into(), std::fs::copy(old.join("defaultkeybindings.lua"), default_bindings_file(root)).map(|_| ()));
    }
    if problems.is_empty() {
        let to = (0..).map(|i| root.join(if i == 0 { "exm_profile_old".to_string() } else { format!("exm_profile_old{i}") })).find(|p| !p.exists()).unwrap();
        match std::fs::rename(&old, &to) {
            Ok(()) => println!("настройки и сейвы перенесены из exm_profile в data (старая папка — {})", to.display()),
            Err(e) => eprintln!("exm_profile перенесена, но не переименована: {e}"),
        }
    } else {
        eprintln!("перенос exm_profile в data — не всё:\n  {}", problems.join("\n  "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("exm_settings_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Числа в `config.cfg` правятся на месте, чужие строки и порядок не трогаются, нового атрибута — строка перед `/>`.
    #[test]
    fn config_cfg_patched_in_place() {
        let text = "<?xml version=\"1.0\" encoding=\"windows-1251\" standalone=\"yes\" ?>\r\n<config\r\n\tfov=\"90.00\"\r\n\tprofile=\"Игрок\"\r\n\tr_Width=\"1024\"\r\n\tweather_PathToTextures=\"data\\weatherTexs\\\" />\r\n";
        let out = patch_attrs(text, &[("r_width", "2560".into()), ("profile", "Тест".into()), ("snd_2dVolume", "17".into())]);
        assert!(out.contains("\tr_Width=\"2560\"\r\n"));
        assert!(out.contains("\tprofile=\"Тест\"\r\n"));
        assert!(out.contains("\tfov=\"90.00\"\r\n"));
        assert!(out.ends_with("\tsnd_2dVolume=\"17\"\r\n\tweather_PathToTextures=\"data\\weatherTexs\\\" />\r\n"), "{out}");
        // Нет файла — новый, атрибут на строку; построчное чтение берёт значения чисто.
        let new = patch_attrs("", &[("profile", "Жаба".into()), ("r_width", "1920".into())]);
        assert!(new.contains("<config\r\n\tprofile=\"Жаба\"\r\n\tr_width=\"1920\"\r\n/>"), "{new}");
        assert!(xml::parse(&new).unwrap().attr("r_width") == Some("1920"));
        // `fov` — не часть `exm_fov`, и наоборот.
        assert_eq!(find_attr("\texm_fov=\"1\"\n\tfov=\"2\"", "fov"), Some((19, 20)));
    }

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
        s.apply_param("g_postEffectBloom", "1");
        s.clamp(&game);
        assert_eq!((s.difficulty, s.flip_y, s.music, s.ware_full, s.graphics.bloom), (3, true, 42, true, 1));
        assert_eq!(s.graphics.lighting, crate::graphics::Lighting::Enhanced);
        // Запись и чтение — во временной папке, не в корне игры.
        let tmp = temp("roundtrip");
        s.apply_param("EXM_GRAVITY", "original");
        assert_eq!(s.gravity, Gravity::Original);
        // Поля кооператива: кириллица и кавычки в нике и пароле переживают запись (файл — UTF-8).
        s.coop_mode = 2;
        // Смена времени суток (динамическая и постоянная) и смена погоды по умолчанию включены (№299); выключенные
        // переживают запись.
        assert!(s.day_cycle && s.day_smooth && s.weather_change);
        (s.day_cycle, s.day_smooth, s.weather_change) = (false, false, false);
        s.help_shown.insert("HELP_ID_INVENTORY".into());
        // Имя устройства звука — как его даёт система, с кириллицей и скобками.
        s.audio_device = "Динамики (Realtek(R) Audio)".into();
        s.coop = ["Игрок \"2\"".into(), "10.0.0.5".into(), "27500".into(), "п<&>".into(), "AB12".into()];
        s.save(&tmp, Some("Тест")).expect("запись");
        set_current_profile(&tmp, "Тест").expect("выбор");
        assert_eq!(current_profile_in(&tmp).as_deref(), Some("Тест"));
        assert_eq!(profiles_in(&tmp), vec!["Тест".to_string()]);
        // Файл профиля — в формате оригинала: имя, все параметры, типы.
        let doc = xml::load(&tmp.join("data/profiles/Тест/profile.xml")).expect("profile.xml");
        assert_eq!(doc.attr("Name"), Some("Тест"));
        assert_eq!(doc.child("Params").unwrap().children_named("Param").count(), PARAMS.len());
        assert_eq!(profile_param(&tmp, "Тест", "PP_MOUSE_SENSITIVITY").as_deref(), Some(format!("{:.3}", s.mouse_sensitivity).as_str()));
        assert_eq!(profile_param(&tmp, "Тест", "PP_HELP_ID_INVENTORY").as_deref(), Some("1"));
        let mut back = Settings::load(&game);
        let cfg = crate::game::read_config(&tmp);
        for k in CONFIG_KEYS {
            back.apply_param(k, cfg.get(&k.to_ascii_lowercase()).expect(k));
        }
        for (k, v) in load_own(&engine_config(&tmp)).expect("exm_config").attrs {
            back.apply_param(&k, &v);
        }
        back.load_profile(&game, &tmp, "Тест");
        back.clamp(&game);
        assert_eq!(back, s);
        back.load_profile(&game, &tmp, "Новый");
        assert_eq!(back.gravity, Gravity::ComRem);
        // Удаление — вся папка профиля.
        delete_profile(&tmp, "Тест").expect("удаление");
        assert!(profiles_in(&tmp).is_empty() && !tmp.join("data/profiles/Тест").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Старая `exm_profile` переезжает: числа, профиль, сейвы (занятая папка — новым номером), раскладка.
    #[test]
    fn exm_profile_migrates_to_data() {
        let tmp = temp("migrate");
        let old = tmp.join("exm_profile");
        std::fs::create_dir_all(old.join("profiles/Жаба/saves/00000000/maps")).unwrap();
        std::fs::create_dir_all(tmp.join("data/profiles/Жаба/saves/00000000")).unwrap();
        std::fs::write(old.join("profiles/Жаба/saves/00000000/saveinfo.xml"), "<SaveInfo Name=\"мой\"/>").unwrap();
        std::fs::write(old.join("config.xml"), "<config r_width=\"1920\" exm_bloom=\"1\" exm_fov=\"100\" />").unwrap();
        std::fs::write(old.join("profile.txt"), "Жаба").unwrap();
        std::fs::write(old.join("profiles/Жаба/settings.xml"), "<profile PP_DIFFICULTY_LEVEL=\"2\" EXM_COOP_0=\"Ник\" />").unwrap();
        std::fs::write(old.join("profiles/Жаба/keybindings.lua"), "IMPULSES:UnbindAll()\n").unwrap();
        migrate(&tmp);
        assert!(!old.exists() && tmp.join("exm_profile_old").is_dir());
        let cfg = crate::game::read_config(&tmp);
        assert_eq!((cfg.get("r_width").map(String::as_str), cfg.get("g_posteffectbloom").map(String::as_str), cfg.get("profile").map(String::as_str)), (Some("1920"), Some("1"), Some("Жаба")));
        assert_eq!(load_own(&engine_config(&tmp)).unwrap().attr("exm_fov"), Some("100"));
        assert_eq!(profile_param(&tmp, "Жаба", "PP_DIFFICULTY_LEVEL").as_deref(), Some("2"));
        assert_eq!(load_own(&engine_profile_file(&tmp, "Жаба")).unwrap().attr("EXM_COOP_0"), Some("Ник"));
        assert!(bindings_file(&tmp, "Жаба").is_file());
        assert!(tmp.join("data/profiles/Жаба/saves/00000001/saveinfo.xml").is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
