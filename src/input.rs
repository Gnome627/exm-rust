//! Раскладка клавиш (`GameImpulse`, `TruxxImpulse` оригинала): клавиши привязываются к импульсам
//! скриптом профиля игрока `data/profiles/<профиль>/keybindings.lua` (профиль и папка — из
//! `config.cfg`: `profile`, `pathToProfiles`), а без него — `data/scripts/defaultkeybindings.lua`.
//! Скрипт зовёт `IMPULSES:BindKey1(режим, клавиша, импульс)` и `BindKey2(режим, клавиша,
//! клавиша-модификатор, импульс)`; здесь он исполняется в отдельном Lua, который только
//! записывает привязки.

use crate::game::Game;
use mlua::{Lua, Value, Variadic};
use winit::keyboard::KeyCode;

/// Привязка: режим игры (`GS_GAME`…), клавиши (последняя — модификатор у `BindKey2`), импульс.
#[derive(Clone, Debug)]
pub struct Binding {
    pub mode: String,
    pub keys: Vec<String>,
    pub impulse: String,
}

#[derive(Default)]
pub struct Bindings {
    pub list: Vec<Binding>,
}

impl Bindings {
    pub fn load(game: &Game) -> Self {
        // Раскладка выбранного профиля: записанная окном настроек (`BindKeysWnd::ApplyBindings` →
        // `SaveToProfile`) лежит у движка (`exm_profile/profiles/<профиль>/keybindings.lua`, в `data` он не
        // пишет), иначе — профиля игры, иначе — по умолчанию.
        Self::load_for(game, &game.root, crate::settings::current_profile(game).as_deref())
    }

    /// Раскладка профиля `profile` со своими файлами в папке записи `root`.
    pub fn load_for(game: &Game, root: &std::path::Path, profile: Option<&str>) -> Self {
        let mut files = Vec::new();
        if let Some(profile) = profile {
            files.push(crate::settings::bindings_file(root, profile));
            files.push(crate::settings::data_bindings_file(game, profile));
        }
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
        self.list.iter().find(|b| b.mode == "GS_GAME" && same_keys(&b.keys, keys)).map(|b| b.impulse.as_str())
    }

    /// `BindKey3`: привязать набор к импульсу в `GS_GAME`.
    pub fn bind(&mut self, impulse: &str, keys: &[String]) {
        if !keys.is_empty() {
            self.list.push(Binding { mode: "GS_GAME".into(), keys: keys.to_vec(), impulse: impulse.into() });
        }
    }

    /// `UnbindKey3`: отвязать набор от импульса в `GS_GAME`.
    pub fn unbind(&mut self, impulse: &str, keys: &[String]) {
        self.list.retain(|b| !(b.mode == "GS_GAME" && b.impulse == impulse && same_keys(&b.keys, keys)));
    }

    /// Текст скрипта раскладки (`SaveToProfile`): по строке `IMPULSES:BindKey<n>` на привязку.
    pub fn to_lua(&self) -> String {
        let mut out = String::from("-- Раскладка клавиш, записанная движком exm (настройки, вкладка «Управление»).\nIMPULSES:UnbindAll()\n");
        for b in &self.list {
            let keys: Vec<String> = b.keys.iter().map(|k| format!("\"{k}\"")).collect();
            out += &format!("IMPULSES:BindKey{}(\"{}\",{},\"{}\")\n", b.keys.len(), b.mode, keys.join(","), b.impulse);
        }
        out
    }

    /// Записать раскладку профиля в его папку у движка.
    pub fn save(&self, root: &std::path::Path, profile: &str) -> std::io::Result<()> {
        let file = crate::settings::bindings_file(root, profile);
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(file, self.to_lua())
    }

    /// Импульсы режима `GS_GAME`, которые даёт нажатая клавиша без модификатора.
    pub fn impulses(&self, key: KeyCode) -> impl Iterator<Item = &str> {
        self.impulses_in("GS_GAME", key)
    }

    /// Импульсы режима `mode` (`GS_GAME`, `GS_CINEMATIC`…) от клавиши без модификатора.
    pub fn impulses_in<'a>(&'a self, mode: &'a str, key: KeyCode) -> impl Iterator<Item = &'a str> {
        self.list.iter().filter(move |b| b.mode == mode && b.keys.len() == 1 && key_code(&b.keys[0]) == Some(key)).map(|b| b.impulse.as_str())
    }

