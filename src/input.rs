//! Раскладка клавиш и импульсы (`GameImpulse`, `KeyBindStation`, `TruxxImpulse` оригинала): клавиши
//! привязываются к импульсам скриптом профиля игрока `data/profiles/<профиль>/keybindings.lua` (профиль и
//! папка — из `config.cfg`: `profile`, `pathToProfiles`), а без него — `data/scripts/defaultkeybindings.lua`.
//! Скрипт зовёт `IMPULSES:BindKey1(режим, клавиша, импульс)`, `BindKey2(режим, клавиша, клавиша, импульс)`
//! и `BindKey3`; здесь он исполняется в отдельном Lua, который только записывает привязки (`Bindings`).
//!
//! Ход импульсов — `Impulses`: набор нажатых клавиш (номера DirectInput оригинала, левый и правый
//! модификаторы сведены в `KEY_SHIFT`, `KEY_ALT`, `KEY_CONTROL`), по нажатой клавише — привязка с самым
//! длинным подходящим набором (`FindImpulseByLongestSetPossible`), у каждого импульса — одно состояние:
//! езда его опрашивает (`GetImpulseState`), окна и игра получают смену состояния событием (`HandleImpulse`).

use crate::game::Game;
use mlua::{Lua, Value, Variadic};
use std::collections::{BTreeSet, HashMap};
use winit::keyboard::KeyCode;

/// Привязка: режим игры (`GS_GAME`…), клавиши (до трёх), импульс.
#[derive(Clone, Debug)]
pub struct Binding {
    pub mode: String,
    pub keys: Vec<String>,
    pub impulse: String,
}

#[derive(Default, Clone)]
pub struct Bindings {
    pub list: Vec<Binding>,
}

impl Bindings {
    /// GameImpulse::HandleBinding: неизвестная часть набора пропускается; нужен хотя бы один правильный ключ.
    pub(crate) fn native_binding(&mut self, mode: &str, keys: &[String], impulse: &str, unbind: bool) -> i32 {
        if mode_index(mode).is_none() || impulse_id(impulse).is_none() { return 0 }
        let ids: BTreeSet<_> = keys.iter().filter_map(|k| key_id(k)).collect();
        if ids.is_empty() { return 0 }
        let keys: Vec<_> = ids.into_iter().filter_map(key_id_name).map(str::to_string).collect();
        if unbind {
            // RVA 0x7590A0: сравнивается только префикс запрошенного набора, удаляется первое совпадение.
            let requested: BTreeSet<_> = keys.iter().filter_map(|k| key_id(k)).collect();
            if let Some(i) = self.list.iter().position(|b| {
                if b.mode != mode || b.impulse != impulse { return false }
                let stored: BTreeSet<_> = b.keys.iter().filter_map(|k| key_id(k)).collect();
                stored.len() >= requested.len() && stored.iter().take(requested.len()).eq(requested.iter())
            }) { self.list.remove(i); }
        } else {
            if let Some(i) = self.list.iter().position(|b| b.mode == mode && b.impulse != impulse && same_keys(&b.keys, &keys)) { self.list.remove(i); }
            self.list.push(Binding { mode: mode.into(), keys, impulse: impulse.into() });
        }
        1
    }
    pub fn load(game: &Game) -> Self {
        // Раскладка выбранного профиля (`LoadFromProfile`: `keybindings.lua` в папке профиля, её пишет окно настроек —
        // `BindKeysWnd::ApplyBindings` → `SaveToProfile`), иначе — по умолчанию.
        Self::load_for(game, &game.root, crate::settings::current_profile(game).as_deref())
    }

