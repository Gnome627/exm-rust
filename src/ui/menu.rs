//! Меню игры: главное меню (`MainMenuUI`, `mainmenuwnd.xml`), выбор сложности новой игры
//! (`RequestDifficultyWnd`), меню в игре (`GameMenuWnd` — строится кодом, как `RecalcLayout`, с
//! подменю гибели `DeathMenu`), настройки (`OptionsWnd` с вкладками `VideoOptionsWnd`,
//! `SoundOptionsWnd`, `ControlOptionsWnd` с раскладкой клавиш `BindKeysWnd`, `GameOptionsWnd`), окна
//! сохранения и загрузки (`SaveWnd`, `LoadWnd`; запись и чтение — `save.rs`) и окна сообщений
//! с вопросами («Выйти?»). У меню своя станция окон (`Ui`): оно рисуется поверх интерфейса езды и
//! забирает мышь и клавиши, пока открыто. Что сделать игре (новая игра, выход, применить настройки),
//! меню отдаёт просьбами `Act` (`take_acts`), как оригинал — сообщениями `UM_…` в очередь.

mod avatar;
mod netplayers;

use super::combo::{Combo, ComboHit};
use super::msgbox::{MsgBox, MB_OK};
use super::{text, Rect, Sprite, Ui, Wnd, WS_DISABLE, WS_IS_VISIBLE, WS_NOFRAME};
use crate::game::Game;
use crate::strings::{tr, trf};
use crate::input::Bindings;
use crate::settings::Settings;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;
use winit::keyboard::KeyCode;

/// Просьба меню к игре.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// «Выбрать» в окне сложности: новая игра с первой карты (`/map firstLevel`).
    NewGame,
    /// «Начать сначала» в меню гибели (тоже `/map firstLevel`).
    StartFromBegin,
    /// «Выйти в главное меню» (`UM_QUIT_TO_MAINMENU`).
    QuitToMainMenu,
    /// «Выйти в Windows» (`QuitToWindows`, `EnqueueMessage(1)`).
    Quit,
    /// Меню закрылось, игра идёт дальше (`UM_GAME_MENU_MODE_EXIT`).
    Resume,
    /// Сменились настройки (сложность, мышь, громкости…): применить `settings`.
    Settings,
    /// «Применить» в видео: разрешение или полноэкранность.
    Video,
    /// «Вступление» главного меню (`StartPlayingVideo(intro)`).
    Intro,
    /// Раскладка клавиш записана: перечитать.
    Bindings,
    /// Записать игру (`SaveWnd::OnSave` → `SavesManager::SaveGame`) в свою папку сейва с этим именем.
    Save { folder: String, name: String },
    /// Загрузить игру из папки сейва (`LoadWnd::OnLoad`, «Загрузить последнюю»).
    Load(PathBuf),
    /// «Начать» в окне «Новая игра» в кооперативе: открыть сессию и начать игру (хост — с первой карты, гость — на карте
    /// хоста). Не вышло — `coop_failed`.
    Coop(CoopStart),
    /// Гость отменил подключение (кнопка окна хода подключения).
    CoopCancel,
    KickGuest(crate::net::NetId),
    /// Гость возрождается после гибели (`MULTYPLAYER-TODO.md`, «Респавн»): мир хоста заново, Bug01 и 100 монет.
    Respawn,
}

/// Кооператив из окна «Новая игра»: поля проверены (`check_coop`).
#[derive(Clone, Debug, PartialEq)]
pub struct CoopStart {
    pub host: bool,
    pub nick: String,
    /// Гость: адрес хоста без порта.
    pub addr: String,
    pub port: u16,
    pub password: String,
    pub id: String,
    /// Хост: продолжить сетевое сохранение (`exm_net/host`), пароль — из него.
    pub resume: bool,
    /// Аватар (`модель:скин:облик`).
    pub avatar: String,
}

/// Строка списка сейвов (`SaveButton`): сейв или «новый сейв» (первая строка окна сохранения).
#[derive(Clone)]
struct SaveRow {
    info: Option<crate::save::SaveInfo>,
    name: String,
    /// Когда записан (`LocalTime2Str`: «чч:мм дд/мм/гггг»).
    when: String,
    level: String,
    /// Игровое время, мс.
    time: i64,
}

/// Список сейвов окна сохранения или загрузки (`SaveList` с кнопками `SaveButton` по заготовке).
struct SaveList {
    /// Окно списка и заготовки строки: кнопка (от списка), имя и дата (от кнопки).
    wnd: usize,
    btn: Rect,
    name: Wnd,
    time: Wnd,
    /// Цвет выбранной и прочих строк (`textColor`, `textColorDisabled` заготовки).
    colors: (u32, u32),
    rows: Vec<SaveRow>,
    sel: Option<usize>,
    scroll: f32,
    last: (f32, Option<usize>),
}

/// Верхние окна меню.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Top {
    Main,
    Difficulty,
    Game,
    Options,
    Save,
    Load,
    Credits,
    Profiles,
    NewProfile,
    /// Выбор аватара сетевой игры (`avatar.rs`).
    Avatar,
}

/// Страница титров (`CreditsWnd::PageInfo`): текст, кегль, сколько показывать.
struct Page {
    text: String,
    font_size: f32,
    show_time: f32,
    /// Портрет говорящего: модель, скин, конфигурация (`modelName`, `modelSkin`, `modelCfg`).
    model: String,
    skin: usize,
    cfg: usize,
}

/// Титры (`CreditsWnd`): страницы из `pathToCredits`, перерыв между ними (`breakTime`), фон показа и
/// перерыва (`CreditsBg`: `file` и `file1`), стрелка-часы (`CreditsPointer`) качается от −45° до 45° за
/// страницу и обратно за перерыв. Портрет говорящего — `ItemModelWnd` (стоит по габаритам, поворот — образца)
/// со случайной стоячей анимацией.
struct Credits {
    wnd: usize,
    text: Option<usize>,
    pages: Vec<Page>,
    break_time: f32,
    cur: Option<usize>,
    in_break: bool,
    /// Время меню, когда начался текущий показ или перерыв.
    start: f32,
    back: [Option<PathBuf>; 2],
    pointer: Option<PathBuf>,
    portrait: Option<super::model::ModelWnd>,
    rand: crate::combat::Rand,
    /// Звуки (`breakSoundFile`, `showSoundFile`, `ambientSoundFile`, `musicFile`) и их каналы: смены страниц и шум.
    sounds: [String; 4],
    switch: Option<u64>,
    ambient: Option<u64>,
}


/// Вкладки настроек (`OptionsWnd::Tab`).
/// Строки списков окна видео (список, подпись, рамка) — под опции движка `graphics::CHOICES` по порядку; имена окон —
/// из разметки оригинала и с опцией не связаны (каждая опция держит прежнее окно, №211 сменил только порядок). Места
/// Списки теней от облаков, материалов и тумана — копии строки сглаживания (`add_fps_rows`).
const GFX_SLOTS: [(&str, &str, &str); 11] = [
    ("cbShadows", "lblShadows", "emboss_cbShadows"),
    ("cbBlum", "lblBlum", "emboss_cbBlum"),
    ("cbCloudShadows", "lblCloudShadows", "emboss_cbCloudShadows"),
    ("cbVolClouds", "lblVolClouds", "emboss_cbVolClouds"),
    ("cbGrass", "lblGrass", "emboss_cbGrass"),
    ("cbMaterials", "lblMaterials", "emboss_cbMaterials"),
    ("cbWaterQuality", "lblWaterQuality", "emboss_cbWaterQuality"),
    ("cbAntialiasing", "lblAntialiasing", "emboss_cbAntialiasing"),
    ("cbFog", "lblFog", "emboss_cbFog"),
    ("cbGraphicQuality", "lblGraphicQuality", "emboss_cbGraphicQuality"),
    ("cbFiltration", "lblFiltration", "emboss_cbFiltration"),
];

/// Строки «флажок + ползунок» вкладки «Графика» (копии строки ограничителя кадров; просьбы пользователя 02.11.2026).
/// Второе — ключ опции `graphics::CHOICES`, под которой строка стоит (`""` — первой); порядок — как принято в играх
/// (№211): детальные тени (№124, без флажка — `NO_CHECK`) — под фильтрацией, Ground Ambient и затенение окружения
/// (№307) — под объёмными облаками, флажок трассировки — под «Отражениями»,
/// сумеречные лучи — под «Солнцем». Ограничитель кадров — не здесь, а под разрешением (`SCREEN_ROWS`). Строку «Лужи в
/// дождь» (№319) пользователь убрал 20.11.2026 — лужи всегда.
const INLINE_ROWS: [(&str, &str); 8] = [
    ("ShadowDist", "exm_filtering"),
    ("Ambient", "exm_cloud_placement"), ("Ao", "exm_cloud_placement"),
    ("RayTrace", "exm_reflections"), ("GodRays", "exm_sun_path"),
    ("Halo", "exm_bloom"), ("ChromaticAberration", "exm_bloom"), ("MotionBlur", "exm_bloom"),
];
const CHECK_ROWS: [&str; 10] = ["Ambient", "Ao", "GodRays", "ShadowDist", "FpsLimit", "FpsBg", "RayTrace", "Halo", "ChromaticAberration", "MotionBlur"];
/// Строки под разрешением сверху вниз (№146, просьба пользователя 04.11.2026): полный экран, вертикальная
/// синхронизация (флажок), ограничитель и «В фоне» (строки `CHECK_ROWS`); яркость и опции — под ними.
const SCREEN_ROWS: [&str; 4] = ["FullScreen", "VSync", "FpsLimit", "FpsBg"];
/// Строки `CHECK_ROWS` только с ползунком: кнопки и ползунок — на местах яркости, во всю ширину (места `slider_row_places`
/// уступают флажку, и ползунок был короче на его ширину — пользователь 20.11.2026).
const NO_CHECK: [&str; 1] = ["ShadowDist"];
/// Строки `CHECK_ROWS` с одним флажком.
const NO_SLIDER: [&str; 3] = ["RayTrace", "Halo", "ChromaticAberration"];

/// Строки опций сверху вниз: `Ok` — номер опции `graphics::CHOICES`, `Err` — строка `INLINE_ROWS`.
fn gfx_order() -> Vec<Result<usize, &'static str>> {
    let mut v: Vec<Result<usize, &'static str>> = INLINE_ROWS.iter().filter(|r| r.1.is_empty()).map(|r| Err(r.0)).collect();
    for (i, c) in crate::graphics::CHOICES.iter().enumerate() {
        v.push(Ok(i));
        v.extend(INLINE_ROWS.iter().filter(|r| r.1 == c.key).map(|r| Err(r.0)));
    }
    v
}

/// Место строки «Солнце» в `GFX_SLOTS` (список `exm_sun_path`, слева от него — флажок `checkSun`, №232).
fn sun_slot() -> Option<&'static (&'static str, &'static str, &'static str)> {
    crate::graphics::CHOICES.iter().position(|c| c.key == "exm_sun_path").and_then(|i| GFX_SLOTS.get(i))
}

/// Флажки, стоящие на одной строке со списком.
fn gfx_combo_check(cb: &str) -> Option<(&'static str, &'static str)> {
    if sun_slot().is_some_and(|s| s.0 == cb) {
        Some(("checkSun", "emboss_checkSun"))
    } else if cb == "cbVolClouds" {
        Some(("checkVolClouds", "emboss_checkVolClouds"))
    } else {
        None
    }
}

/// Номер строки (от первой строки опций) опции или строки «флажок + ползунок» из `INLINE_ROWS`.
fn gfx_row(row: Result<usize, &str>) -> usize {
    gfx_order().iter().position(|r| *r == row).unwrap_or(0)
}
const TABS: [(&str, &str); 4] =[("tabBtnVideo", "VideoOptionsWnd"), ("tabBtnSound", "SoundOptionsWnd"), ("tabBtnControl", "ControlOptionsWnd"), ("tabBtnGame", "GameOptionsWnd")];

/// Импульсы, которые игрок может перепривязать (`l_impulsesForEdit`).
const IMPULSES_FOR_EDIT: [&str; 29] = [
    "IM_CAR_ACC",
    "IM_CAR_BREAK",
    "IM_CAR_HAND_BREAK",
    "IM_CAR_LEFT",
    "IM_CAR_RIGHT",
    "IM_CAR_HORN",
    "IM_CAR_LIGHTS",
    "IM_CAR_GET_OUT_OF_DIFFICULT_PLACE",
    "IM_CAR_FIRE_0",
    "IM_CAR_FIRE_1",
    "IM_CAR_FIRE_2",
    "IM_CAR_FIRE_3",
    "IM_CAR_FIRE_4",
    "IM_CAR_FIRE_ALL",
    "IM_RELOAD_WEAPON",
    "IM_UI_INVENTORY",
    "IM_UI_VEHICLE_INFO",
    "IM_UI_MENUBOOK",
    "IM_UI_QUESTLOG",
    "IM_UI_JOURNAL",
    "IM_UI_MAP",
    "IM_UI_BAR",
    "IM_UI_ADDITIONAL_BUILDING",
    "IM_PAUSE",
    "IM_QUICK_SAVE",
    "IM_QUICK_LOAD",
    "IM_UI_TOGGLE_INTERFACE",
    "IM_UI_PICKUP_ALL",
    "IM_UI_HELP",
];

/// Чужую привязку этих импульсов можно забрать без вопросов (`IsFreelyReplaceable`).
const FREELY_REPLACEABLE: [&str; 4] = ["IM_FWD", "IM_BK", "IM_LEFT", "IM_RIGHT"];

/// Ширина меню в игре (`gameMenuSz.x` раскладки).
fn game_menu_w() -> f32 {
    crate::ui::layout::get().game_menu_sz.0
}
/// Полоса прокрутки (`ScrollWnd` с панелью `scrollPaneName` из `Scrolls` в `frames.xml`): ширина
/// полосы, размер бегунка и кнопок, картинка бегунка, панели полосы и кнопок.
pub(super) struct ScrollPane {
    pub(super) bar_width: f32,
    pub(super) thumb: (f32, f32),
    pub(super) btn: (f32, f32),
    /// Сколько тело полосы выступает за кнопки при рисовании (`scrollSpace`, `ScrollWnd::OnPaint`).
    pub(super) space: f32,
    pub(super) thumb_tex: Option<PathBuf>,
    pub(super) bar_pane: String,
    pub(super) prev_pane: String,
    pub(super) next_pane: String,
}

impl ScrollPane {
    pub(super) fn load(game: &Game, name: &str) -> Option<ScrollPane> {
        let path = game.config_str("ui_pathToFrames").unwrap_or("data\\if\\frames\\frames.xml").to_string();
        let doc = super::game_path(game, &path).and_then(|p| crate::formats::xml::load(&p).ok())?;
        fn find<'a>(e: &'a crate::formats::xml::Element, name: &str) -> Option<&'a crate::formats::xml::Element> {
            if e.name.eq_ignore_ascii_case("Item") && e.attr("name").is_some_and(|n| n.trim() == name) && e.attr("scrollBarWidth").is_some() {
                return Some(e);
            }
            e.children.iter().find_map(|c| find(c, name))
        }
        let e = find(&doc, name)?;
        let pair = |k: &str| {
            let v: Vec<f32> = e.attr(k).unwrap_or("").split_whitespace().filter_map(|t| t.parse().ok()).collect();
            (v.first().copied().unwrap_or(32.0), v.get(1).copied().unwrap_or(32.0))
        };
        Some(ScrollPane {
            bar_width: e.attr("scrollBarWidth").and_then(|v| v.trim().parse().ok()).unwrap_or(28.0),
            thumb: pair("scrollThumbSize"),
            btn: pair("scrollBtnSize"),
            space: e.attr("scrollSpace").and_then(|v| v.trim().parse().ok()).unwrap_or(0.0),
            thumb_tex: e.attr("scrollThumb").and_then(|p| super::game_path(game, p)),
            bar_pane: e.attr("scrollBarPane").unwrap_or("").trim().to_string(),
            prev_pane: e.attr("scrollBtnPrevPane").unwrap_or("").trim().to_string(),
            next_pane: e.attr("scrollBtnNextPane").unwrap_or("").trim().to_string(),
        })
    }

    /// Ширина полосы с кнопками (`GetWidth`).
    pub(super) fn width(&self) -> f32 {
        self.bar_width.max(self.btn.0).max(self.thumb.0)
    }
}

/// Доля подписи импульса в строке раскладки клавиш (`m_impWPerc`); высота строки — `bindKeysItemH` раскладки.
const BIND_LABEL_PERC: f32 = 48.8;

const TEXT_GRAY: u32 = 0xFF40_4040;
/// Имя снимка игры в памяти интерфейса (`$GameScreenshot`).
const SCREENSHOT: &str = "$GameScreenshot";

/// Местное время записи (`LocalTime2Str`: «чч:мм дд/мм/гггг»).
fn local_time(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) + local_offset();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Гражданская дата по числу дней от 1970-01-01 (алгоритм Хиннанта).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{:02}:{:02} {:02}/{:02}/{}", rem / 3600, rem % 3600 / 60, d, m, y)
}

/// Сдвиг местного времени от UTC, секунды (Windows: `GetTimeZoneInformation` недоступна без лишних
/// зависимостей — берём из переменной `TZ_OFFSET`, иначе московское +3).
fn local_offset() -> i64 {
    std::env::var("TZ_OFFSET").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(3) * 3600
}

/// Вид пункта меню в игре (`ControlType`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ctrl {
    Button,
    Label,
    Blank,
    Line,
}

/// Пункт меню в игре (`MenuItem`): имя — `id` строки и имя уровня меню.
#[derive(Clone, Debug)]
struct MenuItem {
    name: &'static str,
    id: u32,
    ctrl: Ctrl,
    visible: bool,
    disabled: bool,
    children: Vec<MenuItem>,
}

impl MenuItem {
    fn new(name: &'static str, id: u32, ctrl: Ctrl) -> Self {
        MenuItem { name, id, ctrl, visible: true, disabled: false, children: Vec::new() }
    }

    /// Путь к уровню по имени (`GetMenuItemViaName`): «main» — корень.
    fn path_to(&self, name: &str) -> Option<Vec<usize>> {
        if name == "main" {
            return Some(Vec::new());
        }
        for (i, c) in self.children.iter().enumerate() {
            if c.name == name {
                return Some(vec![i]);
            }
        }
        for (i, c) in self.children.iter().enumerate() {
            if let Some(mut p) = c.path_to(name) {
                p.insert(0, i);
                return Some(p);
            }
        }
        None
    }

    fn at(&self, path: &[usize]) -> &MenuItem {
        path.iter().fold(self, |m, &i| &m.children[i])
    }

    fn at_mut(&mut self, path: &[usize]) -> &mut MenuItem {
        path.iter().fold(self, |m, &i| &mut m.children[i])
    }
}

/// Пункт меню гибели гостя сетевой игры и сколько секунд он неактивен с открытия меню гибели (решение пользователя
/// 26.10.2026: 45 с).
const RESPAWN: &str = "menu.respawn";
const RESPAWN_WAIT: f32 = 45.0;
/// Пометка сетевых сохранений в окнах сохранения и загрузки хоста (решение пользователя 27.10.2026).
const NET_MARK: &str = "menu.net_mark";

/// Дерево меню в игре (`CreateGameMenuWnd`).
fn game_menu_tree() -> MenuItem {
    let mut root = MenuItem::new("main", 101, Ctrl::Button);
    for (name, id) in [("SaveGame", 103), ("Load Game", 104), ("Options", 108), ("Quit to Main Menu", 106), ("Quit to Windows", 107)] {
        root.children.push(MenuItem::new(name, id, Ctrl::Button));
    }
    root.children.push(MenuItem::new("", 0, Ctrl::Blank));
    root.children.push(MenuItem::new("", 0, Ctrl::Line));
    root.children.push(MenuItem::new("", 0, Ctrl::Blank));
    root.children.push(MenuItem::new("ResumeGame", 109, Ctrl::Button));
    // Подменю гибели — невидимый ребёнок корня.
    let mut death = MenuItem::new("DeathMenu", 101, Ctrl::Button);
    death.visible = false;
    death.children.push(MenuItem::new("GameOver", 0, Ctrl::Label));
    death.children.push(MenuItem::new("", 0, Ctrl::Line));
    death.children.push(MenuItem::new("", 0, Ctrl::Blank));
    for (name, id) in [("Load Last Game", 105), ("Load Game", 104), ("Start Game From Begin", 110), ("Quit to Main Menu", 106), ("Quit to Windows", 107)] {
        death.children.push(MenuItem::new(name, id, Ctrl::Button));
    }
    // Сетевая игра, гость: «Возродиться» (своё, у оригинала нет; подпись — сама строка, строки в данных игры нет).
    let mut respawn = MenuItem::new(RESPAWN, 111, Ctrl::Button);
    respawn.visible = false;
    death.children.insert(3, respawn);
    root.children.push(death);
    root
}