    /// Нажат ли импульс с учётом кнопок мыши (`KEY_LBUTTON`, `KEY_RBUTTON`, `KEY_MBUTTON`): держится весь
    /// набор хоть одной его привязки.
    pub fn held_with(&self, impulse: &str, keys: &std::collections::HashSet<KeyCode>, buttons: [bool; 3]) -> bool {
        let down = |k: &str| match k {
            "KEY_LBUTTON" => buttons[0],
            "KEY_RBUTTON" => buttons[1],
            "KEY_MBUTTON" => buttons[2],
            _ => key_code(k).is_some_and(|c| keys.contains(&c)),
        };
        self.list.iter().any(|b| b.mode == "GS_GAME" && b.impulse == impulse && !b.keys.is_empty() && b.keys.iter().all(|k| down(k)))
    }

    /// Нажат ли импульс (`GetImpulseState`): держится хоть одна его клавиша.
    pub fn held(&self, impulse: &str, keys: &std::collections::HashSet<KeyCode>) -> bool {
        self.list.iter().any(|b| b.mode == "GS_GAME" && b.impulse == impulse && !b.keys.is_empty() && b.keys.iter().all(|k| key_code(k).is_some_and(|c| keys.contains(&c))))
    }

    /// Клавиши импульса в режиме `GS_GAME` по наборам (`GetKeysForImpulse(id, 0)`): имена `KEY_…`.
    pub fn keys_for(&self, impulse: &str) -> Vec<Vec<String>> {
        self.list.iter().filter(|b| b.mode == "GS_GAME" && b.impulse == impulse).map(|b| b.keys.clone()).collect()
    }
}

