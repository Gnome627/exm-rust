//! Раскладка интерфейса (`UiLayout` retruxx, `lib/include/uilayout.h`): размеры и места, которые даёт интерфейсу сам
//! код, а не XML окон. Их два набора: оригинала (`s_uiLayoutVanilla`, интерфейс 1024×768 из `data\if\dialogs`) и HD
//! Community Remaster (`s_uiLayoutWide`, 1920×1080 из `data\if\dialogs_16_9`); выбирает `cp_wideUi`
//! (`EngineConfig::GetUiLayout`). Пространство интерфейса — `ui_width`×`ui_height` (`GetUiWidth`/`GetUiHeight`,
//! у оригинала 1024×768), растянутое на весь экран (`ui_stretch` по умолчанию `STRETCH`, как у оригинала).
//!
//! Выбор (issue #96, работа на чистом оригинале): `cp_wideUi` из `config.cfg`, если он там есть; иначе — по папке
//! окон `pathToUiWindows`: HD-интерфейс CR лежит в `dialogs_16_9`, его ставит `config.cfg` CR (ComMod), а у
//! оригинала там `data\if\dialogs\UiWindows.xml`. Нет `pathToUiWindows` — HD, как было до #96.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Числа раскладки в единицах интерфейса. Поля — как у `UiLayout` retruxx, плюс пространство интерфейса.
#[derive(Debug)]
pub struct UiLayout {
    /// Пространство интерфейса по умолчанию (`ui_width`, `ui_height`).
    pub space: (f32, f32),
    /// Полосы кадра катсцены сверху и снизу (`letterboxH`).
    pub letterbox_h: f32,
    /// Ширина, по которой меряется средняя высота строки прокрутки (`autoScrollMeasureW`).
    pub auto_scroll_measure_w: f32,
    /// Ячейка знака и кегль консоли (`consoleCharW`, `consoleCharH`, `consoleFontSize`).
    pub console_char: (f32, f32),
    pub console_font_size: f32,
    /// Меню в игре (`gameMenuSz`, `gameMenuLogoX0`, `gameMenuLogoSz`, `gameMenuItemH`).
    pub game_menu_sz: (f32, f32),
    pub game_menu_logo_x0: f32,
    pub game_menu_logo_sz: (f32, f32),
    pub game_menu_item_h: f32,
    /// Кольцо захвата цели у курсора (`mainCursorTexCapturingSz`, `mainCursorCapturingRadius`).
    pub capturing_sz: (f32, f32),
    pub capturing_radius: f32,
    /// Стрелка спидометра (`speedPointerSz`, `speedPointerCenter`, `speedPointerRadius`).
    pub speed_pointer_sz: (f32, f32),
    pub speed_pointer_center: (f32, f32),
    pub speed_pointer_radius: f32,
    /// Радар (`radarRotationCenter`, `radarRadius`, `radarCameraSightSz`, `radarHighlightX0`, `radarHighlightSz`).
    pub radar_center: f32,
    pub radar_radius: f32,
    pub radar_camera_sight: (f32, f32),
    pub radar_highlight: (f32, f32),
    /// Кнопки вкладок магазина (`saleTabBtnSz`, `saleTabBtnSpace`).
    pub sale_tab_btn: (f32, f32),
    pub sale_tab_space: f32,
    /// Точки орудий кабины (`cabinFirstGunOrigin`, `cabinSecondGunOrigin`).
    pub cabin_first_gun: (f32, f32),
    pub cabin_second_gun: (f32, f32),
    /// Стрелка титров (`creditsPointerTexSz`, ось на текстуре `creditsPointerRotationCenter.y`, ось на экране).
    pub credits_pointer_sz: (f32, f32),
    pub credits_pointer_axis: f32,
    pub credits_pointer_screen: (f32, f32),
    /// Наибольшая ширина строки окна сведений (`infoItemMaxStringW`).
    pub info_item_max_w: f32,
    /// Промежутки списков (`npcListSpace`, `saveSellListSpace`, `reputationListSpace`).
    pub npc_list_space: f32,
    pub save_sell_list_space: f32,
    pub reputation_list_space: f32,
    /// Строка карты на продажу (`mapSellItemH`, `mapSellItemIcoSz`).
    pub map_sell_item_h: f32,
    pub map_sell_ico: f32,
    /// Значок флажка списка (`checkButtonIcoSz`).
    pub check_ico: f32,
    /// Строка раскладки клавиш (`bindKeysItemH`).
    pub bind_item_h: f32,
    /// Клетка склада (`repositoryCellSz`).
    pub cell: f32,
}

/// Раскладка оригинала, как в `hta.exe` (`s_uiLayoutVanilla`).
pub static VANILLA: UiLayout = UiLayout {
    space: (1024.0, 768.0),
    letterbox_h: 25.0,
    auto_scroll_measure_w: 1024.0,
    console_char: (10.0, 14.0),
    console_font_size: 9.0,
    game_menu_sz: (320.0, 448.0),
    game_menu_logo_x0: 54.0,
    game_menu_logo_sz: (256.0, 64.0),
    game_menu_item_h: 32.0,
    capturing_sz: (32.0, 16.0),
    capturing_radius: 58.0,
    speed_pointer_sz: (8.0, 64.0),
    speed_pointer_center: (62.0, 65.0),
    speed_pointer_radius: 27.0,
    radar_center: 65.0,
    radar_radius: 49.0,
    radar_camera_sight: (128.0, 64.0),
    radar_highlight: (5.0, 123.0),
    sale_tab_btn: (96.0, 48.0),
    sale_tab_space: 10.0,
    cabin_first_gun: (368.0, 70.0),
    cabin_second_gun: (144.0, 112.0),
    credits_pointer_sz: (32.0, 256.0),
    credits_pointer_axis: 129.0,
    credits_pointer_screen: (186.0, 290.0),
    info_item_max_w: 400.0,
    npc_list_space: 14.0,
    save_sell_list_space: 5.0,
    reputation_list_space: 2.0,
    map_sell_item_h: 40.0,
    map_sell_ico: 38.0,
    check_ico: 16.0,
    bind_item_h: 32.0,
    cell: 32.0,
};

