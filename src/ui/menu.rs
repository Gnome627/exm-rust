//! Меню игры: главное меню (`MainMenuUI`, `mainmenuwnd.xml`), выбор сложности новой игры
//! (`RequestDifficultyWnd`), меню в игре (`GameMenuWnd` — строится кодом, как `RecalcLayout`, с
//! подменю гибели `DeathMenu`), настройки (`OptionsWnd` с вкладками `VideoOptionsWnd`,
//! `SoundOptionsWnd`, `ControlOptionsWnd` с раскладкой клавиш `BindKeysWnd`, `GameOptionsWnd`), окна
//! сохранения и загрузки (`SaveWnd`, `LoadWnd` — сама запись сейва пока не сделана) и окна сообщений
//! с вопросами («Выйти?»). У меню своя станция окон (`Ui`): оно рисуется поверх интерфейса езды и
//! забирает мышь и клавиши, пока открыто. Что сделать игре (новая игра, выход, применить настройки),
//! меню отдаёт просьбами `Act` (`take_acts`), как оригинал — сообщениями `UM_…` в очередь.

use super::combo::{Combo, ComboHit};
use super::msgbox::{MsgBox, MB_OK};
use super::{text, Rect, Sprite, Ui, Wnd, WS_DISABLE, WS_IS_VISIBLE, WS_NOFRAME};
use crate::game::Game;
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
    /// Раскладка клавиш записана: перечитать.
    Bindings,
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
}

/// Вкладки настроек (`OptionsWnd::Tab`).
const TABS: [(&str, &str); 4] = [("tabBtnVideo", "VideoOptionsWnd"), ("tabBtnSound", "SoundOptionsWnd"), ("tabBtnControl", "ControlOptionsWnd"), ("tabBtnGame", "GameOptionsWnd")];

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

/// Размеры меню в игре для интерфейса 1920×1080 (`s_uiLayoutWide`): окно, логотип, высота пункта.
const GAME_MENU_W: f32 = 420.0;
const GAME_MENU_LOGO: Rect = Rect { x: 118.0, y: 8.0, w: 295.0, h: 72.0 };
const GAME_MENU_ITEM_H: f32 = 42.0;
/// Высота строки раскладки клавиш (`bindKeysItemH`) и доля подписи импульса (`m_impWPerc`).
const BIND_ITEM_H: f32 = 45.0;
const BIND_LABEL_PERC: f32 = 48.8;

const TEXT_GRAY: u32 = 0xFF40_4040;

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
    /// Разрешение, выбранное в видео, но не применённое.
    video: Option<(u32, u32)>,
}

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
    slider_tex: [Option<PathBuf>; 4],
    slider_ratio: f32,
    /// Подписи уровней сложности и пределы чувствительности мыши (`mouseMin/MaxSensitivity`).
    level_names: Vec<String>,
    sens_range: (f32, f32),
    /// Меню в игре надо разложить заново (ушли на уровень выше).
    relayout: bool,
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
    }
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