    /// Раскладка профиля `profile` в корне `root`.
    pub fn load_for(game: &Game, root: &std::path::Path, profile: Option<&str>) -> Self {
        let mut files = Vec::new();
        if let Some(profile) = profile {
            files.push(crate::settings::bindings_file(root, profile));
        }
        files.push(crate::settings::default_bindings_file(root));
        files.push(game.root.join("data/scripts/defaultkeybindings.lua"));
        for file in files {
            if let Ok(bytes) = std::fs::read(&file) {
                match run(&bytes) {
                    Ok(list) if !list.is_empty() => {
                        println!("раскладка клавиш: {} ({} привязок)", file.display(), list.len());
                        return Bindings { list };
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("раскладка {}: {e}", file.display()),
                }
            }
        }
        eprintln!("раскладка клавиш не найдена");
        Bindings::default()
    }

    /// Раскладка по умолчанию (`LoadFromDefaults`: `pathToDefaultKeyBindings`).
    pub fn defaults(game: &Game) -> Self {
        let file = game.config_str("pathToDefaultKeyBindings").map_or_else(|| game.root.join("data/scripts/defaultkeybindings.lua"), |p| game.root.join(p.replace('\\', "/")));
        let list = std::fs::read(&file).ok().and_then(|b| run(&b).ok()).unwrap_or_default();
        Bindings { list }
    }

    /// Импульс режима `GS_GAME` на этот набор клавиш (`GetImpulseForKeys`): набор совпадает целиком,
    /// без учёта порядка.
    pub fn impulse_for(&self, keys: &[String]) -> Option<&str> {
        self.list.iter().find(|b| mode_index(&b.mode) == Some(0) && same_keys(&b.keys, keys)).map(|b| b.impulse.as_str())
    }

    /// `BindKey3`: привязать набор к импульсу в `GS_GAME`.
    pub fn bind(&mut self, impulse: &str, keys: &[String]) {
        if !keys.is_empty() {
            let mode = if self.list.iter().any(|b| crate::meridian::input::is_mode(&b.mode)) { "CS_VEHICLE" } else { "GS_GAME" };
            self.list.push(Binding { mode: mode.into(), keys: keys.to_vec(), impulse: impulse.into() });
        }
    }

    /// `UnbindKey3`: отвязать набор от импульса в `GS_GAME`.
    pub fn unbind(&mut self, impulse: &str, keys: &[String]) {
        self.list.retain(|b| !(mode_index(&b.mode) == Some(0) && b.impulse == impulse && same_keys(&b.keys, keys)));
    }

    /// Текст скрипта раскладки (`SaveToProfile`): по строке `IMPULSES:BindKey<n>` на привязку.
    pub fn to_lua(&self) -> String {
        let mut out = String::from("-- Раскладка клавиш, записанная движком exm (настройки, вкладка «Управление»).\nIMPULSES:UnbindAll()\n");
        if self.list.iter().any(|b| crate::meridian::input::is_mode(&b.mode)) {
            out.insert_str(0, "IMPULSES = GET_GLOBAL_OBJECT \"IMPULSES\"\n");
        }
        for b in &self.list {
            let keys: Vec<String> = b.keys.iter().map(|k| format!("\"{k}\"")).collect();
            out += &format!("IMPULSES:BindKey{}(\"{}\",{},\"{}\")\n", b.keys.len(), b.mode, keys.join(","), b.impulse);
        }
        out
    }

    /// Записать раскладку профиля в его папку (`SaveToProfile`).
    pub fn save(&self, root: &std::path::Path, profile: &str) -> std::io::Result<()> {
        self.save_to(&crate::settings::bindings_file(root, profile))
    }

    /// Записать раскладку в файл (`SaveToFile`): cp1251, как скрипты игры.
    pub fn save_to(&self, file: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(file, encoding_rs::WINDOWS_1251.encode(&self.to_lua()).0)
    }

    /// Клавиши импульса в режиме `GS_GAME` по наборам (`GetKeysForImpulse(id, 0)`): имена `KEY_…`.
    pub fn keys_for(&self, impulse: &str) -> Vec<Vec<String>> {
        self.list.iter().filter(|b| mode_index(&b.mode) == Some(0) && b.impulse == impulse).map(|b| b.keys.clone()).collect()
    }
}

/// Исполнить скрипт раскладки и собрать привязки.
pub(crate) fn run(bytes: &[u8]) -> mlua::Result<Vec<Binding>> {
    let lua = Lua::new();
    let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Binding>::new()));
    let impulses = lua.create_table()?;
    let text = |v: &Value| match v {
        Value::String(s) => crate::script::text(&s.as_bytes()),
        _ => String::new(),
    };
    for (name, n) in [("BindKey1", 1usize), ("BindKey2", 2), ("BindKey3", 3)] {
        let list = list.clone();
        impulses.set(
            name,
            lua.create_function(move |_, args: Variadic<Value>| {
                // self, режим, клавиши…, импульс.
                let v: Vec<String> = args.iter().skip(1).map(text).collect();
                if v.len() >= n + 2 {
                    list.borrow_mut().push(Binding { mode: v[0].clone(), keys: v[1..1 + n].to_vec(), impulse: v[1 + n].clone() });
                }
                Ok(())
            })?,
        )?;
    }
    for (name, n) in [("UnbindKey1", 1usize), ("UnbindKey2", 2), ("UnbindKey3", 3)] {
        let list = list.clone();
        impulses.set(name, lua.create_function(move |_, args: Variadic<Value>| {
            let v: Vec<_> = args.iter().skip(1).map(text).collect();
            if v.len() < n + 2 { return Ok(0) }
            let mut bindings = Bindings { list: std::mem::take(&mut *list.borrow_mut()) };
            let ok = bindings.native_binding(&v[0], &v[1..1+n], &v[1+n], true);
            *list.borrow_mut() = bindings.list;
            Ok(ok)
        })?)?;
    }
    {
        let list = list.clone();
        impulses.set("UnbindAll", lua.create_function(move |_, _: Variadic<Value>| {
            list.borrow_mut().clear();
            Ok(())
        })?)?;
    }
    let g = lua.globals();
    let imp = impulses.clone();
    g.set("GET_GLOBAL_OBJECT", lua.create_function(move |_, _: Value| Ok(imp.clone()))?)?;
    g.set("IMPULSES", impulses)?;
    lua.load(bytes).set_name("keybindings").exec()?;
    let out = list.borrow().clone();
    Ok(out)
}

/// Один и тот же набор клавиш без учёта порядка.
fn same_keys(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|k| b.iter().any(|x| x.eq_ignore_ascii_case(k)))
}

/// Режимы игры (`l_gameModeNames`).
pub const MODES: [&str; 4] = ["GS_GAME", "GS_CINEMATIC", "GS_MAINMENU", "GS_INITIALIZATION"];

/// Имена режима из раскладки не меняем: при сохранении они нужны оригинальной игре.
pub(crate) fn mode_index(mode: &str) -> Option<usize> {
    let mode = crate::meridian::input::base_mode(mode).unwrap_or(mode);
    MODES.iter().position(|m| *m == mode)
}

