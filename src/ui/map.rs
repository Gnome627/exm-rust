//! Вкладка карты панели (`MotherPanel::OnMap`) по `palmwindows/`: локальная карта (`LocalMapWnd`,
//! `localmapwnd.xml`) и глобальная (`GlobalMapWnd`, `globalmapwnd.xml`).
//!
//! Локальная карта: выбор карты из посещённых (`MapComboBox`), сама карта (`LocalChartWnd`:
//! картинка `image0`, туман неизведанного, сетка по 512 м, значки городов, логов и выездов с
//! именами, машина игрока со стрелкой курса, метки квестов и своя метка), сведения о выбранном
//! объекте (`MapInfoPanel`: имя, «Описание» — строка `<карта>_<объект>_diz`, «Товары» — цены
//! города `MapSellList`), кнопки своей метки, имён объектов, запоминания цен и перехода на
//! глобальную карту, список городов с запомненными ценами (`SaveSellList`). Своя метка
//! (`USER_LOCATION`) ставится правой кнопкой по карте, снимается правой кнопкой по ней.
//!
//! Глобальная карта: значки карт (`LevelIco`: нынешняя — белая, посещённые и известные — серые, с
//! рамкой выбора у нынешней и посещённых), переходы между картами (`LevelConnectionsWnd`: по
//! активным выездам записанных карт). Щелчок по посещённой карте — её локальная карта.
//!
//! Значки, имена и метки — не окна, а записи, которые карта рисует сама: так её дети и стоят в
//! оригинале (значки, над ними машина игрока, имена, метки сверху).

use super::combo::{Combo, ComboHit};
use super::journal::TextBox;
use super::menu::ScrollPane;
use super::scroll::ScrollBar;
use super::{text, Rect, Sprite, Ui, Wnd, WS_DISABLE, WS_NOFRAME};
use crate::drive::Drive;
use crate::game::Game;
use crate::journal::NavKind;
use crate::levelinfo::ObjectInfo;
use glam::Vec3;
use std::collections::HashMap;
use std::path::PathBuf;

/// Клетка сетки карты, толщина линии (`LocalChartWnd::CELL_SIZE`, `m_cellLineThickW`).
const CELL_SIZE: f32 = 512.0;
const CELL_LINE_W: f32 = 2.0;
/// Значок объекта (`MapMarkIcoWnd::AuxInfo`): сам значок и окно с рамкой выбора; цвета отношения.
const MARK_SIZE: (f32, f32) = (32.0, 32.0);
const MARK_SIZE_SEL: (f32, f32) = (64.0, 32.0);
const COLOR_ENEMY: u32 = 0xFF88_0000;
const COLOR_NEUTRAL: u32 = 0xFFCC_CCCC;
const COLOR_FRIEND: u32 = 0xFF00_6600;

/// Машина игрока (`PlayerMarkWnd`) и метка (`NavPointMarkWnd`), точек.
const PLAYER_SIZE: f32 = 16.0;
const NAV_SIZE: f32 = 16.0;
/// Имя объекта (`MapMarkNameWnd::NameAuxInfo`).
const NAME_PANE: &str = "PaneSmallTitle";
const NAME_SPACE: (f32, f32) = (2.0, 0.0);
const NAME_COLOR: u32 = 0xFF40_4040;
/// Строка цен (`MapSellItem::AuxInfo`; высота и значок — `mapSellItemH`, `mapSellItemIcoSz` раскладки).
const SELL_TEXT: u32 = 0xFF40_4040;
const SELL_LINE_PANE: &str = "PaneLineMinimap";
/// Список запомненных городов (`SaveSellList`, `SaveSellButton`): промежутки, панели, цвет.
const SAVE_BTN_SPACE: f32 = 3.0;
const SAVE_TEXT: u32 = 0xFF40_4040;
const PANE_BTN: &str = "PaneBtnGray1";
const PANE_BTN_SEL: &str = "PaneBtnGray1Selected";
/// Толщина перехода на глобальной карте (`LevelConnectionsWnd::AuxInfo::m_connectionH`).
const CONNECTION_H: f32 = 6.0;

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

/// Прямоугольник с отрицательной стороной — тот же, развёрнутый (`AddImagedRect` рисует его так же).
fn norm(r: Rect) -> Rect {
    let (x, w) = if r.w < 0.0 { (r.x + r.w, -r.w) } else { (r.x, r.w) };
    let (y, h) = if r.h < 0.0 { (r.y + r.h, -r.h) } else { (r.y, r.h) };
    Rect::new(x, y, w, h)
}

/// Режим сведений об объекте (`LocalMapWnd::Mode`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Trade,
    Clans,
}

/// Что окно карты просит у панели.
#[derive(Clone, Debug, PartialEq)]
pub enum MapAction {
    None,
    /// Глобальная карта (`65677` → `MotherPanel::OnGlobalMap`).
    Global,
    /// Локальная карта этой карты (`65676` → `OnLocalMap`).
    Local(String),
    /// Окно сообщения с кнопкой «ОК».
    Message(String),
}

/// Север, сторона и направления осей карты (`WorldPosToWndPt`, `WndPtToWorldPos`): где на карте
/// начало мира и куда идут оси; при севере по X оси мира меняются местами.
fn orientation(north: Vec3, w: f32, h: f32) -> (f32, f32, f32, f32) {
    if north.z == -1.0 {
        (w, -1.0, 0.0, 1.0)
    } else if north.z == 1.0 {
        (0.0, 1.0, h, -1.0)
    } else if north.x == 1.0 {
        (w, -1.0, h, -1.0)
    } else if north.x == -1.0 {
        (0.0, 1.0, 0.0, 1.0)
    } else {
        (w, -1.0, 0.0, 1.0)
    }
}

/// `LocalChartWnd::WorldPosToWndPt`: точка мира на карте (в координатах окна карты).
pub fn world_to_chart(client: &Rect, north: Vec3, size: f32, p: Vec3) -> (f32, f32) {
    let (ox, sx, oy, sy) = orientation(north, client.w, client.h);
    let (along, across) = if north.x == 0.0 { (p.x, p.z) } else { (p.z, p.x) };
    let inv = 1.0 / size;
    (client.x + (inv * client.w * along - ox) / sx, client.y + (inv * client.h * across - oy) / sy)
}

/// `LocalChartWnd::WndPtToWorldPos`: точка карты в мире (высота 0); мимо карты — начало мира.
pub fn chart_to_world(client: &Rect, north: Vec3, size: f32, x: f32, y: f32) -> Vec3 {
    if !inside(client, x, y) {
        return Vec3::ZERO;
    }
    let (ox, sx, oy, sy) = orientation(north, client.w, client.h);
    let (cx, cy) = (x - client.x, y - client.y);
    let along = if client.w != 0.0 { (cx * sx + ox) * size / client.w } else { 0.0 };
    let across = if client.h != 0.0 { (cy * sy + oy) * size / client.h } else { 0.0 };
    if north.x != 0.0 {
        Vec3::new(across, 0.0, along)
    } else {
        Vec3::new(along, 0.0, across)
    }
}

/// `HackedConvertCoordinate0`: направление мира в рамке карты, чтобы `atan2(x, −z)` дал курс на
/// карте.
fn chart_dir(mut v: Vec3, north: Vec3) -> Vec3 {
    if north.z == -1.0 {
        v.x = -v.x;
    } else if north.z == 1.0 {
        v.z = -v.z;
    } else if north.x == 1.0 {
        (v.x, v.z) = (-v.z, -v.x);
    } else if north.x == -1.0 {
        (v.x, v.z) = (v.z, v.x);
    } else {
        v.x = -v.x;
    }
    v
}

/// Значок объекта на карте (`MapMarkIcoWnd`): окно с рамкой выбора, значок, цвет отношения.
#[derive(Clone, Debug)]
struct Mark {
    name: String,
    rect: Rect,
    texture: Option<PathBuf>,
    color: u32,
}

/// Имя объекта над значком (`MapMarkNameWnd`).
#[derive(Clone, Debug)]
struct NameMark {
    name: String,
    rect: Rect,
    caption: String,
}

/// Метка на карте (`NavPointMarkWnd`).
#[derive(Clone, Debug)]
struct NavMark {
    id: i32,
    kind: NavKind,
    rect: Rect,
}

/// Строка цен (`MapSellItem`): товар, почём город продаёт и покупает (меньше нуля — «-»), черта под
/// строкой (кроме последней).
#[derive(Clone, Debug)]
struct SellItem {
    proto: String,
    icon: Option<PathBuf>,
    sell: i32,
    buy: i32,
}

/// Кнопка запомненного города (`SaveSellButton`).
#[derive(Clone, Debug)]
struct SaveButton {
    level: String,
    name: String,
    caption: String,
    w: f32,
    x: f32,
}

/// Где нажали в окне карты.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Combo,
    ComboItem(usize),
    Mark(usize),
    Name(usize),
    Button(usize),
    Save(usize),
}