/// Окно-элемент, которое меню рисует и слушает само.
enum Kind {
    Button,
    Check(bool),
    Slider { min: i32, max: i32, cur: i32 },
    Combo(Combo),
    /// Кнопка набора клавиш раскладки (`KeySetButton`): импульс и набор клавиш.
    Key { impulse: &'static str, keys: Vec<String> },
    /// Список строк (`StringsListBoxWnd`): строки, выбранная, время прошлого щелчка (двойной щелчок).
    List { items: Vec<String>, sel: Option<usize>, last: (f32, Option<usize>) },
    /// Поле ввода (`EditWnd`): текст, курсор всегда в конце.
    Edit(String),
}

struct Widget {
    kind: Kind,
    caption: String,
    /// Картинки кнопки (`btnImage`, `btnImageDown`, `btnImageIn`, `btnImageDisabled`).
    images: Option<[Option<PathBuf>; 4]>,
    /// Номер пункта меню в игре (кнопки, построенные кодом).
    id: u32,
}

/// Чего ждёт открытое окно сообщения.
#[derive(Clone, Debug)]
enum Ask {
    /// Только «ОК».
    Info,
    /// «Выйти из игры?» (главное меню, «Выйти в Windows»).
    Quit,
    /// «Выйти в главное меню?».
    QuitToMain,
    /// Раскладка изменена: «Да» — записать, «Нет» — отменить, «Отмена» — остаться (`BindKeysWnd::ApplyChanges`);
    /// после ответа — куда шли.
    Bindings(After),
    /// Набор уже у другого импульса, у которого есть ещё привязка: забрать? (`BINDKEYS_MSG_EXISTS`).
    TakeKeys { impulse: &'static str, existing: String, keys: Vec<String>, prev: Vec<String> },
    /// «Все сохранённые игры будут удалены. Продолжить?» (`DeleteProfileWarning`).
    DeleteProfile(String),
    /// «Перезаписать существующее сохранение?» (`SaveGameExists`).
    Overwrite { folder: String, name: String },
    /// «Выбранная игра будет удалена. Продолжить?» (`SaveGameDeleteWarning`).
    DeleteSave(crate::save::SaveInfo),
    /// Ход подключения к сетевой игре: кнопка — отменить.
    CoopWait,
    /// «Возродиться? Все ресурсы будут потеряны».
    Respawn,
}

/// Куда шли, когда спросили о раскладке.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    CloseOptions,
    Tab(usize),
}

/// Настройки (`OptionsWnd`).
struct Options {
    wnd: usize,
    tabs: [Option<usize>; 4],
    pages: [Option<usize>; 4],
    cur: Option<usize>,
    last: usize,
    /// Строки раскладки клавиш (окно списка, его строки с детьми) и прокрутка.
    list: Option<usize>,
    rows: Vec<Vec<usize>>,
    scroll: f32,
    /// Кнопка раскладки, ждущая клавишу, и изменена ли раскладка.
    capture: Option<usize>,
    bindings_changed: bool,
    /// Прокрутка строк вкладки «Графика» (у оригинала её нет: строки опций движка не влезают между чертами) и места
    /// окон строк без прокрутки.
    video_bar: super::scroll::ScrollBar,
    video_base: HashMap<usize, f32>,
}

/// Режим новой игры в окне «Новая игра»: строки списка `cbGameMode`.
const GAME_MODES: [&str; 3] = ["newgame.single", "newgame.host", "newgame.join"];

/// Поля кооператива окна «Новая игра» (`MULTYPLAYER-TODO.md`, «Сессия и подключение»): подпись, значение по умолчанию и
/// в каких режимах поле включено (бит на строку `GAME_MODES`).
const COOP_FIELDS: [(&str, &str, u8); 5] = [
    ("newgame.nick", "", 0b110),
    ("newgame.addr", "", 0b100),
    ("newgame.port", "27500", 0b110),
    ("newgame.password", "", 0b110),
    ("newgame.id", "", 0b100),
];

/// Окно «Новая игра» движка (решение пользователя 26.10.2026): оригинальное `RequestDifficultyWnd` шире, с «Отменой»
/// (у оригинала открытое окно не закрыть ничем, кроме «Выбрать») и выбором режима; ниже — поля кооператива, в одиночной
/// игре спрятанные, а рамка ужата (пользователь 03.11.2026). Достраивается кодом (`build_new_game`) из образцов других окон игры.
struct NewGameForm {
    mode: Option<usize>,
    /// Поля ввода по `COOP_FIELDS` и подписи: подпись, чьё включение она повторяет, обычный цвет, цвет выключенной.
    fields: [Option<usize>; 5],
    labels: Vec<(usize, Option<usize>, u32, u32)>,
    /// Флажок «впервые» у идентификатора (`MULTYPLAYER-TODO.md`: новый игрок получает id сам) и его подпись.
    first: Option<usize>,
    start: Option<usize>,
    /// Флажок хоста «продолжить» сетевое сохранение.
    resume: Option<usize>,
    /// Кнопка «Аватар» (окно выбора; подпись — модель).
    avatar_btn: Option<usize>,
    /// Черта образца, вынутая из окна (пользователь 04.11.2026): по ней черты рисует окно аватара.
    separator: Option<usize>,
    /// Раскладка по режиму (`layout_new_game`): окно, рамка и её место со всеми строками, строки кооператива (в одиночной
    /// игре вынуты из окна), окна выше и ниже них с местами со всеми строками, высота строк кооператива.
    parent: usize,
    frame: (usize, Rect),
    coop: Vec<usize>,
    above: Vec<(usize, Rect)>,
    below: Vec<(usize, Rect)>,
    cut: f32,
}

/// `WS_EDIT_QUICK_ERASE_ON_ACTIVATION`: при активации поле выделяет текст, первая буква его заменяет.
const WS_EDIT_QUICK_ERASE: u32 = 0x20_0000;

pub struct Menu {
    pub ui: Ui,
    root_dir: PathBuf,
    main: Option<usize>,
    difficulty: Option<(usize, usize)>,
    game_wnd: usize,
    tree: MenuItem,
    cur: Vec<usize>,
    min: Vec<usize>,
    options: Option<Options>,
    save: Option<usize>,
    load: Option<usize>,
    shown: Vec<Top>,
    msgbox: Option<(MsgBox, Ask)>,
    widgets: HashMap<usize, Widget>,
    mouse: (f32, f32),
    pressed: Option<usize>,
    tracking: Option<usize>,
    /// Зажатые клавиши-модификаторы (для наборов раскладки).
    mods: [bool; 3],
    pub settings: Settings,
    /// Раскладка, которую правит вкладка «Управление»; записанная — у игры.
    pub bindings: Bindings,
    saved_bindings: Bindings,
    acts: Vec<Act>,
    /// Игра идёт (меню в игре), а не главное меню (`GetCurGameMode() == GS_GAME`).
    pub in_game: bool,
    /// Режимы экрана для списка разрешений (`GetDisplayMode`).
    pub modes: Vec<(u32, u32)>,
    started: Instant,
    /// Курсор полей ввода (`EditWnd::m_cursorPosition`, в символах) и поля в «быстром стирании»
    /// (`m_bQuickEraseState`: текст выделен, первая буква его заменяет).
    edit_cursor: HashMap<usize, usize>,
    quick_erase: std::collections::HashSet<usize>,
    slider_tex: [Option<PathBuf>; 4],
    slider_ratio: f32,
    /// Полоса прокрутки списка раскладки и тянется ли её бегунок (смещение хвата).
    scroll_pane: Option<ScrollPane>,
    scroll_drag: Option<f32>,
    /// Полные имена карт по имени (`levelinfo`).
    level_names_map: HashMap<String, String>,
    /// Подписи уровней сложности и пределы чувствительности мыши (`mouseMin/MaxSensitivity`).
    level_names: Vec<String>,
    sens_range: (f32, f32),
    /// Меню в игре надо разложить заново (ушли на уровень выше).
    relayout: bool,
    credits: Option<Credits>,
    /// Музыка титров для окна: `Some(файл)` — играть (`CreditsWnd::PlayMusic`), `None` — стихнуть (`StopMusic`).
    pub credits_music: Vec<Option<String>>,
    /// Списки сейвов окон сохранения и загрузки, порядок (по имени? по возрастанию?).
    save_list: Option<SaveList>,
    load_list: Option<SaveList>,
    sort: (bool, bool),
    /// Что подставить в «новый сейв»: полное имя карты и игровое время (`GetNewSaveDefaultName`).
    pub place: (String, i64),
    /// Есть снимок игры для нового сейва (`MakeCurGameScreenshot`).
    pub has_screenshot: bool,
    /// Скрипты разрешают сохраняться (`IsSaveAllowed`): иначе «Сохранить» выключено.
    pub save_allowed: bool,
    /// Сетевая игра, и мы не хост: сохранять и загружать может только хост (`MULTYPLAYER-TODO.md`, «Сохранения»,
    /// решение пользователя 26.10.2026) — «Сохранить» и «Загрузить» выключены.
    pub net_guest: bool,
    /// Сетевая игра, мы хост: окна сохранения и загрузки — со списком сетевых сохранений (`exm_net/saves`), «Загрузить
    /// последнюю» берёт и сетевое сохранение (`exm_net/host`), если оно свежее.
    pub net_host: bool,
    /// Гость: когда (время меню) можно возродиться (`RESPAWN_WAIT` с открытия меню гибели) и какой остаток показан.
    respawn_at: Option<f32>,
    respawn_shown: i32,
    /// Окна снимка окон сохранения и загрузки.
    shots: [Option<usize>; 2],
    /// Окна профилей (`ChangeProfileWnd`, `NewProfileWnd`) и выбранный профиль.
    profiles_wnd: Option<usize>,
    new_profile_wnd: Option<usize>,
    /// Окна нового профиля: поверх окна профилей (`IW_WND_NEW_PROFILE`, с подложкой `wndBg`, затемняющей его) и одно
    /// над главным меню (`IW_WND_NEW_PROFILE_ALONE`); `new_profile_wnd` — то, что показано или покажется.
    new_profile_wnds: [Option<usize>; 2],
    pub profile: Option<String>,
    /// Время меню (секунды настоящего времени, `GetCurTimeUnscaled`), его двигает `frame`.
    clock: f32,
    new_game: Option<NewGameForm>,
    /// Поле ввода, в которое идут буквы, когда в окне их несколько (щелчок, Tab).
    edit_focus: Option<usize>,
    /// Последний показанный ход подключения гостя.
    coop_status: Option<String>,
    /// Окно выбора аватара и портреты игроков в меню паузы (`avatar.rs`).
    avatar: Option<avatar::AvatarWnd>,
    portraits: Vec<super::model::ModelWnd>,
    /// Частота монитора — предел ползунков ограничителя кадров (`set_refresh_rate`).
    refresh_hz: u32,
    /// Устройства вывода звука в списке вкладки «Звук» (№322), без строки «системное»; спрашиваются при её показе.
    audio_devices: Vec<String>,
    /// Сетевая игра: игроки для меню паузы — ник, идентификатор, на связи ли (`set_net_players`).
    net_players: Vec<(String, String, bool, String)>,
    /// Окно игроков слева от меню паузы (`netplayers.rs`).
    net: netplayers::NetPlayersWnd,
}

/// Пустое окно класса `class` (`Wnd::Create`).
fn blank(class: &str, bounds: Rect, style: u32, pane: &str) -> Wnd {
    Wnd {
        name: String::new(),
        class: class.into(),
        bounds,
        style,
        color: 0,
        text_color: TEXT_GRAY,
        caption: String::new(),
        tip: String::new(),
        font: 0,
        format: text::TF_LEFT,
        pane: pane.into(),
        pane_flags: 7,
        client_edges: [0.0; 4],
        back: None,
        image: None,
        attrs: HashMap::new(),
        parent: None,
        children: Vec::new(),
        offset: (0.0, 0.0),
        show_anim: None,
        hide_anim: None,
        progress: None,
        model: None,
    }
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

impl Menu {
    pub fn texture_paths<'a>(&'a self, game: &'a Game) -> impl Iterator<Item = PathBuf> + 'a {
        self.ui.texture_paths(game)
            .chain(self.slider_tex.iter().flatten().cloned())
            .chain(self.scroll_pane.iter().filter_map(|p| p.thumb_tex.clone()))
            .chain(["BindKeysLineBg", "CreditsBg", "CreditsPointer", "ExMachinaLogo", "SortArrow"].into_iter()
                .filter_map(|name| self.ui.icons.get(name)).flatten().flatten().cloned())
    }

    pub fn new(game: &Game, settings: Settings, bindings: Bindings) -> Menu {
        let mut ui = { let (w, h) = crate::ui::layout::space(); Ui::new(game, "mainmenu", w, h) };
        let list = game.config_str("pathToUiWindows").map(str::to_string).unwrap_or_else(|| "data\\if\\dialogs_16_9\\uiwindows.xml".into());
        let mut files: HashMap<String, String> = HashMap::new();
        if let Some(doc) = super::game_path(game, &list).and_then(|p| crate::formats::xml::load(&p).ok()) {
            for item in doc.children_named("Item") {
                if let (Some(class), Some(file)) = (item.attr("class"), item.attr("file")) {
                    files.entry(class.to_string()).or_insert_with(|| file.to_string());
                    // У одного класса бывает несколько окон (`NewProfileWnd`: `IW_WND_NEW_PROFILE` и `_ALONE`) — и по `id`.
                    if let Some(id) = item.attr("id") {
                        files.entry(id.to_string()).or_insert_with(|| file.to_string());
                    }
                }
            }
        }
        let root = ui.root;
        let mut load = |ui: &mut Ui, class: &str| -> Option<usize> {
            let w = ui.load(game, files.get(class)?, root)?;
            ui.detach(w);
            Some(w)
        };
        let main = load(&mut ui, "MainMenuUI");
        let difficulty = load(&mut ui, "RequestDifficultyWnd");
        let options = load(&mut ui, "OptionsWnd");
        let pages = TABS.map(|(_, class)| load(&mut ui, class));
        let bind = load(&mut ui, "BindKeysWnd");
        let save = load(&mut ui, "SaveWnd");
        let credits_wnd = load(&mut ui, "CreditsWnd");
        let profiles_wnd = load(&mut ui, "ChangeProfileWnd");
        let new_profile_wnd = load(&mut ui, "NewProfileWnd");
        let new_profile_alone = load(&mut ui, "IW_WND_NEW_PROFILE_ALONE");
        let load_wnd = load(&mut ui, "LoadWnd");
        // Меню в игре строится кодом (`CreateGameMenuWnd`): окно с панелью `PaneMenu`.
        let mut gm = blank("GameMenuWnd", Rect::new(0.0, 0.0, game_menu_w(), crate::ui::layout::get().game_menu_sz.1), WS_IS_VISIBLE | 0x4E00, "PaneMenu");
        gm.parent = None;
        let game_wnd = ui.wnds.len();
        ui.wnds.push(gm);
        let net = netplayers::NetPlayersWnd::new(&mut ui);
        // Ползунки (`TEX_SLIDER_*` из схемы).
        let schema = crate::formats::xml::load(&game.root.join("data/if/frames/uiSchema2.xml")).ok().and_then(|r| r.child("schema").cloned());
        let tex = |k: &str| schema.as_ref().and_then(|s| s.attr(k)).and_then(|p| super::game_path(game, p));
        let slider_tex = [tex("sliderLeft"), tex("sliderRight"), tex("sliderBody"), tex("sliderThumb")];
        let slider_ratio = schema.as_ref().and_then(|s| s.attr("sliderNotchWidthRatio")).and_then(|v| v.trim().parse().ok()).unwrap_or(1.0);
        let saved_bindings = Bindings { list: bindings.list.clone() };
        let mut menu = Menu {
            ui,
            root_dir: game.root.clone(),
            main,
            difficulty: None,
            game_wnd,
            tree: game_menu_tree(),
            cur: Vec::new(),
            min: Vec::new(),
            options: None,
            save,
            load: load_wnd,
            shown: Vec::new(),
            msgbox: None,
            widgets: HashMap::new(),
            mouse: (0.0, 0.0),
            pressed: None,
            tracking: None,
            mods: [false; 3],
            settings,
            bindings,
            saved_bindings,
            acts: Vec::new(),
            in_game: false,
            modes: Vec::new(),
            started: Instant::now(),
            edit_cursor: HashMap::new(),
            quick_erase: Default::default(),
            slider_tex,
            slider_ratio,
            level_names: Vec::new(),
            level_names_map: crate::levelinfo::LevelInfos::load(&game.root).levels.iter().map(|l| (l.name.to_ascii_lowercase(), l.full_name.clone())).collect(),
            scroll_pane: ScrollPane::load(game, "Scroll1"),
            scroll_drag: None,
            sens_range: (game.config_f32("mouseMinSensitivity", 0.5), game.config_f32("mouseMaxSensitivity", 3.0)),
            relayout: false,
            credits: None,
            credits_music: Vec::new(),
            save_list: None,
            load_list: None,
            sort: (false, false),
            place: (String::new(), 0),
            has_screenshot: false,
            save_allowed: true,
            net_guest: false,
            net_host: false,
            respawn_at: None,
            respawn_shown: -1,
            shots: [None; 2],
            profiles_wnd: None,
            new_profile_wnd: None,
            new_profile_wnds: [None; 2],
            profile: crate::settings::current_profile(game),
            clock: 0.0,
            new_game: None,
            edit_focus: None,
            coop_status: None,
            net_players: Vec::new(),
            net,
            avatar: None,
            portraits: Vec::new(),
            refresh_hz: 144,
            audio_devices: Vec::new(),
        };
        menu.level_names = menu.names_of_levels(game);
        (menu.profiles_wnd, menu.new_profile_wnd) = (profiles_wnd, new_profile_wnd);
        menu.new_profile_wnds = [new_profile_wnd, new_profile_alone.or(new_profile_wnd)];
        if let Some(p) = pages[3] {
            menu.add_day_cycle_row(p);
            menu.add_fov_row(p);
            menu.add_deform_row(p);
            menu.add_gravity_row(p);
        }
        if let (Some(sound), Some(game_page)) = (pages[1], pages[3]) {
            menu.add_gear_sound_row(sound, game_page);
        }
        if let (Some(sound), Some(video)) = (pages[1], pages[0]) {
            menu.add_audio_device_row(sound, video);
        }
        if let (Some(video), Some(game_page)) = (pages[0], pages[3]) {
            menu.add_fullscreen_row(video, game_page);
            menu.add_fps_rows(video, game_page);
        }
        for w in [menu.main, difficulty, options, save, load_wnd, profiles_wnd, new_profile_wnd, new_profile_alone].into_iter().flatten() {
            menu.register(game, w);
        }
        for p in pages.iter().flatten() {
            menu.register(game, *p);
        }
        // `MainMenuUI::GameDataSetup`: версия — заголовок окна; профиль — `OnCurProfileChanged`.
        if let Some(v) = menu.main.and_then(|m| menu.ui.find(m, "wndVersion")) {
            menu.ui.wnds[v].caption = crate::RELEASE.into();
        }
        menu.profile_label();
        // `RequestDifficultyWnd::GameDataSetup`: список уровней.
        menu.difficulty = difficulty.and_then(|d| Some((d, menu.ui.find(d, "cbDifficultyLevels")?)));
        if let Some((d, _)) = menu.difficulty {
            let edit = new_profile_wnd.and_then(|w| menu.ui.find(w, "editName"));
            let check = pages[2].and_then(|p| menu.ui.find(p, "checkMouseFlipY"));
            let label = pages[3].and_then(|p| menu.ui.find(p, "lblGameDifficulty"));
            menu.build_new_game(game, d, edit, check, label);
        }
        // Настройки: вкладки и раскладка клавиш внутри «Управления» (`ControlOptionsWnd::GameDataSetup`).
        if let Some(o) = options {
            let tabs = TABS.map(|(name, _)| menu.ui.find(o, name));
            let mut list = None;
            if let (Some(ctrl), Some(b)) = (pages[2], bind) {
                menu.ui.wnds[b].parent = Some(ctrl);
                menu.ui.wnds[ctrl].children.insert(0, b);
                menu.register(game, b);
                list = menu.ui.find(b, "lstBindings");
            }
            menu.options = Some(Options { wnd: o, tabs, pages, cur: None, last: 0, list, rows: Vec::new(), scroll: 0.0, capture: None, bindings_changed: false, video_bar: Default::default(), video_base: HashMap::new() });
            menu.build_bind_rows();
        }
        // Титры (`CreditsWnd::GameDataSetup`, `LoadPageInfo`).
        if let Some(w) = credits_wnd {
            // `ItemModelWnd::CreateFromPattern`: портрет первым ребёнком. Событий кадра окну не дают
            // (`SetEventsForWindow` нет) — само не вращается, крутится только мышью.
            let portrait = menu.ui.find(w, "wndPortrait").map(|p| {
                let m = menu.ui.from_pattern(p, "ItemModelWnd");
                menu.ui.move_first(w, m);
                let mut v = super::model::ModelWnd::item(&menu.ui, m);
                v.rotate = false;
                // `m_bAutosized` у оригинала включён, но сдвиг по габаритам считается только при показе окна
                // (`OnBeforeAddToWndStation`), а титры начинаются с перерыва без модели (`StartShowingPages`), и
                // `SetModelByName` сдвиг не трогает: модели всегда стоят в `ModelTranslation` образца (#75).
                v.autosized = false;
                v
            });
            let text = menu.ui.find(w, "wndText");
            let path = game.config_str("pathToCredits").unwrap_or("data\\if\\dialogs\\credits.xml").to_string();
            let doc = super::game_path(game, &path).and_then(|p| crate::formats::xml::load(&p).ok());
            let root = doc.as_ref().map(|d| if d.name.eq_ignore_ascii_case("Credits") { d } else { d.child("Credits").unwrap_or(d) });
            let num = |e: &crate::formats::xml::Element, k: &str, d: f32| e.attr(k).and_then(|v| v.trim().parse().ok()).unwrap_or(d);
            let break_time = root.map_or(0.5, |r| num(r, "breakTime", 0.5));
            let pages = root
                .and_then(|r| r.child("Pages"))
                .map(|p| {
                    p.children_named("Page")
                        .map(|e| Page {
                            text: e.attr("text").unwrap_or("").to_string(),
                            font_size: num(e, "fontSize", 12.0),
                            show_time: num(e, "showTime", 3.0),
                            model: e.attr("modelName").unwrap_or("").to_string(),
                            skin: num(e, "modelSkin", 0.0) as usize,
                            cfg: num(e, "modelCfg", 0.0) as usize,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let sounds = ["breakSoundFile", "showSoundFile", "ambientSoundFile", "musicFile"].map(|k| root.and_then(|r| r.attr(k)).unwrap_or("").trim().to_string());
            let back = [menu.ui.icon_at("CreditsBg", 0), menu.ui.icon_at("CreditsBg", 1)];
            let pointer = menu.ui.icon("CreditsPointer");
            menu.credits = Some(Credits { wnd: w, text, pages, break_time, cur: None, in_break: false, start: 0.0, back, pointer, portrait, rand: crate::combat::Rand::new(1), sounds, switch: None, ambient: None });
        }
        // Заготовки строк списка сохранений — не окна (`SaveButton::LoadPattern` их вынимает).
        for (w, save) in [(menu.save, true), (menu.load, false)] {
            let Some(w) = w else { continue };
            let find = |n: &str| menu.ui.find(w, n);
            if let (Some(list), Some(b), Some(nm), Some(tm)) = (find("wndSaveList"), find("SaveButton"), find("wndSaveName"), find("wndTime")) {
                let lb = menu.ui.wnds[list].bounds;
                let bb = menu.ui.wnds[b].bounds;
                let mut name = menu.ui.wnds[nm].clone();
                let mut time = menu.ui.wnds[tm].clone();
                for p in [&mut name, &mut time] {
                    p.bounds.x -= bb.x;
                    p.bounds.y -= bb.y;
                    p.children.clear();
                    p.parent = None;
                }
                let bw = &menu.ui.wnds[b];
                let disabled = bw.attr("textColorDisabled").and_then(|c| u32::from_str_radix(c.trim(), 16).ok()).unwrap_or(0xFF8F_8F8F);
                let sl = SaveList { wnd: list, btn: Rect::new(bb.x - lb.x, bb.y - lb.y, bb.w, bb.h), name, time, colors: (bw.text_color, disabled), rows: Vec::new(), sel: None, scroll: 0.0, last: (-1.0, None) };
                if save { menu.save_list = Some(sl) } else { menu.load_list = Some(sl) }
            }
        }
        menu.shots = [menu.save, menu.load].map(|w| w.and_then(|w| menu.ui.find(w, "wndScreenshot")));
        for w in [menu.save, menu.load].into_iter().flatten() {
            // Окно снимка — вынуто, пока снимка нет.
            for name in ["SaveButton", "wndTime", "wndSaveName", "wndScreenshot"] {
                if let Some(c) = menu.ui.find(w, name) {
                    menu.ui.detach(c);
                }
            }
        }
        menu.build_avatar(game);
        // Сохранений нет: «Загрузить» и «Удалить» выключены (`OnSaveSelectionChange` без выбора).
        for (w, name) in [(menu.load, "btnLoad"), (menu.save, "btnDelete")] {
            if let Some(b) = w.and_then(|w| menu.ui.find(w, name)) {
                menu.ui.wnds[b].style |= WS_DISABLE;
            }
        }
        menu
    }

    /// Окна своих классов в дереве `w`: кнопки, флажки, ползунки, списки — их подписи и рамки
    /// рисует меню (`ButtonWnd::OnPaint`, `CheckWnd`, `SliderWnd`, `ComboBoxWnd`).
    fn register(&mut self, game: &Game, w: usize) {
        let mut stack = vec![w];
        while let Some(id) = stack.pop() {
            stack.extend(self.ui.wnds[id].children.iter().copied());
            let wnd = &self.ui.wnds[id];
            let kind = match wnd.class.as_str() {
                "ButtonWnd" => Kind::Button,
                "CheckWnd" => Kind::Check(wnd.attr("isChecked").is_some_and(|v| v.trim() == "1")),
                "SliderWnd" => Kind::Slider { min: 0, max: 10, cur: 0 },
                "ComboBoxWnd" => Kind::Combo(Combo { wnd: Some(id), items: Vec::new(), sel: 0, open: false, top: 0 }),
                // Списки раскладки и сейвов — свои (`BindKeysList`, `SaveList`: строки — окна), не списки строк.
                "StringsListBoxWnd" if wnd.name != "lstBindings" && wnd.name != "wndSaveList" => Kind::List { items: Vec::new(), sel: None, last: (-1.0, None) },
                "EditWnd" => Kind::Edit(String::new()),
                _ => continue,
            };
            let images = (wnd.attr("btnIsImaged").is_some_and(|v| v.trim() == "1")).then(|| ["btnImage", "btnImageDown", "btnImageIn", "btnImageDisabled"].map(|k| wnd.attr(k).and_then(|p| super::game_path(game, p))));
            let caption = std::mem::take(&mut self.ui.wnds[id].caption);
            self.ui.wnds[id].style |= WS_NOFRAME;
            self.widgets.insert(id, Widget { kind, caption, images, id: 0 });
        }
    }

    // ---------------------------------------------------------------- окна

    fn wnd_of(&self, top: Top) -> Option<usize> {
        match top {
            Top::Main => self.main,
            Top::Difficulty => self.difficulty.map(|d| d.0),
            Top::Game => Some(self.game_wnd),
            Top::Options => self.options.as_ref().map(|o| o.wnd),
            Top::Save => self.save,
            Top::Load => self.load,
            Top::Credits => self.credits.as_ref().map(|c| c.wnd),
            Top::Profiles => self.profiles_wnd,
            Top::Avatar => self.avatar.as_ref().map(|a| a.wnd),
            Top::NewProfile => self.new_profile_wnd,
        }
    }

    fn show(&mut self, game: &Game, top: Top) {
        let Some(w) = self.wnd_of(top) else { return };
        let root = self.ui.root;
        self.ui.detach(w);
        self.ui.wnds[w].parent = Some(root);
        self.ui.wnds[root].children.insert(0, w);
        self.shown.retain(|&t| t != top);
        self.shown.push(top);
        self.on_show(game, top);
    }

    fn hide(&mut self, top: Top) {
        if let Some(w) = self.wnd_of(top) {
            self.ui.detach(w);
        }
        if top == Top::Game {
            self.ui.detach(self.net.wnd);
        }
        // `CreditsWnd::OnAfterRemoveFromWndStation` → `StopAllSoundsAndMusic`: музыка — снова игры.
        if top == Top::Credits && self.shown.contains(&Top::Credits) {
            if let Some(c) = self.credits.as_mut() {
                for k in [c.switch.take(), c.ambient.take()].into_iter().flatten() {
                    self.ui.stop_sound(k);
                }
                self.credits_music.push(None);
            }
        }
        self.shown.retain(|&t| t != top);
        self.pressed = None;
        self.tracking = None;
    }

    fn top(&self) -> Option<Top> {
        self.shown.last().copied()
    }

    /// Открыто ли что-нибудь.
    pub fn open(&self) -> bool {
        !self.shown.is_empty() || self.msgbox.is_some()
    }

    /// Меню в игре открыто: игра стоит (`SetGameMenuMode`, модальное окно).
    pub fn pauses(&self) -> bool {
        self.in_game && self.open()
    }

    /// Под меню игры — плёнка (`OnChangeGameMenuMode`: `BWFadeIn`), кроме меню гибели (`m_bIsPlayerDead`).
    pub fn film(&self) -> bool {
        self.pauses() && !self.shown.is_empty() && self.tree.at(&self.min).name != "DeathMenu"
    }

    /// Главное меню на карте `mainmenu` (`OnChangeMode` с импульсом 1).
    pub fn open_main(&mut self, game: &Game) {
        self.in_game = false;
        self.close_all();
        self.show(game, Top::Main);
        // `ProfileManager::Init`: профилей нет — сразу окно нового профиля (`IW_WND_NEW_PROFILE_ALONE`), отменить
        // его нельзя, пока профиль не создан: без профиля игре некуда писать сейвы.
        if self.profile.is_none() {
            self.show_new_profile(game);
        }
    }

    /// Окно нового профиля: поверх окна профилей — `IW_WND_NEW_PROFILE`, иначе — `IW_WND_NEW_PROFILE_ALONE`
    /// (`ProfileManager::Init`, `DeleteProfile`: `IW_WND_NEW_PROFILE_ALONE - changeProfileVisible`).
    fn show_new_profile(&mut self, game: &Game) {
        let over_profiles = self.shown.contains(&Top::Profiles);
        self.new_profile_wnd = self.new_profile_wnds[usize::from(!over_profiles)];
        self.show(game, Top::NewProfile);
    }

    /// Новая игра началась: окна меню закрыты.
    pub fn start_game(&mut self) {
        self.coop_status = None;
        self.in_game = true;
        self.close_all();
    }

    fn close_all(&mut self) {
        for t in self.shown.clone() {
            self.hide(t);
        }
        if let Some((m, _)) = self.msgbox.take() {
            m.close(&mut self.ui);
        }
    }

    /// Меню в игре на уровне `level` («main» или «DeathMenu», `ShowGameMenu`/`PrepareMenuForShow`).
    pub fn open_game_menu(&mut self, game: &Game, level: &str) {
        let Some(path) = self.tree.path_to(level) else { return };
        if self.tree.at(&path).children.is_empty() {
            return;
        }
        // «Сохранить» выключено, пока скрипты не разрешают (`IsSaveAllowed`, `SetMenuLevel`).
        let (allowed, guest) = (self.save_allowed, self.net_guest);
        for c in self.tree.at_mut(&path).children.iter_mut() {
            match c.name {
                "SaveGame" => c.disabled = !allowed || guest,
                "Load Game" | "Load Last Game" => c.disabled = guest,
                _ => {}
            }
        }
        // У гибели «Загрузить» видны, только если есть сохранения; «Начать сначала» — всегда.
        if level == "DeathMenu" {
            let has_saves = if self.net_host { crate::netsave::latest(&self.root_dir).is_some() } else { self.profile.as_ref().is_some_and(|p| !crate::save::list(game, &self.root_dir, p, false).is_empty()) };
            self.respawn_at = self.net_guest.then_some(self.clock + RESPAWN_WAIT);
            self.respawn_shown = -1;
            let death = self.tree.at_mut(&path);
            // Гость сетевой игры: загрузок и «Начать сначала» нет — «Возродиться» и выход (`MULTYPLAYER-TODO.md`, «Респавн»).
            let guest = self.net_guest;
            for c in &mut death.children {
                match c.name {
                    "Load Game" | "Load Last Game" => c.visible = has_saves && !guest,
                    "Start Game From Begin" => c.visible = !guest,
                    RESPAWN => {
                        c.visible = guest;
                        c.disabled = guest;
                    }
                    _ => {}
                }
            }
        }
        self.cur = path.clone();
        self.min = path;
        self.show(game, Top::Game);
    }

    fn on_show(&mut self, game: &Game, top: Top) {
        match top {
            Top::Game => self.layout_game_menu(game),
            Top::Difficulty => {
                self.fill_difficulty();
                self.fill_new_game();
            }
            Top::Avatar => self.avatar_fill(),
            Top::Options => {
                let last = self.options.as_ref().map_or(0, |o| o.last);
                self.set_tab(Some(last));
            }
            // `StartShowingPages`: первая страница, сначала перерыв.
            Top::Credits => {
                let clock = self.clock;
                if let Some(c) = self.credits.as_mut() {
                    c.cur = (!c.pages.is_empty()).then_some(0);
                    c.in_break = true;
                    c.start = clock;
                }
                self.update_credits();
                // `DoBreak` (звук смены), `PlayAmbientSound`, `PlayMusic` (свой файл музыкой, вид музыки — `CUSTOM`).
                self.credits_switch();
                if let Some(c) = self.credits.as_mut() {
                    if !c.sounds[2].is_empty() {
                        c.ambient = Some(self.ui.play_file(&c.sounds[2], true));
                    }
                    if !c.sounds[3].is_empty() {
                        self.credits_music.push(Some(c.sounds[3].clone()));
                    }
                }
            }
            Top::Save | Top::Load => self.refresh_saves(game, top),
            Top::Profiles => self.fill_profiles(game),
            // `NewProfileWnd::OnBeforeAddToWndStation`: имя по умолчанию; без профиля отменить нельзя.
            Top::NewProfile => {
                let name = self.default_profile_name(game);
                let w = self.new_profile_wnd;
                self.set_edit(w.and_then(|w| self.ui.find(w, "editName")), name);
                if let Some(b) = w.and_then(|w| self.ui.find(w, "btnCancel")) {
                    if self.profile.is_some() {
                        self.ui.wnds[b].style &= !WS_DISABLE;
                    } else {
                        self.ui.wnds[b].style |= WS_DISABLE;
                    }
                }
            }
            _ => {}
        }
    }

    /// `RequestDifficultyWnd::FillDifficultyLevelsList`: уровни по именам строк, выбран текущий.
    fn fill_difficulty(&mut self) {
        let Some((_, cb)) = self.difficulty else { return };
        let names: Vec<String> = self.level_names.clone();
        let sel = self.settings.difficulty.min(names.len().saturating_sub(1));
        if let Some(Widget { kind: Kind::Combo(c), .. }) = self.widgets.get_mut(&cb) {
            c.items = names.iter().enumerate().map(|(i, n)| (i as i32, String::new(), n.clone())).collect();
            c.sel = sel;
        }
    }

    /// `GameMenuWnd::RecalcLayout`: окно заново из пунктов текущего уровня.
    fn layout_game_menu(&mut self, game: &Game) {
        let gm = self.game_wnd;
        self.portraits.clear();
        for c in self.ui.wnds[gm].children.clone() {
            self.widgets.remove(&c);
            self.ui.detach(c);
        }
        let mut logo = blank("ImageWnd", { let l = crate::ui::layout::get(); Rect::new(l.game_menu_logo_x0, 8.0, l.game_menu_logo_sz.0, l.game_menu_logo_sz.1) }, WS_IS_VISIBLE, "defaultWnd");
        logo.image = self.ui.icon("ExMachinaLogo");
        logo.color = 0xFFFF_FFFF;
        self.ui.add(logo, gm);
        let frame_w = self.ui.pane_bar_used("PaneMenu", 0);
        let width = self.ui.wnds[gm].bounds.w;
        let base_x = frame_w + 18.0;
        let base_w = width - base_x * 2.0;
        let mut y = 88.0;
        let items = self.tree.at(&self.cur).children.clone();
        for (j, item) in items.iter().enumerate() {
            if !item.visible {
                continue;
            }
            let (mut x0, mut w, mut h) = (base_x, base_w, crate::ui::layout::get().game_menu_item_h);
            let caption = match item.name {
                "" => String::new(),
                RESPAWN => match self.respawn_at {
                    Some(t) => trf("menu.respawn_in", &[("s", &((t - self.clock).ceil().max(1.0) as i32))]),
                    None => tr("menu.respawn").to_string(),
                },
                n => self.ui.string(n),
            };
            match item.ctrl {
                Ctrl::Blank => h = 24.0,
                Ctrl::Label => {
                    let (tw, th) = self.ui.measure(&caption, 0, 0, 0.0);
                    w = tw + 2.0;
                    x0 = (base_w - tw) * 0.5 + base_x;
                    h = th;
                }
                Ctrl::Line => {
                    x0 = frame_w;
                    w = width - frame_w * 2.0;
                    h = self.ui.panes.get("PaneLineMenu").and_then(|p| p.frame[0]).map_or(3.0, |f| self.ui.frames[f].bar_width);
                }
                Ctrl::Button => {}
            }
            match item.ctrl {
                Ctrl::Button => {
                    let mut emboss = blank("Wnd", Rect::new(x0 - 2.0, y - 2.0, w + 4.0, h + 4.0), 0x300, "PaneEmboss");
                    emboss.pane_flags = 7;
                    self.ui.add(emboss, gm);
                    let style = if item.disabled { WS_DISABLE | WS_IS_VISIBLE | 0xC00 } else { 0x43E00 };
                    let mut b = blank("ButtonWnd", Rect::new(x0, y, w, h), style, "PaneBtnGray1");
                    b.format = text::TF_CENTER;
                    b.caption = caption;
                    b.attrs.insert("index".into(), j.to_string());
                    let id = self.ui.add(b, gm);
                    self.ui.move_first(gm, id);
                    let caption = std::mem::take(&mut self.ui.wnds[id].caption);
                    self.ui.wnds[id].style |= WS_NOFRAME;
                    self.widgets.insert(id, Widget { kind: Kind::Button, caption, images: None, id: item.id });
                }
                Ctrl::Label => {
                    let mut l = blank("Wnd", Rect::new(x0, y, w, h), WS_NOFRAME | 0x100 | WS_IS_VISIBLE | 0xC00, "defaultWnd");
                    l.caption = caption;
                    let id = self.ui.add(l, gm);
                    self.ui.move_first(gm, id);
                }
                Ctrl::Blank => {
                    let id = self.ui.add(blank("Wnd", Rect::new(x0, y, w, h), WS_NOFRAME, "defaultWnd"), gm);
                    self.ui.move_first(gm, id);
                }
                Ctrl::Line => {
                    let id = self.ui.add(blank("LineWnd", Rect::new(x0, y, w, h), WS_IS_VISIBLE, "PaneLineMenu"), gm);
                    self.ui.move_first(gm, id);
                }
            }
            // Между двумя соседними не пустыми пунктами — 16.
            let gap = if item.ctrl != Ctrl::Blank && items.get(j + 1).is_some_and(|n| n.ctrl != Ctrl::Blank) { 16.0 } else { 0.0 };
            y += gap + h;
        }
        // «Назад» — кроме уровня гибели и нижнего уровня.
        if self.tree.at(&self.cur).name != "DeathMenu" && self.cur != self.min {
            if !items.is_empty() {
                y += 32.0;
            }
            let mut b = blank("ButtonWnd", Rect::new(base_x, y, base_w, 32.0), 0x43E00 | WS_NOFRAME, "PaneBtnGray1");
            b.format = text::TF_CENTER;
            let id = self.ui.add(b, gm);
            let caption = self.ui.string("Back");
            self.widgets.insert(id, Widget { kind: Kind::Button, caption, images: None, id: 102 });
        }
        let mut bottom = 0.0f32;
        for &c in &self.ui.wnds[gm].children {
            let b = self.ui.wnds[c].bounds;
            bottom = bottom.max(b.y + b.h);
        }
        if bottom != 0.0 {
            bottom += frame_w + 30.0;
        }
        let b = &mut self.ui.wnds[gm].bounds;
        b.h = bottom;
        let (sw, sh) = crate::ui::layout::space();
        b.x = (sw - b.w) * 0.5;
        b.y = (sh - b.h) * 0.5;
        self.layout_net_players();
        let _ = game;
    }

    // ---------------------------------------------------------------- настройки

    /// Имена уровней сложности для списков (строки по `Name`).
    fn names_of_levels(&self, game: &Game) -> Vec<String> {
        game.difficulty.levels.iter().map(|l| self.ui.string(&l.name)).collect()
    }

    /// `OptionsWnd::SetCurTab` / `ShowOptionWindowForTab`: прежняя страница вынимается, новая — первым
    /// ребёнком окна.
    fn set_tab(&mut self, tab: Option<usize>) {
        let Some(o) = self.options.as_mut() else { return };
        if let Some(c) = o.cur {
            if let Some(p) = o.pages[c] {
                self.ui.detach(p);
            }
        }
        o.cur = tab;
        if let Some(t) = tab {
            o.last = t;
            if let Some(p) = o.pages[t] {
                let w = o.wnd;
                self.ui.wnds[p].parent = Some(w);
                self.ui.wnds[w].children.insert(0, p);
            }
        }
        // `OptionTabButton::Select`: панель выбранной и невыбранной вкладки.
        let tabs = o.tabs;
        for (i, b) in tabs.iter().enumerate() {
            if let Some(b) = *b {
                self.ui.wnds[b].pane = if tab == Some(i) { "PaneBtnOptionsSel" } else { "PaneBtnOptionsUnsel" }.into();
            }
        }
        if let Some(t) = tab {
            self.update_page(t);
        }
    }

    /// Места своей строки «флажок + ползунок» по строке-образцу ползунка оригинала (`prev` — кнопка «−», `slider`):
    /// флажок встаёт на место «−» шириной кнопки, «−» и ползунок сдвигаются вправо на неё, ползунок ужат на неё же,
    /// «+» — на своём месте. Порядок: флажок, «−», ползунок, «+» (x, ширина). В HD CR это 867/912/957 (210)/1167,
    /// в интерфейсе оригинала — 446/478/510 (149)/659 (#96: числа не зашиты, раскладка берётся из окон).
    fn slider_row_places(&self, page: usize, prev: &str, slider: &str, next: &str) -> [(f32, f32); 4] {
        let rect = |name: &str| self.ui.find(page, name).map(|w| self.ui.wnds[w].bounds);
        let (Some(p), Some(s), Some(n)) = (rect(prev), rect(slider), rect(next)) else { return [(0.0, 0.0); 4] };
        [(p.x, p.w), (p.x + p.w, p.w), (s.x + p.w, s.w - p.w), (n.x, n.w)]
    }

    /// Свои строки вкладки «Игра» под «Автоподсказками» — флажки «Динамическая смена времени суток», под ней «Постоянная
    /// смена времени суток» (issue #72) и «Смена погоды» (№279; у оригинала нет): копии флажка, тиснения и подписи на 1–3 шага строк
    /// ниже (шаг — от «Реплик в бою» до «Автоподсказок»).
    fn add_day_cycle_row(&mut self, page: usize) {
        let (Some(check), Some(replies)) = (self.ui.find(page, "checkAutoHelp"), self.ui.find(page, "lblNumReplies")) else { return };
        let dy = self.ui.wnds[check].bounds.y - self.ui.wnds[replies].bounds.y;
        for (row, caption, k) in [("DayCycle", tr("game.day_cycle"), 1.0), ("DaySmooth", tr("game.day_smooth"), 2.0), ("WeatherChange", tr("game.weather_change"), 3.0)] {
            // Флажок — раньше тиснения, как в `gameoptionswnd.xml`: первый ребёнок рисуется сверху, а тиснение поверх
            // непрозрачного флажка легло бы на него светлым квадратом (issue #25).
            for (from, prefix) in [("checkAutoHelp", "check"), ("emboss_checkAutoHelp", "emboss_check"), ("lblAutoHelp", "lbl")] {
                let Some(src) = self.ui.find(page, from) else { continue };
                let mut w = self.ui.wnds[src].clone();
                (w.name, w.children) = (format!("{prefix}{row}"), Vec::new());
                w.bounds.y += dy * k;
                if prefix == "lbl" {
                    w.caption = caption.into();
                }
                self.ui.add(w, page);
            }
        }
    }

    /// Выпадающий список под деформацией машин, оформленный как выбор сложности.
    fn add_gravity_row(&mut self, page: usize) {
        let [Some(difficulty), Some(replies), Some(help), Some(deform)] =
            ["lblGameDifficulty", "lblNumReplies", "lblAutoHelp", "lblDeform"].map(|name| self.ui.find(page, name)) else { return };
        let y = |id: usize| self.ui.wnds[id].bounds.y;
        let dy = y(deform) + (y(help) - y(replies)) - y(difficulty);
        for (from, name) in [("cbGameDifficulty", "cbGravity"), ("emboss_cbGameDifficulty", "emboss_cbGravity"), ("lblGameDifficulty", "lblGravity")] {
            let Some(src) = self.ui.find(page, from) else { continue };
            let mut wnd = self.ui.wnds[src].clone();
            (wnd.name, wnd.children) = (name.into(), Vec::new());
            wnd.attrs.remove("id");
            wnd.bounds.y += dy;
            if name == "lblGravity" {
                wnd.caption = tr("game.gravity").into();
            }
            self.ui.add(wnd, page);
        }
    }

    /// Флажки смены суток по настройкам: «Плавная» выключена, пока не включена динамическая (как «В фоне» у
    /// ограничителя кадров).
    fn update_day_rows(&mut self) {
        let s = &self.settings;
        let (cycle, smooth, change) = (s.day_cycle, s.day_smooth, s.weather_change);
        self.set_check(self.page_child(3, "checkDayCycle"), cycle);
        self.set_check(self.page_child(3, "checkDaySmooth"), smooth);
        self.set_check(self.page_child(3, "checkWeatherChange"), change);
        if let Some(w) = self.page_child(3, "checkDaySmooth") {
            if cycle {
                self.ui.wnds[w].style &= !WS_DISABLE;
            } else {
                self.ui.wnds[w].style |= WS_DISABLE;
            }
        }
    }

    /// Своя строка вкладки «Игра» под «сменой суток» — ползунок угла обзора камеры игрока (issue #67, у оригинала нет):
    /// копии строки «Реплик в бою» (ползунок, кнопки, подпись) на пять шагов строк ниже, подпись — с числом.
    fn add_fov_row(&mut self, page: usize) {
        let (Some(check), Some(replies)) = (self.ui.find(page, "checkAutoHelp"), self.ui.find(page, "lblNumReplies")) else { return };
        let dy = (self.ui.wnds[check].bounds.y - self.ui.wnds[replies].bounds.y) * 5.0;
        for (from, name) in [("sliderNumReplies", "sliderFov"), ("btnNumRepliesPrev", "btnFovPrev"), ("btnNumRepliesNext", "btnFovNext"), ("lblNumReplies", "lblFov")] {
            let Some(src) = self.ui.find(page, from) else { continue };
            let mut w = self.ui.wnds[src].clone();
            (w.name, w.children) = (name.into(), Vec::new());
            w.bounds.y += dy;
            self.ui.add(w, page);
        }
    }

    /// Своя строка вкладки «Игра» под углом обзора — «Деформация машин» (`deform.rs`, решение пользователя 02.11.2026, у
    /// оригинала нет): флажок и ползунок силы, как строки «Графики» (`add_fps_rows`): флажок — копия «Автоподсказок»,
    /// кнопки и ползунок — копии «Реплик в бою», сдвинутые вправо на ширину флажка; на шесть шагов строк ниже «Реплик».
    fn add_deform_row(&mut self, page: usize) {
        let (Some(check), Some(replies)) = (self.ui.find(page, "checkAutoHelp"), self.ui.find(page, "lblNumReplies")) else { return };
        let step = self.ui.wnds[check].bounds.y - self.ui.wnds[replies].bounds.y;
        let y = self.ui.wnds[replies].bounds.y + step * 6.0;
        let [c, p, s, n] = self.slider_row_places(page, "btnNumRepliesPrev", "sliderNumReplies", "btnNumRepliesNext");
        // Как в `gameoptionswnd.xml` и `add_day_cycle_row`: флажок — раньше тиснения (первый ребёнок рисуется сверху).
        let parts = [
            ("checkAutoHelp", "checkDeform", c),
            ("emboss_checkAutoHelp", "emboss_checkDeform", c),
            ("btnNumRepliesPrev", "btnDeformPrev", p),
            ("sliderNumReplies", "sliderDeform", s),
            ("btnNumRepliesNext", "btnDeformNext", n),
            ("lblNumReplies", "lblDeform", (-1.0, -1.0)),
        ];
        for (from, name, (x, w)) in parts {
            let Some(src) = self.ui.find(page, from) else { continue };
            let mut wnd = self.ui.wnds[src].clone();
            (wnd.name, wnd.children) = (name.into(), Vec::new());
            wnd.bounds.y = y;
            if x >= 0.0 {
                (wnd.bounds.x, wnd.bounds.w) = (x, w);
            }
            self.ui.add(wnd, page);
        }
    }

    /// Флажок, ползунок и подпись деформации машин по настройкам.
    fn update_deform_row(&mut self) {
        let (min, max) = (crate::deform::POWER_MIN as i32, crate::deform::POWER_MAX as i32);
        let v = (self.settings.deform_power as i32).clamp(min, max);
        self.set_check(self.page_child(3, "checkDeform"), self.settings.deform);
        self.set_slider(self.page_child(3, "sliderDeform"), min, max, v);
        if let Some(l) = self.page_child(3, "lblDeform") {
            self.ui.wnds[l].caption = trf("game.deform", &[("v", &v)]);
        }
    }

    /// Ползунок и подпись угла обзора по настройкам.
    fn update_fov_row(&mut self) {
        let fov = self.settings.fov.round() as i32;
        self.set_slider(self.page_child(3, "sliderFov"), crate::settings::FOV_MIN as i32, crate::settings::FOV_MAX as i32, fov);
        if let Some(l) = self.page_child(3, "lblFov") {
            self.ui.wnds[l].caption = trf("game.fov", &[("v", &fov)]);
        }
    }

    /// Свои строки «Графики» под опциями (issue #26): «Огран. FPS» и «В фоне» — флажок (копия флажка вкладки «Игра»)
    /// и ползунок с кнопками (копии яркости), подпись — с числом. Места строк ставит `update_page`.
    fn add_fps_rows(&mut self, video: usize, game_page: usize) {
        let src = |m: &Self, page: usize, name: &str| m.ui.find(page, name);
        let [c, p, s, n] = self.slider_row_places(video, "btnGammaPrev", "sliderGamma", "btnGammaNext");
        for (row, label) in [("Ambient", tr("gfx.ambient")), ("Ao", tr("gfx.ambient_occlusion")), ("GodRays", tr("gfx.god_rays")), ("ShadowDist", tr("gfx.shadow_dist")), ("FpsLimit", tr("gfx.fps_limit")), ("FpsBg", tr("gfx.fps_bg")), ("RayTrace", tr("gfx.ray_tracing")), ("Halo", tr("gfx.halo")), ("ChromaticAberration", tr("gfx.chromatic_aberration")), ("MotionBlur", tr("gfx.motion_blur"))] {
            // Как в `gameoptionswnd.xml` и `add_day_cycle_row`: первый ребёнок рисуется сверху.
            // Тиснение должно оставаться под флажком, иначе закрывает его светлым квадратом (№79).
            let parts = [
                (game_page, "checkAutoHelp", format!("check{row}"), c),
                (game_page, "emboss_checkAutoHelp", format!("emboss_check{row}"), c),
                (video, "btnGammaPrev", format!("btn{row}Prev"), p),
                (video, "sliderGamma", format!("slider{row}"), s),
                (video, "btnGammaNext", format!("btn{row}Next"), n),
                (video, "lblGamma", format!("lbl{row}"), (-1.0, -1.0)),
            ];
            for (page, from, name, (x, w)) in parts {
                if NO_CHECK.contains(&row) && from.contains("check") {
                    continue;
                }
                if NO_SLIDER.contains(&row) && matches!(from, "btnGammaPrev" | "sliderGamma" | "btnGammaNext") {
                    continue;
                }
                let Some(s) = src(self, page, from) else { continue };
                let mut wnd = self.ui.wnds[s].clone();
                (wnd.name, wnd.children) = (name, Vec::new());
                if x >= 0.0 && !NO_CHECK.contains(&row) {
                    (wnd.bounds.x, wnd.bounds.w) = (x, w);
                }
                if from == "lblGamma" {
                    wnd.caption = label.into();
                }
                self.ui.add(wnd, video);
            }
        }
        // Дополнительные списки: копии строки сглаживания, место ставит `update_page`.
        for slot in ["Fog", "CloudShadows", "VolClouds", "Materials"] {
            for from in ["cbAntialiasing", "emboss_cbAntialiasing", "lblAntialiasing"] {
                let Some(s) = src(self, video, from) else { continue };
                let mut wnd = self.ui.wnds[s].clone();
                (wnd.name, wnd.children) = (from.replace("Antialiasing", slot), Vec::new());
                self.ui.add(wnd, video);
            }
        }
        // В строках с флажком список начинается сразу справа от него.
        for (cb, _, emboss) in GFX_SLOTS {
            let Some((check, check_emboss)) = gfx_combo_check(cb) else { continue };
            if let Some(list) = src(self, video, cb) {
                for (from, name) in [("checkAutoHelp", check), ("emboss_checkAutoHelp", check_emboss)] {
                    let Some(s) = src(self, game_page, from) else { continue };
                    let mut wnd = self.ui.wnds[s].clone();
                    (wnd.name, wnd.children) = (name.into(), Vec::new());
                    (wnd.bounds.x, wnd.bounds.w) = c;
                    self.ui.add(wnd, video);
                }
                // Левый край списка — сразу за флажком (колонка флажков строк выше), правый — прежний.
                let shift = c.0 + c.1 - self.ui.wnds[list].bounds.x;
                for name in [cb, emboss] {
                    if let Some(l) = src(self, video, name) {
                        self.ui.wnds[l].bounds.x += shift;
                        self.ui.wnds[l].bounds.w -= shift;
                    }
                }
            }
        }
    }

    /// Строка «Полный экран» под разрешением (issue #68): флажок (копия флажка вкладки «Игра») и подпись (копия
    /// яркости); под ней — «Верт. синхронизация» так же (№146) и место строк ограничителя (`add_fps_rows`), строки
    /// ниже сдвинуты на `SCREEN_ROWS` шагов. «Применить» и черта над ним убраны (решение пользователя 02.11.2026):
    /// режим меняется сразу, строки опций занимают и их место — низ области (`wndLine2`) — низ рамки кнопки.
    fn add_fullscreen_row(&mut self, video: usize, game_page: usize) {
        let (Some(res), Some(gamma), Some(line2)) = (self.ui.find(video, "lblResolution"), self.ui.find(video, "lblGamma"), self.ui.find(video, "wndLine2")) else { return };
        let (res_y, row_y, line_y) = (self.ui.wnds[res].bounds.y, self.ui.wnds[gamma].bounds.y, self.ui.wnds[line2].bounds.y);
        let step = row_y - res_y;
        for c in self.ui.wnds[video].children.clone() {
            let y = self.ui.wnds[c].bounds.y;
            if y > res_y + step / 2.0 && y < line_y {
                self.ui.wnds[c].bounds.y += step * SCREEN_ROWS.len() as f32;
            }
        }
        if let Some(e) = self.ui.find(video, "emboss_btnApply") {
            let b = self.ui.wnds[e].bounds;
            self.ui.wnds[line2].bounds.y = b.y + b.h;
        }
        for name in ["wndLine2", "btnApply", "emboss_btnApply"] {
            if let Some(w) = self.ui.find(video, name) {
                self.ui.show(w, false);
            }
        }
        // Как в `add_fps_rows`: тиснение — под флажком.
        let [c, ..] = self.slider_row_places(video, "btnGammaPrev", "sliderGamma", "btnGammaNext");
        for (row, y, caption) in [("FullScreen", row_y, tr("gfx.fullscreen")), ("VSync", row_y + step, tr("gfx.vsync"))] {
            let parts = [
                (game_page, "checkAutoHelp", format!("check{row}"), c),
                (game_page, "emboss_checkAutoHelp", format!("emboss_check{row}"), c),
                (video, "lblGamma", format!("lbl{row}"), (-1.0, -1.0)),
            ];
            for (page, from, name, (x, w)) in parts {
                let Some(s) = self.ui.find(page, from) else { continue };
                let mut wnd = self.ui.wnds[s].clone();
                (wnd.name, wnd.children) = (name, Vec::new());
                wnd.bounds.y = y;
                if x >= 0.0 {
                    (wnd.bounds.x, wnd.bounds.w) = (x, w);
                } else {
                    wnd.caption = caption.into();
                }
                self.ui.add(wnd, video);
            }
        }
    }

    /// Строка «Звук переключения передач» вкладки «Звук» под «Громкостью речи» (№135, у оригинала нет): флажок и ползунок
    /// громкости, как «Деформация машин»: флажок — копия флажка вкладки «Игра», кнопки, ползунок и подпись — копии строки
    /// громкости речи, сдвинутые вправо на ширину флажка; шаг — от «Музыки» до «Эффектов».
    fn add_gear_sound_row(&mut self, sound: usize, game_page: usize) {
        let (Some(music), Some(fx), Some(speech)) = (self.ui.find(sound, "lblMusicVolume"), self.ui.find(sound, "lblEffectsVolume"), self.ui.find(sound, "lblSpeakVolume")) else { return };
        let y = self.ui.wnds[speech].bounds.y + (self.ui.wnds[fx].bounds.y - self.ui.wnds[music].bounds.y);
        // Как в `add_fps_rows`: тиснение — под флажком.
        let [c, p, s, n] = self.slider_row_places(sound, "btnSpeakVolumePrev", "sliderSpeakVolume", "btnSpeakVolumeNext");
        let parts = [
            (game_page, "checkAutoHelp", "checkGearSound", c),
            (game_page, "emboss_checkAutoHelp", "emboss_checkGearSound", c),
            (sound, "btnSpeakVolumePrev", "btnGearSoundPrev", p),
            (sound, "sliderSpeakVolume", "sliderGearSound", s),
            (sound, "btnSpeakVolumeNext", "btnGearSoundNext", n),
            (sound, "lblSpeakVolume", "lblGearSound", (-1.0, -1.0)),
        ];
        for (page, from, name, (x, w)) in parts {
            let Some(s) = self.ui.find(page, from) else { continue };
            let mut wnd = self.ui.wnds[s].clone();
            (wnd.name, wnd.children) = (name.into(), Vec::new());
            wnd.bounds.y = y;
            if x >= 0.0 {
                (wnd.bounds.x, wnd.bounds.w) = (x, w);
            }
            self.ui.add(wnd, sound);
        }
    }

    /// Строка «Устройство вывода» вкладки «Звук» под щелчком передач (№322, у оригинала нет): список, тиснение и подпись
    /// — копии строки разрешения вкладки «Графика»; подпись — по левому краю подписей громкости, шаг — от «Музыки» до
    /// «Эффектов». Строится до `add_fullscreen_row`: та двигает строки «Графики».
    fn add_audio_device_row(&mut self, sound: usize, video: usize) {
        let (Some(music), Some(fx), Some(gear)) = (self.ui.find(sound, "lblMusicVolume"), self.ui.find(sound, "lblEffectsVolume"), self.ui.find(sound, "lblGearSound")) else { return };
        let (Some(res_lbl), Some(res_cb)) = (self.ui.find(video, "lblResolution"), self.ui.find(video, "cbResolution")) else { return };
        let y = self.ui.wnds[gear].bounds.y + (self.ui.wnds[fx].bounds.y - self.ui.wnds[music].bounds.y);
        // Список и тиснение — на своём месте строки разрешения относительно её подписи.
        let dx = self.ui.wnds[music].bounds.x - self.ui.wnds[res_lbl].bounds.x;
        let dy = y - self.ui.wnds[res_cb].bounds.y;
        let lbl_dy = y - self.ui.wnds[res_lbl].bounds.y;
        for (from, name) in [("cbResolution", "cbAudioDevice"), ("emboss_cbResolution", "emboss_cbAudioDevice"), ("lblResolution", "lblAudioDevice")] {
            let Some(s) = self.ui.find(video, from) else { continue };
            let mut wnd = self.ui.wnds[s].clone();
            (wnd.name, wnd.children) = (name.into(), Vec::new());
            wnd.bounds.x += dx;
            wnd.bounds.y += if from == "lblResolution" { lbl_dy } else { dy };
            if from == "lblResolution" {
                wnd.caption = tr("sound.device").into();
            }
            self.ui.add(wnd, sound);
        }
    }

    /// Флажок, ползунок и подпись щелчка передач по настройкам.
    fn update_gear_sound_row(&mut self) {
        let (min, max) = (crate::settings::GEAR_VOLUME_MIN as i32, crate::settings::GEAR_VOLUME_MAX as i32);
        let v = (self.settings.gear_sound_volume as i32).clamp(min, max);
        self.set_check(self.page_child(1, "checkGearSound"), self.settings.gear_sound);
        self.set_slider(self.page_child(1, "sliderGearSound"), min, max, v);
        if let Some(l) = self.page_child(1, "lblGearSound") {
            self.ui.wnds[l].caption = trf("sound.gear_volume", &[("v", &v)]);
        }
    }

    /// Предел ползунков ограничителя: частота монитора (не меньше `FPS_MIN`).
    pub fn set_refresh_rate(&mut self, hz: u32) {
        self.refresh_hz = hz.max(crate::graphics::FPS_MIN);
    }

    /// Строки лучей и ограничителя по настройкам: флажки, ползунки 60…частота монитора (без вертикальной
    /// синхронизации — до `FPS_MAX_FREE`), подписи с числом; «В фоне» — сама по себе (№146).
    fn update_fps_rows(&mut self) {
        let g = self.settings.graphics;
        let max = if g.vsync { self.refresh_hz } else { crate::graphics::FPS_MAX_FREE.max(self.refresh_hz) } as i32;
        let min = crate::graphics::FPS_MIN as i32;
        let (rays_min, rays_max) = (crate::graphics::GOD_RAYS_MIN as i32, crate::graphics::GOD_RAYS_MAX as i32);
        let (amb_min, amb_max) = (crate::graphics::AMBIENT_MIN as i32, crate::graphics::AMBIENT_MAX as i32);
        let (sh_min, sh_max) = (crate::graphics::SHADOW_DIST_MIN as i32, crate::graphics::SHADOW_DIST_MAX as i32);
        let ambient = g.lighting == crate::graphics::Lighting::Enhanced;
        let rows = [
            ("Ambient", tr("gfx.ambient"), ambient, g.lighting_power, true, (amb_min, amb_max), "%"),
            ("Ao", tr("gfx.ambient_occlusion"), g.ao, g.ao_power, true, (crate::graphics::AO_MIN as i32, crate::graphics::AO_MAX as i32), "%"),
            ("GodRays", tr("gfx.god_rays"), g.god_rays, g.god_rays_power, true, (rays_min, rays_max), "%"),
            ("MotionBlur", tr("gfx.motion_blur"), g.motion_blur, g.motion_blur_power, true, (crate::graphics::MOTION_BLUR_MIN as i32, crate::graphics::MOTION_BLUR_MAX as i32), "%"),
            ("ShadowDist", tr("gfx.shadow_dist"), true, g.shadow_distance, true, (sh_min, sh_max), tr("gfx.metres")),
            ("FpsLimit", tr("gfx.fps_limit"), g.fps_on, g.fps, true, (min, max), ""),
            ("FpsBg", tr("gfx.fps_bg"), g.bg_on, g.bg_fps, true, (min, max), ""),
        ];
        for (row, label, on, value, enabled, (min, max), unit) in rows {
            self.set_check(self.page_child(0, &format!("check{row}")), on);
            let v = (value as i32).clamp(min, max);
            self.set_slider(self.page_child(0, &format!("slider{row}")), min, max, v);
            if let Some(l) = self.page_child(0, &format!("lbl{row}")) {
                self.ui.wnds[l].caption = format!("{label}: {v}{unit}");
            }
            for part in ["check", "slider", "btn"] {
                let names: Vec<String> = if part == "btn" { vec![format!("btn{row}Prev"), format!("btn{row}Next")] } else { vec![format!("{part}{row}")] };
                for n in names {
                    if let Some(w) = self.page_child(0, &n) {
                        if enabled {
                            self.ui.wnds[w].style &= !WS_DISABLE;
                        } else {
                            self.ui.wnds[w].style |= WS_DISABLE;
                        }
                    }
                }
            }
        }
        let ray_supported = crate::graphics::ray_tracing_supported();
        self.set_check(self.page_child(0, "checkRayTrace"), g.ray_traced());
        self.set_check(self.page_child(0, "checkHalo"), g.halo);
        self.set_check(self.page_child(0, "checkChromaticAberration"), g.chromatic_aberration);
        self.set_check(self.page_child(0, "checkVolClouds"), g.vol_clouds);
        for (name, enabled) in [
            ("checkRayTrace", ray_supported),
            ("cbVolClouds", g.vol_clouds),
        ] {
            if let Some(w) = self.page_child(0, name) {
                if enabled {
                    self.ui.wnds[w].style &= !WS_DISABLE;
                } else {
                    self.ui.wnds[w].style |= WS_DISABLE;
                }
            }
        }
        // Трассировка включена — список «Отражения» погашен: лучи заменяют его целиком (решение пользователя 10.11.2026).
        let at = crate::graphics::CHOICES.iter().position(|c| c.key == "exm_reflections");
        let slot = at.and_then(|i| GFX_SLOTS.get(i));
        for name in slot.map(|(cb, lbl, emboss)| vec![*cb, *lbl, *emboss]).unwrap_or_default() {
            if let Some(w) = self.page_child(0, name) {
                if g.ray_traced() {
                    self.ui.wnds[w].style |= WS_DISABLE;
                } else {
                    self.ui.wnds[w].style &= !WS_DISABLE;
                }
            }
        }
    }

    fn page_child(&self, tab: usize, name: &str) -> Option<usize> {
        let p = self.options.as_ref()?.pages[tab]?;
        self.ui.find(p, name)
    }

    fn set_slider(&mut self, id: Option<usize>, min: i32, max: i32, cur: i32) {
        if let Some(Widget { kind: Kind::Slider { min: a, max: b, cur: c }, .. }) = id.and_then(|i| self.widgets.get_mut(&i)) {
            (*a, *b) = (min, max.max(min));
            *c = cur.clamp(*a, *b);
        }
    }

    fn slider(&self, id: Option<usize>) -> i32 {
        match id.and_then(|i| self.widgets.get(&i)).map(|w| &w.kind) {
            Some(Kind::Slider { cur, .. }) => *cur,
            _ => 0,
        }
    }

    fn set_check(&mut self, id: Option<usize>, on: bool) {
        if let Some(Widget { kind: Kind::Check(c), .. }) = id.and_then(|i| self.widgets.get_mut(&i)) {
            *c = on;
        }
    }

    fn set_combo(&mut self, id: Option<usize>, items: Vec<String>, sel: usize) {
        if let Some(Widget { kind: Kind::Combo(c), .. }) = id.and_then(|i| self.widgets.get_mut(&i)) {
            c.items = items.into_iter().enumerate().map(|(i, n)| (i as i32, String::new(), n)).collect();
            c.sel = sel;
        }
    }

    /// Страница — по настройкам (`UpdateControls` вкладок).
    /// Строки вкладки «Графика» сверху вниз: разрешение, строки под ним (`SCREEN_ROWS`), яркость, видимые опции
    /// движка — окна каждой строки.
    fn video_rows(&self) -> Vec<Vec<usize>> {
        let checks: Vec<Vec<String>> = CHECK_ROWS.iter().map(|r| ["emboss_check", "check", "slider", "lbl"].iter().map(|p| format!("{p}{r}")).chain([format!("btn{r}Prev"), format!("btn{r}Next")]).collect()).collect();
        let check = |name: &str| checks[CHECK_ROWS.iter().position(|r| *r == name).unwrap()].iter().map(String::as_str).collect::<Vec<_>>();
        let flags: Vec<[String; 3]> = SCREEN_ROWS.iter().map(|r| [format!("check{r}"), format!("emboss_check{r}"), format!("lbl{r}")]).collect();
        let mut names: Vec<Vec<&str>> = vec![vec!["cbResolution", "emboss_cbResolution", "lblResolution"]];
        for (row, flag) in SCREEN_ROWS.iter().zip(&flags) {
            names.push(if CHECK_ROWS.contains(row) { check(row) } else { flag.iter().map(String::as_str).collect() });
        }
        names.push(vec!["sliderGamma", "btnGammaPrev", "btnGammaNext", "lblGamma"]);
        // Строки опций — в порядке мест (`gfx_order`).
        for row in gfx_order() {
            names.push(match row {
                // Флажки и их списки прокручиваются одной строкой.
                Ok(i) => GFX_SLOTS.get(i).map_or(Vec::new(), |s| {
                    let mut v = vec![s.0, s.1, s.2];
                    if let Some((check, emboss)) = gfx_combo_check(s.0) {
                        v.extend([check, emboss]);
                    }
                    v
                }),
                Err(name) => check(name),
            });
        }
        names.into_iter().map(|row| row.into_iter().filter_map(|n| self.page_child(0, n)).collect::<Vec<_>>()).filter(|r| !r.is_empty()).collect()
    }

    /// Место окна страницы «Графика» без прокрутки.
    fn video_y(&self, name: &str) -> Option<f32> {
        let w = self.page_child(0, name)?;
        Some(self.options.as_ref().and_then(|o| o.video_base.get(&w).copied()).unwrap_or(self.ui.wnds[w].bounds.y))
    }

    /// Область строк «Графики» в окне страницы: верх первой строки, низ (спрятанная черта `wndLine2`, её место ставит
    /// `add_fullscreen_row`), правый край (конец черты `wndLine1`) и шаг строк («разрешение → полный экран»).
    fn video_area(&self) -> Option<(f32, f32, f32, f32)> {
        let line = |n: &str| self.page_child(0, n).map(|w| self.ui.wnds[w].bounds);
        let (top, second, line1, line2) = (self.video_y("lblResolution")?, self.video_y("lblFullScreen")?, line("wndLine1")?, line("wndLine2")?);
        Some((top, line2.y, line1.x + line1.w, second - top))
    }

    /// Окна строк «Графики» — на места без прокрутки (перед раскладкой страницы).
    fn video_unscroll(&mut self) {
        let Some(o) = self.options.as_mut() else { return };
        for (&w, &y) in &o.video_base {
            self.ui.wnds[w].bounds.y = y;
        }
        o.video_base.clear();
    }

    /// После раскладки «Графики»: места строк запомнены, полоса — по их числу (видна всегда, выключена, пока строки
    /// влезают; просьба тестировщика, issue #24), строки сдвинуты прокруткой.
    fn video_layout(&mut self) {
        let rows = self.video_rows();
        let base: HashMap<usize, f32> = rows.iter().flatten().map(|&w| (w, self.ui.wnds[w].bounds.y)).collect();
        let Some(o) = self.options.as_mut() else { return };
        o.video_base = base;
        let Some((top, bottom, _, step)) = self.video_area() else { return };
        let o = self.options.as_mut().unwrap();
        let pos = o.video_bar.pos();
        // Видно — целое число строк, как рисует `video_bar_rect`: иначе дробный остаток области прибавлялся к ходу полосы,
        // позиция округлялась до строки вниз, и последняя строка не показывалась (пользователь 02.11.2026).
        let fit = if step > 0.0 { ((bottom - top) / step).floor() * step } else { bottom - top };
        o.video_bar.set_content(fit, rows.len() as f32 * step);
        o.video_bar.set_pos(pos);
        self.video_apply();
    }

    /// Прокрутка «Графики» — целыми строками: строки сдвинуты, не влезшие между чертами спрятаны.
    fn video_apply(&mut self) {
        let Some((top, bottom, _, step)) = self.video_area() else { return };
        let rows = self.video_rows();
        let Some(o) = self.options.as_mut() else { return };
        let pos = if step > 0.0 { (o.video_bar.pos() / step).round() * step } else { 0.0 };
        if !o.video_bar.dragging() {
            o.video_bar.set_pos(pos);
        }
        let base = o.video_base.clone();
        for row in rows {
            let first = row.iter().filter_map(|w| base.get(w)).fold(f32::MAX, |a, &b| a.min(b)) - pos;
            let shown = first >= top - 0.5 && first + step <= bottom + 0.5;
            for w in row {
                if let Some(&y) = base.get(&w) {
                    self.ui.wnds[w].bounds.y = y - pos;
                }
                self.ui.show(w, shown);
            }
        }
    }

    /// Полоса «Графики» на экране, если открыта эта вкладка: справа от списков, высотой в строки, что влезают.
    fn video_bar_rect(&self) -> Option<Rect> {
        let o = self.options.as_ref().filter(|o| o.cur == Some(0) && self.top() == Some(Top::Options))?;
        let p = self.scroll_pane.as_ref()?;
        let page = o.pages[0]?;
        let (top, bottom, right, step) = self.video_area()?;
        let r = self.ui.screen_rect(page);
        let fit = ((bottom - top) / step.max(1.0)).floor();
        Some(Rect::new(r.x + right - p.width(), r.y + top, p.width(), fit * step - 6.0))
    }

    /// Мышь у полосы «Графики»: нажатие, протяжка, колесо над строками. `true` — забрала.
    fn video_mouse(&mut self, x: f32, y: f32, action: &str, steps: f32) -> bool {
        let Some(bar) = self.video_bar_rect() else { return false };
        let step = self.video_area().map_or(51.0, |a| a.3);
        let page = self.options.as_ref().and_then(|o| o.pages[0]).map(|w| self.ui.screen_rect(w));
        let (Some(p), Some(o)) = (self.scroll_pane.as_ref(), self.options.as_mut()) else { return false };
        let took = match action {
            "down" => o.video_bar.press(p, &bar, x, y),
            "move" => o.video_bar.motion(p, &bar, y),
            "up" => {
                let was = o.video_bar.dragging();
                o.video_bar.release();
                was
            }
            "wheel" => {
                // Открытый список листается сам, страница под ним стоит (issue #68).
                let open = self.widgets.values().any(|w| matches!(&w.kind, Kind::Combo(c) if c.open));
                let over = !open && page.is_some_and(|r| inside(&Rect::new(r.x, bar.y, bar.x + bar.w - r.x, bar.h), x, y));
                if over && o.video_bar.enabled() {
                    let pos = o.video_bar.pos() - steps.signum() * step;
                    o.video_bar.set_pos(pos);
                }
                false
            }
            _ => false,
        };
        self.video_apply();
        took
    }

    fn update_page(&mut self, tab: usize) {
        let s = self.settings.clone();
        match tab {
            0 => {
                self.video_unscroll();
                // `InitResolutionControls` + `UpdateResolutionControls`: режимы экрана, выбран текущий.
                let mut modes = self.modes.clone();
                if !modes.contains(&(s.width, s.height)) {
                    modes.push((s.width, s.height));
                }
                let sel = modes.iter().position(|&m| m == (s.width, s.height)).unwrap_or(0);
                let names = modes.iter().map(|(w, h)| format!("{w}x{h}")).collect();
                self.set_combo(self.page_child(0, "cbResolution"), names, sel);
                // Ползунок гаммы — яркость (`graphics.rs`).
                self.set_slider(self.page_child(0, "sliderGamma"), 0, 100, (s.graphics.brightness * 100.0).round() as i32);
                if let Some(l) = self.page_child(0, "lblGamma") {
                    self.ui.wnds[l].caption = tr("gfx.brightness").into();
                }
                // Списки опций оригинала движок не делает: их строки занимают опции движка (`graphics::CHOICES`) по
                // порядку, лишние и дальность обзора спрятаны. Шаг строк в разметке неровный (у списка воды отступ
                // больше) — строки встают под яркостью через шаг «разрешение → полный экран». Отсчёт — от строк, которые
                // здесь не двигаются: от окон опций (`lblGraphicQuality`) раскладка уезжала при каждом вызове.
                let top = |m: &Self, name: &str| m.page_child(0, name).map(|w| m.ui.wnds[w].bounds.y);
                let (first, step) = match (top(self, "lblResolution"), top(self, "lblFullScreen"), top(self, "lblGamma")) {
                    (Some(r), Some(f), Some(g)) => (g + (f - r), f - r),
                    _ => (0.0, 0.0),
                };
                for (i, (cb, lbl, emboss)) in GFX_SLOTS.iter().enumerate() {
                    if let (Some(y), true) = (top(self, lbl), step > 0.0) {
                        let dy = first + step * gfx_row(Ok(i)) as f32 - y;
                        for name in [cb, lbl, emboss] {
                            if let Some(w) = self.page_child(0, name) {
                                self.ui.wnds[w].bounds.y += dy;
                            }
                        }
                    }
                    let choice = crate::graphics::CHOICES.get(i);
                    for name in [cb, lbl, emboss] {
                        if let Some(w) = self.page_child(0, name) {
                            self.ui.show(w, choice.is_some());
                        }
                    }
                    let Some(c) = choice else { continue };
                    if let Some(l) = self.page_child(0, lbl) {
                        self.ui.wnds[l].caption = tr(c.text).into();
                    }
                    if let Some((check, check_emboss)) = gfx_combo_check(cb) {
                        let y = top(self, lbl);
                        for name in [check, check_emboss] {
                            if let (Some(w), Some(y)) = (self.page_child(0, name), y) {
                                self.ui.wnds[w].bounds.y = y;
                            }
                        }
                        if check == "checkSun" {
                            self.set_check(self.page_child(0, check), s.graphics.sun);
                        }
                    }
                    let shown = c.shown();
                    let at = shown.iter().position(|&v| v == (c.get)(&s.graphics)).unwrap_or(0);
                    self.set_combo(self.page_child(0, cb), shown.iter().map(|&v| crate::graphics::value_name(c, v)).collect(), at);
                }
                // Строки «флажок + ползунок» — на свои места (`gfx_row`, под разрешением — `SCREEN_ROWS`) тем же шагом.
                if step > 0.0 {
                    let screen = top(self, "lblResolution").unwrap_or(0.0);
                    for row in CHECK_ROWS {
                        let y = match SCREEN_ROWS.iter().position(|r| *r == row) {
                            Some(i) => screen + step * (i + 1) as f32,
                            None => first + step * gfx_row(Err(row)) as f32,
                        };
                        for part in ["emboss_check", "check", "slider", "lbl", "btnPrev", "btnNext"] {
                            let name = match part {
                                "btnPrev" => format!("btn{row}Prev"),
                                "btnNext" => format!("btn{row}Next"),
                                _ => format!("{part}{row}"),
                            };
                            if let Some(w) = self.page_child(0, &name) {
                                self.ui.wnds[w].bounds.y = y;
                            }
                        }
                    }
                }
                self.update_fps_rows();
                for name in ["sliderFarDistance", "btnFarDistancePrev", "btnFarDistanceNext", "lblFarDistance"] {
                    if let Some(w) = self.page_child(0, name) {
                        self.ui.show(w, false);
                    }
                }
                self.set_check(self.page_child(0, "checkFullScreen"), s.fullscreen);
                self.set_check(self.page_child(0, "checkVSync"), s.graphics.vsync);
                self.video_layout();
            }
            1 => {
                self.set_slider(self.page_child(1, "sliderMusicVolume"), 0, 100, s.music);
                self.set_slider(self.page_child(1, "sliderEffectsVolume"), 0, 100, s.effects);
                self.set_slider(self.page_child(1, "sliderSpeakVolume"), 0, 100, s.speech);
                self.update_gear_sound_row();
                // Устройства — на каждый показ вкладки (могли подключить новое); выбранного нет в системе — строкой списка.
                self.audio_devices = crate::sound::Sound::output_devices();
                if !s.audio_device.is_empty() && !self.audio_devices.contains(&s.audio_device) {
                    self.audio_devices.push(s.audio_device.clone());
                }
                let sel = self.audio_devices.iter().position(|d| *d == s.audio_device).map_or(0, |i| i + 1);
                let names = std::iter::once(tr("sound.device_default").to_string()).chain(self.audio_devices.iter().cloned()).collect();
                self.set_combo(self.page_child(1, "cbAudioDevice"), names, sel);
            }
            2 => {
                let (lo, hi) = (self.sens_range.0, self.sens_range.1);
                self.set_slider(self.page_child(2, "sliderMouseSensitivity"), (lo * 100.0) as i32, (hi * 100.0) as i32, (s.mouse_sensitivity * 100.0) as i32);
                self.set_check(self.page_child(2, "checkMouseFlipY"), s.flip_y);
                self.set_check(self.page_child(2, "checkMouseFlipX"), s.flip_x);
                self.refresh_bind_rows();
            }
            3 => {
                let names = self.level_names.clone();
                self.set_combo(self.page_child(3, "cbGameDifficulty"), names, s.difficulty);
                let gravity = vec!["ComRem".into(), tr("game.gravity_original").into()];
                self.set_combo(self.page_child(3, "cbGravity"), gravity, usize::from(s.gravity == crate::physics::Gravity::Original));
                self.set_slider(self.page_child(3, "sliderNumReplies"), 0, 100, (s.replies * 100.0).round() as i32);
                self.set_check(self.page_child(3, "checkAutoHelp"), s.autohelp);
                self.update_day_rows();
                self.update_fov_row();
                self.update_deform_row();
            }
            _ => {}
        }
    }

    /// `BindKeysList::CreateItems`: строка на импульс — подпись слева, две кнопки наборов справа,
    /// чётные строки — с полосой фона.
    fn build_bind_rows(&mut self) {
        let Some(list) = self.options.as_ref().and_then(|o| o.list) else { return };
        // Строки — без места полосы прокрутки (`ListBoxWnd::RecalcLayout`: строк больше, чем видно).
        let width = self.ui.wnds[list].client().w - self.scroll_pane.as_ref().map_or(0.0, |p| p.width());
        let label_w = BIND_LABEL_PERC * width * 0.01;
        let btn_w = (width - label_w) * 0.5;
        let stripe = self.ui.icon("BindKeysLineBg");
        let mut rows = Vec::new();
        for (i, &imp) in IMPULSES_FOR_EDIT.iter().enumerate() {
            let mut row = Vec::new();
            let mut bg = blank("Wnd", Rect::new(0.0, 0.0, width, crate::ui::layout::get().bind_item_h), 0x300, "defaultWnd");
            bg.pane_flags = 0;
            if i % 2 == 1 {
                bg.back = stripe.clone();
                bg.color = 0xFFFF_FFFF;
            }
            row.push(self.ui.add(bg, list));
            let mut label = blank("Wnd", Rect::new(0.0, 0.0, label_w, crate::ui::layout::get().bind_item_h), WS_NOFRAME | 0x100 | WS_IS_VISIBLE | 0x800, "defaultWnd");
            label.caption = self.ui.string(imp);
            label.font = 1;
            let l = self.ui.add(label, list);
            self.ui.move_first(list, l);
            row.push(l);
            for set in 0..2 {
                let mut b = blank("ButtonWnd", Rect::new(label_w + set as f32 * btn_w, 0.0, btn_w, crate::ui::layout::get().bind_item_h), 0x43E00 | WS_NOFRAME, "defaultBtn");
                b.format = text::TF_CENTER;
                b.font = 1;
                let id = self.ui.add(b, list);
                self.ui.move_first(list, id);
                self.widgets.insert(id, Widget { kind: Kind::Key { impulse: imp, keys: Vec::new() }, caption: String::new(), images: None, id: set });
                row.push(id);
            }
            rows.push(row);
        }
        if let Some(o) = self.options.as_mut() {
            o.rows = rows;
        }
        self.refresh_bind_rows();
    }

    /// Наборы клавиш строк по раскладке (последние два, `TrimToShownKeySets`) и места строк по прокрутке.
    fn refresh_bind_rows(&mut self) {
        let Some(o) = self.options.as_ref() else { return };
        let (rows, scroll) = (o.rows.clone(), o.scroll);
        for (i, row) in rows.iter().enumerate() {
            let y = i as f32 * crate::ui::layout::get().bind_item_h - scroll;
            for &w in row {
                self.ui.wnds[w].bounds.y = y;
            }
            let imp = IMPULSES_FOR_EDIT[i];
            let mut sets = self.bindings.keys_for(imp);
            while sets.len() > 2 {
                sets.remove(0);
            }
            for (set, &w) in row[2..].iter().enumerate() {
                let keys = sets.get(set).cloned().unwrap_or_default();
                let caption = self.bind_text(&keys);
                if let Some(Widget { kind: Kind::Key { keys: k, .. }, caption: c, .. }) = self.widgets.get_mut(&w) {
                    *k = keys;
                    *c = caption;
                }
            }
        }
    }

    /// Список раскладки, если открыта вкладка «Управление».
    fn bind_list(&self) -> Option<usize> {
        self.options.as_ref().filter(|o| o.cur == Some(2) && self.top() == Some(Top::Options)).and_then(|o| o.list)
    }

    /// Наибольшая прокрутка списка раскладки.
    fn scroll_max(&self, list: usize) -> f32 {
        (IMPULSES_FOR_EDIT.len() as f32 * crate::ui::layout::get().bind_item_h - self.ui.wnds[list].bounds.h).max(0.0)
    }

    fn scroll_to(&mut self, pos: f32) {
        let Some(l) = self.bind_list() else { return };
        let max = self.scroll_max(l);
        if let Some(o) = self.options.as_mut() {
            o.scroll = crate::cpp::clamp(pos, 0.0, max);
        }
        self.refresh_bind_rows();
    }

    /// Места частей полосы на экране (`ScrollWnd::RecalcLayot`, `GetBodyRect`, `GetThumbRect`): кнопка
    /// вверх, тело, бегунок, кнопка вниз.
    fn scroll_rects(&self, list: usize) -> Option<[Rect; 4]> {
        let p = self.scroll_pane.as_ref()?;
        let r = self.ui.screen_rect(list);
        let w = p.width();
        let x = r.x + r.w - w;
        let prev = Rect::new(x + (w - p.btn.0) * 0.5, r.y, p.btn.0, p.btn.1);
        let next = Rect::new(prev.x, r.y + r.h - p.btn.1, p.btn.0, p.btn.1);
        let body = Rect::new(x + (w - p.bar_width) * 0.5, r.y + p.btn.1, p.bar_width, r.h - p.btn.1 * 2.0);
        let max = self.scroll_max(list);
        let cur = if max > 0.0 { self.options.as_ref().map_or(0.0, |o| o.scroll) / max } else { 0.0 };
        let thumb = Rect::new(x + (w - p.thumb.0) * 0.5, body.y + (body.h - p.thumb.1) * cur, p.thumb.0, p.thumb.1);
        Some([prev, body, thumb, next])
    }

    /// Нажатие на полосу: кнопки — на строку, бегунок — тянуть, тело — на страницу. `true` — попало.
    fn scroll_press(&mut self, x: f32, y: f32) -> bool {
        let Some(l) = self.bind_list() else { return false };
        let Some([prev, body, thumb, next]) = self.scroll_rects(l) else { return false };
        let pos = self.options.as_ref().map_or(0.0, |o| o.scroll);
        let page = self.ui.wnds[l].bounds.h;
        if inside(&prev, x, y) {
            self.scroll_to(pos - crate::ui::layout::get().bind_item_h);
        } else if inside(&next, x, y) {
            self.scroll_to(pos + crate::ui::layout::get().bind_item_h);
        } else if inside(&thumb, x, y) {
            self.scroll_drag = Some(y - thumb.y);
        } else if inside(&body, x, y) {
            self.scroll_to(if y < thumb.y { pos - page } else { pos + page });
        } else {
            return false;
        }
        true
    }

    /// Бегунок тянется: верх бегунка в `top` (координаты экрана).
    fn drag_scroll(&mut self, top: f32) {
        let Some(l) = self.bind_list() else { return };
        let (Some([_, body, thumb, _]), max) = (self.scroll_rects(l), self.scroll_max(l)) else { return };
        let span = (body.h - thumb.h).max(1.0);
        self.scroll_to((top - body.y) / span * max);
    }

    /// `ScrollWnd::OnPaint` и кнопки: тело панелью полосы, бегунок картинкой, кнопки — панелями по состоянию.
    fn paint_scroll(&self, list: usize, out: &mut Vec<Sprite>) {
        let (Some(p), Some(rects)) = (self.scroll_pane.as_ref(), self.scroll_rects(list)) else { return };
        let screen = Rect::new(0.0, 0.0, self.ui.width, self.ui.height);
        let [prev, body, thumb, next] = rects;
        self.ui.paint_pane_state(&p.bar_pane, 7, 0, &body, 0xFFFF_FFFF, &screen, &screen, out);
        if thumb.h <= body.h {
            self.ui.imaged(&screen, &screen, &thumb, 0xFFFF_FFFF, p.thumb_tex.clone(), [0.0, 0.0, 1.0, 1.0], out);
        }
        for (r, pane) in [(prev, &p.prev_pane), (next, &p.next_pane)] {
            let state = if inside(&r, self.mouse.0, self.mouse.1) { 2 } else { 0 };
            self.ui.paint_pane_state(pane, 7, state, &r, 0xFFFF_FFFF, &screen, &screen, out);
        }
    }

    /// `KeySetButton::SetBindText`: «Ctrl + Shift + A», пустой набор — «---».
    fn bind_text(&self, keys: &[String]) -> String {
        let names: Vec<String> = keys.iter().map(|k| self.ui.string(k)).filter(|n| !n.is_empty()).collect();
        if names.is_empty() { "---".into() } else { names.join(" + ") }
    }

    /// `BindKeysList::ProcessBinding`: кнопка поймала набор клавиш.
    fn process_binding(&mut self, game: &Game, btn: usize, keys: Vec<String>) {
        let Some(Widget { kind: Kind::Key { impulse, keys: prev }, .. }) = self.widgets.get(&btn) else { return };
        let (impulse, prev) = (*impulse, prev.clone());
        let existing = self.bindings.impulse_for(&keys).map(str::to_string);
        match existing.as_deref() {
            Some(e) if e == impulse => {}
            None => self.rebind(impulse, &prev, &keys),
            Some(e) if FREELY_REPLACEABLE.contains(&e) => {
                self.bindings.unbind(e, &keys);
                self.rebind(impulse, &prev, &keys);
            }
            Some(e) if !IMPULSES_FOR_EDIT.contains(&e) => {
                let text = self.ui.string("BINDKEYS_MSG_RESERVED");
                self.ask(game, &text, MB_OK, Ask::Info);
            }
            Some(e) => {
                let name = format!("\"{}\"", self.ui.string(e));
                if self.bindings.keys_for(e).len() > 1 {
                    let text = self.ui.string("BINDKEYS_MSG_EXISTS").replacen("%s", &name, 1);
                    self.ask(game, &text, 2, Ask::TakeKeys { impulse, existing: e.to_string(), keys, prev });
                } else {
                    let text = self.ui.string("BINDKEYS_MSG_EXISTS_ONLY").replacen("%s", &name, 1);
                    self.ask(game, &text, MB_OK, Ask::Info);
                }
            }
        }
        self.refresh_bind_rows();
    }

    fn rebind(&mut self, impulse: &str, prev: &[String], keys: &[String]) {
        self.bindings.unbind(impulse, prev);
        self.bindings.bind(impulse, keys);
        if let Some(o) = self.options.as_mut() {
            o.bindings_changed = true;
        }
    }

    /// `BindKeysWnd::ApplyBindings` → `SaveToProfile`.
    fn apply_bindings(&mut self) {
        let profile = self.profile.clone().unwrap_or_else(|| "default".into());
        if let Err(e) = self.bindings.save(&self.root_dir, &profile) {
            eprintln!("раскладка не записана: {e}");
        }
        self.saved_bindings = Bindings { list: self.bindings.list.clone() };
        if let Some(o) = self.options.as_mut() {
            o.bindings_changed = false;
        }
        self.acts.push(Act::Bindings);
    }

    fn cancel_bindings(&mut self) {
        self.bindings = Bindings { list: self.saved_bindings.list.clone() };
        if let Some(o) = self.options.as_mut() {
            o.bindings_changed = false;
        }
        self.refresh_bind_rows();
    }

    /// Уйти со вкладки «Управление» или из настроек: изменённая раскладка спрашивает
    /// (`ControlOptionsWnd::ApplyChanges` → `BindKeysWnd::ApplyChanges`).
    fn leave_control(&mut self, game: &Game, after: After) -> bool {
        let changed = self.options.as_ref().is_some_and(|o| o.cur == Some(2) && o.bindings_changed);
        if changed {
            let text = self.ui.string("BindingsChanged");
            self.ask(game, &text, 3, Ask::Bindings(after));
        }
        !changed
    }

    fn go(&mut self, game: &Game, after: After) {
        match after {
            After::Tab(t) => self.set_tab(Some(t)),
            After::CloseOptions => self.close_options(game),
        }
    }

    /// Закрыть настройки (`OptionsWnd` → `OnAfterRemoveFromWndStation`): записать, в игре — снова меню.
    fn close_options(&mut self, game: &Game) {
        self.set_tab(None);
        self.hide(Top::Options);
        self.save_settings();
        if self.in_game {
            self.open_game_menu(game, "main");
        }
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.root_dir, self.profile.as_deref()) {
            eprintln!("настройки не записаны: {e}");
        }
    }

    // ---------------------------------------------------------------- события

    fn ask(&mut self, game: &Game, text: &str, flags: u32, ask: Ask) {
        if let Some((m, _)) = self.msgbox.take() {
            m.close(&mut self.ui);
        }
        if let Some(m) = MsgBox::show(&mut self.ui, game, "", text, flags) {
            self.msgbox = Some((m, ask));
        }
    }

    /// Ответ окна сообщения (номер кнопки: 1 — «Да»/«ОК», 2 — «Нет», 3 — «Отмена»).
    fn answered(&mut self, game: &Game, r: i32) {
        let Some((m, ask)) = self.msgbox.take() else { return };
        m.close(&mut self.ui);
        match ask {
            Ask::Info => {}
            Ask::CoopWait => self.acts.push(Act::CoopCancel),
            Ask::Respawn if r == 1 => self.acts.push(Act::Respawn),
            Ask::Quit if r == 1 => self.acts.push(Act::Quit),
            Ask::QuitToMain if r == 1 => {
                self.close_all();
                self.acts.push(Act::QuitToMainMenu);
            }
            Ask::Bindings(after) => match r {
                1 => {
                    self.apply_bindings();
                    self.go(game, after);
                }
                2 => {
                    self.cancel_bindings();
                    self.go(game, after);
                }
                _ => {}
            },
            Ask::Overwrite { folder, name } if r == 1 => self.finish_save(folder, name),
            Ask::DeleteSave(si) if r == 1 => {
                if crate::save::delete(&si).is_ok() {
                    let top = self.top().unwrap_or(Top::Save);
                    self.refresh_saves(game, top);
                }
            }
            // `DeleteProfile`: папка профиля целиком, с раскладкой и сейвами (№321; до того профиль игры не удалялся).
            Ask::DeleteProfile(name) if r == 1 => {
                if let Err(e) = crate::settings::delete_profile(&self.root_dir, &name) {
                    eprintln!("профиль {name} не удалён: {e}");
                    let text = self.ui.string("ProfileDeleteError");
                    self.ask(game, &text, MB_OK, Ask::Info);
                } else {
                    if self.profile.as_deref() == Some(name.as_str()) {
                        let left = crate::settings::profiles_in(&self.root_dir);
                        match left.first() {
                            Some(first) => self.set_profile(game, &first.clone()),
                            None => {
                                self.profile = None;
                                self.profile_label();
                            }
                        }
                    }
                    self.fill_profiles(game);
                    // Удалён последний: окно нового профиля поверх окна профилей (`IW_WND_NEW_PROFILE`), без отмены.
                    if self.profile.is_none() {
                        self.show_new_profile(game);
                    }
                }
            }
            Ask::TakeKeys { impulse, existing, keys, prev } if r == 1 => {
                self.bindings.unbind(&existing, &keys);
                self.rebind(impulse, &prev, &keys);
                self.refresh_bind_rows();
            }
            _ => {}
        }
    }

    pub fn take_acts(&mut self) -> Vec<Act> {
        std::mem::take(&mut self.acts)
    }

    /// Окно-элемент под точкой среди детей открытого верхнего окна (первый ребёнок — сверху).
    fn widget_at(&self, x: f32, y: f32) -> Option<usize> {
        let top = self.wnd_of(self.top()?)?;
        // Открытый список выше всех.
        for (&id, w) in &self.widgets {
            if let Kind::Combo(c) = &w.kind {
                if c.open && c.hit(&self.ui, x, y).is_some() {
                    return Some(id);
                }
            }
        }
        self.net_hit(x, y).or_else(|| self.hit_in(top, x, y))
    }

    fn hit_in(&self, id: usize, x: f32, y: f32) -> Option<usize> {
        let r = self.ui.screen_rect(id);
        let w = &self.ui.wnds[id];
        // Спрятанное окно мышь не ловит (строки «Графики», ушедшие за черты прокруткой, и спрятанные опции оригинала).
        if !w.visible() {
            return None;
        }
        // Прокручиваемый список рисует строки только в своих границах (`ScrollWnd`): строки, уехавшие за край, мышь не
        // ловят — иначе скрытая строка раскладки под ползунком чувствительности забирала щелчок.
        let clipped = Some(id) == self.bind_list() || self.top().and_then(|t| self.ls_list(t)).is_some_and(|l| l.wnd == id) || self.net_clips(id);
        if clipped && !inside(&r, x, y) {
            return None;
        }
        for &c in &w.children {
            if let Some(h) = self.hit_in(c, x, y) {
                return Some(h);
            }
        }
        (self.widgets.contains_key(&id) && inside(&r, x, y) && w.style & WS_DISABLE == 0).then_some(id)
    }

    /// Мышь (координаты пространства интерфейса): `move`, `down`, `up`, `wheel`.
    pub fn mouse(&mut self, game: &Game, x: f32, y: f32, action: &str, steps: f32) {
        self.mouse = (x, y);
        // Мышь видит только верхнее окно (окно сообщения, иначе верхнее окно меню) — как модальные окна оригинала.
        self.ui.modal = self.msgbox.as_ref().map(|(m, _)| m.wnd).or_else(|| self.top().and_then(|t| self.wnd_of(t)));
        self.ui.pointer(x, y, action);
        if let Some((m, _)) = self.msgbox.as_mut() {
            let down = match action {
                "down" => Some(true),
                "up" => Some(false),
                _ => None,
            };
            if let Some(r) = m.mouse(&self.ui, x, y, down) {
                self.answered(game, r);
            }
            return;
        }
        if let Some(s) = self.tracking {
            self.drag_slider(game, s, x);
        }
        if let Some(grab) = self.scroll_drag {
            self.drag_scroll(y - grab);
        }
        // Кнопка раскладки ждёт клавишу: правая и средняя кнопки мыши — тоже набор (`OnMouseButton1`, `2`).
        if let (Some(btn), "right" | "middle") = (self.options.as_ref().and_then(|o| o.capture), action) {
            let key = if action == "right" { "KEY_RBUTTON" } else { "KEY_MBUTTON" };
            self.options.as_mut().unwrap().capture = None;
            self.process_binding(game, btn, vec![key.to_string()]);
            return;
        }
        if self.video_mouse(x, y, action, steps) || self.net_mouse(x, y, action, steps) {
            return;
        }
        if action == "down" && self.scroll_press(x, y) {
            return;
        }
        if matches!(action, "down" | "wheel") && self.ls_mouse(game, x, y, action, steps) {
            return;
        }
        if action == "up" {
            self.scroll_drag = None;
        }
        match action {
            "down" => {
                // Нажатие мимо открытого списка закрывает его.
                let hit = self.widget_at(x, y);
                let open: Vec<usize> = self.widgets.iter().filter(|(_, w)| matches!(&w.kind, Kind::Combo(c) if c.open)).map(|(&i, _)| i).collect();
                for c in open {
                    if hit != Some(c) {
                        if let Some(Widget { kind: Kind::Combo(cb), .. }) = self.widgets.get_mut(&c) {
                            cb.set_open(&mut self.ui, false);
                        }
                    }
                }
                self.pressed = hit;
                if let Some(id) = hit {
                    self.press(game, id);
                }
            }
            "up" => {
                self.tracking = None;
                let hit = self.widget_at(x, y);
                if let (Some(p), Some(h)) = (self.pressed.take(), hit) {
                    if p == h {
                        self.click(game, h);
                    }
                }
            }
            "wheel" => {
                // Открытый список под мышью листается (колесо вверх — к началу).
                let hit = self.widget_at(x, y);
                if let Some(Widget { kind: Kind::Combo(c), .. }) = hit.and_then(|h| self.widgets.get_mut(&h)) {
                    if c.open {
                        c.scroll(&self.ui, -steps.signum() as i32 * steps.abs().ceil().max(1.0) as i32);
                        return;
                    }
                }
                if let Some(l) = self.bind_list() {
                    if inside(&self.ui.screen_rect(l), x, y) {
                        self.scroll_to(self.options.as_ref().map_or(0.0, |o| o.scroll) - steps * crate::ui::layout::get().bind_item_h);
                    }
                }
            }
            _ => {}
        }
    }

    /// Нажатие кнопки мыши на элементе: флажок переключается сразу (`CheckWnd::OnMouseButton0`),
    /// ползунок начинает тянуться, список открывается или выбирает пункт.
    fn press(&mut self, game: &Game, id: usize) {
        let (x, y) = self.mouse;
        let Some(w) = self.widgets.get_mut(&id) else { return };
        match &mut w.kind {
            Kind::Check(c) => {
                *c = !*c;
                let on = *c;
                self.on_check(id, on);
            }
            Kind::Slider { .. } => {
                self.tracking = Some(id);
                self.drag_slider(game, id, x);
            }
            Kind::Combo(c) => {
                let hit = c.hit(&self.ui, x, y);
                let picked = c.press(&mut self.ui, hit);
                if c.open {
                    let parent = self.ui.wnds[id].parent;
                    if let Some(p) = parent {
                        self.ui.move_first(p, id);
                    }
                }
                if let Some(i) = picked {
                    self.on_combo(id, i);
                }
                self.pressed = None;
            }
            Kind::Key { .. } => {
                // `KeySetButton::OnMouseButton0`: первое нажатие ждёт клавишу, нажатие на ждущую — левая кнопка
                // мыши в набор.
                let waiting = self.options.as_ref().and_then(|o| o.capture);
                self.pressed = None;
                if waiting == Some(id) {
                    self.options.as_mut().unwrap().capture = None;
                    self.process_binding(game, id, vec!["KEY_LBUTTON".to_string()]);
                } else if let Some(o) = self.options.as_mut() {
                    o.capture = Some(id);
                }
            }
            // Строка под мышью — выбранная (`SetCurSel`), второй щелчок по ней вскоре — двойной
            // (`ui_dblClickDelay`): у списка профилей — выбрать профиль.
            Kind::List { items, sel, last } => {
                let r = self.ui.screen_rect(id);
                let font = self.ui.wnds[id].font;
                let row = self.ui.fonts.get(font.max(0) as usize).map_or(20.0, |f| text::extent(f, "Ap").1);
                let edges = self.ui.wnds[id].client_edges;
                let i = ((y - r.y - edges[1]) / row).floor();
                let hit = (i >= 0.0 && (i as usize) < items.len()).then_some(i as usize);
                let double = hit.is_some() && last.1 == hit && self.clock - last.0 < 0.3;
                *last = (self.clock, hit);
                if hit.is_some() {
                    *sel = hit;
                }
                self.pressed = None;
                if self.top() == Some(Top::Profiles) {
                    self.profile_buttons();
                    if double {
                        self.chose_profile(game);
                    }
                }
            }
            Kind::Edit(_) => self.edit_focus = Some(id),
            Kind::Button => {}
        }
    }

    /// `SliderWnd::OnMouseMove`.
    fn drag_slider(&mut self, game: &Game, id: usize, x: f32) {
        let r = self.ui.screen_rect(id);
        let notch = self.slider_ratio * r.h;
        if let Some(Widget { kind: Kind::Slider { min, max, cur }, .. }) = self.widgets.get_mut(&id) {
            let t = ((x - r.x - notch * 0.5) / (r.w - notch).max(1.0)).clamp(0.0, 1.0);
            let v = *min + ((*max - *min) as f32 * t) as i32;
            if v != *cur {
                *cur = v;
                self.on_slider(game, id);
            }
        }
    }

    fn step_slider(&mut self, game: &Game, name: &str, tab: usize, d: i32) {
        let id = self.page_child(tab, name);
        if let Some(Widget { kind: Kind::Slider { min, max, cur }, .. }) = id.and_then(|i| self.widgets.get_mut(&i)) {
            *cur = (*cur + d).clamp(*min, *max);
            self.on_slider(game, id.unwrap());
        }
    }

    /// Ползунок сдвинулся (`SetNotch` → уведомление 5): числа — в настройки.
    fn on_slider(&mut self, _game: &Game, id: usize) {
        let name = self.ui.wnds[id].name.clone();
        let v = self.slider(Some(id));
        let s = &mut self.settings;
        match name.as_str() {
            "sliderMusicVolume" => s.music = v,
            "sliderEffectsVolume" => s.effects = v,
            "sliderSpeakVolume" => s.speech = v,
            "sliderMouseSensitivity" => s.mouse_sensitivity = v as f32 * 0.01,
            "sliderNumReplies" => s.replies = v as f32 * 0.01,
            // Яркость и прочее — сразу (рендер берёт опции графики каждый кадр).
            "sliderGamma" => s.graphics.brightness = v as f32 * 0.01,
            "sliderFpsLimit" => s.graphics.fps = v.max(0) as u32,
            "sliderFpsBg" => s.graphics.bg_fps = v.max(0) as u32,
            "sliderGodRays" => s.graphics.god_rays_power = v.max(0) as u32,
            "sliderMotionBlur" => s.graphics.motion_blur_power = v.max(0) as u32,
            "sliderAo" => s.graphics.ao_power = v.max(0) as u32,
            "sliderAmbient" => s.graphics.lighting_power = v.max(0) as u32,
            "sliderShadowDist" => s.graphics.shadow_distance = crate::graphics::shadow_distance(v.max(0) as u32),
            "sliderFov" => s.fov = v as f32,
            "sliderDeform" => s.deform_power = v.max(0) as u32,
            "sliderGearSound" => s.gear_sound_volume = v.max(0) as u32,
            _ => return,
        }
        if name == "sliderGearSound" {
            self.update_gear_sound_row();
        }
        if name.starts_with("sliderFps") || matches!(name.as_str(), "sliderGodRays" | "sliderMotionBlur" | "sliderAo" | "sliderAmbient" | "sliderShadowDist") {
            self.update_fps_rows();
        }
        if name == "sliderFov" {
            self.update_fov_row();
        }
        if name == "sliderDeform" {
            self.update_deform_row();
        }
        self.acts.push(Act::Settings);
    }

    fn on_check(&mut self, id: usize, on: bool) {
        match self.ui.wnds[id].name.as_str() {
            "checkMouseFlipY" => self.settings.flip_y = on,
            "checkMouseFlipX" => self.settings.flip_x = on,
            "checkAutoHelp" => self.settings.autohelp = on,
            "checkDayCycle" => {
                self.settings.day_cycle = on;
                self.update_day_rows();
            }
            "checkDaySmooth" => self.settings.day_smooth = on,
            "checkWeatherChange" => self.settings.weather_change = on,
            "checkDeform" => self.settings.deform = on,
            "checkGearSound" => self.settings.gear_sound = on,
            "checkCoopTeleport" => self.settings.coop_teleport = on,
            "checkCoopTriggers" => self.settings.coop_triggers = on,
            "checkFpsLimit" => {
                self.settings.graphics.fps_on = on;
                self.update_fps_rows();
            }
            "checkFpsBg" => self.settings.graphics.bg_on = on,
            // Без синхронизации ползунки ограничителя идут выше частоты монитора (`update_fps_rows`).
            "checkVSync" => {
                self.settings.graphics.vsync = on;
                self.update_fps_rows();
            }
            "checkGodRays" => self.settings.graphics.god_rays = on,
            "checkHalo" => self.settings.graphics.halo = on,
            "checkChromaticAberration" => self.settings.graphics.chromatic_aberration = on,
            "checkMotionBlur" => self.settings.graphics.motion_blur = on,
            "checkAo" => self.settings.graphics.ao = on,
            "checkSun" => self.settings.graphics.sun = on,
            "checkVolClouds" => {
                self.settings.graphics.vol_clouds = on;
                self.update_fps_rows();
            }
            "checkRayTrace" => {
                self.settings.graphics.ray_tracing = on;
                self.update_fps_rows();
            }
            "checkAmbient" => self.settings.graphics.lighting = if on { crate::graphics::Lighting::Enhanced } else { crate::graphics::Lighting::Original },
            // `r_fullScreen` — своим флажком (issue #68), режим меняется сразу.
            "checkFullScreen" => {
                self.settings.fullscreen = on;
                self.save_settings();
                return self.acts.push(Act::Video);
            }
            "checkCoopFirst" | "checkCoopResume" => return self.update_new_game(),
            _ => return,
        }
        self.acts.push(Act::Settings);
    }

    fn on_combo(&mut self, id: usize, i: usize) {
        match self.ui.wnds[id].name.as_str() {
            // `GameOptionsWnd::ApplyGameDifficulty`.
            "cbGameDifficulty" => {
                self.settings.difficulty = i;
                self.acts.push(Act::Settings);
            }
            "cbGravity" => {
                self.settings.gravity = if i == 1 { crate::physics::Gravity::Original } else { crate::physics::Gravity::ComRem };
                self.acts.push(Act::Settings);
            }
            "cbGameMode" => self.update_new_game(),
            // Сразу, как разрешение: звук переходит на устройство в `Audio::apply_volumes` (№322).
            "cbAudioDevice" => {
                self.settings.audio_device = if i == 0 { String::new() } else { self.audio_devices.get(i - 1).cloned().unwrap_or_default() };
                self.save_settings();
                self.acts.push(Act::Settings);
            }
            "cbAvatarModel" => self.avatar_pick(i),
            "cbResolution" => {
                let mut modes = self.modes.clone();
                if !modes.contains(&(self.settings.width, self.settings.height)) {
                    modes.push((self.settings.width, self.settings.height));
                }
                // Сразу, без «Применить» (решение пользователя 02.11.2026, issue #68): `ApplyResolution`.
                if let Some(&(w, h)) = modes.get(i) {
                    (self.settings.width, self.settings.height) = (w, h);
                    self.save_settings();
                    self.acts.push(Act::Video);
                }
            }
            name => {
                // Опция графики движка — сразу.
                if let Some(c) = GFX_SLOTS.iter().position(|s| s.0 == name).and_then(|slot| crate::graphics::CHOICES.get(slot)) {
                    // Строка списка — номер среди показанных значений, а не среди всех.
                    let Some(&v) = c.shown().get(i) else { return };
                    (c.set)(&mut self.settings.graphics, v);
                    self.acts.push(Act::Settings);
                }
            }
        }
    }

    /// Отпускание кнопки над тем же элементом — нажатие (`OnWndNotify` с сообщением 1).
    fn click(&mut self, game: &Game, id: usize) {
        if !matches!(self.widgets.get(&id).map(|w| &w.kind), Some(Kind::Button)) {
            return;
        }
        let name = self.ui.wnds[id].name.clone();
        let item_id = self.widgets[&id].id;
        match self.top() {
            Some(Top::Main) => self.main_click(game, &name),
            Some(Top::Difficulty) if name == "btnChose" => self.close_difficulty(game, true),
            Some(Top::Difficulty) if name == "btnCancel" => self.close_difficulty(game, false),
            Some(Top::Difficulty) if name == "btnAvatar" => self.show(game, Top::Avatar),
            Some(Top::Avatar) => self.avatar_click(&name),
            Some(Top::Game) => {
                if let Some(guest) = self.net.kick_buttons.get(&id) {
                    self.acts.push(Act::KickGuest(*guest));
                } else {
                    self.game_click(game, id, item_id);
                }
            }
            Some(Top::Options) => self.options_click(game, &name),
            Some(t @ (Top::Save | Top::Load)) => match name.as_str() {
                "btnExit" => self.close_ls(game, t),
                "btnSave" => self.ls_save(game),
                "btnDelete" => self.ls_delete(game),
                "btnLoad" => self.ls_load(),
                "btnSortName" => self.ls_sort(game, t, true),
                "btnSortTime" => self.ls_sort(game, t, false),
                _ => {}
            },
            Some(Top::Profiles) => match name.as_str() {
                "btnChose" => self.chose_profile(game),
                "btnDelete" => {
                    if let Some(p) = self.selected_profile() {
                        let text = self.ui.string("DeleteProfileWarning");
                        self.ask(game, &text, 2, Ask::DeleteProfile(p));
                    }
                }
                "btnCreate" => self.show_new_profile(game),
                "btnExit" => self.hide(Top::Profiles),
                _ => {}
            },
            Some(Top::NewProfile) => match name.as_str() {
                "btnCreate" => self.create_profile(game),
                "btnCancel" => self.hide(Top::NewProfile),
                _ => {}
            },
            _ => {}
        }
    }

    // ---------------------------------------------------------------- сохранение и загрузка

    fn ls_list(&self, top: Top) -> Option<&SaveList> {
        match top {
            Top::Save => self.save_list.as_ref(),
            Top::Load => self.load_list.as_ref(),
            _ => None,
        }
    }

    fn ls_list_mut(&mut self, top: Top) -> Option<&mut SaveList> {
        match top {
            Top::Save => self.save_list.as_mut(),
            Top::Load => self.load_list.as_mut(),
            _ => None,
        }
    }

    /// `SaveList::CreateItems`: у окна сохранения первая строка — новый сейв (имя карты, время сейчас),
    /// дальше сейвы профиля по выбранному порядку; выбрана первая. У хоста сетевой игры — только сетевые сохранения.
    fn refresh_saves(&mut self, game: &Game, top: Top) {
        let saves = self.profile.as_ref().map_or(Vec::new(), |p| crate::save::list(game, &self.root_dir, p, self.net_host));
        let when = |t: std::time::SystemTime| local_time(t);
        let mut rows: Vec<SaveRow> = saves.into_iter().map(|si| SaveRow { name: si.name.clone(), when: when(si.modified), level: si.level.clone(), time: si.time, info: Some(si) }).collect();
        let (by_name, inc) = self.sort;
        rows.sort_by(|a, b| {
            let o = if by_name { a.name.cmp(&b.name) } else { a.info.as_ref().map(|i| i.modified).cmp(&b.info.as_ref().map(|i| i.modified)) };
            if inc { o } else { o.reverse() }
        });
        if top == Top::Save {
            let (level, time) = self.place.clone();
            rows.insert(0, SaveRow { info: None, name: level.clone(), when: when(std::time::SystemTime::now()), level, time });
        }
        if let Some(l) = self.ls_list_mut(top) {
            l.sel = (!rows.is_empty()).then_some(0);
            l.rows = rows;
            l.scroll = 0.0;
        }
        self.ls_arrows(top);
        self.ls_selection(top);
    }

    /// `UpdateSortArrowsState`: стрелка у выбранного порядка, вверх — по возрастанию.
    fn ls_arrows(&mut self, top: Top) {
        let Some(w) = self.wnd_of(top) else { return };
        let (by_name, inc) = self.sort;
        let tex = if inc { "sort_inc" } else { "sort_dec" };
        for (name, active) in [("wndSortNameArrow", by_name), ("wndSortTimeArrow", !by_name)] {
            if let Some(a) = self.ui.find(w, name) {
                if active {
                    self.ui.wnds[a].style |= WS_IS_VISIBLE;
                    let p = self.ui.wnds[a].image.clone();
                    self.ui.wnds[a].image = p.map(|p| p.with_file_name(format!("{tex}.dds")));
                } else {
                    self.ui.wnds[a].style &= !WS_IS_VISIBLE;
                }
            }
        }
    }

    /// `OnSortByArg`: тот же столбец — обратный порядок, другой — он.
    fn ls_sort(&mut self, game: &Game, top: Top, by_name: bool) {
        self.sort = if self.sort.0 == by_name { (by_name, !self.sort.1) } else { (by_name, self.sort.1) };
        self.refresh_saves(game, top);
    }

    /// `OnSaveSelectionChange`: снимок и сведения (карта, игровое число), кнопки; у окна сохранения —
    /// имя выбранного в поле.
    fn ls_selection(&mut self, top: Top) {
        let Some(w) = self.wnd_of(top) else { return };
        let row = self.ls_list(top).and_then(|l| l.sel.and_then(|i| l.rows.get(i).cloned()));
        let sel = self.ls_list(top).and_then(|l| l.sel);
        let info = row.as_ref().map_or(String::new(), |r| {
            let full = self.level_full_name(&r.level);
            let [_, _, d, mo, y] = crate::world::GameTime { ms: r.time, ms0: r.time }.list();
            format!("{full}|{d}/{mo}/{y}")
        });
        if let Some(i) = self.ui.find(w, "wndInfo") {
            self.ui.wnds[i].caption = info;
        }
        // Снимок: у нового сейва — снимок игры, у записанного — его `screenshot.tga`.
        let shot = match &row {
            Some(SaveRow { info: None, .. }) if self.has_screenshot => Some(PathBuf::from(SCREENSHOT)),
            Some(SaveRow { info: Some(si), .. }) => Some(si.dir.join("screenshot.tga")).filter(|p| p.is_file()),
            _ => None,
        };
        if let Some(s) = self.screenshot_wnd(top) {
            match shot {
                Some(p) => {
                    self.ui.wnds[s].image = Some(p);
                    if self.ui.wnds[s].parent.is_none() {
                        self.ui.wnds[s].parent = Some(w);
                        self.ui.wnds[w].children.insert(0, s);
                    }
                }
                None => self.ui.detach(s),
            }
        }
        let own = row.as_ref().is_some_and(|r| r.info.as_ref().is_some_and(|i| i.own));
        for (name, on) in [("btnSave", sel.is_some()), ("btnDelete", sel.is_some_and(|i| top == Top::Load || i > 0) && own), ("btnLoad", sel.is_some())] {
            if let Some(b) = self.ui.find(w, name) {
                if on {
                    self.ui.wnds[b].style &= !WS_DISABLE;
                } else {
                    self.ui.wnds[b].style |= WS_DISABLE;
                }
            }
        }
        if top == Top::Save {
            let name = row.map(|r| r.name).unwrap_or_default();
            self.set_edit(self.ui.find(w, "editSaveName"), name);
        }
    }

    /// Окно снимка окна сохранения или загрузки (вынуто, пока снимка нет).
    fn screenshot_wnd(&self, top: Top) -> Option<usize> {
        match top {
            Top::Save => self.shots[0],
            Top::Load => self.shots[1],
            _ => None,
        }
    }

    /// Полное имя карты (`levelinfo`).
    fn level_full_name(&self, level: &str) -> String {
        self.level_names_map.get(&level.to_ascii_lowercase()).cloned().unwrap_or_else(|| level.to_string())
    }

    /// `SaveWnd::OnSave`: имя не пустое и без служебных знаков; поверх записанного — с вопросом.
    fn ls_save(&mut self, game: &Game) {
        const SERVICE: &str = ".~!@#$%^&*|\\/\"<>?:";
        let Some(w) = self.save else { return };
        let name = self.edit_text(self.ui.find(w, "editSaveName"));
        if name.trim().is_empty() {
            let text = self.ui.string("SaveNameDemand");
            self.ask(game, &text, MB_OK, Ask::Info);
            return;
        }
        if name.chars().any(|c| SERVICE.contains(c)) {
            let shown: Vec<String> = SERVICE.chars().map(|c| if "|@$#&".contains(c) { format!("#{c}") } else { c.to_string() }).collect();
            let text = self.ui.string("ServiceSymbolsUsed").replacen("%s", &shown.join(" "), 1);
            self.ask(game, &text, MB_OK, Ask::Info);
            return;
        }
        let Some(profile) = self.profile.clone() else { return };
        let row = self.save_list.as_ref().and_then(|l| l.sel.and_then(|i| l.rows.get(i).cloned()));
        match row.and_then(|r| r.info).filter(|i| i.own) {
            Some(si) => {
                let text = self.ui.string("SaveGameExists");
                self.ask(game, &text, 2, Ask::Overwrite { folder: si.folder, name });
            }
            None => {
                let folder = crate::save::new_folder(&self.root_dir, &profile, self.net_host);
                self.finish_save(folder, name);
            }
        }
    }

    /// Запись решена: окно закрывается, игра идёт (`UM_GAME_MENU_MODE_EXIT`).
    fn finish_save(&mut self, folder: String, name: String) {
        self.close_all();
        self.acts.push(Act::Save { folder, name });
        self.acts.push(Act::Resume);
    }

    /// `SaveWnd::OnDelete` / удаление в окне загрузки.
    fn ls_delete(&mut self, game: &Game) {
        let Some(top) = self.top() else { return };
        let Some(si) = self.ls_list(top).and_then(|l| l.sel.and_then(|i| l.rows.get(i))).and_then(|r| r.info.clone()) else { return };
        let text = self.ui.string("SaveGameDeleteWarning");
        self.ask(game, &text, 2, Ask::DeleteSave(si));
    }

    /// `LoadWnd::OnLoad`.
    fn ls_load(&mut self) {
        let Some(si) = self.load_list.as_ref().and_then(|l| l.sel.and_then(|i| l.rows.get(i))).and_then(|r| r.info.clone()) else { return };
        self.close_all();
        self.acts.push(Act::Load(si.dir));
    }

    /// Мышь в списке сейвов: строка — выбрана, второй щелчок по ней вскоре — запись или загрузка. `true` —
    /// попало в список.
    fn ls_mouse(&mut self, game: &Game, x: f32, y: f32, action: &str, steps: f32) -> bool {
        let Some(top) = self.top().filter(|t| matches!(t, Top::Save | Top::Load)) else { return false };
        let clock = self.clock;
        let Some(l) = self.ls_list(top) else { return false };
        let r = self.ui.screen_rect(l.wnd);
        if !inside(&r, x, y) {
            return false;
        }
        let h = l.btn.h.max(1.0);
        match action {
            "down" => {
                let i = ((y - r.y + l.scroll) / h).floor();
                let hit = (i >= 0.0 && (i as usize) < l.rows.len()).then_some(i as usize);
                let l = self.ls_list_mut(top).unwrap();
                let double = hit.is_some() && l.last.1 == hit && clock - l.last.0 < 0.3;
                l.last = (clock, hit);
                if hit.is_some() {
                    l.sel = hit;
                }
                self.ls_selection(top);
                if double {
                    if top == Top::Save { self.ls_save(game) } else { self.ls_load() }
                }
            }
            "wheel" => {
                let max = (l.rows.len() as f32 * h - r.h).max(0.0);
                let l = self.ls_list_mut(top).unwrap();
                l.scroll = crate::cpp::clamp(l.scroll - steps * h, 0.0, max);
            }
            _ => {}
        }
        true
    }

    /// Строки списка сейвов (`SaveButton`): имя и дата по заготовкам, выбранная — цветом текста, прочие —
    /// выключенным, под мышью — `m_selectColor`.
    fn paint_saves(&self, l: &SaveList, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let clip = clipped.intersect(original);
        for (i, row) in l.rows.iter().enumerate() {
            let y = original.y + l.btn.y + i as f32 * l.btn.h - l.scroll;
            let btn = Rect::new(original.x + l.btn.x, y, l.btn.w, l.btn.h);
            if btn.y + btn.h < clip.y || btn.y > clip.y + clip.h {
                continue;
            }
            let color = if l.sel == Some(i) {
                l.colors.0
            } else if inside(&btn, self.mouse.0, self.mouse.1) && inside(&clip, self.mouse.0, self.mouse.1) {
                0x80FF_0000
            } else {
                l.colors.1
            };
            // Список хоста сетевой игры — сетевые сохранения: помечены, чтобы не путать с одиночными.
            let name = if self.net_host { format!("{}{}", tr(NET_MARK), row.name) } else { row.name.clone() };
            for (pat, text) in [(&l.name, &name), (&l.time, &row.when)] {
                let mut w = pat.clone();
                w.caption = text.clone();
                w.text_color = color;
                let at = Rect::new(btn.x + pat.bounds.x, btn.y + pat.bounds.y, pat.bounds.w, pat.bounds.h);
                self.ui.draw_wnd_text(&w, &at, &clip.intersect(&at), out);
            }
        }
    }

    /// Снимок игры для нового сейва (`MakeCurGameScreenshot`): RGBA в память интерфейса.
    pub fn set_screenshot(&mut self, rgba: Vec<u8>, w: u32, h: u32) {
        let p = PathBuf::from(SCREENSHOT);
        crate::render::ui::unregister_memory_texture(&p);
        crate::render::ui::register_memory_texture(p, crate::formats::dds::Texture::from_rgba(w, h, rgba));
        self.has_screenshot = true;
    }

    // ---------------------------------------------------------------- профили

    /// `MainMenuUI::OnCurProfileChanged`: «Профиль: <имя>».
    fn profile_label(&mut self) {
        let Some(p) = self.main.and_then(|m| self.ui.find(m, "wndProfile")) else { return };
        let prefix = format!("{}: ", self.ui.string("Profile"));
        self.ui.wnds[p].caption = match &self.profile {
            Some(name) => format!("{prefix}@ffe5ca9d{name}"),
            None => format!("{prefix}{}", self.ui.string("ProfileDontChosen")),
        };
    }

    /// `EditWnd::SetText`: курсор — в конец; поле с `WS_EDIT_QUICK_ERASE_ON_ACTIVATION` — в «быстрое стирание»
    /// (`OnActivate`: окно показано с новым текстом).
    fn set_edit(&mut self, id: Option<usize>, text: String) {
        let Some(i) = id else { return };
        let len = text.chars().count();
        if let Some(Widget { kind: Kind::Edit(t), .. }) = self.widgets.get_mut(&i) {
            *t = text;
        } else {
            return;
        }
        self.edit_cursor.insert(i, len);
        if self.ui.wnds[i].style & WS_EDIT_QUICK_ERASE != 0 {
            self.quick_erase.insert(i);
        }
    }

    /// Поле ввода верхнего окна.
    fn top_edit(&self) -> Option<usize> {
        let top = self.top().and_then(|t| self.wnd_of(t))?;
        let usable = |i: usize| self.attached_under(i, top) && self.ui.wnds[i].style & WS_DISABLE == 0;
        if let Some(f) = self.edit_focus.filter(|&f| usable(f)) {
            return Some(f);
        }
        // Без фокуса — верхнее поле окна (у окон оригинала оно одно).
        let mut edits: Vec<usize> = self.widgets.iter().filter(|(_, w)| matches!(w.kind, Kind::Edit(_))).map(|(&i, _)| i).filter(|&i| usable(i)).collect();
        edits.sort_by(|&a, &b| self.ui.screen_rect(a).y.total_cmp(&self.ui.screen_rect(b).y));
        edits.first().copied()
    }

    /// Текст поля без перевода курсора.
    fn put_edit(&mut self, id: usize, text: String) {
        if let Some(Widget { kind: Kind::Edit(t), .. }) = self.widgets.get_mut(&id) {
            *t = text;
        }
    }

    /// `EditWnd::OnKey`: Home, End, стрелки, Delete (в «быстром стирании» — стирает всё).
    fn edit_key(&mut self, code: KeyCode) -> bool {
        let Some(id) = self.top_edit() else { return false };
        let text = self.edit_text(Some(id));
        let len = text.chars().count();
        let mut cur = self.edit_cursor.get(&id).copied().unwrap_or(len).min(len);
        match code {
            KeyCode::Home => cur = 0,
            KeyCode::End => cur = len,
            KeyCode::ArrowLeft => cur = cur.saturating_sub(1),
            KeyCode::ArrowRight => cur = (cur + 1).min(len),
            KeyCode::Delete => {
                if self.quick_erase.contains(&id) {
                    self.put_edit(id, String::new());
                    cur = 0;
                } else if cur < len {
                    let t: String = text.chars().enumerate().filter(|&(i, _)| i != cur).map(|(_, c)| c).collect();
                    self.put_edit(id, t);
                }
            }
            _ => return false,
        }
        self.quick_erase.remove(&id);
        self.edit_cursor.insert(id, cur);
        true
    }

    fn edit_text(&self, id: Option<usize>) -> String {
        match id.and_then(|i| self.widgets.get(&i)).map(|w| &w.kind) {
            Some(Kind::Edit(t)) => t.clone(),
            _ => String::new(),
        }
    }

    fn profile_list(&self) -> Option<usize> {
        self.profiles_wnd.and_then(|w| self.ui.find(w, "wndProfileList"))
    }

    /// `ChangeProfileWnd::OnProfilesListChanged` и `OnCurProfileChanged`: список профилей (выбран первый) и
    /// подпись текущего.
    fn fill_profiles(&mut self, _game: &Game) {
        let names = crate::settings::profiles_in(&self.root_dir);
        let sel = (!names.is_empty()).then_some(0);
        if let Some(Widget { kind: Kind::List { items, sel: s, .. }, .. }) = self.profile_list().and_then(|l| self.widgets.get_mut(&l)) {
            *items = names;
            *s = sel;
        }
        let label = match &self.profile {
            Some(p) => format!("{}: @ff904040{p}", self.ui.string("CurProfile")),
            None => self.ui.string("CurProfile"),
        };
        if let Some(l) = self.profiles_wnd.and_then(|w| self.ui.find(w, "lblCurProfileName")) {
            self.ui.wnds[l].caption = label;
        }
        self.profile_buttons();
    }

    /// `OnChangeProfileSelection`: «Выбрать» и «Удалить» — только при выбранном профиле.
    fn profile_buttons(&mut self) {
        let on = self.selected_profile().is_some();
        for name in ["btnChose", "btnDelete"] {
            if let Some(b) = self.profiles_wnd.and_then(|w| self.ui.find(w, name)) {
                if on {
                    self.ui.wnds[b].style &= !WS_DISABLE;
                } else {
                    self.ui.wnds[b].style |= WS_DISABLE;
                }
            }
        }
    }

    fn selected_profile(&self) -> Option<String> {
        match self.profile_list().and_then(|l| self.widgets.get(&l)).map(|w| &w.kind) {
            Some(Kind::List { items, sel: Some(i), .. }) => items.get(*i).cloned(),
            _ => None,
        }
    }

    /// `ChoseProfileAndExit`.
    fn chose_profile(&mut self, game: &Game) {
        if let Some(p) = self.selected_profile() {
            self.set_profile(game, &p);
            self.hide(Top::Profiles);
        }
    }

    /// `ProfileManager::SetCurProfile`: числа и раскладка профиля, подписи.
    fn set_profile(&mut self, game: &Game, name: &str) {
        if let Err(e) = crate::settings::set_current_profile(&self.root_dir, name) {
            eprintln!("профиль не выбран: {e}");
        }
        self.profile = Some(name.to_string());
        self.settings.load_profile(game, &self.root_dir, name);
        self.bindings = Bindings::load_for(game, &self.root_dir, Some(name));
        self.saved_bindings = Bindings { list: self.bindings.list.clone() };
        self.refresh_bind_rows();
        self.profile_label();
        self.acts.push(Act::Settings);
        self.acts.push(Act::Bindings);
    }

    /// `ProfileManager::GetDefaultProfileName`: «Игрок», занятое — «Игрок00», «Игрок01»…
    fn default_profile_name(&self, _game: &Game) -> String {
        let names = crate::settings::profiles_in(&self.root_dir);
        let base = self.ui.string("DefaultProfileName");
        if !names.contains(&base) {
            return base;
        }
        (0..).map(|i| format!("{base}{i:02}")).find(|n| !names.contains(n)).unwrap_or(base)
    }

    /// `NewProfileWnd::CreateNewProfile`: проверка имени, новый профиль с числами по умолчанию, он — текущий.
    fn create_profile(&mut self, game: &Game) {
        const SERVICE: &str = ".~!@#$%^&*|\\/\"<>?:";
        let name = self.edit_text(self.new_profile_wnd.and_then(|w| self.ui.find(w, "editName")));
        let problem = if name.is_empty() {
            Some(self.ui.string("EmptyProfileName"))
        } else if name.ends_with(' ') {
            Some(self.ui.string("InvalidProfileName"))
        } else if name.chars().any(|c| SERVICE.contains(c)) {
            // `GetServiceSymbolsForVisualisation`: через пробел, знаки разметки — с `#`.
            let shown: Vec<String> = SERVICE.chars().map(|c| if "|@$#&".contains(c) { format!("#{c}") } else { c.to_string() }).collect();
            Some(self.ui.string("ServiceSymbolsUsed").replacen("%s", &shown.join(" "), 1))
        } else if crate::settings::profiles_in(&self.root_dir).contains(&name) {
            Some(self.ui.string("ProfileExists"))
        } else {
            None
        };
        if let Some(text) = problem {
            self.ask(game, &text, MB_OK, Ask::Info);
            return;
        }
        let mut fresh = self.settings.clone();
        fresh.load_profile(game, &self.root_dir, &name);
        if fresh.save_profile(&self.root_dir, &name).is_err() {
            let text = self.ui.string("ProfileCreateError");
            self.ask(game, &text, MB_OK, Ask::Info);
            return;
        }
        self.set_profile(game, &name);
        // `CreateProfile`: окно создания ответило «1» — окно профилей тоже закрывается.
        self.hide(Top::NewProfile);
        self.hide(Top::Profiles);
    }

    /// Буквы с клавиатуры — в поле ввода верхнего окна (`EditWnd::OnChar`); длиннее поля — не влезает
    /// (`NewProfileWnd::OnEditChange`).
    pub fn text(&mut self, s: &str) {
        let Some(id) = self.top_edit() else { return };
        let (font, width) = (self.ui.wnds[id].font, self.ui.wnds[id].client().w);
        for c in s.chars().filter(|c| !c.is_control()) {
            // `EditWnd::OnChar`: в «быстром стирании» буква заменяет весь текст; вставка — у курсора.
            if self.quick_erase.remove(&id) {
                self.put_edit(id, String::new());
                self.edit_cursor.insert(id, 0);
            }
            let cur_text = self.edit_text(Some(id));
            let len = cur_text.chars().count();
            let at = self.edit_cursor.get(&id).copied().unwrap_or(len).min(len);
            let mut next: String = cur_text.chars().take(at).collect();
            next.push(c);
            next.extend(cur_text.chars().skip(at));
            if self.ui.measure(&next, font, 0, 0.0).0 > width - 8.0 {
                break;
            }
            self.put_edit(id, next);
            self.edit_cursor.insert(id, at + 1);
        }
    }

    fn attached_under(&self, id: usize, top: usize) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if c == top {
                return true;
            }
            cur = self.ui.wnds[c].parent;
        }
        false
    }

    /// Стереть последнюю букву поля верхнего окна.
    fn backspace(&mut self) {
        let Some(id) = self.top_edit() else { return };
        // `KBD_BKSPACE`: буква перед курсором.
        self.quick_erase.remove(&id);
        let text = self.edit_text(Some(id));
        let len = text.chars().count();
        let cur = self.edit_cursor.get(&id).copied().unwrap_or(len).min(len);
        if cur == 0 {
            return;
        }
        let t: String = text.chars().enumerate().filter(|&(i, _)| i + 1 != cur).map(|(_, c)| c).collect();
        self.put_edit(id, t);
        self.edit_cursor.insert(id, cur - 1);
    }

    /// `MainMenuUI::OnWndNotify`.
    fn main_click(&mut self, game: &Game, name: &str) {
        match name {
            "itemNewGame" => self.show(game, Top::Difficulty),
            "itemLoad" => self.show(game, Top::Load),
            "itemOptions" => self.show(game, Top::Options),
            "itemQuit" => self.quit_to_windows(game),
            "itemCredits" => self.show(game, Top::Credits),
            "itemIntro" => self.acts.push(Act::Intro),
            "btnChangeProfile" => self.show(game, Top::Profiles),
            _ => {}
        }
    }

    /// `MainMenuUI::QuitToWindows`.
    fn quit_to_windows(&mut self, game: &Game) {
        let text = self.ui.string("quitGame");
        self.ask(game, &text, 2, Ask::Quit);
    }

    /// Окно сложности закрылось (`CloseModal`): уровень применяется при любом закрытии
    /// (`OnBeforeRemoveFromWndStation` → `ApplyDifficultyLevel`), а новая игра — только по «Выбрать». В кооперативе
    /// сперва проверяются поля: с ошибкой окно остаётся открытым. Режим и поля запоминаются в профиле при любом закрытии.
    fn close_difficulty(&mut self, game: &Game, chose: bool) {
        let coop = match (chose, self.new_game_mode()) {
            (true, m) if m != 0 => match self.check_coop() {
                Ok(c) => Some(c),
                Err(e) => return self.ask(game, &e, MB_OK, Ask::Info),
            },
            _ => None,
        };
        if let Some((_, cb)) = self.difficulty {
            if let Some(Widget { kind: Kind::Combo(c), .. }) = self.widgets.get(&cb) {
                if !c.items.is_empty() {
                    self.settings.difficulty = c.sel;
                    self.acts.push(Act::Settings);
                }
            }
        }
        self.store_new_game();
        self.save_settings();
        self.hide(Top::Difficulty);
        match coop {
            Some(c) => self.acts.push(Act::Coop(c)),
            None if chose => self.acts.push(Act::NewGame),
            None => {}
        }
    }

    /// Окно «Новая игра» по профилю (`Settings::coop_mode`, `coop`): режим, поля; ник по умолчанию — имя профиля,
    /// порт — 27500; «впервые» стоит, пока идентификатора нет.
    fn fill_new_game(&mut self) {
        let Some(f) = self.new_game.as_ref() else { return };
        let (mode, fields, first) = (f.mode, f.fields, f.first);
        let saved = self.settings.coop.clone();
        let sel = self.settings.coop_mode.min(GAME_MODES.len() - 1);
        self.set_combo(mode, GAME_MODES.iter().map(|s| tr(s).to_string()).collect(), sel);
        for (i, (_, default, _)) in COOP_FIELDS.iter().enumerate() {
            let value = match (saved[i].trim(), i) {
                ("", 0) => self.profile.clone().unwrap_or_default(),
                ("", _) => default.to_string(),
                (v, _) => v.to_string(),
            };
            self.set_edit(fields[i], value);
        }
        if let Some(Widget { kind: Kind::Check(c), .. }) = first.and_then(|c| self.widgets.get_mut(&c)) {
            *c = saved[4].trim().is_empty();
        }
        self.edit_focus = None;
        self.update_new_game();
    }

    /// Режим и поля окна «Новая игра» — в настройки профиля (записывает вызывающий).
    fn store_new_game(&mut self) {
        let Some(f) = self.new_game.as_ref() else { return };
        let fields = f.fields;
        self.settings.coop_mode = self.new_game_mode();
        for (i, id) in fields.iter().enumerate() {
            if id.is_some() {
                self.settings.coop[i] = self.edit_text(*id).trim().to_string();
            }
        }
    }

    /// Поля кооператива — в `CoopStart` или текст ошибки. Присоединяющийся «впервые» получает идентификатор здесь: он
    /// встаёт в поле, флажок снимается, и в профиль он уйдёт вместе с полями (`MULTYPLAYER-TODO.md`: ~4 символа).
    fn check_coop(&mut self) -> Result<CoopStart, String> {
        let host = self.new_game_mode() == 1;
        let Some(f) = self.new_game.as_ref() else { return Err("Нет окна «Новая игра»".into()) };
        let (fields, first_box, resume_box) = (f.fields, f.first, f.resume);
        let text = |m: &Menu, i: usize| m.edit_text(fields[i]).trim().to_string();
        let nick = crate::net::clean_nick(&text(self, 0));
        if nick.is_empty() {
            return Err(tr("newgame.err_nick").into());
        }
        let addr = text(self, 1);
        if !host && addr.is_empty() {
            return Err(tr("newgame.err_addr").into());
        }
        let port = match text(self, 2).parse::<u16>() {
            Ok(p) if p > 0 => p,
            _ => return Err(tr("newgame.err_port").into()),
        };
        let resume = host && resume_box.is_some_and(|c| self.ui.wnds[c].style & WS_DISABLE == 0 && matches!(self.widgets.get(&c).map(|w| &w.kind), Some(Kind::Check(true))));
        let password = text(self, 3);
        if password.is_empty() && !resume {
            return Err(tr(if host { "newgame.err_host_password" } else { "newgame.err_password" }).into());
        }
        let first = first_box.and_then(|c| self.widgets.get(&c)).is_some_and(|w| matches!(w.kind, Kind::Check(true)));
        let mut id = text(self, 4).to_ascii_uppercase();
        // Хост — тоже со своим постоянным идентификатором: поле у него выключено, берётся сохранённый или новый.
        if first || id.is_empty() {
            if !host && !first {
                return Err(tr("newgame.err_no_id").into());
            }
            if first || crate::net::NetId::parse(&id).is_none() {
                id = crate::net::NetId::random().as_str().to_string();
            }
        }
        if crate::net::NetId::parse(&id).is_none() {
            return Err(tr("newgame.err_id").into());
        }
        self.set_edit(fields[4], id.clone());
        if let Some(Widget { kind: Kind::Check(c), .. }) = first_box.and_then(|c| self.widgets.get_mut(&c)) {
            *c = false;
        }
        let avatar = self.profile_avatar().text();
        Ok(CoopStart { host, nick, addr, port, password, id, resume, avatar })
    }

    /// Ход подключения гостя («Подключение к хосту…», «Загрузка мира хоста: 45%»): окно сообщения с кнопкой — отменить.
    pub fn coop_progress(&mut self, game: &Game, text: &str) {
        self.coop_status = Some(text.to_string());
        // Окно сообщения переносит само, `\n` не понимает.
        let text = trf("newgame.wait_cancel", &[("text", &text)]);
        match self.msgbox.as_ref() {
            Some((m, Ask::CoopWait)) => m.set_text(&mut self.ui, &text),
            _ => self.ask(game, &text, MB_OK, Ask::CoopWait),
        }
    }

    /// Игроки сетевой игры для меню паузы; изменился список, а меню открыто — разложить заново.
    pub fn set_net_players(&mut self, game: &Game, list: Vec<(String, String, bool, String)>) {
        if list == self.net_players {
            return;
        }
        self.net_players = list;        if self.top() == Some(Top::Game) {
            self.layout_game_menu(game);
        }
    }

    /// Последний показанный ход подключения.
    pub fn coop_status(&self) -> Option<&str> {
        self.coop_status.as_deref()
    }

    /// Сессия не открылась (порт занят, хост отказал или молчит): снова главное меню и окно «Новая игра» с текстом.
    pub fn coop_failed(&mut self, game: &Game, text: &str) {
        self.coop_status = None;
        self.open_main(game);
        self.show(game, Top::Difficulty);
        self.ask(game, text, MB_OK, Ask::Info);
    }

    /// Окно «Новая игра» (`NewGameForm`): рамка оригинала раздвигается вокруг той же середины, сложность и режим —
    /// строками «подпись — список», ниже поля кооператива, внизу «Начать» и «Отмена». Образцы: поле — `editName` окна
    /// нового профиля, флажок — `checkMouseFlipY` «Управления», подпись — `lblGameDifficulty` вкладки «Игра».
    fn build_new_game(&mut self, game: &Game, d: usize, edit: Option<usize>, check: Option<usize>, label: Option<usize>) {
        let find = |m: &Menu, n: &str| m.ui.find(d, n);
        let (Some(frame), Some(cb), Some(btn)) = (find(self, "wndMainFrame"), find(self, "cbDifficultyLevels"), find(self, "btnChose")) else { return };
        // Своё окно (у оригинала нет): числа — в единицах HD CR, в интерфейсе оригинала ужаты (#96).
        let sc = |v: f32| v * crate::ui::layout::own_scale();
        #[allow(non_snake_case)]
        let W: f32 = sc(680.0);
        #[allow(non_snake_case)]
        let ROW: f32 = sc(58.0);
        #[allow(non_snake_case)]
        let FIELD_W: f32 = sc(334.0);
        // Строки: сложность, режим, поля кооператива, сетевое сохранение хоста, аватар.
        let rows = 2 + COOP_FIELDS.len() + 2;
        let h = sc(120.0) + rows as f32 * ROW + sc(74.0) + sc(31.0);
        let f = self.ui.wnds[frame].bounds;
        let (cx, cy) = (f.x + f.w * 0.5, f.y + f.h * 0.5);
        let (x0, y0) = ((cx - W * 0.5).round(), (cy - h * 0.5).round());
        let (left, inner) = (x0 + sc(50.0), W - sc(100.0));
        let field_x = left + inner - FIELD_W;
        let row_y = |i: usize| y0 + sc(120.0) + i as f32 * ROW;
        self.ui.wnds[frame].bounds = Rect::new(x0, y0, W, h);
        if let Some(l) = find(self, "lbl") {
            self.ui.wnds[l].bounds = Rect::new(left, y0 + sc(32.0), inner, sc(70.0));
            self.ui.wnds[l].caption = tr("newgame.title").into();
        }
        // Черты образца над строками и над кнопками в этом окне лишние (пользователь 04.11.2026) — вынуты из окна.
        // Первая — образец черты окна аватара (`build_avatar`).
        let sep_y = row_y(rows) + sc(6.0);
        let separator = find(self, "wndSeparator1");
        for s in [separator, find(self, "wndSeparator2")].into_iter().flatten() {
            self.ui.detach(s);
        }
        // Подписи строк — по образцу, прижаты вправо к своему полю.
        let mut labels = Vec::new();
        let mut add_label = |m: &mut Menu, text: &str, r: Rect, format: i32, of: Option<usize>| -> Option<usize> {
            let mut w = m.ui.wnds[label?].clone();
            w.children.clear();
            (w.name, w.caption, w.bounds, w.format) = (String::new(), text.into(), r, format);
            let disabled = w.attr("textColorDisabled").and_then(|c| u32::from_str_radix(c.trim(), 16).ok()).unwrap_or(0xFF7F_7F7F);
            let color = w.text_color;
            let id = m.ui.add(w, d);
            labels.push((id, of, color, disabled));
            Some(id)
        };
        // У списка подпись выбранного — верхние `selTextFixedHeight` (36) окна, у поля — всё окно.
        let label_rect = |y: f32| Rect::new(left, y, field_x - left - sc(16.0), sc(51.0));
        let combo_label = |y: f32| Rect::new(left, y, field_x - left - sc(16.0), sc(36.0));
        let difficulty = self.ui.string("GameDifficulty");
        add_label(self, &difficulty, combo_label(row_y(0)), text::TF_RIGHT, None);
        self.ui.wnds[cb].bounds = Rect::new(field_x, row_y(0), FIELD_W, sc(51.0));
        add_label(self, tr("newgame.mode"), combo_label(row_y(1)), text::TF_RIGHT, None);
        let mut mode = self.ui.wnds[cb].clone();
        (mode.name, mode.bounds, mode.children) = ("cbGameMode".into(), Rect::new(field_x, row_y(1), FIELD_W, sc(51.0)), Vec::new());
        let mode = self.ui.add(mode, d);
        self.register(game, mode);
        self.set_combo(Some(mode), GAME_MODES.iter().map(|s| tr(s).to_string()).collect(), 0);
        // Поля кооператива; у идентификатора поле короче, справа — флажок «впервые».
        let mut fields = [None; 5];
        let mut first = None;
        for (i, (text, default, _)) in COOP_FIELDS.iter().enumerate() {
            let y = row_y(2 + i);
            let Some(e) = edit else { continue };
            let mut w = self.ui.wnds[e].clone();
            let is_id = i == COOP_FIELDS.len() - 1;
            (w.name, w.children) = (format!("editCoop{i}"), Vec::new());
            w.bounds = Rect::new(field_x, y, if is_id { sc(120.0) } else { FIELD_W }, sc(51.0));
            w.style &= !WS_EDIT_QUICK_ERASE;
            let id = self.ui.add(w, d);
            self.register(game, id);
            let value = if i == 0 { self.profile.clone().unwrap_or_default() } else { default.to_string() };
            self.set_edit(Some(id), value);
            fields[i] = Some(id);
            add_label(self, tr(text), label_rect(y), text::TF_RIGHT, Some(id));
            if let (true, Some(c)) = (is_id, check) {
                let mut w = self.ui.wnds[c].clone();
                (w.name, w.children) = ("checkCoopFirst".into(), Vec::new());
                w.bounds = Rect::new(field_x + sc(136.0), y + sc(9.5), sc(32.0), sc(32.0));
                w.attrs.insert("isChecked".into(), "1".into());
                let id = self.ui.add(w, d);
                self.register(game, id);
                first = Some(id);
                add_label(self, tr("newgame.first"), Rect::new(field_x + sc(176.0), y, FIELD_W - sc(176.0), sc(51.0)), text::TF_LEFT, Some(id));
            }
        }
        // Сетевое сохранение хоста: флажок «продолжить» (`exm_net/host`).
        let mut resume = None;
        if let Some(c) = check {
            let y = row_y(2 + COOP_FIELDS.len());
            let mut w = self.ui.wnds[c].clone();
            (w.name, w.children) = ("checkCoopResume".into(), Vec::new());
            w.bounds = Rect::new(field_x, y + sc(9.5), sc(32.0), sc(32.0));
            w.attrs.insert("isChecked".into(), "0".into());
            let id = self.ui.add(w, d);
            self.register(game, id);
            resume = Some(id);
            add_label(self, tr("newgame.net_save"), label_rect(y), text::TF_RIGHT, Some(id));
            add_label(self, tr("newgame.resume"), Rect::new(field_x + sc(40.0), y, FIELD_W - sc(40.0), sc(51.0)), text::TF_LEFT, Some(id));
        }
        // Аватар: кнопка открывает окно выбора (`avatar.rs`).
        let avatar_btn = {
            let y = row_y(3 + COOP_FIELDS.len());
            let mut b = self.ui.wnds[btn].clone();
            (b.name, b.caption, b.tip, b.children) = ("btnAvatar".into(), String::new(), String::new(), Vec::new());
            b.bounds = Rect::new(field_x, y + sc(3.0), FIELD_W, sc(45.0));
            let id = self.ui.add(b, d);
            self.register(game, id);
            add_label(self, tr("newgame.avatar"), label_rect(y), text::TF_RIGHT, Some(id));
            Some(id)
        };
        // «Начать» (бывшее «Выбрать») и «Отмена» рядом под второй чертой; рамки-тиснения — по образцу у «Выбрать».
        let btn_y = sep_y + sc(15.0);
        let emboss = find(self, "emboss_btnChose");
        let bw = self.ui.wnds[btn].bounds.w;
        let mut cancel = self.ui.wnds[btn].clone();
        (cancel.name, cancel.caption, cancel.tip, cancel.children) = ("btnCancel".into(), self.ui.string("Cancel"), String::new(), Vec::new());
        let cancel = self.ui.add(cancel, d);
        self.register(game, cancel);
        if let Some(wd) = self.widgets.get_mut(&btn) {
            wd.caption = tr("newgame.start").into();
        }
        self.ui.wnds[btn].tip.clear();
        for (b, x) in [(btn, cx - sc(10.0) - bw), (cancel, cx + sc(10.0))] {
            self.ui.wnds[b].bounds = Rect::new(x, btn_y, bw, sc(45.0));
        }
        if let Some(e) = emboss {
            let mut copy = self.ui.wnds[e].clone();
            copy.children.clear();
            copy.bounds.x = cx + sc(10.0) - sc(2.0);
            copy.bounds.y = btn_y - sc(3.0);
            self.ui.wnds[e].bounds.x = cx - sc(10.0) - bw - sc(2.0);
            self.ui.wnds[e].bounds.y = btn_y - sc(3.0);
            self.ui.add(copy, d);
        }
        // Первый ребёнок — сверху: новые окна встали в конец, под рамку; рамку — снова вниз.
        self.ui.wnds[d].children.retain(|&c| c != frame);
        self.ui.wnds[d].children.push(frame);
        // Строки кооператива — поля, флажки, кнопка аватара и их подписи; прочие окна в рамке выше или ниже них.
        let mut coop: Vec<usize> = fields.iter().flatten().copied().chain(first).chain(resume).chain(avatar_btn).collect();
        coop.extend(labels.iter().filter(|l| l.1.is_some()).map(|l| l.0));
        let (coop_top, bottom) = (row_y(2), y0 + h);
        let (mut above, mut below) = (Vec::new(), Vec::new());
        for &c in &self.ui.wnds[d].children {
            let r = self.ui.wnds[c].bounds;
            if c == frame || coop.contains(&c) {
                continue;
            }
            if r.y >= y0 && r.y < coop_top {
                above.push((c, r));
            } else if r.y >= coop_top && r.y < bottom {
                below.push((c, r));
            }
        }
        let cut = (rows - 2) as f32 * ROW;
        let frame = (frame, self.ui.wnds[frame].bounds);
        self.new_game = Some(NewGameForm { mode: Some(mode), fields, labels, first, start: Some(btn), resume, avatar_btn, separator, parent: d, frame, coop, above, below, cut });
        self.update_new_game();
    }

    /// Режим окна «Новая игра» (`cbGameMode`), 0 — одиночная.
    fn new_game_mode(&self) -> usize {
        match self.new_game.as_ref().and_then(|f| f.mode).and_then(|m| self.widgets.get(&m)) {
            Some(Widget { kind: Kind::Combo(c), .. }) => c.sel,
            _ => 0,
        }
    }

    /// Строки кооператива по режиму: в одиночной игре они вынуты из окна, рамка ужата на их высоту вокруг той же середины.
    fn layout_new_game(&mut self, single: bool) {
        let Some(f) = self.new_game.as_ref() else { return };
        let (d, (frame, base), cut) = (f.parent, f.frame, if single { f.cut } else { 0.0 });
        let dy = (cut * 0.5).round();
        let moves: Vec<(usize, Rect)> = f.above.iter().map(|&(w, r)| (w, Rect { y: r.y + dy, ..r })).chain(f.below.iter().map(|&(w, r)| (w, Rect { y: r.y + dy - cut, ..r }))).collect();
        let coop = f.coop.clone();
        self.ui.wnds[frame].bounds = Rect { y: base.y + dy, h: base.h - cut, ..base };
        for (w, r) in moves {
            self.ui.wnds[w].bounds = r;
        }
        for w in coop {
            match (single, self.ui.wnds[w].parent) {
                (true, Some(_)) => self.ui.detach(w),
                (false, None) => {
                    // Обратно — перед рамкой: она последний ребёнок и рисуется под всеми.
                    self.ui.wnds[w].parent = Some(d);
                    let at = self.ui.wnds[d].children.iter().position(|&c| c == frame).unwrap_or(self.ui.wnds[d].children.len());
                    self.ui.wnds[d].children.insert(at, w);
                }
                _ => {}
            }
        }
    }

    /// Поля кооператива — по режиму: в одиночной игре спрятаны и выключены все, у хоста нет адреса и идентификатора, у
    /// присоединяющегося идентификатор выключен, пока стоит «впервые».
    fn update_new_game(&mut self) {
        let mode = self.new_game_mode();
        self.layout_new_game(mode == 0);
        let Some(f) = self.new_game.as_ref() else { return };
        let first = f.first.and_then(|c| self.widgets.get(&c)).is_some_and(|w| matches!(w.kind, Kind::Check(true)));
        let mut on: Vec<(usize, bool)> = Vec::new();
        for (i, (_, _, modes)) in COOP_FIELDS.iter().enumerate() {
            let mut enabled = modes & (1 << mode) != 0;
            if i == COOP_FIELDS.len() - 1 && first {
                enabled = false;
            }
            on.extend(f.fields[i].map(|id| (id, enabled)));
        }
        on.extend(f.first.map(|c| (c, mode == 2)));
        on.extend(f.avatar_btn.map(|b| (b, mode != 0)));
        if let Some(b) = f.avatar_btn {
            let caption = avatar::Avatar::parse(&self.settings.coop_avatar).map_or(tr("newgame.avatar_pick").to_string(), |a| trf("newgame.avatar_change", &[("model", &avatar::title(&a.model))]));
            if let Some(wd) = self.widgets.get_mut(&b) {
                wd.caption = caption;
            }
        }
        let Some(f) = self.new_game.as_ref() else { return };
        let saved = crate::netsave::latest(&self.root_dir).is_some();
        on.extend(f.resume.map(|c| (c, mode == 1 && saved)));
        // Продолжая сохранение, пароль берётся из него (`MULTYPLAYER-TODO.md`: менять — только руками в файле); сохранение
        // до первого входа гостя — без `session.xml`, пароль тогда из окна.
        let session = crate::netsave::Session::load(&self.root_dir).is_some();
        let resuming = mode == 1 && saved && session && f.resume.and_then(|c| self.widgets.get(&c)).is_some_and(|w| matches!(w.kind, Kind::Check(true)));
        if resuming {
            on.extend(f.fields[3].map(|p| (p, false)));
        }
        let labels = f.labels.clone();
        for (id, enabled) in on {
            if enabled {
                self.ui.wnds[id].style &= !WS_DISABLE;
            } else {
                self.ui.wnds[id].style |= WS_DISABLE;
            }
        }
        // Подпись гаснет вместе со своим полем.
        for (lbl, of, color, disabled) in labels {
            let enabled = of.map_or(true, |w| self.ui.wnds[w].style & WS_DISABLE == 0);
            self.ui.wnds[lbl].text_color = if enabled { color } else { disabled };
        }
        if self.edit_focus.is_some_and(|e| self.ui.wnds[e].style & WS_DISABLE != 0) {
            self.edit_focus = None;
        }
    }

    /// Tab в окне с несколькими полями: фокус на следующее включённое поле (Shift — на предыдущее).
    fn next_edit(&mut self, back: bool) {
        let Some(top) = self.top().and_then(|t| self.wnd_of(t)) else { return };
        let mut edits: Vec<usize> = self.widgets.iter().filter(|(_, w)| matches!(w.kind, Kind::Edit(_))).map(|(&i, _)| i).filter(|&i| self.attached_under(i, top) && self.ui.wnds[i].style & WS_DISABLE == 0).collect();
        edits.sort_by(|&a, &b| self.ui.screen_rect(a).y.total_cmp(&self.ui.screen_rect(b).y));
        if edits.is_empty() {
            return;
        }
        let at = self.top_edit().and_then(|e| edits.iter().position(|&x| x == e));
        let n = edits.len();
        let i = match at {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None => 0,
        };
        self.edit_focus = Some(edits[i]);
    }

    /// `GameMenuWnd::OnWndNotify`.
    fn game_click(&mut self, game: &Game, wnd: usize, id: u32) {
        let death = self.tree.at(&self.cur).name == "DeathMenu";
        match id {
            102 => self.game_back(),
            103 => {
                self.hide(Top::Game);
                self.show(game, Top::Save);
            }
            104 => {
                self.hide(Top::Game);
                self.show(game, Top::Load);
            }
            // «Загрузить последнюю» (`LastLoad`): последний записанный сейв любого вида.
            105 => {
                // Хост сетевой игры: самое свежее из сетевых — свои сохранения и сохранение хоста (вход и уход игроков,
                // раз в 5 минут).
                let pick = if self.net_host {
                    crate::netsave::latest(&self.root_dir)
                } else {
                    self.profile.clone().and_then(|p| crate::save::last(&crate::save::list(game, &self.root_dir, &p, false), "")).map(|si| si.dir)
                };
                if let Some(dir) = pick {
                    self.close_all();
                    self.acts.push(Act::Load(dir));
                }
            }
            106 if !death => {
                let text = self.ui.string("ExitCurGame");
                self.ask(game, &text, 2, Ask::QuitToMain);
            }
            106 => {
                self.close_all();
                self.acts.push(Act::QuitToMainMenu);
            }
            107 if !death => {
                let text = self.ui.string("quitGameWithSaveWarn");
                self.ask(game, &text, 2, Ask::Quit);
            }
            107 => self.acts.push(Act::Quit),
            108 => {
                self.hide(Top::Game);
                self.show(game, Top::Options);
            }
            109 => {
                self.hide(Top::Game);
                self.acts.push(Act::Resume);
            }
            110 => {
                self.close_all();
                self.acts.push(Act::StartFromBegin);
            }
            111 => {
                let text = tr("menu.respawn_ask");
                self.ask(game, text, 2, Ask::Respawn);
            }
            _ => {
                // Подменю по номеру пункта.
                if let Some(j) = self.ui.wnds[wnd].attr("index").and_then(|v| v.parse::<usize>().ok()) {
                    if !self.tree.at(&self.cur).children[j].children.is_empty() {
                        self.cur.push(j);
                        self.layout_game_menu(game);
                    }
                }
            }
        }
    }

    /// «Назад» и `Esc` в меню в игре: на уровень выше, с нижнего — закрыть (кроме гибели).
    fn game_back(&mut self) {
        if self.tree.at(&self.cur).name == "DeathMenu" {
            return;
        }
        if self.cur != self.min {
            self.cur.pop();
            self.relayout = true;
        } else {
            self.hide(Top::Game);
            self.acts.push(Act::Resume);
        }
    }

    /// `OptionsWnd::OnWndNotify` и вкладки.
    fn options_click(&mut self, game: &Game, name: &str) {
        if let Some(t) = TABS.iter().position(|(n, _)| *n == name) {
            if self.options.as_ref().is_some_and(|o| o.cur != Some(t)) && self.leave_control(game, After::Tab(t)) {
                self.set_tab(Some(t));
            }
            return;
        }
        match name {
            "btnExit" => {
                if self.leave_control(game, After::CloseOptions) {
                    self.close_options(game);
                }
            }
            "btnFovPrev" => self.step_slider(game, "sliderFov", 3, -1),
            "btnFovNext" => self.step_slider(game, "sliderFov", 3, 1),
            "btnDeformPrev" => self.step_slider(game, "sliderDeform", 3, -5),
            "btnDeformNext" => self.step_slider(game, "sliderDeform", 3, 5),
            "btnGearSoundPrev" => self.step_slider(game, "sliderGearSound", 1, -10),
            "btnGearSoundNext" => self.step_slider(game, "sliderGearSound", 1, 10),
            "btnFpsLimitPrev" => self.step_slider(game, "sliderFpsLimit", 0, -1),
            "btnFpsLimitNext" => self.step_slider(game, "sliderFpsLimit", 0, 1),
            "btnFpsBgPrev" => self.step_slider(game, "sliderFpsBg", 0, -1),
            "btnFpsBgNext" => self.step_slider(game, "sliderFpsBg", 0, 1),
            "btnGodRaysPrev" => self.step_slider(game, "sliderGodRays", 0, -5),
            "btnGodRaysNext" => self.step_slider(game, "sliderGodRays", 0, 5),
            "btnMotionBlurPrev" => self.step_slider(game, "sliderMotionBlur", 0, -5),
            "btnMotionBlurNext" => self.step_slider(game, "sliderMotionBlur", 0, 5),
            "btnAoPrev" => self.step_slider(game, "sliderAo", 0, -5),
            "btnAoNext" => self.step_slider(game, "sliderAo", 0, 5),
            "btnAmbientPrev" => self.step_slider(game, "sliderAmbient", 0, -5),
            "btnAmbientNext" => self.step_slider(game, "sliderAmbient", 0, 5),
            "btnShadowDistPrev" => self.step_slider(game, "sliderShadowDist", 0, -(crate::graphics::SHADOW_DIST_STEP as i32)),
            "btnShadowDistNext" => self.step_slider(game, "sliderShadowDist", 0, crate::graphics::SHADOW_DIST_STEP as i32),
            "btnGammaPrev" => self.step_slider(game, "sliderGamma", 0, -1),
            "btnGammaNext" => self.step_slider(game, "sliderGamma", 0, 1),
            "btnMusicVolumePrev" => self.step_slider(game, "sliderMusicVolume", 1, -1),
            "btnMusicVolumeNext" => self.step_slider(game, "sliderMusicVolume", 1, 1),
            "btnEffectsVolumePrev" => self.step_slider(game, "sliderEffectsVolume", 1, -1),
            "btnEffectsVolumeNext" => self.step_slider(game, "sliderEffectsVolume", 1, 1),
            "btnSpeakVolumePrev" => self.step_slider(game, "sliderSpeakVolume", 1, -1),
            "btnSpeakVolumeNext" => self.step_slider(game, "sliderSpeakVolume", 1, 1),
            "btnMouseSensitivityPrev" => self.step_slider(game, "sliderMouseSensitivity", 2, -1),
            "btnMouseSensitivityNext" => self.step_slider(game, "sliderMouseSensitivity", 2, 1),
            "btnNumRepliesPrev" => self.step_slider(game, "sliderNumReplies", 3, -1),
            "btnNumRepliesNext" => self.step_slider(game, "sliderNumReplies", 3, 1),
            // Раскладка: «Применить» — записать, «По умолчанию» — раскладка по умолчанию (`LoadFromDefaults`).
            "btnSave" => self.apply_bindings(),
            "btnDefaults" => {
                self.bindings = Bindings::defaults(game);
                if let Some(o) = self.options.as_mut() {
                    o.bindings_changed = true;
                }
                self.refresh_bind_rows();
            }
            _ => {}
        }
    }

    /// Закрыть окно сохранения или загрузки (`LSWnd::OnKey` с `Esc`, «Выход»): в игре — снова меню.
    fn close_ls(&mut self, game: &Game, top: Top) {
        self.hide(top);
        if self.in_game {
            self.open_game_menu(game, "main");
        }
    }

    /// Клавиша. `true` — меню её забрало.
    pub fn key(&mut self, game: &Game, code: KeyCode, pressed: bool) -> bool {
        // Модификаторы для наборов раскладки.
        let m = match code {
            KeyCode::ControlLeft | KeyCode::ControlRight => Some(0),
            KeyCode::ShiftLeft | KeyCode::ShiftRight => Some(1),
            KeyCode::AltLeft | KeyCode::AltRight => Some(2),
            _ => None,
        };
        if let Some(i) = m {
            self.mods[i] = pressed;
        }
        if !self.open() {
            return false;
        }
        if let Some((m, _)) = self.msgbox.as_ref() {
            if pressed && matches!(code, KeyCode::Escape | KeyCode::Enter | KeyCode::NumpadEnter) {
                let r = m.key(code != KeyCode::Escape);
                self.answered(game, r);
            }
            return true;
        }
        // Кнопка раскладки ждёт клавишу (`KeySetButton::OnKey`): модификатор один — при отпускании,
        // остальное — при нажатии вместе с зажатыми модификаторами; `Esc` — отказ.
        if let Some(btn) = self.options.as_ref().and_then(|o| o.capture) {
            if code == KeyCode::Escape {
                if pressed {
                    self.options.as_mut().unwrap().capture = None;
                }
                return true;
            }
            let keys: Option<Vec<String>> = match m {
                Some(i) if !pressed => Some(vec![["KEY_CONTROL", "KEY_SHIFT", "KEY_ALT"][i].to_string()]),
                Some(_) => None,
                None if pressed => crate::input::key_name(code).map(|k| {
                    let mut v = vec![k];
                    for (i, n) in ["KEY_CONTROL", "KEY_SHIFT", "KEY_ALT"].iter().enumerate().rev() {
                        if self.mods[i] && v.len() < 3 {
                            v.push(n.to_string());
                        }
                    }
                    v
                }),
                None => None,
            };
            if let Some(keys) = keys {
                self.options.as_mut().unwrap().capture = None;
                self.process_binding(game, btn, keys);
            }
            return true;
        }
        if !pressed {
            return true;
        }
        match code {
            KeyCode::Escape => self.escape(game),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Home | KeyCode::End | KeyCode::ArrowLeft | KeyCode::ArrowRight | KeyCode::Delete if self.top_edit().is_some() => {
                self.edit_key(code);
            }
            // Вставка из буфера обмена (у оригинала её нет; пользователь 27.10.2026 — адрес хоста кооператива): первая
            // строка без пробелов по краям, буквами через `text` — сколько влезет в поле.
            KeyCode::KeyV | KeyCode::Insert if self.top_edit().is_some() && (self.mods[0] && code == KeyCode::KeyV || self.mods[1] && code == KeyCode::Insert) => {
                if let Some(c) = crate::console::get_clipboard() {
                    let line = c.lines().next().unwrap_or("").trim().to_string();
                    self.text(&line);
                }
            }
            KeyCode::Tab if self.top() == Some(Top::Difficulty) => self.next_edit(self.mods[1]),
            KeyCode::Enter | KeyCode::NumpadEnter => match self.top() {
                Some(Top::Difficulty) => self.close_difficulty(game, true),
                Some(Top::Avatar) => self.avatar_done(true),
                Some(Top::Profiles) => self.chose_profile(game),
                Some(Top::NewProfile) => self.create_profile(game),
                Some(Top::Save) => self.ls_save(game),
                Some(Top::Load) => self.ls_load(),
                _ => {}
            },
            _ => {}
        }
        true
    }

    /// `Esc` по верхнему окну.
    fn escape(&mut self, game: &Game) {
        let open: Vec<usize> = self.widgets.iter().filter(|(_, w)| matches!(&w.kind, Kind::Combo(c) if c.open)).map(|(&i, _)| i).collect();
        if !open.is_empty() {
            for c in open {
                if let Some(Widget { kind: Kind::Combo(cb), .. }) = self.widgets.get_mut(&c) {
                    cb.set_open(&mut self.ui, false);
                }
            }
            return;
        }
        match self.top() {
            Some(Top::Main) => self.quit_to_windows(game),
            Some(Top::Difficulty) => self.close_difficulty(game, false),
            Some(Top::Avatar) => self.avatar_done(false),
            Some(Top::Game) => {
                self.game_back();
                if std::mem::take(&mut self.relayout) {
                    self.layout_game_menu(game);
                }
            }
            Some(Top::Options) => self.options_click(game, "btnExit"),
            Some(t @ (Top::Save | Top::Load)) => self.close_ls(game, t),
            // `CreditsWnd::OnKey`: `Esc` — выход.
            Some(Top::Credits) => self.hide(Top::Credits),
            Some(Top::Profiles) => self.hide(Top::Profiles),
            // `NewProfileWnd::OnKey`: `Esc` — только если «Отмена» включена.
            Some(Top::NewProfile) => {
                let cancel = self.new_profile_wnd.and_then(|w| self.ui.find(w, "btnCancel"));
                if cancel.is_none_or(|b| self.ui.wnds[b].style & WS_DISABLE == 0) {
                    self.hide(Top::NewProfile);
                }
            }
            None => {}
        }
    }

    /// Кадр меню (`dt` — настоящее время кадра): отложенная раскладка меню в игре, ход титров.
    pub fn frame(&mut self, game: &Game, dt: f32) {
        self.clock += dt;
        if std::mem::take(&mut self.relayout) && self.top() == Some(Top::Game) {
            self.layout_game_menu(game);
        }
        if self.top() == Some(Top::Credits) {
            self.credits_frame();
        }
        self.avatar_frame();
        self.respawn_frame(game);
        if self.options.is_some() {
            self.slider_ends();
        }
    }

    /// `Update…PrevNextButtonsState` вкладок настроек (#81): «−» гаснет на минимуме ползунка, «+» — на максимуме
    /// (`EnableWindow(notch > GetMin())`), рисунок — `bgDisable` рамки `PaneBtnSlider…`. Кнопки `btnXPrev`/`btnXNext`
    /// ползунка `sliderX`; выключенная строка (флажок снят — `update_…_rows`) гасит их вместе с ползунком.
    fn slider_ends(&mut self) {
        let sliders: Vec<(usize, i32, i32, i32)> = self.widgets.iter()
            .filter_map(|(&id, w)| match w.kind { Kind::Slider { min, max, cur } => Some((id, min, max, cur)), _ => None })
            .collect();
        for (id, min, max, cur) in sliders {
            let Some(row) = self.ui.wnds[id].name.strip_prefix("slider").map(str::to_string) else { continue };
            let Some(parent) = self.ui.wnds[id].parent else { continue };
            let on = self.ui.wnds[id].style & WS_DISABLE == 0;
            for (suffix, enabled) in [("Prev", on && cur > min), ("Next", on && cur < max)] {
                if let Some(b) = self.ui.find(parent, &format!("btn{row}{suffix}")) {
                    if enabled {
                        self.ui.wnds[b].style &= !WS_DISABLE;
                    } else {
                        self.ui.wnds[b].style |= WS_DISABLE;
                    }
                }
            }
        }
    }

    /// Обратный отсчёт «Возродиться (через N с)»: раз в секунду меню гибели раскладывается заново, по истечении пункт
    /// включается.
    fn respawn_frame(&mut self, game: &Game) {
        let Some(t) = self.respawn_at else { return };
        let left = (t - self.clock).ceil() as i32;
        if left == self.respawn_shown {
            return;
        }
        self.respawn_shown = left;
        if left <= 0 {
            self.respawn_at = None;
            if let Some(path) = self.tree.path_to("DeathMenu") {
                if let Some(r) = self.tree.at_mut(&path).children.iter_mut().find(|c| c.name == RESPAWN) {
                    r.disabled = false;
                }
            }
        }
        if self.top() == Some(Top::Game) && self.tree.at(&self.cur).name == "DeathMenu" {
            self.layout_game_menu(game);
        }
    }

    /// `CreditsWnd::OnNewFrame`: кончился перерыв — страница, кончилась страница — перерыв перед
    /// следующей, страниц больше нет — выход.
    fn credits_frame(&mut self) {
        let clock = self.clock;
        let Some(c) = self.credits.as_mut() else { return };
        // `UpdatePortraitAnimation`: к концу анимации — случайная стоячая; кадр портрета.
        if let Some(p) = c.portrait.as_mut() {
            if !c.in_break {
                p.npc_update(&mut c.rand);
            }
            p.tick(&mut self.ui);
        }
        let Some(i) = c.cur else {
            self.hide(Top::Credits);
            return;
        };
        let period = if c.in_break { c.break_time } else { c.pages[i].show_time };
        if clock - c.start < period {
            return;
        }
        if c.in_break {
            c.in_break = false;
        } else if i + 1 < c.pages.len() {
            c.cur = Some(i + 1);
            c.in_break = true;
        } else {
            self.hide(Top::Credits);
            return;
        }
        c.start = clock;
        self.update_credits();
        self.credits_switch();
    }

    /// `PlaySwitchSound`: прежний звук смены стихает, звучит звук перерыва или показа.
    fn credits_switch(&mut self) {
        let Some(c) = self.credits.as_mut() else { return };
        if let Some(k) = c.switch.take() {
            self.ui.stop_sound(k);
        }
        let file = &c.sounds[if c.in_break { 0 } else { 1 }];
        if !file.is_empty() {
            c.switch = Some(self.ui.play_file(file, false));
        }
    }

    /// `UpdateBg`, `UpdateText`: фон показа или перерыва, текст страницы своим кеглем.
    fn update_credits(&mut self) {
        // `UpdatePortrait`: модель страницы со случайной стоячей анимацией; в перерыве — пусто.
        if let Some(c) = self.credits.as_mut() {
            let page = c.cur.filter(|_| !c.in_break).and_then(|i| c.pages.get(i)).map(|p| (p.model.clone(), p.skin, p.cfg));
            if let Some(p) = c.portrait.as_mut() {
                match page.filter(|(m, ..)| !m.is_empty()) {
                    Some((m, skin, cfg)) if p.set_model_look(&m, skin, cfg) => {
                        let stand = [crate::anim::STAND1, crate::anim::STAND2, crate::anim::MOVE1][c.rand.next() as usize % 3];
                        if !p.set_action(stand) {
                            p.set_action(crate::anim::STAND1);
                        }
                    }
                    _ => p.clear(&mut self.ui),
                }
            }
        }
        let Some(c) = self.credits.as_ref() else { return };
        let (wnd, text, in_break) = (c.wnd, c.text, c.in_break);
        let page = c.cur.map(|i| (c.pages[i].text.clone(), c.pages[i].font_size));
        self.ui.wnds[wnd].back = c.back[in_break as usize].clone().or_else(|| self.ui.wnds[wnd].back.clone());
        if let Some(t) = text {
            match page {
                Some((s, size)) if !in_break => {
                    let font = text::scaled_font(&mut self.ui.fonts, 0, size);
                    self.ui.wnds[t].font = font as i32;
                    self.ui.wnds[t].caption = s;
                }
                _ => self.ui.wnds[t].caption.clear(),
            }
        }
    }

    /// Стрелка титров (`CreditsWnd::Pointer::Draw`): поворот вокруг оси на экране, угол — по ходу
    /// страницы (`Pointer::Update`).
    fn credits_pointer(&self, out: &mut Vec<Sprite>) {
        let Some(c) = self.credits.as_ref().filter(|_| self.top() == Some(Top::Credits)) else { return };
        let (lo, hi) = (-std::f32::consts::FRAC_PI_4, std::f32::consts::FRAC_PI_4);
        let angle = match c.cur {
            Some(i) => {
                let period = if c.in_break { c.break_time } else { c.pages[i].show_time };
                let (from, to) = if c.in_break { (hi, lo) } else { (lo, hi) };
                if period < 0.001 { from } else { (to - from) / period * (self.clock - c.start) + from }
            }
            None => lo,
        };
        // Середина спрайта — ось, сдвинутая на `-axis` по повёрнутой вертикали.
        let (sn, cs) = angle.sin_cos();
        let off = -crate::ui::layout::get().credits_pointer_axis;
        let at = (crate::ui::layout::get().credits_pointer_screen.0 - sn * off, crate::ui::layout::get().credits_pointer_screen.1 + cs * off);
        out.push(super::hud::rotated_about(c.pointer.clone(), at, (crate::ui::layout::get().credits_pointer_sz.0 * 0.5, crate::ui::layout::get().credits_pointer_sz.1 * 0.5), 0xFFFF_FFFF, angle, (0.0, 0.0)));
    }

    // ---------------------------------------------------------------- рисование

    pub fn sprites(&self) -> Vec<Sprite> {
        if !self.open() {
            return Vec::new();
        }
        let credits = self.credits.as_ref().map(|c| c.wnd);
        let hovered = self.hovered_widget();
        self.ui.paint(&|id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>| {
            self.paint_widget(id, original, clipped, hovered, out);
            if Some(id) == credits {
                self.credits_pointer(out);
            }
            for l in [self.save_list.as_ref(), self.load_list.as_ref()].into_iter().flatten() {
                if l.wnd == id {
                    self.paint_saves(l, original, clipped, out);
                }
            }
        }, &|id: usize, _: &Rect, _: &Rect, out: &mut Vec<Sprite>| {
            if Some(id) == self.bind_list() {
                self.paint_scroll(id, out);
            }
            self.paint_net_bar(id, out);
            if let (Some(bar), Some(p), Some(o)) = (self.video_bar_rect(), self.scroll_pane.as_ref(), self.options.as_ref()) {
                if o.pages[0] == Some(id) {
                    let screen = Rect::new(0.0, 0.0, self.ui.width, self.ui.height);
                    o.video_bar.paint(&self.ui, p, &bar, &screen, self.mouse, out);
                }
            }
        })
    }

    fn hovered_widget(&self) -> Option<usize> {
        if self.msgbox.is_some() {
            return None;
        }
        self.widget_at(self.mouse.0, self.mouse.1)
    }

    fn paint_widget(&self, id: usize, original: &Rect, clipped: &Rect, hovered: Option<usize>, out: &mut Vec<Sprite>) {
        let Some(wd) = self.widgets.get(&id) else { return };
        let w = &self.ui.wnds[id];
        let over = hovered == Some(id) && inside(original, self.mouse.0, self.mouse.1);
        let disabled = w.style & WS_DISABLE != 0;
        let full = Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h);
        let state = if disabled {
            3
        } else if over && self.pressed == Some(id) {
            1
        } else if over {
            2
        } else {
            0
        };
        let text = |caption: &str, color: u32, out: &mut Vec<Sprite>| {
            let mut t = w.clone();
            t.caption = caption.to_string();
            t.text_color = color;
            self.ui.draw_wnd_text(&t, original, clipped, out);
        };
        let text_color = if disabled { w.attr("textColorDisabled").and_then(|c| u32::from_str_radix(c.trim(), 16).ok()).unwrap_or(0xFF8F_8F8F) } else { w.text_color };
        match &wd.kind {
            Kind::Button => {
                match &wd.images {
                    Some(images) => {
                        let tex = images[state].clone().or_else(|| images[0].clone());
                        let clr = if disabled && images[3].is_none() { self.ui.resolve(3) } else { self.ui.resolve(w.color) };
                        self.ui.imaged(original, clipped, &full, clr, tex, [0.0, 0.0, 1.0, 1.0], out);
                    }
                    None => {
                        let clr = if disabled { self.ui.resolve(3) } else { self.ui.resolve(w.color) };
                        self.ui.paint_pane_state(&w.pane, w.pane_flags, state, &full, clr, original, clipped, out);
                    }
                }
                text(&wd.caption, text_color, out);
            }
            // `CheckWnd::OnNcPaint`: квадрат со стороной в высоту окна, панелью `SetCheck` — `checkedPaneName` или
            // `uncheckedPaneName` (по умолчанию `defaultCheckChecked`/`defaultCheckUnchecked`, `paneName` окна она
            // заменяет), состояние — как у кнопки: под мышью, нажат, выключен (issue #25: был `paneName` с «нажат»
            // вместо галочки).
            Kind::Check(on) => {
                let r = Rect::new(0.0, 0.0, w.bounds.h, w.bounds.h);
                let pane = match *on {
                    true => w.attr("checkedPaneName").map(str::trim).filter(|p| !p.is_empty()).unwrap_or("defaultCheckChecked"),
                    false => w.attr("uncheckedPaneName").map(str::trim).filter(|p| !p.is_empty()).unwrap_or("defaultCheckUnchecked"),
                };
                self.ui.paint_pane_state(pane, w.pane_flags, state, &r, self.ui.resolve(w.color), original, clipped, out);
            }
            Kind::Slider { min, max, cur } => {
                // `SliderWnd::OnPaint`: края, полоса, бегунок.
                let clr = if disabled { self.ui.resolve(3) } else { 0xFFFF_FFFF };
                let side = self.slider_tex[0].as_ref().map_or(0.0, |t| self.ui.texture_size(t).0);
                let h = w.bounds.h;
                self.ui.imaged(original, clipped, &Rect::new(0.0, 0.0, side, h), clr, self.slider_tex[0].clone(), [0.0, 0.0, 1.0, 1.0], out);
                self.ui.imaged(original, clipped, &Rect::new(w.bounds.w - side, 0.0, side, h), clr, self.slider_tex[1].clone(), [0.0, 0.0, 1.0, 1.0], out);
                let body = w.bounds.w - side * 2.0;
                self.ui.imaged(original, clipped, &Rect::new(side, 0.0, body, h), clr, self.slider_tex[2].clone(), [0.0, 0.0, body / h, 1.0], out);
                let notch = self.slider_ratio * h;
                let t = if max > min { (*cur - *min) as f32 / (*max - *min) as f32 } else { 0.0 };
                self.ui.imaged(original, clipped, &Rect::new((w.bounds.w - notch) * t, 0.0, notch, h), clr, self.slider_tex[3].clone(), [0.0, 0.0, 1.0, 1.0], out);
            }
            Kind::Combo(c) => {
                c.paint(&self.ui, original, clipped, self.mouse, self.pressed == Some(id), out);
            }
            // `ListBoxWnd::OnPaint`: рамка, выбранная строка — цвет схемы 1, строки текстом окна.
            Kind::List { items, sel, .. } => {
                self.ui.paint_pane(&w.pane, w.pane_flags, &full, self.ui.resolve(w.color), original, clipped, out);
                let Some(font) = self.ui.fonts.get(w.font.max(0) as usize) else { return };
                let c = w.client();
                let row = text::extent(font, "Ap").1;
                let clip = clipped.intersect(&Rect::new(original.x + c.x, original.y + c.y, c.w, c.h));
                for (i, item) in items.iter().enumerate() {
                    let y = original.y + c.y + i as f32 * row;
                    if *sel == Some(i) {
                        self.ui.imaged(original, &clip, &Rect::new(c.x, y - original.y, c.w, row), self.ui.resolve(1), None, [0.0, 0.0, 1.0, 1.0], out);
                    }
                    let x = if w.format == text::TF_CENTER { original.x + c.x + c.w * 0.5 } else { original.x + c.x };
                    let line = text::Line { x, y, text: format!("@{:08x}{item}", self.ui.resolve(w.text_color)), color: 0xFFFF_FFFF };
                    text::draw_line(font, &line, w.format, &clip, out);
                }
            }
            // `EditWnd::OnPaint`: рамка; в «быстром стирании» — выделение шириной текста; текст; курсор `_` цветом
            // `cursorColor` у своей позиции (мигает: секунда, видно вторую половину).
            Kind::Edit(t) => {
                self.ui.paint_pane(&w.pane, w.pane_flags, &full, self.ui.resolve(w.color), original, clipped, out);
                let mut e = w.clone();
                e.caption = t.clone();
                e.text_color = text_color;
                e.format = text::TF_LEFT;
                e.style |= 0x800;
                e.client_edges = [8.0, 0.0, 8.0, 0.0];
                let (tw, th) = self.ui.measure(t, w.font, 0, 0.0);
                let line_h = if t.is_empty() { self.ui.measure("A", w.font, 0, 0.0).1 } else { th };
                let y = crate::cpp::clamp((full.h - line_h) * 0.5, 0.0, full.h);
                if self.quick_erase.contains(&id) {
                    self.ui.imaged(original, clipped, &Rect::new(8.0, y, tw, line_h), self.ui.resolve(1), None, [0.0, 0.0, 1.0, 1.0], out);
                }
                self.ui.draw_wnd_text(&e, original, clipped, out);
                // Курсор — только у поля, куда идут буквы (в окне «Новая игра» их несколько).
                if (self.started.elapsed().as_millis() % 1000) > 500 && self.top_edit() == Some(id) {
                    let len = t.chars().count();
                    let at = self.edit_cursor.get(&id).copied().unwrap_or(len).min(len);
                    let prefix: String = t.chars().take(at).collect();
                    let x = self.ui.measure(&prefix, w.font, 0, 0.0).0;
                    let color = self.ui.resolve(w.attr("cursorColor").and_then(|c| u32::from_str_radix(c.trim(), 16).ok()).unwrap_or(1));
                    let mut c = w.clone();
                    c.caption = format!("@{color:08x}_");
                    c.format = text::TF_LEFT;
                    c.style |= 0x800;
                    c.client_edges = [8.0 + x, 0.0, 0.0, 0.0];
                    self.ui.draw_wnd_text(&c, original, clipped, out);
                }
            }
            Kind::Key { .. } => {
                // `KeySetButton::OnNcPaint`: под мышью или в ожидании — заливка, текст мигает в ожидании.
                let capture = self.options.as_ref().and_then(|o| o.capture);
                let waiting = capture == Some(id);
                if (over || waiting) && (capture.is_none() || waiting) {
                    self.ui.imaged(original, clipped, &full, 0xFFFF_CC00, None, [0.0, 0.0, 1.0, 1.0], out);
                }
                let blink = waiting && (self.started.elapsed().as_millis() / 300) % 2 == 1;
                text(&wd.caption, if blink { 0xF0FF_0000 } else { TEXT_GRAY }, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn menu() -> (Game, Menu) {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let mut settings = Settings::load(&game);
        // Опции движка — по умолчанию, а не из `data/exm_config.xml` корня игры: там остаются записи прогонов и окна.
        settings.graphics = crate::graphics::Graphics { brightness: settings.graphics.brightness, bloom: settings.graphics.bloom, ..Default::default() };
        (settings.deform, settings.deform_power) = (true, crate::deform::POWER_DEFAULT);
        let bindings = Bindings::defaults(&game);
        let mut m = Menu::new(&game, settings, bindings);
        // Записи — во временную папку, не в корень игры.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        m.root_dir = std::env::temp_dir().join(format!("exm_menu_test_{}_{n}", std::process::id()));
        (game, m)
    }

    /// Щелчок по середине окна `id`.
    pub(super) fn click(m: &mut Menu, game: &Game, id: usize) {
        let r = m.ui.screen_rect(id);
        let (x, y) = (r.x + r.w * 0.5, r.y + r.h.min(30.0) * 0.5);
        m.mouse(game, x, y, "down", 0.0);
        m.mouse(game, x, y, "up", 0.0);
    }

    fn find(m: &Menu, top: Top, name: &str) -> usize {
        m.ui.find(m.wnd_of(top).expect("окно"), name).unwrap_or_else(|| panic!("нет {name}"))
    }

    #[test]
    fn new_game_with_difficulty() {
        let (game, mut m) = menu();
        m.open_main(&game);
        let w = find(&m, Top::Main, "itemNewGame");
        click(&mut m, &game, w);
        assert_eq!(m.top(), Some(Top::Difficulty));
        // Список уровней: открыть и выбрать последний («Мастер»).
        let cb = find(&m, Top::Difficulty, "cbDifficultyLevels");
        click(&mut m, &game, cb);
        let (_, list, item_h) = match &m.widgets[&cb].kind {
            Kind::Combo(c) => c.geom(&m.ui).expect("список"),
            _ => unreachable!(),
        };
        let last = game.difficulty.levels.len() - 1;
        let y = list.y + m.ui.pane_bar_used("PaneComboBox", 0) + (last as f32 + 0.5) * item_h;
        m.mouse(&game, list.x + 20.0, y, "down", 0.0);
        m.mouse(&game, list.x + 20.0, y, "up", 0.0);
        let w = find(&m, Top::Difficulty, "btnChose");
        click(&mut m, &game, w);
        assert_eq!(m.settings.difficulty, last);
        assert_eq!(m.take_acts(), vec![Act::Settings, Act::NewGame]);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Окно «Новая игра» движка: «Отмена» закрывает без новой игры; поля кооператива — по режиму; «Начать» в
    /// кооперативе проверяет поля и отдаёт `Act::Coop`, «впервые» выдаёт идентификатор.
    #[test]
    fn new_game_cancel_and_coop_fields() {
        let (game, mut m) = menu();
        // Поля — с чистого профиля, не с того, что записал игрок.
        (m.settings.coop_mode, m.settings.coop) = (0, Default::default());
        m.open_main(&game);
        let w = find(&m, Top::Main, "itemNewGame");
        click(&mut m, &game, w);
        let disabled = |m: &Menu, name: &str| m.ui.wnds[find(m, Top::Difficulty, name)].style & WS_DISABLE != 0;
        // Одиночная: строк кооператива в окне нет, рамка ниже, «Начать» выше.
        let shown = |m: &Menu, name: &str| m.wnd_of(Top::Difficulty).and_then(|t| m.ui.find(t, name)).is_some();
        let frame_h = |m: &Menu| m.ui.wnds[find(m, Top::Difficulty, "wndMainFrame")].bounds.h;
        let start_y = |m: &Menu| m.ui.screen_rect(find(m, Top::Difficulty, "btnChose")).y;
        assert!(!shown(&m, "editCoop0") && !shown(&m, "checkCoopResume") && !shown(&m, "btnAvatar") && !disabled(&m, "btnChose"));
        let (single_h, single_y) = (frame_h(&m), start_y(&m));
        let mode = find(&m, Top::Difficulty, "cbGameMode");
        for (sel, nick, ip, id) in [(1, false, true, true), (2, false, false, true)] {
            m.set_combo(Some(mode), GAME_MODES.iter().map(|s| tr(s).to_string()).collect(), sel);
            m.on_combo(mode, sel);
            assert_eq!((disabled(&m, "editCoop0"), disabled(&m, "editCoop1"), disabled(&m, "editCoop4"), disabled(&m, "btnChose")), (nick, ip, id, false), "режим {sel}");
            assert!(frame_h(&m) > single_h + 300.0 && start_y(&m) > single_y + 150.0, "режим {sel}");
        }
        m.set_combo(Some(mode), GAME_MODES.iter().map(|s| tr(s).to_string()).collect(), 0);
        m.on_combo(mode, 0);
        assert!(!shown(&m, "editCoop0") && !shown(&m, "checkCoopFirst"));
        assert_eq!((frame_h(&m), start_y(&m)), (single_h, single_y));
        // «Присоединиться» без «впервые» — идентификатор включён; Tab идёт по включённым полям сверху вниз.
        m.set_combo(Some(mode), GAME_MODES.iter().map(|s| tr(s).to_string()).collect(), 2);
        m.on_combo(mode, 2);
        let first = find(&m, Top::Difficulty, "checkCoopFirst");
        click(&mut m, &game, first);
        assert!(!disabled(&m, "editCoop4"));
        let edit = |m: &Menu, i: usize| find(m, Top::Difficulty, &format!("editCoop{i}"));
        m.put_edit(edit(&m, 0), "Гость".into());
        assert_eq!(m.top_edit(), Some(edit(&m, 0)));
        m.next_edit(false);
        m.text("10.0.0.5");
        assert_eq!(m.edit_text(Some(edit(&m, 1))), "10.0.0.5");
        // Пароля нет — Enter не начинает, окно остаётся с сообщением.
        m.take_acts();
        m.key(&game, KeyCode::Enter, true);
        assert_eq!(m.top(), Some(Top::Difficulty));
        assert!(m.msgbox.is_some());
        m.msgbox = None;
        // Пароль есть, «впервые» снова стоит — идентификатор выдан и встал в поле; «Начать» — `Act::Coop`.
        m.put_edit(edit(&m, 3), "секрет".into());
        click(&mut m, &game, first);
        let start = find(&m, Top::Difficulty, "btnChose");
        click(&mut m, &game, start);
        let coop = m.take_acts().into_iter().find_map(|a| if let Act::Coop(c) = a { Some(c) } else { None }).expect("Act::Coop");
        assert_eq!((coop.host, coop.nick.as_str(), coop.addr.as_str(), coop.port, coop.password.as_str()), (false, "Гость", "10.0.0.5", 27500, "секрет"));
        assert!(crate::net::NetId::parse(&coop.id).is_some(), "{}", coop.id);
        assert_eq!((m.settings.coop_mode, m.settings.coop[4].as_str()), (2, coop.id.as_str()));
        // Снова окно: поля из профиля, «впервые» снят (идентификатор уже есть); «Отмена» закрывает без новой игры.
        m.open_main(&game);
        let w = find(&m, Top::Main, "itemNewGame");
        click(&mut m, &game, w);
        assert_eq!(m.edit_text(Some(edit(&m, 1))), "10.0.0.5");
        assert!(!disabled(&m, "editCoop4"));
        let cancel = find(&m, Top::Difficulty, "btnCancel");
        click(&mut m, &game, cancel);
        assert_eq!(m.top(), Some(Top::Main));
        assert!(!m.take_acts().iter().any(|a| matches!(a, Act::NewGame | Act::Coop(_))));
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    #[test]
    fn game_menu_esc_and_death() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        assert!(m.pauses());
        // «Вернуться в игру» — последняя кнопка корня.
        assert!(m.key(&game, KeyCode::Escape, true));
        assert!(!m.open());
        assert_eq!(m.take_acts(), vec![Act::Resume]);
        // Меню гибели: без «Назад», `Esc` его не закрывает, загрузок нет (у профиля нет сохранений).
        m.profile = Some("exm_test_no_saves".into());
        m.open_game_menu(&game, "DeathMenu");
        let names: Vec<String> = m.widgets.iter().filter(|(&id, w)| w.id != 0 && m.ui.wnds[id].parent == Some(m.game_wnd)).map(|(_, w)| w.caption.clone()).collect();
        assert!(names.contains(&m.ui.string("Start Game From Begin")));
        assert!(!names.contains(&m.ui.string("Back")) && !names.contains(&m.ui.string("Load Game")));
        m.key(&game, KeyCode::Escape, true);
        assert!(m.open());
    }

    /// Сеть, пожелания #34: под списком игроков у гостя — «Телепортироваться к хосту», у хоста — «Активация триггеров
    /// гостями»; щелчок — в настройки.
    #[test]
    fn coop_pause_checks() {
        for guest in [true, false] {
            let (game, mut m) = menu();
            m.start_game();
            m.net_guest = guest;
            m.set_net_players(&game, vec![("Хост".into(), "HOST".into(), true, String::new()), ("Гость".into(), "GST1".into(), true, String::new())]);
            m.open_game_menu(&game, "main");
            let name = if guest { "checkCoopTeleport" } else { "checkCoopTriggers" };
            let id = m.widgets.keys().copied().find(|&i| m.ui.wnds[i].name == name).expect("флажок");
            assert!(matches!(m.widgets[&id].kind, Kind::Check(true)));
            click(&mut m, &game, id);
            assert_eq!(if guest { m.settings.coop_teleport } else { m.settings.coop_triggers }, false);
            let _ = std::fs::remove_dir_all(&m.root_dir);
        }
    }

    #[test]
    fn rebind_key_in_options() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        assert_eq!(m.top(), Some(Top::Options));
        let w = find(&m, Top::Options, "tabBtnControl");
        click(&mut m, &game, w);
        // Первая кнопка строки «Газ» ждёт клавишу, T — новый набор.
        let btn = m.options.as_ref().unwrap().rows[0][2];
        click(&mut m, &game, btn);
        assert_eq!(m.options.as_ref().unwrap().capture, Some(btn));
        m.key(&game, KeyCode::KeyT, true);
        assert_eq!(m.bindings.impulse_for(&["KEY_T".to_string()]), Some("IM_CAR_ACC"));
        assert_eq!(m.bindings.impulse_for(&["KEY_W".to_string()]), None);
        // Выход из настроек спрашивает о раскладке; «Нет» — раскладка прежняя, и снова меню игры.
        let w = find(&m, Top::Options, "btnExit");
        click(&mut m, &game, w);
        assert!(m.msgbox.is_some());
        let (mb, _) = m.msgbox.as_ref().unwrap();
        let _ = mb;
        m.answered(&game, 2);
        assert_eq!(m.bindings.impulse_for(&["KEY_W".to_string()]), Some("IM_CAR_ACC"));
        assert_eq!(m.top(), Some(Top::Game));
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Строки ограничителя кадров (issue #26): «В фоне» доступна и без основного (№146); флажки и ползунки — в
    /// настройки, ползунки 60…частота монитора (без вертикальной синхронизации — выше), подпись с числом; строки —
    /// сразу под разрешением.
    #[test]
    fn video_page_fps_limit_rows() {
        let (game, mut m) = menu();
        m.set_refresh_rate(165);
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnVideo");
        click(&mut m, &game, w);
        let off = |m: &Menu, name: &str| m.ui.wnds[m.page_child(0, name).unwrap()].style & WS_DISABLE != 0;
        assert!(!off(&m, "checkFpsLimit") && !off(&m, "checkFpsBg") && !off(&m, "sliderFpsBg"));
        let y = |m: &Menu, name: &str| m.video_y(name).unwrap();
        let step = y(&m, "lblFullScreen") - y(&m, "lblResolution");
        for (i, row) in ["lblVSync", "lblFpsLimit", "lblFpsBg", "lblGamma"].into_iter().enumerate() {
            assert_eq!(y(&m, row), y(&m, "lblFullScreen") + step * (i + 1) as f32, "{row}");
        }
        assert_eq!(m.ui.wnds[m.page_child(0, "lblVSync").unwrap()].caption, "Верт. синхронизация");
        let vsync = m.page_child(0, "checkVSync").unwrap();
        m.on_check(vsync, false);
        assert!(!m.settings.graphics.vsync);
        let Kind::Slider { max, .. } = m.widgets[&m.page_child(0, "sliderFpsLimit").unwrap()].kind else { panic!("не ползунок") };
        assert_eq!(max, crate::graphics::FPS_MAX_FREE as i32);
        m.on_check(vsync, true);
        let check = m.page_child(0, "checkFpsLimit").unwrap();
        m.set_check(Some(check), true);
        m.on_check(check, true);
        assert!(m.settings.graphics.fps_on);
        assert!(!off(&m, "checkFpsBg") && !off(&m, "sliderFpsBg"));
        let Kind::Slider { min, max, .. } = m.widgets[&m.page_child(0, "sliderFpsLimit").unwrap()].kind else { panic!("не ползунок") };
        assert_eq!((min, max), (60, 165));
        m.step_slider(&game, "sliderFpsLimit", 0, -4);
        assert_eq!(m.settings.graphics.fps, 140);
        assert_eq!(m.ui.wnds[m.page_child(0, "lblFpsLimit").unwrap()].caption, "Огран. FPS: 140");
        // Сумеречные лучи — та же строка, сразу под «Солнцем» (просьба пользователя 02.11.2026).
        let sun = sun_slot().unwrap().1;
        assert_eq!(y(&m, "lblGodRays"), y(&m, sun) + step);
        assert_eq!(y(&m, "lblCloudShadows"), y(&m, "lblShadowDist") + step);
        assert!(m.page_child(0, "cbRayShadows").is_none());
        assert!(m.page_child(0, "checkRayShadows").is_none());
        assert_eq!(y(&m, "lblVolClouds"), y(&m, "lblCloudShadows") + step);
        let cloud_check = m.page_child(0, "checkVolClouds").unwrap();
        let cloud_combo = m.page_child(0, "cbVolClouds").unwrap();
        let check = m.ui.wnds[cloud_check].bounds;
        let list = m.ui.wnds[cloud_combo].bounds;
        assert!((check.y + 0.5 * check.h - list.y - 0.5 * list.h).abs() <= 3.0);
        assert!((check.x + check.w - list.x).abs() <= 3.0);
        let Kind::Combo(combo) = &m.widgets[&cloud_combo].kind else { panic!("не список") };
        assert_eq!(combo.sel, 0);
        assert_eq!(combo.items.iter().map(|item| item.2.as_str()).collect::<Vec<_>>(), ["Из погоды", "Случайно"]);
        m.on_combo(cloud_combo, 1);
        m.on_check(cloud_check, false);
        assert!(off(&m, "cbVolClouds"));
        m.on_check(cloud_check, true);
        assert!(!off(&m, "cbVolClouds"));
        assert_eq!(m.settings.graphics.cloud_placement, crate::graphics::CloudPlacement::Random);
        assert_eq!(m.video_rows().iter().position(|r| r.contains(&m.page_child(0, "lblGodRays").unwrap())), m.video_rows().iter().position(|r| r.contains(&m.page_child(0, sun).unwrap())).map(|i| i + 1));
        let check = m.page_child(0, "checkGodRays").unwrap();
        m.on_check(check, true);
        assert!(m.settings.graphics.god_rays);
        assert_eq!(m.ui.wnds[m.page_child(0, "lblGodRays").unwrap()].caption, format!("Сумеречные лучи: {}%", crate::graphics::GOD_RAYS_DEFAULT));
        m.step_slider(&game, "sliderGodRays", 0, 5);
        assert_eq!(m.settings.graphics.god_rays_power, crate::graphics::GOD_RAYS_DEFAULT + 5);
        let halo = m.page_child(0, "checkHalo").unwrap();
        let aberration = m.page_child(0, "checkChromaticAberration").unwrap();
        assert_eq!(y(&m, "lblChromaticAberration"), y(&m, "lblHalo") + step);
        assert!(m.settings.graphics.halo && m.settings.graphics.chromatic_aberration);
        m.on_check(aberration, false);
        assert!(m.settings.graphics.halo && !m.settings.graphics.chromatic_aberration);
        m.on_check(aberration, true);
        m.on_check(halo, false);
        assert!(!m.settings.graphics.halo && m.settings.graphics.chromatic_aberration);
        assert_eq!(y(&m, "lblMotionBlur"), y(&m, "lblChromaticAberration") + step);
        assert!(m.settings.graphics.motion_blur);
        let blur = m.page_child(0, "checkMotionBlur").unwrap();
        m.on_check(blur, false);
        m.step_slider(&game, "sliderMotionBlur", 0, 5);
        assert!(!m.settings.graphics.motion_blur && !m.settings.graphics.halo && m.settings.graphics.chromatic_aberration);
        assert_eq!(m.settings.graphics.motion_blur_power, crate::graphics::MOTION_BLUR_DEFAULT + 5);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Полоса «Графики» (issue #24): видна всегда; строки влезают — выключена; не влезают — колесо листает целыми
    /// строками, ушедшие за черты строки спрятаны.
    #[test]
    fn video_page_scrolls_rows() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnVideo");
        click(&mut m, &game, w);
        let visible = |m: &Menu, name: &str| m.page_child(0, name).is_some_and(|i| m.ui.wnds[i].style & WS_IS_VISIBLE != 0);
        let bar = m.video_bar_rect().expect("полоса видна");
        // До прокрутки видны тени от облаков под дальностью теней. Нижние опции за краем.
        assert!(m.options.as_ref().unwrap().video_bar.enabled());
        assert!(visible(&m, "cbResolution") && visible(&m, "checkFullScreen") && visible(&m, "checkFpsBg") && visible(&m, "sliderShadowDist") && visible(&m, "cbCloudShadows") && !visible(&m, "cbGrass") && !visible(&m, "cbFog"));
        assert!(!visible(&m, "btnApply") && !visible(&m, "wndLine2"));
        // Низ области под четвёртой строкой: влезают разрешение, полный экран, синхронизация, ограничитель.
        let full_y = m.ui.wnds[m.page_child(0, "lblFullScreen").unwrap()].bounds.y;
        let res_y = m.ui.wnds[m.page_child(0, "lblResolution").unwrap()].bounds.y;
        let line2 = m.page_child(0, "wndLine2").unwrap();
        m.ui.wnds[line2].bounds.y = res_y + (full_y - res_y) * 4.0;
        m.update_page(0);
        assert!(m.options.as_ref().unwrap().video_bar.enabled());
        assert!(visible(&m, "checkFpsLimit") && !visible(&m, "checkFpsBg"));
        m.video_mouse(bar.x - 100.0, bar.y + 10.0, "wheel", -1.0);
        assert!(!visible(&m, "cbResolution"));
        assert_eq!(m.ui.wnds[m.page_child(0, "lblFullScreen").unwrap()].bounds.y, res_y);
        // Щелчок колеса — строка вниз: въезжает «В фоне», яркость — следующей.
        assert!(visible(&m, "checkFpsBg") && !visible(&m, "sliderGamma") && !visible(&m, "checkAmbient"));
        // Раскладка страницы заново (смена опции) держит прокрутку и места строк.
        m.update_page(0);
        assert!(!visible(&m, "cbResolution"));
        assert_eq!(m.ui.wnds[m.page_child(0, "lblFullScreen").unwrap()].bounds.y, res_y);
        // Колесо над открытым списком листает список, а не страницу (issue #68).
        let cb = m.page_child(0, "cbWaterQuality").unwrap();
        if let Some(Widget { kind: Kind::Combo(c), .. }) = m.widgets.get_mut(&cb) {
            c.set_open(&mut m.ui, true);
        }
        m.video_mouse(bar.x - 100.0, bar.y + 10.0, "wheel", 5.0);
        assert!(!visible(&m, "cbResolution"));
        if let Some(Widget { kind: Kind::Combo(c), .. }) = m.widgets.get_mut(&cb) {
            c.set_open(&mut m.ui, false);
        }
        m.video_mouse(bar.x - 100.0, bar.y + 10.0, "wheel", 5.0);
        assert!(visible(&m, "cbResolution"));
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Разрешение и полный экран (issue #68): выбор в списке и флажок меняют режим сразу, без «Применить».
    #[test]
    fn video_page_applies_mode_at_once() {
        let (game, mut m) = menu();
        m.modes = vec![(1280, 720), (1920, 1080)];
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnVideo");
        click(&mut m, &game, w);
        m.take_acts();
        let check = m.page_child(0, "checkFullScreen").expect("флажок полного экрана");
        assert!(matches!(m.widgets[&check].kind, Kind::Check(_)));
        assert_eq!(m.ui.wnds[m.page_child(0, "lblFullScreen").unwrap()].caption, "Полный экран");
        let full = !m.settings.fullscreen;
        m.on_check(check, full);
        assert_eq!(m.settings.fullscreen, full);
        assert_eq!(m.take_acts(), vec![Act::Video]);
        let cb = m.page_child(0, "cbResolution").unwrap();
        m.on_combo(cb, 0);
        assert_eq!((m.settings.width, m.settings.height), (1280, 720));
        assert_eq!(m.take_acts(), vec![Act::Video]);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    #[test]
    fn video_page_shows_engine_graphics() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnVideo");
        click(&mut m, &game, w);
        let visible = |m: &Menu, name: &str| m.page_child(0, name).is_some_and(|i| m.ui.wnds[i].style & WS_IS_VISIBLE != 0);
        // Строки опций движка — по таблице, лишние строки оригинала и дальность спрятаны. Нижние строки таблицы, не
        // влезшие между чертами, спрятаны прокруткой — они показаны после неё.
        let rows = m.video_rows().len();
        for (i, (cb, lbl, _)) in GFX_SLOTS.iter().enumerate() {
            if i >= crate::graphics::CHOICES.len() {
                assert!(!visible(&m, cb), "{cb}");
            }
            if let Some(c) = crate::graphics::CHOICES.get(i) {
                assert_eq!(m.ui.wnds[m.page_child(0, lbl).unwrap()].caption, tr(c.text));
                let Kind::Combo(combo) = &m.widgets[&m.page_child(0, cb).unwrap()].kind else { panic!("{cb} не список") };
                assert_eq!(combo.items.len(), c.shown().len());
                if c.key == "exm_lights" {
                    assert_eq!(combo.items[2].2, "Ультра");
                    assert_eq!((c.get)(&m.settings.graphics), 2);
                }
            }
        }
        assert!(!visible(&m, "sliderFarDistance"));
        // Первая строка опций — сглаживание (`cbShadows`), последняя — блум (`cbFiltration`), №211.
        assert!(visible(&m, "cbShadows"));
        let bar = m.video_bar_rect().expect("полоса видна");
        // Прокрутка до конца показывает последнюю строку (пользователь 02.11.2026: «не опускается до конца»).
        for _ in 0..rows {
            m.video_mouse(bar.x - 100.0, bar.y + 10.0, "wheel", -1.0);
        }
        assert!(visible(&m, "cbFiltration") && !visible(&m, "checkFpsBg"));
        for _ in 0..rows {
            m.video_mouse(bar.x - 100.0, bar.y + 10.0, "wheel", 1.0);
        }
        assert!(visible(&m, "cbShadows"));
        // Выбор в списке — сразу в настройки.
        let check = m.page_child(0, "checkAmbient").unwrap();
        m.on_check(check, true);
        assert_eq!(m.settings.graphics.lighting, crate::graphics::Lighting::Enhanced);
        m.step_slider(&game, "sliderAmbient", 0, -5);
        assert_eq!(m.settings.graphics.lighting_power, crate::graphics::AMBIENT_DEFAULT - 5);
        m.take_acts();
        // Строка «Солнце» (№232): список — откуда солнце, флажок слева — диск; список правее флажка, в одной строке.
        let cb = m.page_child(0, "cbGraphicQuality").unwrap();
        assert!(m.settings.graphics.sun_override);
        m.on_combo(cb, 0);
        assert!(!m.settings.graphics.sun_override && m.settings.graphics.sun);
        let check = m.page_child(0, "checkSun").unwrap();
        let (cbb, chb) = (m.ui.wnds[cb].bounds, m.ui.wnds[check].bounds);
        assert!(chb.x + chb.w <= cbb.x + 0.5 && (chb.y - cbb.y).abs() < cbb.h, "флажок {chb:?} и список {cbb:?}");
        m.on_check(check, false);
        assert!(!m.settings.graphics.sun);
        let cb = m.page_child(0, "cbWaterQuality").unwrap();
        m.on_combo(cb, 2);
        assert_eq!(m.settings.graphics.reflections, crate::graphics::Reflections::Ssr);
        assert!(m.page_child(0, "cbRayTrace").is_none());
        assert_eq!(m.video_y("checkRayTrace").unwrap(), m.video_y("lblRayTrace").unwrap());
        assert_eq!(m.video_y("lblRayTrace").unwrap() - m.video_y("lblWaterQuality").unwrap(),
            m.video_y("lblFullScreen").unwrap() - m.video_y("lblResolution").unwrap());
        let cb = m.page_child(0, "cbMaterials").unwrap();
        assert!(m.settings.graphics.high_materials);
        m.on_combo(cb, 0);
        assert!(!m.settings.graphics.high_materials);
        m.on_combo(cb, 1);
        assert!(m.settings.graphics.high_materials);
        // Сглаживание: без устройства показаны «Выкл» и «MSAA 4x» — вторая строка списка — это 4 выборки.
        let cb = m.page_child(0, "cbShadows").unwrap();
        m.on_combo(cb, 0);
        assert_eq!(m.settings.graphics.antialiasing, 1);
        m.on_combo(cb, 1);
        assert_eq!(m.settings.graphics.antialiasing, 4);
        // Список и флажок «Солнца», список отражений, два выбора материалов и два выбора сглаживания.
        assert_eq!(m.take_acts(), vec![Act::Settings; 7]);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// #81: «−» гаснет на минимуме, «+» — на максимуме (`UpdateNumRepliesPrevNextButtonsState`).
    #[test]
    fn slider_buttons_dim_at_ends() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnGame");
        click(&mut m, &game, w);
        let [slider, prev, next] = ["sliderNumReplies", "btnNumRepliesPrev", "btnNumRepliesNext"].map(|n| m.page_child(3, n).unwrap_or_else(|| panic!("нет {n}")));
        let off = |m: &Menu, b: usize| m.ui.wnds[b].style & WS_DISABLE != 0;
        for (v, dims) in [(0, (true, false)), (50, (false, false)), (100, (false, true))] {
            m.set_slider(Some(slider), 0, 100, v);
            m.frame(&game, 0.0);
            assert_eq!((off(&m, prev), off(&m, next)), dims, "значение {v}");
        }
        // Выключенный ползунок гасит обе.
        m.ui.wnds[slider].style |= WS_DISABLE;
        m.set_slider(Some(slider), 0, 100, 50);
        m.frame(&game, 0.0);
        assert!(off(&m, prev) && off(&m, next));
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Вкладка «Игра»: своя строка «Динамическая смена времени суток» под «Автоподсказками», по умолчанию включена,
    /// щелчок по флажку — в настройки (№53).
    #[test]
    fn game_page_day_cycle_check() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnGame");
        click(&mut m, &game, w);
        let [help, check, label] = ["checkAutoHelp", "checkDayCycle", "lblDayCycle"].map(|n| m.page_child(3, n).unwrap_or_else(|| panic!("нет {n}")));
        assert!(m.ui.screen_rect(check).y > m.ui.screen_rect(help).y + 10.0, "строка ниже «Автоподсказок»");
        assert_eq!(m.ui.wnds[label].caption, "Динамическая смена времени суток");
        assert!(matches!(m.widgets[&check].kind, Kind::Check(true)), "по умолчанию включена");
        m.take_acts();
        // «Постоянная смена» (issue #72) — строкой ниже, по умолчанию включена (№299); щелчок — в настройки.
        let smooth = m.page_child(3, "checkDaySmooth").expect("нет checkDaySmooth");
        assert!(m.ui.screen_rect(smooth).y > m.ui.screen_rect(check).y + 10.0, "строка ниже динамической");
        assert_eq!(m.ui.wnds[m.page_child(3, "lblDaySmooth").unwrap()].caption, "Постоянная смена времени суток");
        assert!(matches!(m.widgets[&smooth].kind, Kind::Check(true)));
        let change = m.page_child(3, "checkWeatherChange").expect("нет checkWeatherChange");
        assert!(matches!(m.widgets[&change].kind, Kind::Check(true)), "«Смена погоды» по умолчанию включена (№299)");
        click(&mut m, &game, smooth);
        assert!(!m.settings.day_smooth);
        m.take_acts();
        click(&mut m, &game, check);
        assert!(!m.settings.day_cycle);
        assert_eq!(m.take_acts(), vec![Act::Settings]);
        // Динамическая выключена — плавная недоступна и щелчка не берёт.
        assert!(m.ui.wnds[smooth].style & WS_DISABLE != 0);
        click(&mut m, &game, smooth);
        assert!(!m.settings.day_smooth, "выключенный флажок не меняется");
        click(&mut m, &game, check);
        assert!(m.ui.wnds[smooth].style & WS_DISABLE == 0);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    #[test]
    fn game_page_gravity_combo_applies_selection() {
        use crate::physics::Gravity;
        let (game, mut m) = menu();
        m.settings.gravity = Gravity::default();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let tab = find(&m, Top::Options, "tabBtnGame");
        click(&mut m, &game, tab);
        let cb = m.page_child(3, "cbGravity").unwrap();
        let label = m.page_child(3, "lblGravity").unwrap();
        assert_eq!(m.ui.wnds[label].caption, "Гравитация");
        let Kind::Combo(c) = &m.widgets[&cb].kind else { panic!("нет списка") };
        assert_eq!(c.sel, 0);
        assert_eq!(c.items.iter().map(|item| item.2.as_str()).collect::<Vec<_>>(), ["ComRem", "Оригинал"]);
        m.take_acts();
        click(&mut m, &game, cb);
        let Kind::Combo(c) = &m.widgets[&cb].kind else { unreachable!() };
        let (_, list, item_h) = c.geom(&m.ui).expect("список открыт");
        let y = list.y + m.ui.pane_bar_used("PaneComboBox", 0) + 1.5 * item_h;
        m.mouse(&game, list.x + 20.0, y, "down", 0.0);
        m.mouse(&game, list.x + 20.0, y, "up", 0.0);
        assert_eq!(m.settings.gravity, Gravity::Original);
        assert_eq!(m.take_acts(), vec![Act::Settings]);
    }

    /// Вкладка «Игра»: строка угла обзора (issue #67) под «сменой суток», по умолчанию `fov` оригинала (90),
    /// кнопки двигают его на градус и просят применить настройки.
    #[test]
    fn game_page_fov_slider() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnGame");
        click(&mut m, &game, w);
        let [day, slider, label, next] = ["checkDayCycle", "sliderFov", "lblFov", "btnFovNext"].map(|n| m.page_child(3, n).unwrap_or_else(|| panic!("нет {n}")));
        assert!(m.ui.screen_rect(slider).y > m.ui.screen_rect(day).y + 10.0, "строка ниже «смены суток»");
        assert_eq!(m.ui.wnds[label].caption, "Угол обзора: 90°");
        m.take_acts();
        click(&mut m, &game, next);
        assert_eq!(m.settings.fov, 91.0);
        assert_eq!(m.ui.wnds[label].caption, "Угол обзора: 91°");
        assert_eq!(m.take_acts(), vec![Act::Settings]);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Вкладка «Игра»: строка «Деформация машин» под углом обзора — флажок (по умолчанию включён) и ползунок силы,
    /// кнопки двигают её на 5%.
    #[test]
    fn game_page_deform_row() {
        let (game, mut m) = menu();
        m.start_game();
        m.open_game_menu(&game, "main");
        let options = m.widgets.iter().find(|(_, w)| w.id == 108).map(|(&i, _)| i).expect("«Настройки»");
        click(&mut m, &game, options);
        let w = find(&m, Top::Options, "tabBtnGame");
        click(&mut m, &game, w);
        let [fov, check, label, prev] = ["sliderFov", "checkDeform", "lblDeform", "btnDeformPrev"].map(|n| m.page_child(3, n).unwrap_or_else(|| panic!("нет {n}")));
        assert!(m.ui.screen_rect(check).y > m.ui.screen_rect(fov).y + 10.0, "строка ниже угла обзора");
        assert_eq!(m.ui.wnds[label].caption, format!("Деформация машин: {}%", crate::deform::POWER_DEFAULT));
        assert!(matches!(m.widgets[&check].kind, Kind::Check(true)), "по умолчанию включена");
        m.take_acts();
        click(&mut m, &game, prev);
        assert_eq!(m.settings.deform_power, crate::deform::POWER_DEFAULT - 5);
        assert_eq!(m.take_acts(), vec![Act::Settings]);
        click(&mut m, &game, check);
        assert!(!m.settings.deform);
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Верхние окна закрывают нижние: ползунок чувствительности ловит мышь сам, а не скрытые прокруткой строки
    /// раскладки под ним; кнопки главного меню под открытыми настройками не нажимаются.
    #[test]
    fn upper_windows_block_lower() {
        let (game, mut m) = menu();
        m.open_main(&game);
        fn under(m: &Menu, id: usize, out: &mut Vec<usize>) {
            if m.widgets.contains_key(&id) {
                out.push(id);
            }
            for &c in &m.ui.wnds[id].children {
                under(m, c, out);
            }
        }
        let mut main_items = Vec::new();
        under(&m, m.wnd_of(Top::Main).expect("главное меню"), &mut main_items);
        let w = find(&m, Top::Main, "itemOptions");
        let r = m.ui.screen_rect(w);
        m.mouse(&game, r.x + r.w * 0.5, r.y + r.h * 0.5, "move", 0.0);
        assert_eq!(m.hovered_widget(), Some(w));
        click(&mut m, &game, w);
        let w = find(&m, Top::Options, "tabBtnControl");
        click(&mut m, &game, w);
        let slider = find(&m, Top::Options, "sliderMouseSensitivity");
        let r = m.ui.screen_rect(slider);
        m.mouse(&game, r.x + r.w * 0.5, r.y + r.h * 0.5, "down", 0.0);
        assert_eq!(m.pressed, Some(slider), "нажат не ползунок");
        m.mouse(&game, r.x + r.w * 0.5, r.y + r.h * 0.5, "up", 0.0);
        assert!(m.msgbox.is_none(), "щелчок ушёл в раскладку");
        for id in main_items {
            let r = m.ui.screen_rect(id);
            m.mouse(&game, r.x + r.w * 0.5, r.y + r.h * 0.5, "move", 0.0);
            assert_ne!(m.hovered_widget(), Some(id), "подсветилась кнопка главного меню");
            m.mouse(&game, r.x + r.w * 0.5, r.y + r.h * 0.5, "down", 0.0);
            m.mouse(&game, r.x + r.w * 0.5, r.y + r.h * 0.5, "up", 0.0);
            assert!(m.msgbox.is_none() && m.top() == Some(Top::Options), "под настройками нажалась кнопка главного меню");
        }
    }

    #[test]
    fn mouse_button_and_scroll_in_bindings() {
        let (game, mut m) = menu();
        m.open_main(&game);
        let w = find(&m, Top::Main, "itemOptions");
        click(&mut m, &game, w);
        let w = find(&m, Top::Options, "tabBtnControl");
        click(&mut m, &game, w);
        // Правая кнопка — единственная привязка «Атаки группы 2»: «Ручной тормоз» её не забирает
        // (`BINDKEYS_MSG_EXISTS_ONLY`).
        let brake = m.options.as_ref().unwrap().rows[2][2];
        click(&mut m, &game, brake);
        m.mouse(&game, 10.0, 10.0, "right", 0.0);
        assert!(m.msgbox.is_some());
        m.answered(&game, 1);
        assert_eq!(m.bindings.impulse_for(&["KEY_RBUTTON".to_string()]), Some("IM_CAR_FIRE_1"));
        // У «Атаки группы 2» другая клавиша — правая кнопка свободна и уходит тормозу.
        // Десятая строка скрыта за краем списка — сначала пролистать к ней.
        let fire1 = m.options.as_ref().unwrap().rows[9][2];
        m.scroll_to(crate::ui::layout::get().bind_item_h * 3.0);
        click(&mut m, &game, fire1);
        m.key(&game, KeyCode::KeyT, true);
        m.scroll_to(0.0);
        click(&mut m, &game, brake);
        m.mouse(&game, 10.0, 10.0, "right", 0.0);
        assert_eq!(m.bindings.impulse_for(&["KEY_RBUTTON".to_string()]), Some("IM_CAR_HAND_BREAK"));
        // Колесо и кнопка «вниз» полосы листают список.
        let list = m.bind_list().expect("список");
        let r = m.ui.screen_rect(list);
        m.mouse(&game, r.x + 50.0, r.y + 50.0, "wheel", -2.0);
        assert_eq!(m.options.as_ref().unwrap().scroll, crate::ui::layout::get().bind_item_h * 2.0);
        let [_, _, _, next] = m.scroll_rects(list).expect("полоса");
        m.mouse(&game, next.x + 5.0, next.y + 5.0, "down", 0.0);
        m.mouse(&game, next.x + 5.0, next.y + 5.0, "up", 0.0);
        assert_eq!(m.options.as_ref().unwrap().scroll, crate::ui::layout::get().bind_item_h * 3.0);
    }

    #[test]
    fn credits_pages_and_exit() {
        let (game, mut m) = menu();
        m.open_main(&game);
        let w = find(&m, Top::Main, "itemCredits");
        click(&mut m, &game, w);
        assert_eq!(m.top(), Some(Top::Credits));
        let text = m.credits.as_ref().unwrap().text.unwrap();
        // Сначала перерыв, потом первая страница.
        m.frame(&game, 0.1);
        assert!(m.ui.wnds[text].caption.is_empty());
        m.frame(&game, 1.0);
        assert!(m.ui.wnds[text].caption.contains("Targem"));
        // До конца страниц — и окно закрывается само.
        for _ in 0..2000 {
            m.frame(&game, 0.5);
        }
        assert_eq!(m.top(), Some(Top::Main));
    }

    /// Поле ввода (`EditWnd::OnKey`, `OnChar`): курсор стрелками и Home/End, вставка и Backspace у курсора, Delete.
    #[test]
    fn edit_cursor_keys() {
        let (game, mut m) = menu();
        m.open_main(&game);
        let w = find(&m, Top::Main, "btnChangeProfile");
        click(&mut m, &game, w);
        let w = find(&m, Top::Profiles, "btnCreate");
        click(&mut m, &game, w);
        let edit = find(&m, Top::NewProfile, "editName");
        m.set_edit(Some(edit), "Ваня".into());
        m.quick_erase.remove(&edit);
        m.key(&game, KeyCode::Home, true);
        m.text("И");
        assert_eq!(m.edit_text(Some(edit)), "ИВаня");
        m.key(&game, KeyCode::End, true);
        m.key(&game, KeyCode::ArrowLeft, true);
        m.backspace();
        assert_eq!(m.edit_text(Some(edit)), "ИВая");
        m.key(&game, KeyCode::Delete, true);
        assert_eq!(m.edit_text(Some(edit)), "ИВа");
        // «Быстрое стирание»: первая буква заменяет весь текст.
        m.quick_erase.insert(edit);
        m.text("П");
        assert_eq!(m.edit_text(Some(edit)), "П");
    }

    #[test]
    fn create_choose_delete_profile() {
        let (game, mut m) = menu();
        m.open_main(&game);
        let w = find(&m, Top::Main, "btnChangeProfile");
        click(&mut m, &game, w);
        assert_eq!(m.top(), Some(Top::Profiles));
        let w = find(&m, Top::Profiles, "btnCreate");
        click(&mut m, &game, w);
        assert_eq!(m.top(), Some(Top::NewProfile));
        // Имя: стереть подставленное и ввести своё; со служебным знаком — отказ.
        let edit = find(&m, Top::NewProfile, "editName");
        m.set_edit(Some(edit), String::new());
        m.text("Тест?");
        m.key(&game, KeyCode::Enter, true);
        assert!(m.msgbox.is_some());
        m.answered(&game, 1);
        m.backspace();
        m.key(&game, KeyCode::Enter, true);
        assert_eq!(m.profile.as_deref(), Some("Тест"));
        assert_eq!(m.top(), Some(Top::Main));
        // Профиль — как у оригинала: папка в `data/profiles` с `profile.xml` (№321).
        assert!(crate::settings::profile_dir(&m.root_dir, "Тест").join("profile.xml").is_file());
        // Удаляется вся папка профиля.
        let w = find(&m, Top::Main, "btnChangeProfile");
        click(&mut m, &game, w);
        let names = crate::settings::profiles_in(&m.root_dir);
        let i = names.iter().position(|n| n == "Тест").unwrap();
        if let Some(Widget { kind: Kind::List { sel, .. }, .. }) = m.profile_list().and_then(|l| m.widgets.get_mut(&l)) {
            *sel = Some(i);
        }
        let w = find(&m, Top::Profiles, "btnDelete");
        click(&mut m, &game, w);
        m.answered(&game, 1);
        assert!(!crate::settings::profiles_in(&m.root_dir).contains(&"Тест".to_string()));
        assert!(!crate::settings::profile_dir(&m.root_dir, "Тест").exists());
        assert_ne!(m.profile.as_deref(), Some("Тест"));
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }

    /// Профилей нет вовсе — ни папки `data/profiles`, ни своей (`ProfileManager::Init`): главное меню сразу
    /// открывает окно нового профиля, `Esc` и «Отмена» его не закрывают, `Enter` создаёт профиль по умолчанию, и у
    /// него пустой список сейвов. Удалён последний профиль — окно снова.
    #[test]
    fn no_profiles_folder_asks_for_profile() {
        let (mut game, _) = menu();
        game.set_config("pathToProfiles", "нет_такой_папки_профилей");
        let settings = Settings::load(&game);
        let mut m = Menu::new(&game, settings, Bindings::defaults(&game));
        m.root_dir = std::env::temp_dir().join(format!("exm_menu_test_{}_empty", std::process::id()));
        let _ = std::fs::remove_dir_all(&m.root_dir);
        assert!(crate::settings::profiles_in(&m.root_dir).is_empty());
        m.profile = crate::settings::current_profile_in(&m.root_dir);
        assert_eq!(m.profile, None);
        m.open_main(&game);
        assert_eq!(m.top(), Some(Top::NewProfile));
        // Над главным меню — окно `IW_WND_NEW_PROFILE_ALONE`: без подложки `wndBg`, что затемняет окно профилей.
        let alone = m.new_profile_wnd.expect("окно нового профиля");
        assert_eq!(Some(alone), m.new_profile_wnds[1]);
        assert!(m.ui.find(alone, "wndBg").is_none());
        let cancel = find(&m, Top::NewProfile, "btnCancel");
        assert!(m.ui.wnds[cancel].style & WS_DISABLE != 0);
        m.key(&game, KeyCode::Escape, true);
        assert_eq!(m.top(), Some(Top::NewProfile));
        m.key(&game, KeyCode::Enter, true);
        let name = m.profile.clone().expect("профиль создан");
        assert_eq!(name, m.ui.string("DefaultProfileName"));
        assert_eq!(m.top(), Some(Top::Main));
        assert_eq!(crate::settings::current_profile_in(&m.root_dir).as_deref(), Some(name.as_str()));
        assert!(crate::save::list(&game, &m.root_dir, &name, false).is_empty());
        // Удалить единственный профиль — окно нового профиля поверх окна профилей.
        let w = find(&m, Top::Main, "btnChangeProfile");
        click(&mut m, &game, w);
        let w = find(&m, Top::Profiles, "btnDelete");
        click(&mut m, &game, w);
        m.answered(&game, 1);
        assert_eq!(m.profile, None);
        assert_eq!(m.top(), Some(Top::NewProfile));
        // Поверх окна профилей — обычное окно, с подложкой.
        let over = m.new_profile_wnd.expect("окно нового профиля");
        assert_eq!(Some(over), m.new_profile_wnds[0]);
        assert!(m.ui.find(over, "wndBg").is_some());
        let _ = std::fs::remove_dir_all(&m.root_dir);
    }
}