/// Импульсы и их номера (`l_impulseNames`): номер нужен окнам (`m_impulseToEvent`) и порядку событий.
pub const IMPULSE_IDS: [(&str, i32); 56] = [
    ("IM_MODE_GAME_MENU", 0),
    ("IM_FWD", 4),
    ("IM_BK", 5),
    ("IM_LEFT", 6),
    ("IM_RIGHT", 7),
    ("IM_GAME_MS_MOVE", 10),
    ("IM_GAME_MS_MOVE_ON_UI", 11),
    ("IM_GAME_ZOOM_CAMERA", 8),
    ("IM_GAME_DRAG_CAMERA", 9),
    ("IM_DEBUG_0", 12),
    ("IM_DEBUG_1", 13),
    ("IM_DEBUG_2", 14),
    ("IM_DEBUG_3", 15),
    ("IM_DEBUG_4", 16),
    ("IM_DEBUG_5", 17),
    ("IM_DEBUG_6", 18),
    ("IM_DEBUG_7", 19),
    ("IM_DEBUG_8", 20),
    ("IM_DEBUG_9", 21),
    ("IM_DEBUG_WIREFRAME", 22),
    ("IM_CAR_ACC", 23),
    ("IM_CAR_BREAK", 24),
    ("IM_CAR_HAND_BREAK", 25),
    ("IM_CAR_LEFT", 26),
    ("IM_CAR_RIGHT", 27),
    ("IM_CAR_HORN", 28),
    ("IM_CAR_TURNTOWHEELS", 29),
    ("IM_CAR_SWITCHCAMERA", 30),
    ("IM_CAR_LIGHTS", 31),
    ("IM_CAR_GET_OUT_OF_DIFFICULT_PLACE", 32),
    ("IM_CINEMATIC_SKIP", 40),
    ("IM_CINEMATIC_SKIP_MSG", 41),
    ("IM_UI_INVENTORY", 42),
    ("IM_UI_MENUBOOK", 43),
    ("IM_UI_QUESTLOG", 44),
    ("IM_UI_JOURNAL", 45),
    ("IM_UI_MAP", 46),
    ("IM_UI_VEHICLE_INFO", 47),
    ("IM_PAUSE", 51),
    ("IM_CAR_FIRE_0", 33),
    ("IM_CAR_FIRE_1", 34),
    ("IM_CAR_FIRE_2", 35),
    ("IM_CAR_FIRE_3", 36),
    ("IM_CAR_FIRE_4", 37),
    ("IM_CAR_FIRE_ALL", 38),
    ("IM_UI_TOGGLE_INTERFACE", 52),
    ("IM_QUICK_SAVE", 53),
    ("IM_QUICK_LOAD", 54),
    ("IM_RELOAD_WEAPON", 39),
    ("IM_UI_BAR", 48),
    ("IM_UI_ADDITIONAL_BUILDING", 49),
    ("IM_UI_PICKUP_ALL", 55),
    ("IM_UI_HELP", 50),
    // Номера 1, 2 и 3 — смены режима без имени (`OnChangeMode`); в раскладке их нет.
    ("", 1),
    ("", 2),
    ("", 3),
];

/// Номер импульса по имени (`GetImpulseIdByName`); пустое и чужое имя — нет.
pub fn impulse_id(name: &str) -> Option<i32> {
    (!name.is_empty()).then(|| IMPULSE_IDS.iter().find(|(n, _)| *n == name).map(|&(_, id)| id)).flatten()
}

/// Имя импульса по номеру (`GetImpulseNameById`).
pub fn impulse_name(id: i32) -> &'static str {
    IMPULSE_IDS.iter().find(|&&(_, i)| i == id).map_or("", |&(n, _)| n)
}

/// Кнопки мыши, движение, колесо и сведённые модификаторы — номера после клавиш DirectInput (`l_keyNames`).
pub const KEY_LBUTTON: i32 = 0x100;
pub const KEY_RBUTTON: i32 = 0x101;
pub const KEY_MBUTTON: i32 = 0x102;
pub const KEY_MOUSE_MOVE: i32 = 0x103;
pub const KEY_MWHEEL: i32 = 0x104;
pub const KEY_CONTROL: i32 = 0x105;
pub const KEY_ALT: i32 = 0x106;
pub const KEY_SHIFT: i32 = 0x107;
pub const KEY_MOUSE_MOVE_ON_UI: i32 = 0x108;