/// Локальная карта (`LocalMapWnd`).
pub struct LocalMapView {
    pub wnd: usize,
    combo: Combo,
    chart: usize,
    info: usize,
    lbl_name: Option<usize>,
    trade_ctrls: Vec<usize>,
    txt_diz: Option<TextBox>,
    sell_list: Option<usize>,
    sell_scroll_pane: Option<ScrollPane>,
    sell_scroll: ScrollBar,
    btn_trade: Option<usize>,
    btn_clans: Option<usize>,
    emboss_trade: Option<usize>,
    emboss_clans: Option<usize>,
    btn_nav: Option<usize>,
    btn_names: Option<usize>,
    btn_save: Option<usize>,
    btn_world: Option<usize>,
    emboss_nav: Option<usize>,
    emboss_save: Option<usize>,
    save_wnd: Option<usize>,
    save_next: Option<usize>,
    save_prev: Option<usize>,
    /// Где в списке запомненных городов кнопки (`m_listBounds`, от окна списка).
    save_bounds: Rect,
    save_buttons: Vec<SaveButton>,
    save_first: Option<usize>,
    save_last: Option<usize>,
    save_sel: Option<usize>,
    /// Картинки кнопок по состояниям: обычная, нажатая, под мышью, выключенная.
    images: HashMap<usize, [Option<PathBuf>; 4]>,
    /// Подписи кнопок с панелью (режимы): окно их не рисует, кнопку рисует карта.
    captions: HashMap<usize, String>,
    /// Карта на карте (`m_levelName` у `LocalChartWnd`) и та, где игрок.
    pub level: String,
    current: String,
    mode: Mode,
    /// Выбранный объект (`MapInfoPanel::m_objectInfo`) и откуда выбран (`m_fromSaveList`).
    object: Option<ObjectInfo>,
    from_save: bool,
    names: bool,
    image: Option<PathBuf>,
    fog: Option<(String, u64, PathBuf)>,
    north: Vec3,
    size: f32,
    marks: Vec<Mark>,
    name_marks: Vec<NameMark>,
    nav_marks: Vec<NavMark>,
    /// Машина игрока на карте: точка окна карты и угол.
    player: Option<((f32, f32), f32)>,
    sell_items: Vec<SellItem>,
    user_location: Option<i32>,
    pressed: Option<Hit>,
    seen: Option<(u64, u64)>,
    tex_line: Option<PathBuf>,
    tex_sel: Option<PathBuf>,
    tex_player: Option<PathBuf>,
    tex_nav: [Option<PathBuf>; 3],
}

/// Окно-образец `name` под `from` переезжает под `to` на то же место экрана (`GrabControlFromPattern`).
fn grab(ui: &mut Ui, from: usize, to: usize, name: &str) -> Option<usize> {
    let c = ui.find(from, name)?;
    ui.reparent(c, to);
    Some(c)
}

/// Показать или спрятать ребёнка выниманием (`AddChild` + `MoveChildToFirstPosition` / `RemoveChild`).
fn attach_first(ui: &mut Ui, parent: usize, child: usize, on: bool) {
    let here = ui.wnds[child].parent == Some(parent);
    if on && !here {
        ui.wnds[child].parent = Some(parent);
        ui.wnds[parent].children.insert(0, child);
    } else if !on && here {
        ui.detach(child);
    }
}

/// Картинки кнопки из её узла (`btnImage`, `btnImageDown`, `btnImageIn`, `btnImageDisabled`).
fn button_images(game: &Game, ui: &Ui, b: usize) -> [Option<PathBuf>; 4] {
    let w = &ui.wnds[b];
    ["btnImage", "btnImageDown", "btnImageIn", "btnImageDisabled"].map(|k| w.attr(k).and_then(|p| super::game_path(game, p)))
}

/// Окно без своего узла (`Wnd::Create`) для рисования подписи и панели как у окна игры.
fn temp_wnd(base: &Wnd, caption: &str, bounds: Rect, style: u32, edges: [f32; 4], pane: &str, text_color: u32) -> Wnd {
    let mut w = base.clone();
    w.name.clear();
    w.class = "Wnd".into();
    w.caption = caption.to_string();
    w.bounds = bounds;
    w.style = style;
    w.font = 1;
    w.format = text::TF_LEFT;
    w.text_color = text_color;
    w.color = 0;
    w.client_edges = edges;
    w.pane = pane.to_string();
    w.pane_flags = 7;
    w.back = None;
    w.image = None;
    w.attrs = HashMap::from([("wrap".to_string(), "0".to_string())]);
    w.children.clear();
    w.offset = (0.0, 0.0);
    w
}

