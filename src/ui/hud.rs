//! Интерфейс езды (окна `TruxxUIManager` на карте): главная панель, радар, спидометр, здоровье и
//! топливо, оружие, прицел, сведения о цели, сообщения, таймер. Окна и их файлы — из
//! `uiwindows.xml` (путь `pathToUiWindows` в `config.cfg`), по `id`.

use super::{Rect, Sprite, Ui};
use crate::formats::xml;
use crate::game::Game;
use std::collections::HashMap;

/// Окна экрана езды: `id` из `uiwindows.xml` и видно ли окно сразу.
const WINDOWS: [(&str, bool); 10] = [
    ("IW_WND_MAIN_GAME_INTERFACE", true),
    ("IW_WND_RADAR", true),
    ("IW_WND_SPEEDOMETER", true),
    ("IW_WND_DAMAGEINFO", true),
    ("IW_WND_WEAPON_INFO_LIST", true),
    ("IW_WND_CURSOR_MAIN", true),
    ("IW_WND_TARGET_INFO_IN_MAIN_INTERFACE", false),
    ("IW_WND_FADING_MSG_LIST", true),
    ("IW_WND_IMPORTANT_FADING_MSG_LIST", true),
    ("IW_WND_COUNTER", false),
];

pub struct Hud {
    pub ui: Ui,
    /// Окна по `id` из `uiwindows.xml`.
    pub windows: HashMap<String, usize>,
}

impl Hud {
    pub fn new(game: &Game) -> Self {
        let mut ui = Ui::new(game, 1920.0, 1080.0);
        let list = game.config_str("pathToUiWindows").map(str::to_string).unwrap_or_else(|| "data\\if\\dialogs_16_9\\uiwindows.xml".into());
        let mut files: HashMap<String, String> = HashMap::new();
        match super::game_path(game, &list).map(|p| xml::load(&p)) {
            Some(Ok(doc)) => {
                for item in doc.children_named("Item") {
                    if let (Some(id), Some(file)) = (item.attr("id"), item.attr("file")) {
                        files.insert(id.to_string(), file.to_string());
                    }
                }
            }
            _ => println!("интерфейс: не прочитан {list}"),
        }
        let mut windows = HashMap::new();
        for (id, visible) in WINDOWS {
            let Some(file) = files.get(id) else {
                println!("интерфейс: в {list} нет {id}");
                continue;
            };
            if let Some(w) = ui.load(game, file, ui.root) {
                ui.show(w, visible);
                windows.insert(id.to_string(), w);
            }
        }
        Hud { ui, windows }
    }

    /// Обновить окна по состоянию игры (кадр интерфейса).
    pub fn update(&mut self, _drive: &crate::drive::Drive, _game: &Game) {}

    /// Спрайты кадра.
    pub fn sprites(&self) -> Vec<Sprite> {
        self.ui.paint(&|_: usize, _: &Rect, _: &Rect, _: &mut Vec<Sprite>| {})
    }
}