/// Клавиши оригинала (`l_keyNames`): номер DirectInput и имя `KEY_…`.
const KEY_NAMES: &[(i32, &str)] = &[
    (0x01, "KEY_ESCAPE"),
    (0x02, "KEY_1"),
    (0x03, "KEY_2"),
    (0x04, "KEY_3"),
    (0x05, "KEY_4"),
    (0x06, "KEY_5"),
    (0x07, "KEY_6"),
    (0x08, "KEY_7"),
    (0x09, "KEY_8"),
    (0x0A, "KEY_9"),
    (0x0B, "KEY_0"),
    (0x0C, "KEY_MINUS"),
    (0x0D, "KEY_EQUALS"),
    (0x0E, "KEY_BACKSPACE"),
    (0x0F, "KEY_TAB"),
    (0x10, "KEY_Q"),
    (0x11, "KEY_W"),
    (0x12, "KEY_E"),
    (0x13, "KEY_R"),
    (0x14, "KEY_T"),
    (0x15, "KEY_Y"),
    (0x16, "KEY_U"),
    (0x17, "KEY_I"),
    (0x18, "KEY_O"),
    (0x19, "KEY_P"),
    (0x1A, "KEY_LBRACKET"),
    (0x1B, "KEY_RBRACKET"),
    (0x1C, "KEY_RETURN"),
    (0x1D, "KEY_LCONTROL"),
    (0x1E, "KEY_A"),
    (0x1F, "KEY_S"),
    (0x20, "KEY_D"),
    (0x21, "KEY_F"),
    (0x22, "KEY_G"),
    (0x23, "KEY_H"),
    (0x24, "KEY_J"),
    (0x25, "KEY_K"),
    (0x26, "KEY_L"),
    (0x27, "KEY_SEMICOLON"),
    (0x28, "KEY_APOSTROPHE"),
    (0x29, "KEY_GRAVE"),
    (0x2A, "KEY_LSHIFT"),
    (0x2B, "KEY_BACKSLASH"),
    (0x2C, "KEY_Z"),
    (0x2D, "KEY_X"),
    (0x2E, "KEY_C"),
    (0x2F, "KEY_V"),
    (0x30, "KEY_B"),
    (0x31, "KEY_N"),
    (0x32, "KEY_M"),
    (0x33, "KEY_COMMA"),
    (0x34, "KEY_PERIOD"),
    (0x35, "KEY_SLASH"),
    (0x36, "KEY_RSHIFT"),
    (0x37, "KEY_NUMPADSTAR"),
    (0x38, "KEY_LALT"),
    (0x39, "KEY_SPACE"),
    (0x3A, "KEY_CAPSLOCK"),
    (0x3B, "KEY_F1"),
    (0x3C, "KEY_F2"),
    (0x3D, "KEY_F3"),
    (0x3E, "KEY_F4"),
    (0x3F, "KEY_F5"),
    (0x40, "KEY_F6"),
    (0x41, "KEY_F7"),
    (0x42, "KEY_F8"),
    (0x43, "KEY_F9"),
    (0x44, "KEY_F10"),
    (0x45, "KEY_NUMLOCK"),
    (0x46, "KEY_SCROLL"),
    (0x47, "KEY_NUMPAD7"),
    (0x48, "KEY_NUMPAD8"),
    (0x49, "KEY_NUMPAD9"),
    (0x4A, "KEY_NUMPADMINUS"),
    (0x4B, "KEY_NUMPAD4"),
    (0x4C, "KEY_NUMPAD5"),
    (0x4D, "KEY_NUMPAD6"),
    (0x4E, "KEY_NUMPADPLUS"),
    (0x4F, "KEY_NUMPAD1"),
    (0x50, "KEY_NUMPAD2"),
    (0x51, "KEY_NUMPAD3"),
    (0x52, "KEY_NUMPAD0"),
    (0x53, "KEY_NUMPADPERIOD"),
    (0x56, "KEY_OEM_102"),
    (0x57, "KEY_F11"),
    (0x58, "KEY_F12"),
    (0x64, "KEY_F13"),
    (0x65, "KEY_F14"),
    (0x66, "KEY_F15"),
    (0x70, "KEY_KANA"),
    (0x73, "KEY_ABNT_C1"),
    (0x79, "KEY_CONVERT"),
    (0x7B, "KEY_NOCONVERT"),
    (0x7D, "KEY_YEN"),
    (0x7E, "KEY_ABNT_C2"),
    (0x8D, "KEY_NUMPADEQUALS"),
    (0x90, "KEY_PREVTRACK"),
    (0x91, "KEY_AT"),
    (0x92, "KEY_COLON"),
    (0x93, "KEY_UNDERLINE"),
    (0x94, "KEY_KANJI"),
    (0x95, "KEY_STOP"),
    (0x96, "KEY_AX"),
    (0x97, "KEY_UNLABELED"),
    (0x99, "KEY_NEXTTRACK"),
    (0x9C, "KEY_NUMPADENTER"),
    (0x9D, "KEY_RCONTROL"),
    (0xA0, "KEY_MUTE"),
    (0xA1, "KEY_CALCULATOR"),
    (0xA2, "KEY_PLAYPAUSE"),
    (0xA4, "KEY_MEDIASTOP"),
    (0xAE, "KEY_VOLUMEDOWN"),
    (0xB0, "KEY_VOLUMEUP"),
    (0xB2, "KEY_WEBHOME"),
    (0xB3, "KEY_NUMPADCOMMA"),
    (0xB5, "KEY_NUMPADSLASH"),
    (0xB7, "KEY_SYSRQ"),
    (0xB8, "KEY_RALT"),
    (0xC5, "KEY_PAUSE"),
    (0xC7, "KEY_HOME"),
    (0xC8, "KEY_UPARROW"),
    (0xC9, "KEY_PGUP"),
    (0xCB, "KEY_LEFTARROW"),
    (0xCD, "KEY_RIGHTARROW"),
    (0xCF, "KEY_END"),
    (0xD0, "KEY_DOWNARROW"),
    (0xD1, "KEY_PGDN"),
    (0xD2, "KEY_INSERT"),
    (0xD3, "KEY_DELETE"),
    (0xDB, "KEY_LWIN"),
    (0xDC, "KEY_RWIN"),
    (0xDD, "KEY_APPS"),
    (0xDE, "KEY_POWER"),
    (0xDF, "KEY_SLEEP"),
    (0xE3, "KEY_WAKE"),
    (0xE5, "KEY_WEBSEARCH"),
    (0xE6, "KEY_WEBFAVORITES"),
    (0xE7, "KEY_WEBREFRESH"),
    (0xE8, "KEY_WEBSTOP"),
    (0xE9, "KEY_WEBFORWARD"),
    (0xEA, "KEY_WEBBACK"),
    (0xEB, "KEY_MYCOMPUTER"),
    (0xEC, "KEY_MAIL"),
    (0xED, "KEY_MEDIASELECT"),
    (KEY_LBUTTON, "KEY_LBUTTON"),
    (KEY_RBUTTON, "KEY_RBUTTON"),
    (KEY_MBUTTON, "KEY_MBUTTON"),
    (KEY_MOUSE_MOVE, "KEY_MOUSE_MOVE"),
    (KEY_MWHEEL, "KEY_MWHEEL"),
    (KEY_CONTROL, "KEY_CONTROL"),
    (KEY_ALT, "KEY_ALT"),
    (KEY_SHIFT, "KEY_SHIFT"),
    (KEY_MOUSE_MOVE_ON_UI, "KEY_MOUSE_MOVE_ON_UI"),
];

/// Номер клавиши по имени (`GetKeyIdByName`): имя — точно как в таблице оригинала.
pub fn key_id(name: &str) -> Option<i32> {
    KEY_NAMES.iter().find(|(_, n)| *n == name).map(|&(id, _)| id)
}

/// Имя клавиши по номеру (`GetKeyNameById`).
pub fn key_id_name(id: i32) -> Option<&'static str> {
    KEY_NAMES.iter().find(|&&(i, _)| i == id).map(|&(_, n)| n)
}