impl LocalMapView {
    /// `LocalMapWnd::GameDataSetup` с окнами из образцов: карта, сведения, список запомненных
    /// городов, выбор карты (поверх), рамка карты (под всем).
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<LocalMapView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "localmapwnd.xml"), panel)?;
        let find = |ui: &Ui, n: &str| ui.find(wnd, n);
        let mut images = HashMap::new();
        let mut captions = HashMap::new();
        let (btn_save, btn_nav, btn_names, btn_world) = (find(ui, "btnSaveList"), find(ui, "btnNavPoint"), find(ui, "btnEnableObjectNames"), find(ui, "btnWorldMap"));
        for b in [btn_save, btn_nav, btn_names, btn_world].into_iter().flatten() {
            ui.wnds[b].style |= WS_NOFRAME;
            images.insert(b, button_images(game, ui, b));
        }
        let (emboss_save, emboss_nav) = (find(ui, "emboss_btnSaveList"), find(ui, "emboss_btnNavPoint"));
        let chart_pat = find(ui, "wndChart")?;
        let chart = ui.from_pattern(chart_pat, "LocalChartWnd");
        ui.wnds[chart].style |= WS_NOFRAME;
        // `MapInfoPanel::CreateFromPattern`: панель на месте образца, её окна переезжают в неё.
        let info_pat = find(ui, "wndInfo")?;
        let info = ui.from_pattern(info_pat, "MapInfoPanel");
        let g = |ui: &mut Ui, n: &str| grab(ui, wnd, info, n);
        let lbl_name = g(ui, "lblObjectName");
        let wnd_sell = g(ui, "wndSell");
        let wnd_buy = g(ui, "wndBuy");
        let _ln_h0 = g(ui, "lnHorz0");
        let ln_h1 = g(ui, "lnHorz1");
        let ln_v0 = g(ui, "lnVert0");
        let ln_v1 = g(ui, "lnVert1");
        let txt_diz = g(ui, "txtObjectDiz").map(|t| TextBox::new(ui, t));
        let btn_trade = g(ui, "btnModeTrade");
        let btn_clans = g(ui, "btnModeClans");
        let emboss_trade = g(ui, "emboss_btnModeTrade");
        let emboss_clans = g(ui, "emboss_btnModeClans");
        let _frame = g(ui, "wndInfoFrame");
        for b in [btn_trade, btn_clans].into_iter().flatten() {
            ui.wnds[b].style |= WS_NOFRAME;
            captions.insert(b, std::mem::take(&mut ui.wnds[b].caption));
        }
        let sell_scroll_pane = find(ui, "wndSellList").and_then(|p| {
            let name = ui.wnds[p].attr("scrollPaneName").map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Scroll1");
            ScrollPane::load(game, name)
        });
        let sell_list = find(ui, "wndSellList").map(|p| {
            let l = ui.from_pattern(p, "MapSellList");
            ui.reparent(l, info);
            l
        });
        // Окна торгового режима (`ShowTradeModeControls`; черта `lnHorz0` остаётся всегда).
        let trade_ctrls: Vec<usize> = [sell_list, wnd_sell, wnd_buy, ln_h1, ln_v0, ln_v1, lbl_name].into_iter().flatten().collect();
        // `SaveSellList::CreateFromPattern`: стрелки переезжают в список, кнопки встают между ними.
        let save_wnd = find(ui, "wndSaveSellList").map(|p| ui.from_pattern(p, "SaveSellList"));
        let (mut save_next, mut save_prev, mut save_bounds) = (None, None, Rect::default());
        if let Some(s) = save_wnd {
            save_next = grab(ui, wnd, s, "btnNext");
            save_prev = grab(ui, wnd, s, "btnPrev");
            grab(ui, wnd, s, "emboss_btnNext");
            grab(ui, wnd, s, "emboss_btnPrev");
            if let (Some(n), Some(p)) = (save_next, save_prev) {
                let (nb, pb) = (ui.wnds[n].bounds, ui.wnds[p].bounds);
                let x0 = nb.w + crate::ui::layout::get().save_sell_list_space + nb.x;
                save_bounds = Rect::new(x0, 0.0, (pb.x - crate::ui::layout::get().save_sell_list_space) - x0, ui.wnds[s].bounds.h);
            }
            for b in [save_next, save_prev].into_iter().flatten() {
                ui.wnds[b].style |= WS_NOFRAME;
                images.insert(b, button_images(game, ui, b));
            }
        }
        let combo = Combo::from_pattern(ui, find(ui, "cbMaps"));
        if let Some(c) = combo.wnd {
            ui.move_first(wnd, c);
        }
        if let Some(bg) = find(ui, "wndChartBg") {
            let c = &mut ui.wnds[wnd].children;
            c.retain(|&x| x != bg);
            c.push(bg);
        }
        let mut view = LocalMapView {
            wnd,
            combo,
            chart,
            info,
            lbl_name,
            trade_ctrls,
            txt_diz,
            sell_list,
            sell_scroll_pane,
            sell_scroll: ScrollBar::default(),
            btn_trade,
            btn_clans,
            emboss_trade,
            emboss_clans,
            btn_nav,
            btn_names,
            btn_save,
            btn_world,
            emboss_nav,
            emboss_save,
            save_wnd,
            save_next,
            save_prev,
            save_bounds,
            save_buttons: Vec::new(),
            save_first: None,
            save_last: None,
            save_sel: None,
            images,
            captions,
            level: String::new(),
            current: String::new(),
            mode: Mode::Trade,
            object: None,
            from_save: false,
            names: true,
            image: None,
            fog: None,
            north: Vec3::new(0.0, 0.0, -1.0),
            size: 0.0,
            marks: Vec::new(),
            name_marks: Vec::new(),
            nav_marks: Vec::new(),
            player: None,
            sell_items: Vec::new(),
            user_location: None,
            pressed: None,
            seen: None,
            tex_line: ui.icon("MapCellLine"),
            tex_sel: ui.icon("MapMarkSelection"),
            tex_player: ui.icon("PlayerMark"),
            tex_nav: [ui.icon("MapMarkMainQuest"), ui.icon("MapMarkUserQuest"), ui.icon("MapMarkUserLocation")],
        };
        // `ShowInfo(nullptr)`: сведений нет — окна сведений вынуты.
        view.setup_info(ui, None);
        ui.detach(wnd);
        Some(view)
    }

    fn chart_client(&self, ui: &Ui) -> Rect {
        ui.wnds[self.chart].client()
    }

    /// Перед показом (`OnBeforeAddToWndStation` окна и его детей): пункты выбора карты (при новой
    /// карте), карта заново, запомненные города проверены, сведения — о прежнем объекте или о
    /// ближайшем к игроку видимом (`EnsureShowInfo`).
    pub fn shown(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, town: Option<(i32, Option<i32>)>) {
        self.combo.set_open(ui, false);
        self.pressed = None;
        let Some(script) = drive.script.as_ref() else { return };
        self.sync_levels(drive);
        self.names = script.shared.borrow().levels.names_enabled;
        self.full_update(ui, drive, game);
        // `ValidateSavedObjectInfos`: разрушенный город из запомненных уходит.
        {
            let mut sh = script.shared.borrow_mut();
            let levels = &mut sh.levels;
            let bad: Vec<(String, String)> = levels.saved.iter().filter(|(l, n)| !levels.object(l, n).is_some_and(valid_for_prices)).cloned().collect();
            for (l, n) in bad {
                levels.saved.retain(|s| s != &(l.clone(), n.clone()));
                if let Some(o) = levels.object_mut(&l, &n) {
                    o.prices_persistent = false;
                }
            }
        }
        self.rebuild_save_list(ui, drive);
        let object = match self.object.take() {
            // Сведения о прежнем объекте — свежие.
            Some(o) => script.shared.borrow().levels.object(&o.level, &o.name).cloned(),
            None => None,
        };
        let object = object.or_else(|| self.nearest_visible(drive));
        let from_save = self.from_save;
        self.show_info(ui, drive, game, object, from_save, town);
    }

    /// `MapComboBox::OnStartLevel` (при новой карте или новой посещённой): посещённые карты, выбрана
    /// карта игрока.
    fn sync_levels(&mut self, drive: &Drive) {
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        self.current = sh.world.level_name.clone();
        let have: Vec<&String> = self.combo.items.iter().map(|i| &i.1).collect();
        if have != sh.levels.visited.iter().collect::<Vec<_>>() || self.level.is_empty() {
            self.combo.set_levels(&sh.levels, None, &self.current);
            self.level = self.combo.selected().map(|s| s.1.clone()).unwrap_or_default();
        }
    }

    /// `LocalMapWnd::SetUpForLevel` (`OnLocalMap`): выбрать карту в списке; нет её там — `false`.
    pub fn set_level(&mut self, drive: &Drive, level: &str) -> bool {
        self.sync_levels(drive);
        let Some(i) = self.combo.items.iter().position(|it| it.1 == level) else { return false };
        self.combo.sel = i;
        self.level = level.to_string();
        true
    }

    /// `GetInfoForNearestVisibleObject`: ближайший к машине игрока объект его карты в открытой части.
    fn nearest_visible(&self, drive: &Drive) -> Option<ObjectInfo> {
        let script = drive.script.as_ref()?;
        let sh = script.shared.borrow();
        let pos = sh.world.player_vehicle().and_then(|v| sh.world.get(v)).map(|e| e.pos)?;
        let vis = sh.levels.vis.get(&self.current)?;
        let mut list: Vec<&ObjectInfo> = sh.levels.objects.get(&self.current)?.values().collect();
        list.sort_by(|a, b| a.pos.distance(pos).partial_cmp(&b.pos.distance(pos)).unwrap_or(std::cmp::Ordering::Equal));
        list.into_iter().find(|o| vis.visible(o.pos)).cloned()
    }

    /// `LocalChartWnd::FullUpdate`: туман дорисован, картинка, машина игрока, значки, имена, метки.
    fn full_update(&mut self, ui: &mut Ui, drive: &Drive, _game: &Game) {
        let Some(script) = drive.script.as_ref() else { return };
        script.shared.borrow_mut().levels.update_bg(&self.level);
        let sh = script.shared.borrow();
        let level = self.level.clone();
        self.size = sh.levels.size(&level);
        self.north = sh.levels.north(&level);
        self.image = sh.levels.info(&level).and_then(|l| l.image0.clone());
        // Туман: картинка из памяти под новым именем, когда она перерисована.
        self.fog = match sh.levels.vis.get(&level) {
            Some(v) if self.fog.as_ref().is_some_and(|f| f.0 == level && f.1 == v.version) => self.fog.take(),
            Some(v) => {
                if let Some(old) = self.fog.take() {
                    crate::render::ui::unregister_memory_texture(&old.2);
                }
                let path = PathBuf::from(format!("mem:vismap/{level}/{}", v.version));
                crate::render::ui::register_memory_texture(path.clone(), crate::formats::dds::Texture::from_rgba(v.bg_size as u32, v.bg_size as u32, v.rgba()));
                Some((level.clone(), v.version, path))
            }
            None => None,
        };
        let client = self.chart_client(ui);
        // `UpdatePlayerMark`: машина игрока, если он на этой карте.
        self.player = None;
        if level == self.current && self.size > 0.0 && sh.world.player_vehicle().is_some() {
            let st = drive.player_status();
            let at = world_to_chart(&client, self.north, self.size, st.position);
            let d = chart_dir(st.forward.normalize_or_zero(), self.north);
            self.player = Some((at, d.x.atan2(-d.z)));
        }
        // `UpdateMapMarkIcons`: объекты в открытой части (выезды — только активные).
        self.marks.clear();
        let player_belong = sh.world.player_vehicle().and_then(|v| sh.world.get(v)).map(|e| e.belong);
        if let (Some(objects), Some(vis), true) = (sh.levels.objects.get(&level), sh.levels.vis.get(&level), self.size > 0.0) {
            for o in objects.values().filter(|o| vis.visible(o.pos) && (!o.is_location() || o.active)) {
                let (x, y) = world_to_chart(&client, self.north, self.size, o.pos);
                let rect = Rect::new(x - MARK_SIZE_SEL.0 * 0.5, y - MARK_SIZE_SEL.1 * 0.5, MARK_SIZE_SEL.0, MARK_SIZE_SEL.1);
                // `UpdateToleranceColor` у городов: по отношению группировки города к машине игрока.
                let color = match (o.is_town(), player_belong) {
                    (true, Some(pb)) => match sh.world.relations.borrow().tolerance(o.belong, pb) {
                        crate::game::ENEMY => COLOR_ENEMY,
                        crate::game::NEUTRAL => COLOR_NEUTRAL,
                        crate::game::ALLY | crate::game::OWN => COLOR_FRIEND,
                        _ => 0xFFFF_FFFF,
                    },
                    (true, None) => 0xFFFF_FFFF,
                    _ => ui.resolve(0),
                };
                self.marks.push(Mark { name: o.name.clone(), rect, texture: ui.icon_at(&o.prototype, 1), color });
            }
        }
        // `UpdateMapMarkNames`: имя над значком, не дальше краёв карты.
        self.name_marks.clear();
        let bar = ui.pane_bar_used(NAME_PANE, 0);
        if let Some(font) = ui.fonts.get(1).or(ui.fonts.first()) {
            for m in &self.marks {
                let Some(o) = sh.levels.object(&level, &m.name) else { continue };
                let (tw, th) = text::extent(font, &o.full_name);
                let mut x = (m.rect.x * 2.0 + m.rect.w) * 0.5 - tw * 0.5;
                let mut y = m.rect.y - NAME_SPACE.1 * 2.0 - th - bar;
                let (min_x, max_x) = (client.x + NAME_SPACE.0 + bar, client.x + client.w - tw - NAME_SPACE.0 - bar);
                let (min_y, max_y) = (client.y + NAME_SPACE.1 + bar, client.y + client.h - th - NAME_SPACE.1 - bar);
                x = x.max(min_x).min(max_x);
                y = y.max(min_y).min(max_y);
                let rect = Rect::new(x - NAME_SPACE.0 - bar, y - NAME_SPACE.1 - bar, (NAME_SPACE.0 + bar) * 2.0 + tw, (NAME_SPACE.1 + bar) * 2.0 + th);
                self.name_marks.push(NameMark { name: m.name.clone(), rect, caption: o.full_name.clone() });
            }
        }
        drop(sh);
        self.update_nav_marks(ui, drive);
    }

    /// `UpdateNavPointMarks`: метки этой карты, только пока игрок на ней.
    fn update_nav_marks(&mut self, ui: &mut Ui, drive: &Drive) {
        self.nav_marks.clear();
        self.user_location = None;
        let chart = self.chart;
        ui.tip_areas.retain(|a| a.0 != chart);
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let ctx = crate::journal::Ctx { quests: &script.quests, world: &sh.world, level: &self.current };
        self.user_location = sh.journal.level_points(&self.current).find(|p| p.kind == NavKind::UserLocation).map(|p| p.id);
        if self.level != self.current || self.size <= 0.0 {
            return;
        }
        let client = self.chart_client(ui);
        for np in sh.journal.level_points(&self.level) {
            let Some(p) = sh.journal.point_coordinate(&ctx, np) else { continue };
            let (x, y) = world_to_chart(&client, self.north, self.size, p);
            let rect = Rect::new(x - NAV_SIZE * 0.5, y - NAV_SIZE * 0.5, NAV_SIZE, NAV_SIZE);
            // `NavPointMarkWnd::GetTooltipForNp`: у квеста — краткое описание (`GetBriefDiz`; у поручения — с
            // подстановкой его данных, как в журнале), у своей метки — строка `NavPoint`.
            let tip = match np.quest {
                Some(q) if crate::journal::is_dynamic(q) => sh.journal.dynamic.get(&(q - crate::journal::DYNAMIC)).map(|d| ui.format(&d.info.brief, &d.params)),
                Some(q) => script.quests.quests.list.get(q as usize).and_then(|qq| sh.journal.infos.get(&qq.name)).map(|i| i.brief.clone()),
                None if np.kind == NavKind::UserLocation => Some(ui.string("NavPoint")),
                None => None,
            };
            ui.tip_areas.push((chart, rect, tip.unwrap_or_default()));
            self.nav_marks.push(NavMark { id: np.id, kind: np.kind, rect });
        }
        self.seen = Some((sh.levels.version, sh.journal.version));
    }

    /// Журнал или сведения о картах изменились, пока окно открыто: метки и кнопки заново.
    pub fn refresh(&mut self, ui: &mut Ui, drive: &Drive) {
        let Some(script) = drive.script.as_ref() else { return };
        let v = {
            let sh = script.shared.borrow();
            (sh.levels.version, sh.journal.version)
        };
        if self.seen == Some(v) {
            return;
        }
        self.update_nav_marks(ui, drive);
        self.update_buttons(ui, drive);
    }

    /// `MapInfoPanel::SetUpForObject` + `OnObjectInfoChanged`: объект с другой карты — всегда «из
    /// списка»; кнопки, выбор в списке запомненных, рамка выбора значка.
    fn show_info(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, object: Option<ObjectInfo>, from_save: bool, town: Option<(i32, Option<i32>)>) {
        self.from_save = from_save || object.as_ref().is_some_and(|o| o.level != self.current);
        self.object = object;
        let o = self.object.clone();
        self.setup_info(ui, o.as_ref());
        self.setup_trade(ui, drive, game, town);
        self.update_buttons(ui, drive);
        self.save_sel = self.object.as_ref().and_then(|o| self.save_buttons.iter().position(|b| b.level == o.level && b.name == o.name));
        if let Some(i) = self.save_sel {
            self.ensure_show_save(i);
        }
    }

    /// `MapInfoPanel::Setup`: нет объекта — окна сведений вынуты; «Товары» только у целого города.
    fn setup_info(&mut self, ui: &mut Ui, o: Option<&ObjectInfo>) {
        let info = self.info;
        let Some(o) = o else {
            for &c in &self.trade_ctrls {
                attach_first(ui, info, c, false);
            }
            if let Some(t) = self.txt_diz.as_ref() {
                attach_first(ui, info, t.wnd, false);
            }
            if let Some(l) = self.lbl_name {
                ui.wnds[l].caption.clear();
            }
            self.sell_items.clear();
            self.update_mode_buttons(ui);
            return;
        };
        if self.mode == Mode::Trade && !valid_for_prices(o) {
            self.mode = Mode::Clans;
        }
        // `GetObjFullName`: у разрушенного — «(разрушен)».
        let mut name = o.full_name.clone();
        if o.ruined {
            name += &format!(" ({})", ui.string("Ruined"));
        }
        match self.mode {
            Mode::Trade => {
                if let Some(t) = self.txt_diz.as_ref() {
                    attach_first(ui, info, t.wnd, false);
                }
                for &c in &self.trade_ctrls {
                    attach_first(ui, info, c, true);
                }
            }
            Mode::Clans => {
                for &c in &self.trade_ctrls {
                    attach_first(ui, info, c, false);
                }
                for c in [self.lbl_name, self.txt_diz.as_ref().map(|t| t.wnd)].into_iter().flatten() {
                    attach_first(ui, info, c, true);
                }
                // Описание — строка `<карта>_<объект>_diz` (нет — `…MISSING!`).
                let id = format!("{}_{}_diz", o.level, o.name);
                let s = ui.string(&id);
                let s = if s.is_empty() { format!("{id}MISSING!") } else { s };
                if let Some(t) = self.txt_diz.as_mut() {
                    t.set(ui, &s, false);
                }
            }
        }
        if let Some(l) = self.lbl_name {
            ui.wnds[l].caption = name;
        }
        self.update_mode_buttons(ui);
    }

    /// `MapSellList::SetUpForObject`: в городе, где игрок сейчас, — живые цены всех товаров
    /// (решение пользователя, #178), в остальных — цены, запомненные при выезде.
    fn setup_trade(&mut self, ui: &Ui, drive: &Drive, game: &Game, town: Option<(i32, Option<i32>)>) {
        self.sell_items.clear();
        self.sell_scroll.set_content(0.0, 0.0);
        let Some(o) = self.object.clone().filter(|o| self.mode == Mode::Trade && valid_for_prices(o)) else { return };
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let live = town.filter(|&(id, _)| o.level == self.current && o.id == Some(id));
        let prices: Vec<(String, i32, i32)> = if let Some((_, shop)) = live {
            shop.map(|s| crate::shop::ware_prices(game, &sh.world, s)).unwrap_or_default().into_values().collect()
        } else {
            // Цены из сейва знают только номер прототипа (`SavePrices`): имя (и иконка) — по нему.
            let order = game.prototype_order();
            o.prices.iter().map(|(&pid, (name, sell, buy))| (if name.is_empty() { order.get(pid).cloned().unwrap_or_default() } else { name.clone() }, *sell, *buy)).collect()
        };
        for (proto, sell, buy) in prices {
            self.sell_items.push(SellItem { icon: ui.icon(&proto), proto, sell, buy });
        }
        if let Some(id) = self.sell_list {
            let view = ui.wnds[id].client().h;
            let content = self.sell_items.len() as f32 * crate::ui::layout::get().map_sell_item_h;
            self.sell_scroll.set_content(view, content);
        }
    }

    /// В раскладке 4:3 правый край списка выходит за панель сведений (`wndInfo`).
    fn sell_scroll_rect(&self, ui: &Ui, pane: &ScrollPane, wnd: &Wnd, original: &Rect) -> Rect {
        let c = wnd.client();
        let width = pane.width();
        let info = ui.screen_rect(self.info);
        let right = (original.x + original.w).min(info.x + info.w) - c.x;
        Rect::new(right - width, original.y + c.y, width, c.h)
    }

    fn visible_sell_list(&self, ui: &Ui) -> Option<usize> {
        self.sell_list.filter(|&id| ui.wnds[id].visible() && is_attached(ui, id))
    }

    pub fn scroll_motion(&mut self, ui: &Ui, y: f32) {
        if self.sell_scroll.dragging() {
            if let (Some(id), Some(pane)) = (self.visible_sell_list(ui), self.sell_scroll_pane.as_ref()) {
                let bar = self.sell_scroll_rect(ui, pane, &ui.wnds[id], &ui.screen_rect(id));
                self.sell_scroll.motion(pane, &bar, y);
            }
        }
    }

    /// `UpdateModeButtonsState`.
    fn update_mode_buttons(&mut self, ui: &mut Ui) {
        let valid = self.object.as_ref().is_some_and(valid_for_prices);
        let has = self.object.is_some();
        for (b, e, on, mode) in [(self.btn_clans, self.emboss_clans, has, Mode::Clans), (self.btn_trade, self.emboss_trade, has && valid, Mode::Trade)] {
            if let Some(b) = b {
                ui.show(b, on);
                ui.wnds[b].pane = if self.mode == mode { PANE_BTN_SEL } else { PANE_BTN }.to_string();
            }
            if let Some(e) = e {
                ui.show(e, on);
            }
        }
    }

    /// `UpdateBtnNavPointState`, `UpdateBtnAddTownToSavedListState`, `UpdateBtnEnableObjectNamesState`:
    /// видимость кнопок и их картинки по состоянию.
    fn update_buttons(&mut self, ui: &mut Ui, _drive: &Drive) {
        let tex = |ui: &Ui, base: &str, active: bool| -> [Option<PathBuf>; 4] {
            let b = format!("{base}_{}_", if active { "active" } else { "inactive" });
            [ui.icon(&format!("{b}out")), ui.icon(&format!("{b}down")), ui.icon(&format!("{b}in")), None]
        };
        // Своя метка: снять — если стоит на этой карте, поставить — если её нет, а выбранный объект
        // на этой карте.
        let here = self.level == self.current;
        let can_delete = here && self.user_location.is_some();
        let can_add = here && self.user_location.is_none() && self.object.as_ref().is_some_and(|o| o.level == self.current);
        if let Some(b) = self.btn_nav {
            ui.show(b, can_delete || can_add);
            if can_delete || can_add {
                self.images.insert(b, tex(ui, "NavPointBtn_userLocation", !can_add));
            }
        }
        if let Some(e) = self.emboss_nav {
            ui.show(e, can_delete || can_add);
        }
        // Запомнить цены — только у целого города.
        let valid = self.object.as_ref().is_some_and(valid_for_prices);
        let saved = self.object.as_ref().is_some_and(|o| self.save_buttons.iter().any(|b| b.level == o.level && b.name == o.name));
        if let Some(b) = self.btn_save {
            ui.show(b, valid);
            if valid {
                self.images.insert(b, tex(ui, "BtnSavePrices", saved));
            }
        }
        if let Some(e) = self.emboss_save {
            ui.show(e, valid);
        }
        if let Some(b) = self.btn_names {
            self.images.insert(b, tex(ui, "BtnEnableObjectNames", !self.names));
        }
    }

    /// `SaveSellList`: кнопки запомненных городов (из сведений о картах), раскладка заново.
    fn rebuild_save_list(&mut self, ui: &Ui, drive: &Drive) {
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let bar = ui.pane_bar_used(PANE_BTN, 0);
        let font = ui.fonts.get(1).or(ui.fonts.first());
        self.save_buttons = sh
            .levels
            .saved
            .iter()
            .filter_map(|(l, n)| {
                let o = sh.levels.object(l, n)?;
                let tw = font.map_or(0.0, |f| text::extent(f, &o.full_name).0);
                Some(SaveButton { level: l.clone(), name: n.clone(), caption: o.full_name.clone(), w: tw + (SAVE_BTN_SPACE + bar) * 2.0, x: 0.0 })
            })
            .collect();
        self.save_first = (!self.save_buttons.is_empty()).then_some(self.save_first.unwrap_or(0).min(self.save_buttons.len() - 1));
        self.relayout_save();
        // `ShowAtEnd`.
        while self.can_scroll_next() {
            self.scroll_next();
        }
    }

    /// `SaveSellList::RecalcLayot`: кнопки справа налево с первой видимой, пока влезают.
    fn relayout_save(&mut self) {
        let Some(start) = self.save_first.filter(|&s| s < self.save_buttons.len()) else {
            self.save_last = None;
            return;
        };
        let mut right = self.save_bounds.x + self.save_bounds.w;
        self.save_last = Some(start);
        for i in start..self.save_buttons.len() {
            let x = right - self.save_buttons[i].w;
            if self.save_bounds.x > x {
                break;
            }
            self.save_buttons[i].x = x;
            right = x - crate::ui::layout::get().save_sell_list_space;
            self.save_last = Some(i);
        }
    }

    fn can_scroll_next(&self) -> bool {
        self.save_last.is_some_and(|l| l + 1 < self.save_buttons.len())
    }

    fn can_scroll_prev(&self) -> bool {
        self.save_first.is_some_and(|f| f > 0)
    }

    /// `ScrollNext`: последняя видимая сдвигается (раскладка от первой её не меняет — как в оригинале).
    fn scroll_next(&mut self) {
        if let Some(l) = self.save_last.filter(|&l| l + 1 < self.save_buttons.len()) {
            self.save_last = Some(l + 1);
        }
        let last = self.save_last;
        self.relayout_save();
        // `RecalcLayot` считает последнюю заново от первой: сдвиг держится, только если влезает.
        if last > self.save_last {
            if let Some(f) = self.save_first {
                self.save_first = Some(f + 1);
                self.relayout_save();
            }
        }
    }

    fn scroll_prev(&mut self) {
        if let Some(f) = self.save_first.filter(|&f| f > 0) {
            self.save_first = Some(f - 1);
        }
        self.relayout_save();
    }

    /// `EnsureShowButton`.
    fn ensure_show_save(&mut self, i: usize) {
        let (Some(_), Some(_)) = (self.save_first, self.save_last) else { return };
        while self.save_first.is_some_and(|f| i < f) && self.can_scroll_prev() {
            self.scroll_prev();
        }
        let mut guard = 0;
        while self.save_last.is_some_and(|l| i > l) && self.can_scroll_next() && guard < 64 {
            self.scroll_next();
            guard += 1;
        }
    }

    fn visible_save(&self, i: usize) -> bool {
        matches!((self.save_first, self.save_last), (Some(f), Some(l)) if i >= f && i <= l)
    }

    fn hit(&self, ui: &Ui, x: f32, y: f32) -> Option<Hit> {
        match self.combo.hit(ui, x, y) {
            Some(ComboHit::Item(i)) => return Some(Hit::ComboItem(i)),
            Some(ComboHit::Text) => return Some(Hit::Combo),
            None => {}
        }
        let shown = |ui: &Ui, b: usize| ui.wnds[b].parent.is_some() && ui.wnds[b].visible() && ui.wnds[self.wnd].parent.is_some() && is_attached(ui, b);
        for b in [self.btn_nav, self.btn_names, self.btn_save, self.btn_world, self.btn_trade, self.btn_clans, self.save_next, self.save_prev].into_iter().flatten() {
            if shown(ui, b) && inside(&ui.screen_rect(b), x, y) {
                return Some(Hit::Button(b));
            }
        }
        if let Some(s) = self.save_wnd {
            let r = ui.screen_rect(s);
            for (i, b) in self.save_buttons.iter().enumerate().filter(|(i, _)| self.visible_save(*i)) {
                if inside(&Rect::new(r.x + b.x, r.y, b.w, r.h), x, y) {
                    return Some(Hit::Save(i));
                }
            }
        }
        // Карта (`HandleMouseClickOnMapMark`): сначала значки, потом имена.
        let cr = ui.screen_rect(self.chart);
        let (lx, ly) = (x - cr.x, y - cr.y);
        if inside(&Rect::new(cr.x, cr.y, cr.w, cr.h), x, y) {
            if let Some(i) = self.marks.iter().position(|m| inside(&m.rect, lx, ly)) {
                return Some(Hit::Mark(i));
            }
            if let Some(i) = self.name_marks.iter().position(|m| inside(&m.rect, lx, ly)) {
                return Some(Hit::Name(i));
            }
        }
        None
    }

    /// Нажатие: значок и имя на карте, пункт выбора карты — сразу; кнопки — по отпусканию.
    /// `true` — нажатие пришлось на окно карты.
    pub fn press(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, town: Option<(i32, Option<i32>)>, x: f32, y: f32) -> bool {
        let h = self.hit(ui, x, y);
        if h.is_none() && self.sell_scroll.enabled() {
            if let (Some(id), Some(pane)) = (self.visible_sell_list(ui), self.sell_scroll_pane.as_ref()) {
                let bar = self.sell_scroll_rect(ui, pane, &ui.wnds[id], &ui.screen_rect(id));
                if self.sell_scroll.press(pane, &bar, x, y) {
                    self.pressed = None;
                    self.combo.set_open(ui, false);
                    return true;
                }
            }
        }
        self.pressed = h;
        match h {
            Some(Hit::ComboItem(i)) => {
                self.combo.press(ui, Some(ComboHit::Item(i)));
                // `ChangeMap`.
                self.level = self.combo.selected().map(|s| s.1.clone()).unwrap_or_default();
                self.full_update(ui, drive, game);
                self.update_buttons(ui, drive);
            }
            Some(Hit::Combo) => {
                self.combo.press(ui, Some(ComboHit::Text));
            }
            Some(Hit::Mark(i)) | Some(Hit::Name(i)) => {
                self.combo.set_open(ui, false);
                // Имя скрыто — щелчок по нему ничего не делает (`ShowWindow(false)` снимает бит 0x200).
                let name = match h {
                    Some(Hit::Mark(_)) => self.marks.get(i).map(|m| m.name.clone()),
                    _ => self.name_marks.get(i).filter(|_| self.names).map(|m| m.name.clone()),
                };
                let level = self.level.clone();
                if let Some(o) = name.and_then(|n| drive.script.as_ref().and_then(|s| s.shared.borrow().levels.object(&level, &n).cloned())) {
                    self.show_info(ui, drive, game, Some(o), false, town);
                }
            }
            _ => self.combo.set_open(ui, false),
        }
        h.is_some()
    }

    /// Отпускание: кнопки (`OnWndNotify` с `message` 1).
    pub fn release(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, town: Option<(i32, Option<i32>)>, x: f32, y: f32) -> MapAction {
        self.sell_scroll.release();
        let pressed = self.pressed.take();
        let h = self.hit(ui, x, y);
        if pressed.is_none() || pressed != h {
            return MapAction::None;
        }
        let Some(script) = drive.script.as_ref() else { return MapAction::None };
        match h {
            Some(Hit::Button(b)) if Some(b) == self.btn_world => return MapAction::Global,
            Some(Hit::Button(b)) if Some(b) == self.btn_trade || Some(b) == self.btn_clans => {
                self.mode = if Some(b) == self.btn_trade { Mode::Trade } else { Mode::Clans };
                let o = self.object.clone();
                self.setup_info(ui, o.as_ref());
                self.setup_trade(ui, drive, game, town);
            }
            // `OnBtnNavPointClick`: снять свою метку или поставить её на выбранный объект.
            Some(Hit::Button(b)) if Some(b) == self.btn_nav => {
                let current = self.current.clone();
                if let (true, Some(np)) = (self.level == current, self.user_location) {
                    script.with_journal(|j, _| j.remove(np));
                } else if let Some(o) = self.object.clone().filter(|o| o.level == current && self.level == current && self.user_location.is_none()) {
                    script.with_journal(|j, _| j.add_user_location(&current, o.pos));
                }
                self.update_nav_marks(ui, drive);
                self.update_buttons(ui, drive);
            }
            Some(Hit::Button(b)) if Some(b) == self.btn_names => {
                self.names = !self.names;
                script.shared.borrow_mut().levels.names_enabled = self.names;
                self.update_buttons(ui, drive);
            }
            // `OnBtnAddTownToSavedListClick`: город в список запомненных или из него.
            Some(Hit::Button(b)) if Some(b) == self.btn_save => {
                if let Some(o) = self.object.clone().filter(valid_for_prices) {
                    {
                        let mut sh = script.shared.borrow_mut();
                        let key = (o.level.clone(), o.name.clone());
                        let saved = sh.levels.saved.contains(&key);
                        if saved {
                            sh.levels.saved.retain(|s| s != &key);
                        } else {
                            sh.levels.saved.push(key);
                        }
                        if let Some(oi) = sh.levels.object_mut(&o.level, &o.name) {
                            oi.prices_persistent = !saved;
                        }
                    }
                    self.rebuild_save_list(ui, drive);
                    self.save_sel = self.save_buttons.iter().position(|b| b.level == o.level && b.name == o.name);
                    if let Some(i) = self.save_sel {
                        self.ensure_show_save(i);
                    }
                    self.update_buttons(ui, drive);
                }
            }
            Some(Hit::Button(b)) if Some(b) == self.save_next => self.scroll_next(),
            Some(Hit::Button(b)) if Some(b) == self.save_prev => self.scroll_prev(),
            Some(Hit::Save(i)) => {
                let o = self.save_buttons.get(i).and_then(|b| script.shared.borrow().levels.object(&b.level, &b.name).cloned());
                if o.is_some() {
                    self.show_info(ui, drive, game, o, true, town);
                }
            }
            _ => {}
        }
        MapAction::None
    }

    /// Правая кнопка по карте (`LocalChartWnd::OnMouseButton1`), только пока на ней карта игрока:
    /// по своей метке — снять её, по карте — поставить свою метку в эту точку (`AddNavPoint` без
    /// вопроса: новая встаёт вместо прежней).
    pub fn right_click(&mut self, ui: &mut Ui, drive: &Drive, x: f32, y: f32) -> bool {
        if self.level != self.current || ui.wnds[self.wnd].parent.is_none() {
            return false;
        }
        let Some(script) = drive.script.as_ref() else { return false };
        let cr = ui.screen_rect(self.chart);
        let (lx, ly) = (x - cr.x, y - cr.y);
        if let Some(m) = self.nav_marks.iter().find(|m| inside(&m.rect, lx, ly)) {
            if m.kind == NavKind::UserLocation {
                let id = m.id;
                script.with_journal(|j, _| j.remove(id));
            }
        } else {
            let client = self.chart_client(ui);
            if !inside(&client, lx, ly) {
                return false;
            }
            let p = chart_to_world(&client, self.north, self.size, lx, ly);
            let level = self.current.clone();
            if let Some(id) = script.with_journal(|j, _| j.add_user_location(&level, p)) {
                println!("своя метка {id}: {:.0} {:.0}", p.x, p.z);
            }
        }
        self.update_nav_marks(ui, drive);
        self.update_buttons(ui, drive);
        true
    }

    /// Колесо над ценами или описанием объекта.
    pub fn wheel(&mut self, ui: &Ui, x: f32, y: f32, steps: f32) {
        if self.visible_sell_list(ui).is_some_and(|id| inside(&ui.screen_rect(id), x, y)) {
            let step = crate::ui::layout::get().map_sell_item_h;
            self.sell_scroll.set_pos(self.sell_scroll.pos() - steps * step);
        } else if let Some(t) = self.txt_diz.as_mut().filter(|t| is_attached(ui, t.wnd) && inside(&ui.screen_rect(t.wnd), x, y)) {
            t.wheel(ui, steps);
        }
    }

    /// Свои рисунки окон карты (`OnPaint`).
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        if id == self.chart {
            self.paint_chart(ui, original, clipped, out);
        } else if Some(id) == self.combo.wnd {
            self.combo.paint(ui, original, clipped, mouse, self.pressed == Some(Hit::Combo), out);
        } else if let Some(images) = self.images.get(&id) {
            let w = &ui.wnds[id];
            let over = inside(original, mouse.0, mouse.1);
            let disabled = (Some(id) == self.save_prev && !self.can_scroll_prev()) || (Some(id) == self.save_next && !self.can_scroll_next()) || w.style & WS_DISABLE != 0;
            let state = if disabled {
                3
            } else if over && self.pressed == Some(Hit::Button(id)) {
                1
            } else if over {
                2
            } else {
                0
            };
            let tex = images[state].clone().or_else(|| images[0].clone());
            ui.imaged(original, clipped, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), if disabled { ui.resolve(3) } else { 0xFFFF_FFFF }, tex, [0.0, 0.0, 1.0, 1.0], out);
        } else if let Some(caption) = self.captions.get(&id) {
            // Кнопка режима (`ButtonWnd` без картинок): панель по состоянию, сверху подпись.
            let w = &ui.wnds[id];
            let over = inside(original, mouse.0, mouse.1);
            let state = if over && self.pressed == Some(Hit::Button(id)) { 1 } else if over { 2 } else { 0 };
            ui.paint_pane_state(&w.pane, w.pane_flags, state, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), ui.resolve(w.color), original, clipped, out);
            let mut t = w.clone();
            t.caption = caption.clone();
            ui.draw_wnd_text(&t, original, clipped, out);
        } else if Some(id) == self.sell_list {
            self.paint_sell(ui, id, original, clipped, mouse, out);
        } else if Some(id) == self.save_wnd {
            self.paint_save(ui, id, original, clipped, mouse, out);
        } else if let Some(t) = self.txt_diz.as_ref().filter(|t| t.wnd == id) {
            t.paint(ui, original, clipped, out);
        }
    }

    /// `LocalChartWnd::OnPaint` и его дети: картинка, рамка, туман, сетка; значки, машина игрока,
    /// имена, метки.
    fn paint_chart(&self, ui: &Ui, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let w = &ui.wnds[self.chart];
        let client = w.client();
        let white = 0xFFFF_FFFF;
        ui.imaged(original, clipped, &client, ui.resolve(w.color), self.image.clone(), [0.0, 0.0, 1.0, 1.0], out);
        ui.paint_pane(&w.pane, w.pane_flags, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), ui.resolve(w.color), original, clipped, out);
        // `DrawVisibilityMap`: картинка тумана на всю карту, развёрнутая по северу.
        if let Some((_, _, path)) = &self.fog {
            let (cx, cy) = (original.x + original.w * 0.5, original.y + original.h * 0.5);
            let (hw, hh) = (client.w * 0.5, client.h * 0.5);
            let mut c = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]];
            let mut uv = [0.0, 0.0, 1.0, 1.0];
            let quarter: f32 = -1.570_796_4;
            let (s, k) = quarter.sin_cos();
            let rotate = |c: &mut [[f32; 2]; 4]| {
                for p in c.iter_mut() {
                    *p = [k * p[0] - s * p[1], s * p[0] + k * p[1]];
                }
            };
            let n = self.north;
            if n.z == 1.0 {
                uv = [0.0, 1.0, 1.0, 0.0];
            } else if n.z == -1.0 {
                uv = [1.0, 0.0, 0.0, 1.0];
            } else if n.x == 1.0 {
                uv = [0.0, 1.0, 1.0, 0.0];
                rotate(&mut c);
            } else if n.x == -1.0 {
                rotate(&mut c);
                uv = [1.0, 0.0, 0.0, 1.0];
            }
            out.push(Sprite { texture: Some(path.clone()), rect: *original, uv, color: white, quad: Some(c.map(|p| [p[0] + cx, p[1] + cy])) });
        }
        // `DrawCells`: черта под каждой строкой и справа у каждого столбца, кроме последних.
        let grid = (self.size / CELL_SIZE) as i32;
        if grid > 0 {
            let cell = |i: i32| {
                let (col, row) = (i % grid, i / grid);
                let near = world_to_chart(&client, self.north, self.size, Vec3::new(col as f32 * CELL_SIZE, 0.0, row as f32 * CELL_SIZE));
                let far = world_to_chart(&client, self.north, self.size, Vec3::new((col + 1) as f32 * CELL_SIZE, 0.0, (row + 1) as f32 * CELL_SIZE));
                Rect::new(far.0, near.1, near.0 - far.0, far.1 - near.1)
            };
            for i in 0..grid * grid {
                let b = cell(i);
                let row = i / grid;
                let span = grid as f32 * b.w;
                if i % grid == 0 && row < grid - 1 {
                    let r = Rect::new(b.x + b.w - span, b.y + b.h, span, CELL_LINE_W);
                    ui.imaged(original, clipped, &norm(r), white, self.tex_line.clone(), [0.0, 0.0, 1.0, 1.0], out);
                }
                if row == 0 && i % grid < grid - 1 {
                    let r = Rect::new(b.x, b.y, CELL_LINE_W, grid as f32 * b.h);
                    ui.imaged(original, clipped, &norm(r), white, self.tex_line.clone(), [0.0, 0.0, 1.0, 1.0], out);
                }
            }
        }
        let clip = clipped.intersect(original);
        let sel = self.object.as_ref().filter(|o| o.level == self.level).map(|o| o.name.as_str());
        // Значки (`MapMarkIcoWnd::OnPaint`): значок в середине окна, у выбранного — рамка поверх.
        for m in &self.marks {
            let (dx, dy) = ((MARK_SIZE_SEL.0 - MARK_SIZE.0) * 0.5, (MARK_SIZE_SEL.1 - MARK_SIZE.1) * 0.5);
            let at = Rect::new(original.x + m.rect.x, original.y + m.rect.y, m.rect.w, m.rect.h);
            let c = clip.intersect(&at);
            ui.imaged(&at, &c, &Rect::new(dx, dy, m.rect.w - dx * 2.0, m.rect.h - dy * 2.0), m.color, m.texture.clone(), [0.0, 0.0, 1.0, 1.0], out);
            if sel == Some(m.name.as_str()) {
                ui.imaged(&at, &c, &Rect::new(0.0, 0.0, m.rect.w, m.rect.h), white, self.tex_sel.clone(), [0.0, 0.0, 1.0, 1.0], out);
            }
        }
        // Машина игрока (`PlayerMarkWnd::OnPaint`): повёрнутый значок.
        if let Some(((x, y), angle)) = self.player {
            out.push(super::hud::rotated_about(self.tex_player.clone(), (original.x + x, original.y + y), (PLAYER_SIZE * 0.5, PLAYER_SIZE * 0.5), white, angle, (0.0, 0.0)));
        }
        // Имена (`MapMarkNameWnd`): окно с панелью, подпись шрифтом 1.
        if self.names {
            for n in &self.name_marks {
                let t = temp_wnd(w, &n.caption, n.rect, 0x220, [NAME_SPACE.0, NAME_SPACE.1, NAME_SPACE.0, NAME_SPACE.1], NAME_PANE, NAME_COLOR);
                let at = Rect::new(original.x + n.rect.x, original.y + n.rect.y, n.rect.w, n.rect.h);
                let c = clip.intersect(&at);
                ui.paint_frame(&t, &at, &c, out);
                ui.draw_wnd_text(&t, &at, &c, out);
            }
        }
        // Метки (`NavPointMarkWnd`): значок по виду.
        for m in &self.nav_marks {
            let at = Rect::new(original.x + m.rect.x, original.y + m.rect.y, m.rect.w, m.rect.h);
            let c = clip.intersect(&at);
            ui.imaged(&at, &c, &Rect::new(0.0, 0.0, m.rect.w, m.rect.h), white, self.tex_nav[m.kind as usize].clone(), [0.0, 0.0, 1.0, 1.0], out);
        }
    }

    /// `MapSellList`: строки цен сверху вниз — значок товара, цена продажи, цена покупки (по трети
    /// ширины), черта между строками.
    fn paint_sell(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        let w = &ui.wnds[id];
        // `ListBoxWnd::GetClientBounds`: без вертикальной полосы прокрутки справа (и левый край ещё раз — так у оригинала).
        let mut c = w.client();
        let scroll_width = self.sell_scroll_pane.as_ref().map_or(0.0, ScrollPane::width);
        c.w = (c.w - scroll_width - w.client_edges[0]).max(0.0);
        let col = c.w * 0.333_333_34;
        let bar = ui.pane_bar_used(SELL_LINE_PANE, 0);
        let scroll = self.sell_scroll_pane.as_ref().filter(|_| self.sell_scroll.enabled())
            .map(|pane| (pane, self.sell_scroll_rect(ui, pane, w, original)));
        let left = original.x + c.x;
        let visible_w = scroll.map_or(c.w, |(_, rect)| c.w.min((rect.x - left).max(0.0)));
        let clip = clipped.intersect(&Rect::new(left, original.y + c.y, visible_w, c.h));
        let row_h = crate::ui::layout::get().map_sell_item_h;
        let ico_size = crate::ui::layout::get().map_sell_ico;
        let offset = self.sell_scroll.pos();
        let first = (offset / row_h) as usize;
        for (i, it) in self.sell_items.iter().enumerate().skip(first) {
            let top = c.y + i as f32 * row_h - offset;
            if top >= c.y + c.h {
                break;
            }
            let ico = Rect::new(c.x + (col - ico_size) * 0.5, top + (row_h - ico_size) * 0.5, ico_size, ico_size);
            ui.imaged(original, &clip, &ico, 0xFFFF_FFFF, it.icon.clone(), [0.0, 0.0, 1.0, 1.0], out);
            for (x, v) in [(col, it.sell), (col * 2.0, it.buy)] {
                let s = if v < 0 { "-".to_string() } else { v.to_string() };
                let r = Rect::new(c.x + x, top, if x == col { col } else { c.w - x }, row_h);
                let t = temp_wnd(w, &s, r, 3904, [0.0; 4], "defaultWnd", SELL_TEXT);
                let at = Rect::new(original.x + r.x, original.y + r.y, r.w, r.h);
                ui.draw_wnd_text(&t, &at, &clip.intersect(&at), out);
            }
            if i + 1 < self.sell_items.len() {
                let line = Rect::new(c.x, top + row_h - bar, visible_w, bar);
                ui.paint_pane(SELL_LINE_PANE, 7, &line, ui.resolve(0), original, &clip, out);
            }
        }
        if let Some((pane, rect)) = scroll {
            self.sell_scroll.paint(ui, pane, &rect, clipped, mouse, out);
        }
    }

    /// `SaveSellList`: видимые кнопки запомненных городов (панель по выбору и состоянию, имя).
    fn paint_save(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        let w = &ui.wnds[id];
        let bar = ui.pane_bar_used(PANE_BTN, 0);
        for (i, b) in self.save_buttons.iter().enumerate().filter(|(i, _)| self.visible_save(*i)) {
            let r = Rect::new(b.x, 0.0, b.w, w.bounds.h);
            let at = Rect::new(original.x + r.x, original.y, r.w, r.h);
            let over = inside(&at, mouse.0, mouse.1);
            let state = if over && self.pressed == Some(Hit::Save(i)) { 1 } else if over { 2 } else { 0 };
            let pane = if self.save_sel == Some(i) { PANE_BTN_SEL } else { PANE_BTN };
            ui.paint_pane_state(pane, 7, state, &r, 0xFFFF_FFFF, original, clipped, out);
            let lbl = Rect::new(b.x + SAVE_BTN_SPACE + bar, bar, b.w - (SAVE_BTN_SPACE + bar) * 2.0, w.bounds.h - bar * 2.0);
            let t = temp_wnd(w, &b.caption, lbl, 3904, [0.0; 4], "defaultWnd", SAVE_TEXT);
            let at = Rect::new(original.x + lbl.x, original.y + lbl.y, lbl.w, lbl.h);
            ui.draw_wnd_text(&t, &at, &clipped.intersect(&at), out);
        }
    }

    /// Строки окна карты для проверки без окна.
    pub fn dump(&self, ui: &Ui) -> String {
        let mut s = format!("локальная карта {} (игрок на {}): значков {}, меток {}", self.level, self.current, self.marks.len(), self.nav_marks.len());
        if let Some(((x, y), a)) = self.player {
            s += &format!(", игрок в точке карты {x:.0} {y:.0}, курс {:.0}", a.to_degrees().rem_euclid(360.0));
        }
        s += "\n";
        for m in &self.nav_marks {
            s += &format!("  метка {} {:?} в точке карты {:.0} {:.0}\n", m.id, m.kind, m.rect.x + m.rect.w * 0.5, m.rect.y + m.rect.h * 0.5);
        }
        if let Some(o) = self.object.as_ref() {
            let name = self.lbl_name.map(|l| ui.wnds[l].caption.clone()).unwrap_or_default();
            s += &format!("  выбран {} «{name}», режим {:?}", o.name, self.mode);
            match self.mode {
                Mode::Trade => {
                    let list: Vec<String> = self.sell_items.iter().map(|i| format!("{} {}/{}", i.proto, i.sell, i.buy)).collect();
                    s += &format!(", цены: {}", list.join(", "));
                }
                Mode::Clans => s += &format!(", описание: {}", self.txt_diz.as_ref().map_or("", |t| t.text.as_str()).chars().take(60).collect::<String>()),
            }
            s += "\n";
        }
        let shown: Vec<&str> = [(self.btn_nav, "метка"), (self.btn_save, "цены"), (self.btn_names, "имена")].iter().filter(|(b, _)| b.is_some_and(|b| ui.wnds[b].visible())).map(|(_, n)| *n).collect();
        s += &format!("  кнопки: {}; запомнены: {}\n", shown.join(" "), self.save_buttons.iter().map(|b| b.caption.as_str()).collect::<Vec<_>>().join(", "));
        s
    }
}