impl Menu {
    pub fn new(game: &Game, settings: Settings, bindings: Bindings) -> Menu {
        let mut ui = Ui::new(game, "mainmenu", 1920.0, 1080.0);
        let list = game.config_str("pathToUiWindows").map(str::to_string).unwrap_or_else(|| "data\\if\\dialogs_16_9\\uiwindows.xml".into());
        let mut files: HashMap<String, String> = HashMap::new();
        if let Some(doc) = super::game_path(game, &list).and_then(|p| crate::formats::xml::load(&p).ok()) {
            for item in doc.children_named("Item") {
                if let (Some(class), Some(file)) = (item.attr("class"), item.attr("file")) {
                    files.entry(class.to_string()).or_insert_with(|| file.to_string());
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
        let load_wnd = load(&mut ui, "LoadWnd");
        // Меню в игре строится кодом (`CreateGameMenuWnd`): окно с панелью `PaneMenu`.
        let mut gm = blank("GameMenuWnd", Rect::new(0.0, 0.0, GAME_MENU_W, 630.0), WS_IS_VISIBLE | 0x4E00, "PaneMenu");
        gm.parent = None;
        let game_wnd = ui.wnds.len();
        ui.wnds.push(gm);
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
            slider_tex,
            slider_ratio,
            level_names: Vec::new(),
            sens_range: (game.config_f32("mouseMinSensitivity", 0.5), game.config_f32("mouseMaxSensitivity", 3.0)),
            relayout: false,
        };
        menu.level_names = menu.names_of_levels(game);
        for w in [menu.main, difficulty, options, save, load_wnd].into_iter().flatten() {
            menu.register(game, w);
        }
        for p in pages.iter().flatten() {
            menu.register(game, *p);
        }
        // `MainMenuUI::GameDataSetup`: версия — заголовок окна; профиль — `OnCurProfileChanged`.
        if let Some(m) = menu.main {
            if let Some(v) = menu.ui.find(m, "wndVersion") {
                menu.ui.wnds[v].caption = "Ex Machina — exm".into();
            }
            if let Some(p) = menu.ui.find(m, "wndProfile") {
                let prefix = format!("{}: ", menu.ui.string("Profile"));
                menu.ui.wnds[p].caption = match game.config_str("profile").filter(|p| !p.is_empty()) {
                    Some(name) => format!("{prefix}@ffe5ca9d{name}"),
                    None => format!("{prefix}{}", menu.ui.string("ProfileDontChosen")),
                };
            }
        }
        // `RequestDifficultyWnd::GameDataSetup`: список уровней.
        menu.difficulty = difficulty.and_then(|d| Some((d, menu.ui.find(d, "cbDifficultyLevels")?)));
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
            menu.options = Some(Options { wnd: o, tabs, pages, cur: None, last: 0, list, rows: Vec::new(), scroll: 0.0, capture: None, bindings_changed: false, video: None });
            menu.build_bind_rows();
        }
        // Заготовки строк списка сохранений — не окна (`LSWnd::GameDataSetup` их вынимает).
        for w in [menu.save, menu.load].into_iter().flatten() {
            // Снимка игры для сохранения пока нет — пустое окно снимка не показывается.
            for name in ["SaveButton", "wndTime", "wndSaveName", "wndScreenshot"] {
                if let Some(c) = menu.ui.find(w, name) {
                    menu.ui.detach(c);
                }
            }
        }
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
                "ComboBoxWnd" => Kind::Combo(Combo { wnd: Some(id), items: Vec::new(), sel: 0, open: false }),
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

    /// Главное меню на карте `mainmenu` (`OnChangeMode` с импульсом 1).
    pub fn open_main(&mut self, game: &Game) {
        self.in_game = false;
        self.close_all();
        self.show(game, Top::Main);
    }

    /// Новая игра началась: окна меню закрыты.
    pub fn start_game(&mut self) {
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
        // У гибели «Загрузить» видны, только если есть сохранения (их пока нет); «Начать сначала» — всегда.
        if level == "DeathMenu" {
            let death = self.tree.at_mut(&path);
            for c in &mut death.children {
                match c.name {
                    "Load Game" | "Load Last Game" => c.visible = false,
                    "Start Game From Begin" => c.visible = true,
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
            Top::Difficulty => self.fill_difficulty(),
            Top::Options => {
                let last = self.options.as_ref().map_or(0, |o| o.last);
                self.set_tab(Some(last));
            }
            Top::Save => {
                if let Some(e) = self.save.and_then(|s| self.ui.find(s, "editSaveName")) {
                    self.ui.wnds[e].caption = self.ui.string("SaveGame");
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
        for c in self.ui.wnds[gm].children.clone() {
            self.widgets.remove(&c);
            self.ui.detach(c);
        }
        let mut logo = blank("ImageWnd", GAME_MENU_LOGO, WS_IS_VISIBLE, "defaultWnd");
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
            let (mut x0, mut w, mut h) = (base_x, base_w, GAME_MENU_ITEM_H);
            let caption = if item.name.is_empty() { String::new() } else { self.ui.string(item.name) };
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
        b.x = (1920.0 - b.w) * 0.5;
        b.y = (1080.0 - b.h) * 0.5;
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
    fn update_page(&mut self, tab: usize) {
        let s = self.settings.clone();
        match tab {
            0 => {
                // `InitResolutionControls` + `UpdateResolutionControls`: режимы экрана, выбран текущий.
                let mut modes = self.modes.clone();
                if !modes.contains(&(s.width, s.height)) {
                    modes.push((s.width, s.height));
                }
                let sel = modes.iter().position(|&m| m == (s.width, s.height)).unwrap_or(0);
                let names = modes.iter().map(|(w, h)| format!("{w}x{h}")).collect();
                self.set_combo(self.page_child(0, "cbResolution"), names, sel);
                self.set_slider(self.page_child(0, "sliderGamma"), 0, 100, (s.gamma * 100.0).round() as i32);
                self.set_slider(self.page_child(0, "sliderFarDistance"), 0, 100, (s.far_distance * 100.0).round() as i32);
                // Качество графики, воды, травы, теней, фильтрации, свечения и сглаживания движок не
                // меняет — списки выключены.
                for name in ["cbGraphicQuality", "cbWaterQuality", "cbGrass", "cbShadows", "cbFiltration", "cbBlum", "cbAntialiasing"] {
                    if let Some(c) = self.page_child(0, name) {
                        self.ui.wnds[c].style |= WS_DISABLE;
                        // Выключенное окно — цвет схемы 3.
                        self.ui.wnds[c].color = 3;
                    }
                }
                if let Some(o) = self.options.as_mut() {
                    o.video = None;
                }
            }
            1 => {
                self.set_slider(self.page_child(1, "sliderMusicVolume"), 0, 100, s.music);
                self.set_slider(self.page_child(1, "sliderEffectsVolume"), 0, 100, s.effects);
                self.set_slider(self.page_child(1, "sliderSpeakVolume"), 0, 100, s.speech);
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
                self.set_slider(self.page_child(3, "sliderNumReplies"), 0, 100, (s.replies * 100.0).round() as i32);
                self.set_check(self.page_child(3, "checkAutoHelp"), s.autohelp);
            }
            _ => {}
        }
    }

    /// `BindKeysList::CreateItems`: строка на импульс — подпись слева, две кнопки наборов справа,
    /// чётные строки — с полосой фона.
    fn build_bind_rows(&mut self) {
        let Some(list) = self.options.as_ref().and_then(|o| o.list) else { return };
        let width = self.ui.wnds[list].client().w;
        let label_w = BIND_LABEL_PERC * width * 0.01;
        let btn_w = (width - label_w) * 0.5;
        let stripe = self.ui.icon("BindKeysLineBg");
        let mut rows = Vec::new();
        for (i, &imp) in IMPULSES_FOR_EDIT.iter().enumerate() {
            let mut row = Vec::new();
            let mut bg = blank("Wnd", Rect::new(0.0, 0.0, width, BIND_ITEM_H), 0x300, "defaultWnd");
            bg.pane_flags = 0;
            if i % 2 == 1 {
                bg.back = stripe.clone();
                bg.color = 0xFFFF_FFFF;
            }
            row.push(self.ui.add(bg, list));
            let mut label = blank("Wnd", Rect::new(0.0, 0.0, label_w, BIND_ITEM_H), WS_NOFRAME | 0x100 | WS_IS_VISIBLE | 0x800, "defaultWnd");
            label.caption = self.ui.string(imp);
            label.font = 1;
            let l = self.ui.add(label, list);
            self.ui.move_first(list, l);
            row.push(l);
            for set in 0..2 {
                let mut b = blank("ButtonWnd", Rect::new(label_w + set as f32 * btn_w, 0.0, btn_w, BIND_ITEM_H), 0x43E00 | WS_NOFRAME, "defaultBtn");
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
            let y = i as f32 * BIND_ITEM_H - scroll;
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
        if let Err(e) = self.bindings.save(&self.root_dir) {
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
        if let Err(e) = self.settings.save(&self.root_dir) {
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
        self.hit_in(top, x, y)
    }

    fn hit_in(&self, id: usize, x: f32, y: f32) -> Option<usize> {
        let r = self.ui.screen_rect(id);
        let w = &self.ui.wnds[id];
        for &c in &w.children {
            if let Some(h) = self.hit_in(c, x, y) {
                return Some(h);
            }
        }
        (self.widgets.contains_key(&id) && inside(&r, x, y) && w.style & WS_DISABLE == 0).then_some(id)
    }

    /// Мышь (координаты интерфейса 1920×1080): `move`, `down`, `up`, `wheel`.
    pub fn mouse(&mut self, game: &Game, x: f32, y: f32, action: &str, steps: f32) {
        self.mouse = (x, y);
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
                let list = self.options.as_ref().filter(|o| o.cur == Some(2)).and_then(|o| o.list);
                if let Some(l) = list {
                    if inside(&self.ui.screen_rect(l), x, y) {
                        let max = (IMPULSES_FOR_EDIT.len() as f32 * BIND_ITEM_H - self.ui.wnds[l].bounds.h).max(0.0);
                        if let Some(o) = self.options.as_mut() {
                            o.scroll = (o.scroll - steps * BIND_ITEM_H).clamp(0.0, max);
                        }
                        self.refresh_bind_rows();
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
                // `KeySetButton::OnMouseButton0`: первое нажатие ждёт клавишу.
                if let Some(o) = self.options.as_mut() {
                    o.capture = if o.capture == Some(id) { None } else { Some(id) };
                }
                self.pressed = None;
            }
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
            // Видео применяется «Применить».
            "sliderGamma" => s.gamma = v as f32 * 0.01,
            "sliderFarDistance" => s.far_distance = v as f32 * 0.01,
            _ => return,
        }
        self.acts.push(Act::Settings);
    }

    fn on_check(&mut self, id: usize, on: bool) {
        match self.ui.wnds[id].name.as_str() {
            "checkMouseFlipY" => self.settings.flip_y = on,
            "checkMouseFlipX" => self.settings.flip_x = on,
            "checkAutoHelp" => self.settings.autohelp = on,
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
            "cbResolution" => {
                let mut modes = self.modes.clone();
                if !modes.contains(&(self.settings.width, self.settings.height)) {
                    modes.push((self.settings.width, self.settings.height));
                }
                if let (Some(&m), Some(o)) = (modes.get(i), self.options.as_mut()) {
                    o.video = Some(m);
                }
            }
            _ => {}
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
            Some(Top::Difficulty) if name == "btnChose" => self.close_difficulty(true),
            Some(Top::Game) => self.game_click(game, id, item_id),
            Some(Top::Options) => self.options_click(game, &name),
            Some(Top::Save) => match name.as_str() {
                "btnExit" => self.close_ls(game, Top::Save),
                // Запись сейва — следующая задача.
                "btnSave" => self.ask(game, "Сохранение игры в движке exm пока не сделано.", MB_OK, Ask::Info),
                _ => {}
            },
            Some(Top::Load) if name == "btnExit" => self.close_ls(game, Top::Load),
            _ => {}
        }
    }

    /// `MainMenuUI::OnWndNotify`.
    fn main_click(&mut self, game: &Game, name: &str) {
        match name {
            "itemNewGame" => self.show(game, Top::Difficulty),
            "itemLoad" => self.show(game, Top::Load),
            "itemOptions" => self.show(game, Top::Options),
            "itemQuit" => self.quit_to_windows(game),
            // Титры (`CreditsWnd`) и смена профиля (`ChangeProfileWnd`) — пока нет.
            _ => println!("меню: «{name}» пока не сделано"),
        }
    }

    /// `MainMenuUI::QuitToWindows`.
    fn quit_to_windows(&mut self, game: &Game) {
        let text = self.ui.string("quitGame");
        self.ask(game, &text, 2, Ask::Quit);
    }

    /// Окно сложности закрылось (`CloseModal`): уровень применяется при любом закрытии
    /// (`OnBeforeRemoveFromWndStation` → `ApplyDifficultyLevel`), а новая игра — только по «Выбрать».
    fn close_difficulty(&mut self, chose: bool) {
        if let Some((_, cb)) = self.difficulty {
            if let Some(Widget { kind: Kind::Combo(c), .. }) = self.widgets.get(&cb) {
                if !c.items.is_empty() {
                    self.settings.difficulty = c.sel;
                    self.acts.push(Act::Settings);
                    self.save_settings();
                }
            }
        }
        self.hide(Top::Difficulty);
        if chose {
            self.acts.push(Act::NewGame);
        }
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
            105 => self.ask(game, "Загрузка игры в движке exm пока не сделана.", MB_OK, Ask::Info),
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
            // Видео: «Применить» (`ApplyResolution`, `/r_videomode`).
            "btnApply" => {
                if let Some((w, h)) = self.options.as_mut().and_then(|o| o.video.take()) {
                    self.settings.width = w;
                    self.settings.height = h;
                    self.save_settings();
                    self.acts.push(Act::Video);
                }
            }
            "btnGammaPrev" => self.step_slider(game, "sliderGamma", 0, -1),
            "btnGammaNext" => self.step_slider(game, "sliderGamma", 0, 1),
            "btnFarDistancePrev" => self.step_slider(game, "sliderFarDistance", 0, -1),
            "btnFarDistanceNext" => self.step_slider(game, "sliderFarDistance", 0, 1),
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
            KeyCode::Enter | KeyCode::NumpadEnter if self.top() == Some(Top::Difficulty) => self.close_difficulty(true),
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
            Some(Top::Difficulty) => self.close_difficulty(false),
            Some(Top::Game) => {
                self.game_back();
                if std::mem::take(&mut self.relayout) {
                    self.layout_game_menu(game);
                }
            }
            Some(Top::Options) => self.options_click(game, "btnExit"),
            Some(t @ (Top::Save | Top::Load)) => self.close_ls(game, t),
            None => {}
        }
    }

    /// Кадр меню: отложенная раскладка меню в игре.
    pub fn frame(&mut self, game: &Game) {
        if std::mem::take(&mut self.relayout) && self.top() == Some(Top::Game) {
            self.layout_game_menu(game);
        }
    }

    // ---------------------------------------------------------------- рисование

    pub fn sprites(&self) -> Vec<Sprite> {
        if !self.open() {
            return Vec::new();
        }
        self.ui.paint(&|id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>| self.paint_widget(id, original, clipped, out), &|_: usize, _: &Rect, _: &Rect, _: &mut Vec<Sprite>| {})
    }

    fn paint_widget(&self, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let Some(wd) = self.widgets.get(&id) else { return };
        let w = &self.ui.wnds[id];
        let over = inside(original, self.mouse.0, self.mouse.1);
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
            Kind::Check(on) => {
                let r = Rect::new(0.0, 0.0, w.bounds.h, w.bounds.h);
                self.ui.paint_pane_state(&w.pane, w.pane_flags, if *on { 1 } else { 0 }, &r, self.ui.resolve(w.color), original, clipped, out);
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

    fn menu() -> (Game, Menu) {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        let settings = Settings::load(&game);
        let bindings = Bindings::defaults(&game);
        let mut m = Menu::new(&game, settings, bindings);
        // Записи — во временную папку, не в корень игры.
        m.root_dir = std::env::temp_dir().join(format!("exm_menu_test_{}_{}", std::process::id(), m.ui.wnds.len()));
        (game, m)
    }

    /// Щелчок по середине окна `id`.
    fn click(m: &mut Menu, game: &Game, id: usize) {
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
        // Меню гибели: без «Назад», `Esc` его не закрывает, загрузок нет (сохранений нет).
        m.open_game_menu(&game, "DeathMenu");
        let names: Vec<String> = m.widgets.iter().filter(|(&id, w)| w.id != 0 && m.ui.wnds[id].parent == Some(m.game_wnd)).map(|(_, w)| w.caption.clone()).collect();
        assert!(names.contains(&m.ui.string("Start Game From Begin")));
        assert!(!names.contains(&m.ui.string("Back")) && !names.contains(&m.ui.string("Load Game")));
        m.key(&game, KeyCode::Escape, true);
        assert!(m.open());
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
}