/// Клавиша winit — её номер DirectInput (раскладка оригинала — по положению клавиши, не по букве).
pub fn scan(code: KeyCode) -> Option<i32> {
    use KeyCode::*;
    Some(match code {
        Escape => 0x01,
        Digit1 => 0x02,
        Digit2 => 0x03,
        Digit3 => 0x04,
        Digit4 => 0x05,
        Digit5 => 0x06,
        Digit6 => 0x07,
        Digit7 => 0x08,
        Digit8 => 0x09,
        Digit9 => 0x0A,
        Digit0 => 0x0B,
        Minus => 0x0C,
        Equal => 0x0D,
        Backspace => 0x0E,
        Tab => 0x0F,
        KeyQ => 0x10,
        KeyW => 0x11,
        KeyE => 0x12,
        KeyR => 0x13,
        KeyT => 0x14,
        KeyY => 0x15,
        KeyU => 0x16,
        KeyI => 0x17,
        KeyO => 0x18,
        KeyP => 0x19,
        BracketLeft => 0x1A,
        BracketRight => 0x1B,
        Enter => 0x1C,
        ControlLeft => 0x1D,
        KeyA => 0x1E,
        KeyS => 0x1F,
        KeyD => 0x20,
        KeyF => 0x21,
        KeyG => 0x22,
        KeyH => 0x23,
        KeyJ => 0x24,
        KeyK => 0x25,
        KeyL => 0x26,
        Semicolon => 0x27,
        Quote => 0x28,
        Backquote => 0x29,
        ShiftLeft => 0x2A,
        Backslash => 0x2B,
        KeyZ => 0x2C,
        KeyX => 0x2D,
        KeyC => 0x2E,
        KeyV => 0x2F,
        KeyB => 0x30,
        KeyN => 0x31,
        KeyM => 0x32,
        Comma => 0x33,
        Period => 0x34,
        Slash => 0x35,
        ShiftRight => 0x36,
        NumpadMultiply => 0x37,
        AltLeft => 0x38,
        Space => 0x39,
        CapsLock => 0x3A,
        F1 => 0x3B,
        F2 => 0x3C,
        F3 => 0x3D,
        F4 => 0x3E,
        F5 => 0x3F,
        F6 => 0x40,
        F7 => 0x41,
        F8 => 0x42,
        F9 => 0x43,
        F10 => 0x44,
        NumLock => 0x45,
        ScrollLock => 0x46,
        Numpad7 => 0x47,
        Numpad8 => 0x48,
        Numpad9 => 0x49,
        NumpadSubtract => 0x4A,
        Numpad4 => 0x4B,
        Numpad5 => 0x4C,
        Numpad6 => 0x4D,
        NumpadAdd => 0x4E,
        Numpad1 => 0x4F,
        Numpad2 => 0x50,
        Numpad3 => 0x51,
        Numpad0 => 0x52,
        NumpadDecimal => 0x53,
        IntlBackslash => 0x56,
        F11 => 0x57,
        F12 => 0x58,
        F13 => 0x64,
        F14 => 0x65,
        F15 => 0x66,
        KanaMode => 0x70,
        IntlRo => 0x73,
        Convert => 0x79,
        NonConvert => 0x7B,
        IntlYen => 0x7D,
        NumpadEqual => 0x8D,
        MediaTrackPrevious => 0x90,
        MediaTrackNext => 0x99,
        NumpadEnter => 0x9C,
        ControlRight => 0x9D,
        AudioVolumeMute => 0xA0,
        LaunchApp2 => 0xA1,
        MediaPlayPause => 0xA2,
        MediaStop => 0xA4,
        AudioVolumeDown => 0xAE,
        AudioVolumeUp => 0xB0,
        BrowserHome => 0xB2,
        NumpadComma => 0xB3,
        NumpadDivide => 0xB5,
        PrintScreen => 0xB7,
        AltRight => 0xB8,
        Pause => 0xC5,
        Home => 0xC7,
        ArrowUp => 0xC8,
        PageUp => 0xC9,
        ArrowLeft => 0xCB,
        ArrowRight => 0xCD,
        End => 0xCF,
        ArrowDown => 0xD0,
        PageDown => 0xD1,
        Insert => 0xD2,
        Delete => 0xD3,
        SuperLeft => 0xDB,
        SuperRight => 0xDC,
        ContextMenu => 0xDD,
        Power => 0xDE,
        Sleep => 0xDF,
        WakeUp => 0xE3,
        BrowserSearch => 0xE5,
        BrowserFavorites => 0xE6,
        BrowserRefresh => 0xE7,
        BrowserStop => 0xE8,
        BrowserForward => 0xE9,
        BrowserBack => 0xEA,
        LaunchApp1 => 0xEB,
        LaunchMail => 0xEC,
        MediaSelect => 0xED,
        _ => return None,
    })
}

/// Клавиша winit — имя клавиши оригинала (`KEY_…`): так окно раскладки записывает нажатую клавишу.
pub fn key_name(code: KeyCode) -> Option<String> {
    scan(code).and_then(key_id_name).map(str::to_string)
}

/// Набор клавиш (`KeysSet`): упорядоченный, как `std::set<int>` оригинала.
type KeysSet = BTreeSet<i32>;

/// Привязки одного режима (`KeyBindStation`): импульс и его наборы в порядке привязки.
#[derive(Default, Clone)]
struct Station {
    binds: Vec<(i32, Vec<KeysSet>)>,
    longest: usize,
}

impl Station {
    /// `BindKeyToImpulse`: набор принадлежит одному импульсу — у прежнего он отнимается; повтор у того же
    /// импульса дописывается ещё раз, как у оригинала.
    fn bind(&mut self, ks: KeysSet, imp: i32) {
        if let Some(old) = self.binds.iter_mut().find(|(i, sets)| *i != imp && sets.contains(&ks)) {
            if let Some(p) = old.1.iter().position(|s| *s == ks) {
                old.1.remove(p);
            }
        }
        self.longest = self.longest.max(ks.len());
        match self.binds.iter_mut().find(|(i, _)| *i == imp) {
            Some((_, sets)) => sets.push(ks),
            None => self.binds.push((imp, vec![ks])),
        }
    }

    /// `GetBindByKey`: импульс с этим набором и сам набор.
    fn by_keys(&self, ks: &KeysSet) -> Option<(i32, KeysSet)> {
        self.binds.iter().find_map(|(imp, sets)| sets.iter().find(|s| *s == ks).map(|s| (*imp, s.clone())))
    }

    /// `FindImpulseBySet_r`: привязка клавиши `key` с наибольшим числом клавиш из `ks`.
    fn find_r(&self, ks: &KeysSet, key: i32) -> Option<(i32, KeysSet)> {
        if ks.len() <= self.longest {
            if ks.len() <= 1 {
                let mut with = ks.clone();
                with.insert(key);
                return self.by_keys(&with).or_else(|| self.by_keys(&KeysSet::from([key])));
            }
            // Того же размера: одна из клавиш заменяется на `key`.
            for &k in ks {
                let mut swapped = ks.clone();
                swapped.remove(&k);
                swapped.insert(key);
                if let Some(b) = self.by_keys(&swapped) {
                    return Some(b);
                }
            }
        }
        // На клавишу меньше.
        for &k in ks {
            let mut less = ks.clone();
            less.remove(&k);
            if let Some(b) = self.find_r(&less, key) {
                return Some(b);
            }
        }
        None
    }