/// Окно вынуто из дерева где-то выше.
fn is_attached(ui: &Ui, mut id: usize) -> bool {
    loop {
        match ui.wnds[id].parent {
            Some(p) if p == ui.root => return true,
            Some(p) => {
                if !ui.wnds[p].children.contains(&id) {
                    return false;
                }
                id = p;
            }
            None => return false,
        }
    }
}

/// `LocalMapWnd::IsObjectInfoValidForPrices`: целый город.
fn valid_for_prices(o: &ObjectInfo) -> bool {
    o.is_town() && !o.ruined
}

/// Состояние значка карты (`LevelIco::State`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LevelState {
    Current,
    Visited,
    Known,
    Invisible,
}

/// Значок карты на глобальной карте (`LevelIco`).
struct LevelIcon {
    wnd: usize,
    level: String,
    state: LevelState,
}

/// Глобальная карта (`GlobalMapWnd`).
pub struct GlobalMapView {
    pub wnd: usize,
    icons: Vec<LevelIcon>,
    /// Окно переходов (`LevelConnectionsWnd`) и переходы: середины значков в его координатах.
    connections_wnd: Option<usize>,
    connections: Vec<((f32, f32), (f32, f32))>,
    pairs: Vec<(String, String)>,
    btn_local: Option<usize>,
    images: HashMap<usize, [Option<PathBuf>; 4]>,
    current: String,
    pressed: Option<usize>,
    inited: bool,
    tex_sel: Option<PathBuf>,
    tex_connection: Option<PathBuf>,
}

