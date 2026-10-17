//! Заставка загрузки карты (`SplashWnd`, окно `IW_WND_SPLASH`): картинка карты из `splashes` её
//! `LevelInfo`, панели сверху и снизу, полоса хода загрузки. Показывается перед переездом на другую
//! карту (`StartSplashing` из `LoadMapFromConsole`), пока карта грузится.

use super::{Sprite, Ui};
use crate::game::Game;

/// Картинка заставки карты (`SplashWnd::GetLevelSplashes` → `LevelInfo::GetSplashes`): первая из
/// списка `splashes`. `GetRandomImage` выбирает другую, чем на экране, — у карт игры она одна.
pub fn image(game: &Game, map: &str) -> Option<String> {
    let path = game.config_str("pathToLevelInfo").unwrap_or("data\\if\\diz\\levelinfo.xml").to_string();
    let doc = crate::formats::xml::load(&super::game_path(game, &path)?).ok()?;
    let info = doc.children_named("LevelInfo").find(|i| i.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(map)))?;
    info.attr("splashes")?.split_whitespace().next().map(str::to_string)
}

pub struct Splash {
    ui: Ui,
}

impl Splash {
    /// Окно заставки карты `map` (`StartSplashing`: картинка, полоса на нуле, надпись пуста).
    pub fn new(game: &Game, map: &str) -> Option<Splash> {
        let mut ui = Ui::new(game, map, 1920.0, 1080.0);
        let root = ui.root;
        let wnd = ui.load(game, "data\\if\\dialogs_16_9\\splashwnd.xml", root)?;
        if let Some(img) = ui.find(wnd, "wndImage") {
            ui.wnds[img].image = image(game, map).and_then(|s| super::game_path(game, &s));
        }
        if let Some(bar) = ui.find(wnd, "progressBar").and_then(|b| ui.wnds[b].progress.as_mut()) {
            bar.min = 0.0;
            bar.set_max(100.0);
            bar.cur = 0.0;
        }
        Some(Splash { ui })
    }

    /// Кадр заставки: чёрный экран (`ClearViewport`) и окно поверх.
    pub fn sprites(&self) -> Vec<Sprite> {
        let mut out = vec![Sprite { texture: None, rect: super::Rect::new(0.0, 0.0, self.ui.width, self.ui.height), uv: [0.0, 0.0, 1.0, 1.0], color: 0xFF00_0000, quad: None }];
        out.extend(self.ui.paint(&|_, _, _, _| {}, &|_, _, _, _| {}));
        out
    }
}