    /// `FindImpulseByLongestSetPossible`: без клавиши поиска (`None`) пробуется каждая клавиша набора, от
    /// старшей.
    fn longest_set(&self, from: &KeysSet, key: Option<i32>) -> Option<(i32, KeysSet)> {
        match key {
            Some(k) => {
                let mut rest = from.clone();
                rest.remove(&k);
                self.find_r(&rest, k)
            }
            None => from.iter().rev().find_map(|&k| {
                let mut rest = from.clone();
                rest.remove(&k);
                self.find_r(&rest, k)
            }),
        }
    }
}

/// Смена состояния импульса (`AuxImpulseInfo`): номер, нажат ли, режим, колесо (щелчки, `UnpackWheel`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImpulseEvent {
    pub id: i32,
    pub state: bool,
    pub mode: usize,
    pub wheel: f32,
}

impl ImpulseEvent {
    pub fn name(&self) -> &'static str {
        impulse_name(self.id)
    }
}

/// Ход импульсов (`GameImpulse`).
#[derive(Default)]
pub struct Impulses {
    stations: HashMap<usize, Station>,
    states: HashMap<i32, bool>,
    reset_after_read: HashMap<i32, bool>,
    cur_keys: KeysSet,
    /// `FilterShifts`: левый, правый, сведённый — у Shift, Alt и Control.
    mods: [[bool; 3]; 3],
    /// Смены состояния по порядку — их разбирают окна и игра (`HandleImpulse`).
    pub events: Vec<ImpulseEvent>,
}

impl Impulses {
    /// Привязки раскладки по режимам (`HandleBinding`: неизвестные режим, клавиши и импульс пропускаются).
    pub fn new(bindings: &Bindings) -> Self {
        let mut out = Impulses::default();
        out.rebind(bindings);
        out
    }

    /// Раскладка сменилась (`UnbindAll` и привязки заново); состояния и нажатые клавиши остаются.
    pub fn rebind(&mut self, bindings: &Bindings) {
        self.stations.clear();
        for b in &bindings.list {
            let Some(mode) = mode_index(&b.mode) else { continue };
            let ks: KeysSet = b.keys.iter().filter_map(|k| key_id(k)).collect();
            let Some(imp) = impulse_id(&b.impulse) else { continue };
            if ks.is_empty() {
                continue;
            }
            self.stations.entry(mode).or_default().bind(ks, imp);
        }
        for &(_, id) in &IMPULSE_IDS {
            self.states.entry(id).or_insert(false);
        }
    }

    /// `SetImpulseState`: смена — событием.
    fn set(&mut self, id: i32, state: bool, mode: usize, wheel: f32) {
        let Some(s) = self.states.get_mut(&id) else { return };
        if *s == state {
            return;
        }
        *s = state;
        self.events.push(ImpulseEvent { id, state, mode, wheel });
    }

    /// `SetImpulsesStateBySet`: импульсам подмножеств набора — состояние, длинные наборы первыми.
    fn set_by_set(&mut self, mut set: KeysSet, state: bool, mode: usize) {
        while !set.is_empty() {
            let Some((imp, keys)) = self.stations.get(&mode).and_then(|s| s.longest_set(&set, None)) else { break };
            self.set(imp, state, mode, 0.0);
            for k in &keys {
                set.remove(k);
            }
        }
    }

    /// `FilterShifts`: левая и правая клавиши модификатора — один `KEY_SHIFT`, `KEY_ALT`, `KEY_CONTROL`;
    /// `false` — сведённое состояние не сменилось.
    fn filter_shifts(&mut self, key: &mut i32, state: &mut bool) -> bool {
        for (i, (l, r, v)) in [(0x2A, 0x36, KEY_SHIFT), (0x38, 0xB8, KEY_ALT), (0x1D, 0x9D, KEY_CONTROL)].into_iter().enumerate() {
            if *key != l && *key != r {
                continue;
            }
            let m = &mut self.mods[i];
            m[if *key == l { 0 } else { 1 }] = *state;
            let down = m[0] || m[1];
            if down == m[2] {
                return false;
            }
            m[2] = down;
            *key = v;
            *state = down;
        }
        true
    }

    /// Клавиша или кнопка (`HandleKeyboardMouseEvent`) в режиме `mode` (номер в `MODES`). Движение мыши и
    /// колесо (`only_down`) нажимаются и тут же отпускаются; `wheel` — щелчки колеса.
    pub fn key(&mut self, key: i32, down: bool, mode: usize, wheel: f32) {
        let only_down = matches!(key, KEY_MOUSE_MOVE | KEY_MWHEEL | KEY_MOUSE_MOVE_ON_UI);
        let (mut key, mut state) = (key, down || only_down);
        if !self.filter_shifts(&mut key, &mut state) {
            return;
        }
        if state && !self.cur_keys.contains(&key) {
            self.cur_keys.insert(key);
            if let Some((imp, set)) = self.stations.get(&mode).and_then(|s| s.longest_set(&self.cur_keys, Some(key))) {
                // Короткие наборы, вошедшие в длинный, отпускаются: Alt+1 не стреляет группой 1.
                let mut rest = set.clone();
                rest.remove(&key);
                self.set_by_set(rest, false, mode);
                self.set(imp, true, mode, wheel);
            }
            if only_down {
                state = false;
            }
        }
        if !state && self.cur_keys.contains(&key) {
            if let Some((imp, set)) = self.stations.get(&mode).and_then(|s| s.longest_set(&self.cur_keys, Some(key))) {
                self.set(imp, false, mode, wheel);
                let mut rest = set.clone();
                rest.remove(&key);
                self.set_by_set(rest, true, mode);
            }
            self.cur_keys.remove(&key);
        }
    }

    /// Клавиша winit (`EV_KEY_DOWN`, `EV_KEY_UP`).
    pub fn keyboard(&mut self, code: KeyCode, down: bool, mode: usize) {
        if let Some(k) = scan(code) {
            self.key(k, down, mode, 0.0);
        }
    }