/// Исполнить скрипт раскладки и собрать привязки.
fn run(bytes: &[u8]) -> mlua::Result<Vec<Binding>> {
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

/// Клавиша winit — имя клавиши оригинала (`KEY_…`), первое из подходящих.
pub fn key_name(code: KeyCode) -> Option<String> {
    const NAMES: &[&str] = &[
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "F1", "F2", "F3",
        "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "UPARROW", "DOWNARROW", "LEFTARROW", "RIGHTARROW", "SPACE", "ESCAPE", "TAB", "BACKSPACE", "RETURN", "LCONTROL", "RCONTROL", "LALT", "RALT", "LSHIFT",
        "RSHIFT", "INSERT", "DELETE", "HOME", "END", "PGUP", "PGDN", "MINUS", "EQUALS", "NUMPAD0", "NUMPAD1", "NUMPAD2", "NUMPAD3", "NUMPAD4", "NUMPAD5", "NUMPAD6", "NUMPAD7", "NUMPAD8", "NUMPAD9",
    ];
    NAMES.iter().map(|n| format!("KEY_{n}")).find(|n| key_code(n) == Some(code))
}

/// Имя клавиши оригинала (`KEY_…`) — клавиша winit. Кнопки мыши и колесо — не клавиатура.
pub fn key_code(name: &str) -> Option<KeyCode> {
    let n = name.strip_prefix("KEY_")?;
    Some(match n {
        "A" => KeyCode::KeyA,
        "B" => KeyCode::KeyB,
        "C" => KeyCode::KeyC,
        "D" => KeyCode::KeyD,
        "E" => KeyCode::KeyE,
        "F" => KeyCode::KeyF,
        "G" => KeyCode::KeyG,
        "H" => KeyCode::KeyH,
        "I" => KeyCode::KeyI,
        "J" => KeyCode::KeyJ,
        "K" => KeyCode::KeyK,
        "L" => KeyCode::KeyL,
        "M" => KeyCode::KeyM,
        "N" => KeyCode::KeyN,
        "O" => KeyCode::KeyO,
        "P" => KeyCode::KeyP,
        "Q" => KeyCode::KeyQ,
        "R" => KeyCode::KeyR,
        "S" => KeyCode::KeyS,
        "T" => KeyCode::KeyT,
        "U" => KeyCode::KeyU,
        "V" => KeyCode::KeyV,
        "W" => KeyCode::KeyW,
        "X" => KeyCode::KeyX,
        "Y" => KeyCode::KeyY,
        "Z" => KeyCode::KeyZ,
        "0" => KeyCode::Digit0,
        "1" => KeyCode::Digit1,
        "2" => KeyCode::Digit2,
        "3" => KeyCode::Digit3,
        "4" => KeyCode::Digit4,
        "5" => KeyCode::Digit5,
        "6" => KeyCode::Digit6,
        "7" => KeyCode::Digit7,
        "8" => KeyCode::Digit8,
        "9" => KeyCode::Digit9,
        "F1" => KeyCode::F1,
        "F2" => KeyCode::F2,
        "F3" => KeyCode::F3,
        "F4" => KeyCode::F4,
        "F5" => KeyCode::F5,
        "F6" => KeyCode::F6,
        "F7" => KeyCode::F7,
        "F8" => KeyCode::F8,
        "F9" => KeyCode::F9,
        "F10" => KeyCode::F10,
        "F11" => KeyCode::F11,
        "F12" => KeyCode::F12,
        "UPARROW" => KeyCode::ArrowUp,
        "DOWNARROW" => KeyCode::ArrowDown,
        "LEFTARROW" => KeyCode::ArrowLeft,
        "RIGHTARROW" => KeyCode::ArrowRight,
        "SPACE" => KeyCode::Space,
        "ESCAPE" => KeyCode::Escape,
        "TAB" => KeyCode::Tab,
        "BACKSPACE" => KeyCode::Backspace,
        "RETURN" => KeyCode::Enter,
        "ENTER" => KeyCode::Enter,
        "CONTROL" => KeyCode::ControlLeft,
        "LCONTROL" => KeyCode::ControlLeft,
        "RCONTROL" => KeyCode::ControlRight,
        "ALT" => KeyCode::AltLeft,
        "LALT" => KeyCode::AltLeft,
        "RALT" => KeyCode::AltRight,
        "SHIFT" => KeyCode::ShiftLeft,
        "LSHIFT" => KeyCode::ShiftLeft,
        "RSHIFT" => KeyCode::ShiftRight,
        "INSERT" => KeyCode::Insert,
        "DELETE" => KeyCode::Delete,
        "HOME" => KeyCode::Home,
        "END" => KeyCode::End,
        "PGUP" => KeyCode::PageUp,
        "PGDN" => KeyCode::PageDown,
        "PRIOR" => KeyCode::PageUp,
        "NEXT" => KeyCode::PageDown,
        "MINUS" => KeyCode::Minus,
        "EQUALS" => KeyCode::Equal,
        "NUMPAD0" => KeyCode::Numpad0,
        "NUMPAD1" => KeyCode::Numpad1,
        "NUMPAD2" => KeyCode::Numpad2,
        "NUMPAD3" => KeyCode::Numpad3,
        "NUMPAD4" => KeyCode::Numpad4,
        "NUMPAD5" => KeyCode::Numpad5,
        "NUMPAD6" => KeyCode::Numpad6,
        "NUMPAD7" => KeyCode::Numpad7,
        "NUMPAD8" => KeyCode::Numpad8,
        "NUMPAD9" => KeyCode::Numpad9,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_bindings() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let b = Bindings::load(&game);
        assert!(b.keys_for("IM_UI_INVENTORY").iter().any(|k| k == &["KEY_I".to_string()]));
        assert!(b.impulses(KeyCode::KeyW).any(|i| i == "IM_CAR_ACC"));
        let held: std::collections::HashSet<KeyCode> = [KeyCode::KeyD].into_iter().collect();
        assert!(b.held("IM_CAR_RIGHT", &held) && !b.held("IM_CAR_LEFT", &held));
    }

    /// Перепривязка и запись: скрипт `to_lua` читается обратно в тот же список.
    #[test]
    fn rebind_roundtrip() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let mut b = Bindings::defaults(&game);
        let w = vec!["KEY_W".to_string()];
        assert_eq!(b.impulse_for(&w), Some("IM_CAR_ACC"));
        b.unbind("IM_CAR_ACC", &w);
        b.bind("IM_CAR_ACC", &["KEY_T".to_string()]);
        assert_eq!(b.impulse_for(&w), None);
        let back = run(b.to_lua().as_bytes()).expect("скрипт раскладки");
        assert_eq!(back.len(), b.list.len());
        assert!(back.iter().any(|x| x.impulse == "IM_CAR_ACC" && x.keys == ["KEY_T"]));
        assert_eq!(key_name(KeyCode::KeyT).as_deref(), Some("KEY_T"));
    }
}