impl GlobalMapView {
    /// `GlobalMapWnd::GameDataSetup`: образцы значков карт спрятаны, окно переходов — над картой.
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<GlobalMapView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "globalmapwnd.xml"), panel)?;
        for c in ui.wnds[wnd].children.clone() {
            if ui.wnds[c].name.contains("_ico") {
                ui.show(c, false);
            }
        }
        let connections_wnd = ui.find(wnd, "wndChart").map(|chart| {
            let mut w = temp_wnd(&ui.wnds[chart], "", ui.wnds[chart].bounds, 832, [0.0; 4], "defaultWnd", 0);
            w.class = "LevelConnectionsWnd".into();
            let id = ui.add(w, wnd);
            ui.move_first(wnd, id);
            id
        });
        let btn_local = ui.find(wnd, "btnToLocalMap");
        let mut images = HashMap::new();
        if let Some(b) = btn_local {
            ui.wnds[b].style |= WS_NOFRAME;
            images.insert(b, button_images(game, ui, b));
        }
        let view = GlobalMapView {
            wnd,
            icons: Vec::new(),
            connections_wnd,
            connections: Vec::new(),
            pairs: Vec::new(),
            btn_local,
            images,
            current: String::new(),
            pressed: None,
            inited: false,
            tex_sel: ui.icon("MapSelFrame"),
            tex_connection: ui.icon("Connection"),
        };
        ui.detach(wnd);
        Some(view)
    }

    /// Перед показом: значки карт (при первом начале карты — из образцов, `InitLevelIcons`), их
    /// состояния (`UpdateState`) и переходы (`UpdateConnections`).
    pub fn shown(&mut self, ui: &mut Ui, drive: &Drive) {
        self.pressed = None;
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let lv = &sh.levels;
        self.current = sh.world.level_name.clone();
        if !self.inited {
            self.inited = true;
            for l in &lv.levels {
                let Some(p) = ui.find(self.wnd, &format!("{}_ico", l.name)).filter(|&p| ui.wnds[p].class == "ImageWnd") else { continue };
                // `LevelIco::CreateFromPattern`: на месте образца, поверх остальных; картинка — `image1`.
                let id = ui.clone_under(p, "ImageWnd", self.wnd);
                ui.detach(p);
                ui.wnds[id].image = l.image1.clone();
                // `SetUpForLevel`: подсказка — полное имя карты (`PROP_WND_TOOLTIP`). Подсказку показывает поле `tip`, а не
                // атрибут узла: копия образца берёт `tip` образца (пустой), и названия регионов не всплывали (issue #12).
                ui.wnds[id].tip = l.full_name.clone();
                self.icons.push(LevelIcon { wnd: id, level: l.name.clone(), state: LevelState::Invisible });
            }
        }
        for ico in &mut self.icons {
            ico.state = if ico.level == self.current {
                LevelState::Current
            } else if lv.visited.contains(&ico.level) {
                LevelState::Visited
            } else if lv.known.contains(&ico.level) {
                LevelState::Known
            } else {
                LevelState::Invisible
            };
            // `SetState`: нынешняя — цвет схемы 0, посещённые и известные — 3.
            ui.show(ico.wnd, ico.state != LevelState::Invisible);
            ui.wnds[ico.wnd].color = if ico.state == LevelState::Current { 0 } else { 3 };
        }
        // `UpdateConnections`: активные выезды записанных карт, пара — один раз.
        self.pairs.clear();
        for l in &lv.levels {
            let Some(objects) = lv.objects.get(&l.name) else { continue };
            for o in objects.values() {
                let Some(a) = o.passage_address() else { continue };
                let to = crate::levelinfo::level_from_passage(a);
                if to.is_empty() || self.pairs.iter().any(|(x, y)| (x == &l.name && y == &to) || (y == &l.name && x == &to)) {
                    continue;
                }
                self.pairs.push((l.name.clone(), to));
            }
        }
        // `UpdateConnectionsDrawInfo`: середины значков в координатах окна переходов.
        self.connections.clear();
        if let Some(cw) = self.connections_wnd {
            let cb = ui.wnds[cw].bounds;
            let center = |level: &str| self.icons.iter().find(|i| i.level == level).map(|i| {
                let b = ui.wnds[i.wnd].bounds;
                ((b.x * 2.0 + b.w) * 0.5 - cb.x, (b.y * 2.0 + b.h) * 0.5 - cb.y)
            });
            for (a, b) in &self.pairs {
                if let (Some(p0), Some(p1)) = (center(a), center(b)) {
                    self.connections.push((p0, p1));
                }
            }
        }
    }

    fn hit(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        if let Some(b) = self.btn_local.filter(|&b| inside(&ui.screen_rect(b), x, y)) {
            return Some(b);
        }
        self.icons.iter().filter(|i| i.state != LevelState::Invisible).find(|i| inside(&ui.screen_rect(i.wnd), x, y)).map(|i| i.wnd)
    }

    /// Нажатие: значок карты срабатывает сразу (`LevelIco::OnMouseButton0`), кнопка — по отпусканию.
    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) -> (bool, MapAction) {
        let h = self.hit(ui, x, y);
        self.pressed = h;
        let Some(ico) = h.and_then(|w| self.icons.iter().find(|i| i.wnd == w)) else { return (h.is_some(), MapAction::None) };
        let action = match ico.state {
            LevelState::Current | LevelState::Visited => MapAction::Local(ico.level.clone()),
            LevelState::Known => MapAction::Message(ui.string("MapUnavailable")),
            LevelState::Invisible => MapAction::None,
        };
        (true, action)
    }

    /// Отпускание: «К локальной карте» (`LaunchLocalMap`) — карта игрока.
    pub fn release(&mut self, ui: &Ui, x: f32, y: f32) -> MapAction {
        let pressed = self.pressed.take();
        if pressed.is_some() && pressed == self.btn_local && self.hit(ui, x, y) == pressed {
            return MapAction::Local(self.current.clone());
        }
        MapAction::None
    }

    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        if Some(id) == self.connections_wnd {
            // `DrawConnections`: полоса между серединами значков.
            for &(p0, p1) in &self.connections {
                let (dx, dy) = (p0.0 - p1.0, p0.1 - p1.1);
                let mid = (p0.0 + (p1.0 - p0.0) * 0.5, p0.1 + (p1.1 - p0.1) * 0.5);
                let half_w = (dx * dx + dy * dy).sqrt() * 0.5;
                let angle = -dy.atan2(-dx);
                out.push(super::hud::rotated_about(self.tex_connection.clone(), (mid.0 + original.x, mid.1 + original.y), (half_w, CONNECTION_H * 0.5), 0xFFFF_FFFF, angle, (0.0, 0.0)));
            }
        } else if let Some(ico) = self.icons.iter().find(|i| i.wnd == id) {
            // `LevelIco::OnPaint`: рамка выбора у нынешней и посещённых.
            if matches!(ico.state, LevelState::Current | LevelState::Visited) {
                let w = &ui.wnds[id];
                ui.imaged(original, clipped, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), 0xFFFF_FFFF, self.tex_sel.clone(), [0.0, 0.0, 1.0, 1.0], out);
            }
        } else if let Some(images) = self.images.get(&id) {
            let w = &ui.wnds[id];
            let over = inside(original, mouse.0, mouse.1);
            let state = if over && self.pressed == Some(id) { 1 } else if over { 2 } else { 0 };
            ui.imaged(original, clipped, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), 0xFFFF_FFFF, images[state].clone().or_else(|| images[0].clone()), [0.0, 0.0, 1.0, 1.0], out);
        }
    }

    pub fn dump(&self) -> String {
        let icons: Vec<String> = self.icons.iter().filter(|i| i.state != LevelState::Invisible).map(|i| format!("{} {:?}", i.level, i.state)).collect();
        let pairs: Vec<String> = self.pairs.iter().map(|(a, b)| format!("{a}–{b}")).collect();
        format!("глобальная карта: {}; переходы: {}\n", icons.join(", "), pairs.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_projection() {
        let client = Rect::new(0.0, 0.0, 736.0, 736.0);
        // Север +Z (r1m1): X вправо, Z вверх.
        let n = Vec3::new(0.0, 0.0, 1.0);
        let (x, y) = world_to_chart(&client, n, 4096.0, Vec3::new(1024.0, 0.0, 1024.0));
        assert!((x - 184.0).abs() < 0.01 && (y - 552.0).abs() < 0.01, "{x} {y}");
        let p = chart_to_world(&client, n, 4096.0, x, y);
        assert!((p.x - 1024.0).abs() < 0.1 && (p.z - 1024.0).abs() < 0.1);
        // Север −Z: X влево, Z вниз; север +X — оси меняются.
        for n in [Vec3::new(0.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(-1.0, 0.0, 0.0)] {
            let w = Vec3::new(700.0, 0.0, 3100.0);
            let (x, y) = world_to_chart(&client, n, 4096.0, w);
            let back = chart_to_world(&client, n, 4096.0, x, y);
            assert!((back - w).length() < 0.1, "{n} {back}");
        }
        // Курс на север при севере +Z — вверх, на восток (+X) — вправо (по часовой 90°).
        let d = chart_dir(Vec3::Z, Vec3::Z);
        assert!(d.x.atan2(-d.z).abs() < 1e-5);
        let d = chart_dir(Vec3::X, Vec3::Z);
        assert!((d.x.atan2(-d.z) - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }
}