    /// `GetImpulseState`: разовый импульс (`RaiseOneTimeImpulse`) после чтения отпускается.
    pub fn state(&mut self, name: &str) -> bool {
        let Some(id) = impulse_id(name) else { return false };
        let s = self.states.get(&id).copied().unwrap_or(false);
        if std::mem::take(self.reset_after_read.entry(id).or_insert(false)) && s {
            self.set(id, false, 0, 0.0);
        }
        s
    }

    /// Состояние без последствий чтения.
    pub fn peek(&self, name: &str) -> bool {
        impulse_id(name).and_then(|id| self.states.get(&id)).copied().unwrap_or(false)
    }

    /// `ResetImpulseWithoutNotification`.
    pub fn reset(&mut self, name: &str) {
        if let Some(s) = impulse_id(name).and_then(|id| self.states.get_mut(&id)) {
            *s = false;
        }
    }

    pub fn unbind_reset(&mut self, name: &str) {
        self.reset(name);
        if let Some(id) = impulse_id(name) { self.reset_after_read.insert(id, false); }
    }

    /// `GetImpulseStateAndReset`: прочесть и отпустить с событием.
    pub fn state_and_reset(&mut self, name: &str) -> bool {
        let s = self.state(name);
        if let Some(id) = impulse_id(name) {
            self.set(id, false, 0, 0.0);
        }
        s
    }

    /// `RaiseOneTimeImpulse`: нажать до следующего чтения (`--press` прогона).
    pub fn raise_once(&mut self, name: &str, mode: usize) {
        let Some(id) = impulse_id(name) else { return };
        self.set(id, true, mode, 0.0);
        self.reset_after_read.insert(id, true);
    }

    /// `ResetAllImpulses`: всё отпускается молча; с `clear_keys` забываются и зажатые клавиши (модальное
    /// окно, потеря фокуса).
    pub fn reset_all(&mut self, clear_keys: bool) {
        for s in self.states.values_mut() {
            *s = false;
        }
        for r in self.reset_after_read.values_mut() {
            *r = false;
        }
        if clear_keys {
            self.cur_keys.clear();
            self.mods = [[false; 3]; 3];
        }
    }

    /// Разобрать накопленные смены.
    pub fn take_events(&mut self) -> Vec<ImpulseEvent> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Game {
        Game::open(crate::test_snapshot()).expect("игра")
    }