/// HD-интерфейс CR для 1920×1080 (`s_uiLayoutWide`).
pub static WIDE: UiLayout = UiLayout {
    space: (1920.0, 1080.0),
    letterbox_h: 25.0 * 1080.0 / 768.0,
    auto_scroll_measure_w: 1920.0,
    console_char: (13.0, 19.0),
    console_font_size: 8.0,
    game_menu_sz: (420.0, 630.0),
    game_menu_logo_x0: 118.0,
    game_menu_logo_sz: (295.0, 72.0),
    game_menu_item_h: 42.0,
    capturing_sz: (45.0, 22.0),
    capturing_radius: 82.0,
    speed_pointer_sz: (10.0, 103.0),
    speed_pointer_center: (100.0, 104.0),
    speed_pointer_radius: 44.0,
    radar_center: 104.0,
    radar_radius: 79.0,
    radar_camera_sight: (205.0, 103.0),
    radar_highlight: (6.0, 211.0),
    sale_tab_btn: (149.0, 70.0),
    sale_tab_space: 17.0,
    cabin_first_gun: (736.0, 98.0),
    cabin_second_gun: (370.0, 158.0),
    credits_pointer_sz: (45.0, 360.0),
    credits_pointer_axis: 181.0,
    credits_pointer_screen: (262.0, 408.0),
    info_item_max_w: 500.0,
    npc_list_space: 8.0,
    save_sell_list_space: 12.0,
    reputation_list_space: 4.0,
    map_sell_item_h: 56.0,
    map_sell_ico: 53.0,
    check_ico: 22.0,
    bind_item_h: 45.0,
    cell: 45.0,
};

static WIDE_ON: AtomicBool = AtomicBool::new(true);
/// Пространство интерфейса (биты `f32`), если `config.cfg` задал `ui_width`/`ui_height`; 0 — по раскладке.
static SPACE_W: AtomicU32 = AtomicU32::new(0);
static SPACE_H: AtomicU32 = AtomicU32::new(0);

/// Раскладка, выбранная данными игры (`EngineConfig::GetUiLayout`).
pub fn get() -> &'static UiLayout {
    if WIDE_ON.load(Ordering::Relaxed) {
        &WIDE
    } else {
        &VANILLA
    }
}

/// HD-интерфейс CR (`cp_wideUi`)?
pub fn wide() -> bool {
    WIDE_ON.load(Ordering::Relaxed)
}

/// Пространство интерфейса (`GetUiWidth`, `GetUiHeight`).
pub fn space() -> (f32, f32) {
    let (w, h) = (f32::from_bits(SPACE_W.load(Ordering::Relaxed)), f32::from_bits(SPACE_H.load(Ordering::Relaxed)));
    let d = get().space;
    (if w >= 1.0 { w } else { d.0 }, if h >= 1.0 { h } else { d.1 })
}

/// Во сколько раз пространство интерфейса меньше 1920×1080 по высоте: свои окна движка (у оригинала их нет)
/// свёрстаны в единицах HD-интерфейса и умножаются на это.
pub fn own_scale() -> f32 {
    space().1 / 1080.0
}

/// Выбрать раскладку по `config.cfg` (имена строчными, как `Game::read_config`). Зовёт `Game::open`.
pub fn choose(config: &std::collections::HashMap<String, String>) {
    let wide = match config.get("cp_wideui") {
        Some(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "yes" | "true" | "on"),
        None => config.get("pathtouiwindows").is_none_or(|p| dialogs_dir_of(p).eq_ignore_ascii_case("data\\if\\dialogs_16_9")),
    };
    WIDE_ON.store(wide, Ordering::Relaxed);
    let num = |k: &str| config.get(k).and_then(|v| v.trim().parse::<i32>().ok()).filter(|&v| v > 0).map_or(0.0, |v| v as f32);
    SPACE_W.store(num("ui_width").to_bits(), Ordering::Relaxed);
    SPACE_H.store(num("ui_height").to_bits(), Ordering::Relaxed);
}

/// Папка списка окон (`data\if\dialogs_16_9\uiwindows.xml` → `data\if\dialogs_16_9`), разделители — `\`.
fn dialogs_dir_of(list: &str) -> String {
    let p = list.trim().replace('/', "\\");
    p.rsplit_once('\\').map_or(String::new(), |(d, _)| d.to_string())
}

/// Путь к файлу окна в папке окон интерфейса: той же, где список окон `pathToUiWindows`.
pub fn dialog(game: &crate::game::Game, file: &str) -> String {
    let list = game.config_str("pathToUiWindows").unwrap_or("data\\if\\dialogs_16_9\\uiwindows.xml");
    format!("{}\\{file}", dialogs_dir_of(list))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_dir_follows_ui_windows_list() {
        assert_eq!(dialogs_dir_of("data\\if\\dialogs_16_9\\uiwindows.xml"), "data\\if\\dialogs_16_9");
        assert_eq!(dialogs_dir_of("data/if/dialogs/UiWindows.xml"), "data\\if\\dialogs");
    }
}