    #[test]
    fn meridian_control_states() {
        // Имена режимов и импульсов — из defaultkeybindings.lua М113.
        let mut b = Bindings { list: run(br#"
            IMPULSES = GET_GLOBAL_OBJECT "IMPULSES"
            IMPULSES:UnbindAll()
            IMPULSES:BindKey1("CS_VEHICLE", "KEY_W", "IM_CAR_ACC")
            IMPULSES:BindKey1("CS_VEHICLE", "KEY_D", "IM_CAR_RIGHT")
            IMPULSES:BindKey1("CS_VEHICLE", "KEY_LBUTTON", "IM_CAR_FIRE_0")
            IMPULSES:BindKey1("CS_VEHICLE", "KEY_I", "IM_UI_INVENTORY")
            IMPULSES:BindKey1("CS_VEHICLE", "KEY_ESCAPE", "IM_MODE_GAME_MENU")
            IMPULSES:BindKey1("CS_VEHICLE", "KEY_MWHEEL", "IM_GAME_ZOOM_CAMERA")
            IMPULSES:BindKey1("CS_DOT", "KEY_SPACE", "IM_CAR_FIRE_ALL")
            IMPULSES:BindKey1("CS_TEAM_JOINING", "KEY_TAB", "IM_UI_MENUBOOK")
            IMPULSES:BindKey1("CS_CINEMATIC", "KEY_ESCAPE", "IM_CINEMATIC_SKIP")
            IMPULSES:BindKey1("CS_CINEMATIC", "KEY_SPACE", "IM_CINEMATIC_SKIP_MSG")
            IMPULSES:BindKey1("CS_MAINMENU", "KEY_ESCAPE", "IM_MODE_GAME_MENU")
        "#).unwrap() };
        let mut imp = Impulses::new(&b);
        imp.keyboard(KeyCode::KeyW, true, 0);
        imp.keyboard(KeyCode::KeyD, true, 0);
        assert!(imp.peek("IM_CAR_ACC") && imp.peek("IM_CAR_RIGHT"));
        imp.keyboard(KeyCode::KeyW, false, 0);
        assert!(!imp.peek("IM_CAR_ACC") && imp.peek("IM_CAR_RIGHT"));
        imp.key(KEY_LBUTTON, true, 0, 0.0);
        assert!(imp.peek("IM_CAR_FIRE_0"));
        imp.key(KEY_MWHEEL, true, 0, 1.0);
        assert!(imp.take_events().iter().any(|e| e.name() == "IM_GAME_ZOOM_CAMERA"));
        imp.keyboard(KeyCode::KeyI, true, 0);
        assert!(imp.peek("IM_UI_INVENTORY"));
        imp.keyboard(KeyCode::Space, true, 0);
        imp.keyboard(KeyCode::Tab, true, 0);
        assert!(!imp.peek("IM_CAR_FIRE_ALL") && !imp.peek("IM_UI_MENUBOOK"));
        imp.reset_all(true);
        imp.keyboard(KeyCode::Escape, true, 1);
        assert!(imp.peek("IM_CINEMATIC_SKIP") && !imp.peek("IM_MODE_GAME_MENU"));
        imp.reset_all(true);
        imp.keyboard(KeyCode::Escape, true, 2);
        assert!(imp.peek("IM_MODE_GAME_MENU") && !imp.peek("IM_CINEMATIC_SKIP"));

        let old = ["KEY_I".to_string()];
        let new = ["KEY_E".to_string()];
        assert_eq!(b.keys_for("IM_UI_INVENTORY"), vec![old.to_vec()]);
        assert_eq!(b.impulse_for(&old), Some("IM_UI_INVENTORY"));
        b.unbind("IM_UI_INVENTORY", &old);
        b.bind("IM_UI_INVENTORY", &new);
        assert_eq!(b.native_binding("CS_VEHICLE", &["KEY_F".into()], "IM_CAR_HORN", false), 1);
        let saved = b.to_lua();
        assert!(saved.contains("\"CS_VEHICLE\",\"KEY_E\",\"IM_UI_INVENTORY\""));
        assert!(saved.contains("\"CS_DOT\"") && saved.contains("\"CS_TEAM_JOINING\""));
        assert!(!saved.contains("GS_GAME"));
        let b = Bindings { list: run(saved.as_bytes()).unwrap() };
        assert_eq!(b.keys_for("IM_UI_INVENTORY"), vec![new.to_vec()]);
        imp.reset_all(true);
        imp.rebind(&b);
        imp.keyboard(KeyCode::KeyI, true, 0);
        assert!(!imp.peek("IM_UI_INVENTORY"));
        imp.keyboard(KeyCode::KeyE, true, 0);
        assert!(imp.peek("IM_UI_INVENTORY"));
        imp.keyboard(KeyCode::KeyF, true, 0);
        assert!(imp.peek("IM_CAR_HORN"));
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn profile_bindings() {
        let b = Bindings::load(&game());
        assert!(b.keys_for("IM_UI_INVENTORY").iter().any(|k| k == &["KEY_I".to_string()]));
        let mut imp = Impulses::new(&b);
        imp.keyboard(KeyCode::KeyD, true, 0);
        assert!(imp.peek("IM_CAR_RIGHT") && !imp.peek("IM_CAR_LEFT"));
        imp.keyboard(KeyCode::KeyD, false, 0);
        assert!(!imp.peek("IM_CAR_RIGHT"));
    }

    /// Перепривязка и запись: скрипт `to_lua` читается обратно в тот же список.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn rebind_roundtrip() {
        let mut b = Bindings::defaults(&game());
        let w = vec!["KEY_W".to_string()];
        assert_eq!(b.impulse_for(&w), Some("IM_CAR_ACC"));
        b.unbind("IM_CAR_ACC", &w);
        b.bind("IM_CAR_ACC", &["KEY_T".to_string()]);
        assert_eq!(b.impulse_for(&w), None);
        let back = run(b.to_lua().as_bytes()).expect("скрипт раскладки");
        assert_eq!(back.len(), b.list.len());
        assert!(back.iter().any(|x| x.impulse == "IM_CAR_ACC" && x.keys == ["KEY_T"]));
        assert_eq!(key_name(KeyCode::KeyT).as_deref(), Some("KEY_T"));
        // Клавиши, которых не было в прежней таблице: знаки, цифровая клавиатура.
        assert_eq!(key_name(KeyCode::Semicolon).as_deref(), Some("KEY_SEMICOLON"));
        assert_eq!(key_name(KeyCode::NumpadAdd).as_deref(), Some("KEY_NUMPADPLUS"));
    }

    /// Наборы с модификатором: Alt+1 — `IM_DEBUG_1`, а не огонь группы 4 (`KEY_1`), и при отпускании Alt
    /// зажатая 1 снова стреляет; правый Alt — тот же `KEY_ALT`.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn chords_and_modifiers() {
        let mut imp = Impulses::new(&Bindings::defaults(&game()));
        imp.keyboard(KeyCode::Digit1, true, 0);
        assert!(imp.peek("IM_CAR_FIRE_3"));
        imp.keyboard(KeyCode::AltRight, true, 0);
        assert!(imp.peek("IM_DEBUG_1") && !imp.peek("IM_CAR_FIRE_3"));
        imp.keyboard(KeyCode::AltRight, false, 0);
        assert!(!imp.peek("IM_DEBUG_1") && imp.peek("IM_CAR_FIRE_3"));
        // Колесо — разовое: событие нажатия и тут же отпускания.
        imp.take_events();
        imp.key(KEY_MWHEEL, true, 0, 2.0);
        let ev = imp.take_events();
        assert_eq!(ev.len(), 2);
        assert!(ev[0].state && ev[0].name() == "IM_GAME_ZOOM_CAMERA" && ev[0].wheel == 2.0 && !ev[1].state);
        // Свой набор на знак и кнопку мыши.
        let mut b = Bindings::defaults(&game());
        b.bind("IM_CAR_LIGHTS", &["KEY_SEMICOLON".to_string()]);
        b.bind("IM_CAR_HORN", &["KEY_RBUTTON".to_string(), "KEY_SHIFT".to_string()]);
        imp.rebind(&b);
        imp.keyboard(KeyCode::Semicolon, true, 0);
        assert!(imp.peek("IM_CAR_LIGHTS"));
        imp.keyboard(KeyCode::ShiftLeft, true, 0);
        imp.key(KEY_RBUTTON, true, 0, 0.0);
        assert!(imp.peek("IM_CAR_HORN") && !imp.peek("IM_CAR_FIRE_1"));
    }

    /// Зажатые педаль и руль не мешают нажатию и отпусканию ручника (issue #47).
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn handbrake_with_movement_keys() {
        let bindings = Bindings::defaults(&game());
        for pedal in ["IM_CAR_ACC", "IM_CAR_BREAK"] {
            for steer in ["IM_CAR_LEFT", "IM_CAR_RIGHT"] {
                let keys = |name| bindings.keys_for(name)[0].iter().map(|k| key_id(k).unwrap()).collect::<Vec<_>>();
                let mut imp = Impulses::new(&bindings);
                for name in [pedal, steer, "IM_CAR_HAND_BREAK"] {
                    for key in keys(name) {
                        imp.key(key, true, 0, 0.0);
                    }
                }
                assert!(imp.peek(pedal) && imp.peek(steer) && imp.peek("IM_CAR_HAND_BREAK"));
                for key in keys("IM_CAR_HAND_BREAK") {
                    imp.key(key, false, 0, 0.0);
                }
                assert!(imp.peek(pedal) && imp.peek(steer) && !imp.peek("IM_CAR_HAND_BREAK"));
            }
        }
    }
}
