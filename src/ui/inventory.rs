//! Окно снаряжения — вкладка «Инвентарь» панели персонажа (`MotherPanel::OnInventory`): слева
//! кабина и кузов машины игрока (`InventoryWnd`: `CabinWnd`, `BasketWnd`), справа «земля» —
//! предметы ящиков вокруг (`GroundWnd`). Окно модальное и ставит игру на паузу.
//!
//! Сетки — по `RepositoryWnd` и `IzvratRepositoryWnd`: клетка `repositoryCellSz` (45 в раскладке
//! HD); сетка кузова стоит посередине своей заготовки по размеру поля, клетки вне поля не рисуются,
//! поле обведено рамкой панели `PaneInventory` по контуру (`CalculateSegmentsBounds`); сетка
//! «земли» занимает заготовку по ширине (18 клеток) и прокручивается колесом. Предмет — иконка
//! прототипа на своих клетках. Перетаскивание — по `DragDropItemsWnd`: нажатие на предмет берёт
//! его, сдвиг больше 10 точек или отпускание кнопки — предмет едет за курсором, а его место пустеет;
//! отпускание над сеткой кладёт его на клетки под ним (зелёные — встанет, красные — нет), где-то ещё —
//! возвращает. Правая кнопка (`OnMouseButton1`, быстрый перенос) перекладывает предмет в другую
//! сетку на первое свободное место.
//!
//! В городе вкладка «Инвентарь» — магазин (`MotherPanel::OnShop`): слева кабина и кузов, справа
//! магазин (`shop.rs`) с вкладками товаров и орудий; «земли» там нет. Прилавок орудий — сетка
//! типа «магазин» (`REPOSITORYTYPE_SHOP`): свои предметы по нему не двигаются, а брошенное из
//! кузова орудие или гаджет он берёт куда угодно — предмет встаёт на первое место (прилавок сам
//! сортируется), игрок получает цену, по которой город покупает, а предмет чинится. Перенос с
//! прилавка в кузов — покупка по цене города; денег мало — окно «Недостаточно денег». На предметах
//! прилавка — значки «не подходит машине» и «не по карману» (`ItemUncompatible`, `ItemTooRich`).

use super::shop::ShopView;
use super::{Rect, Sprite, Ui};
use crate::drive::Drive;
use crate::game::Game;
use crate::repository::{Bounds, Item, Repository};
use crate::world::GROUND;
use std::path::PathBuf;

/// Сдвиг мыши, после которого нажатый предмет едет за курсором (`DragDropItemsWnd::OnMouseMove`).
const DRAG_START: f32 = 10.0;

/// Состояние клеток под предметом (`SlotState`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Bunch {
    Selected,
    Suitable,
    Unsuitable,
    OwnPlace,
}

/// Сетка склада на экране.
struct Grid {
    /// Окно сетки (бывшая заготовка) и место заготовки в родителе (`m_maxBounds`).
    wnd: usize,
    max: Rect,
    /// Склад кузова (с клетками поля) или обычный.
    izvrat: bool,
    /// Отступы клиента (`clientEdges`), ширина полосы прокрутки (`Scroll1`) — у «земли».
    edges: [f32; 4],
    scrollbar: f32,
    /// Полоса прокрутки (`m_scrollVWnd`, панель `scrollPaneName`) — у «земли» и прилавка; рисуется и выключенной.
    pane: Option<super::menu::ScrollPane>,
    bar: super::scroll::ScrollBar,
    cell: f32,
    scroll: f32,
    /// Снимок склада: поле, клетки сетки наибольшего размера, предметы с иконками.
    size: (i32, i32),
    max_grid: (i32, i32),
    offset: (i32, i32),
    cells: Vec<i32>,
    items: Vec<(Item, Option<PathBuf>)>,
    bunch: Option<(Bounds, Bunch)>,
    /// Рамка поля кузова: номер текстуры рамки (0–3 полосы, 4–7 углы) и место в окне сетки.
    frame: Vec<(usize, Rect)>,
    /// Значки предметов прилавка по номеру объекта: не подходит машине, не по карману
    /// (`m_gsStyle` 0x10 и 0x20).
    badges: std::collections::HashMap<i32, (bool, bool)>,
}

impl Grid {
    fn new(ui: &mut Ui, game: &Game, pattern: usize, izvrat: bool) -> Grid {
        let w = &ui.wnds[pattern];
        let edges = w.client_edges;
        let max = w.bounds;
        // `CreateScrollWnd`: ширина полосы — ширина её панели (`m_scrollPaneName`, по умолчанию `Scroll1`).
        let pane = (!izvrat).then(|| super::menu::ScrollPane::load(game, w.attr("scrollPaneName").map_or("Scroll1", |n| n.trim()))).flatten();
        // `CreateFromPattern`: окно класса вместо заготовки, стиль 512, первым ребёнком.
        let wnd = ui.from_pattern(pattern, "RepositoryWnd");
        ui.wnds[wnd].style = super::WS_IS_VISIBLE;
        if let Some(p) = ui.wnds[wnd].parent {
            ui.move_first(p, wnd);
        }
        Grid { wnd, max, izvrat, edges, scrollbar: pane.as_ref().map_or(0.0, |p| p.width()), pane, bar: Default::default(), cell: crate::ui::layout::get().cell, scroll: 0.0, size: (1, 1), max_grid: (1, 1), offset: (0, 0), cells: Vec::new(), items: Vec::new(), bunch: None, frame: Vec::new(), badges: Default::default() }
    }

    /// Снимок склада и раскладка окна под него (`SetRepository`, `AdjustWndToCells`): новое место
    /// окна сетки.
    fn set(&mut self, game: &Ui, repo: Option<&Repository>, protos: &dyn Fn(i32) -> String) -> Rect {
        let Some(repo) = repo else {
            self.items.clear();
            self.cells.clear();
            self.size = (0, 0);
            return Rect::new(self.max.x, self.max.y, 0.0, 0.0);
        };
        let changed = self.size != repo.size || self.cells.as_slice() != repo.cells().unwrap_or(&[]);
        self.size = repo.size;
        self.max_grid = repo.max_size();
        self.offset = repo.offset();
        self.cells = repo.cells().map(<[i32]>::to_vec).unwrap_or_default();
        self.items = repo.items.iter().map(|it| (*it, game.icon(&protos(it.obj)))).collect();
        // `AdjustWndToCells`: поле посередине заготовки; не влезло по ширине — клетки ужимаются
        // под ширину окна (`AdjustCellsToWnd`).
        let scroll_edge = if self.scrollbar > 0.0 { self.edges[2] } else { 0.0 };
        let want_w = self.size.0 as f32 * crate::ui::layout::get().cell + self.edges[0] * 2.0 + scroll_edge + self.scrollbar;
        let mut b = Rect::new(0.0, 0.0, 0.0, 0.0);
        self.cell = crate::ui::layout::get().cell;
        if self.max.w <= want_w {
            (b.x, b.w) = (self.max.x, self.max.w);
            self.cell = (self.max.w - self.edges[0] * 2.0 - (self.scrollbar + scroll_edge)) / self.size.0.max(1) as f32;
        } else {
            (b.x, b.w) = ((self.max.w - want_w) * 0.5 + self.max.x, want_w);
        }
        let want_h = self.size.1 as f32 * self.cell + self.edges[1] + self.edges[3];
        if self.max.h < want_h {
            (b.y, b.h) = (self.max.y, self.max.h);
        } else {
            (b.y, b.h) = ((self.max.h - want_h) * 0.5 + self.max.y, want_h);
        }
        self.set_scroll(self.scroll, b.h);
        if self.izvrat && changed {
            self.frame = self.frame_segments(game);
        }
        b
    }

    /// Сдвиг в пределах прокрутки и полоса под него (`UpdateScrollWnd`: включена, если есть куда прокручивать).
    fn set_scroll(&mut self, scroll: f32, height: f32) {
        let max = self.max_scroll(height);
        self.scroll = crate::cpp::clamp(scroll, 0.0, max);
        let client = height - self.edges[1] - self.edges[3];
        self.bar.set_content(client, client + max);
        self.bar.set_pos(self.scroll);
    }

    /// Полоса на экране (`UpdateScrollWnd`: справа в клиенте, его высотой).
    fn bar_rect(&self, ui: &Ui) -> Option<Rect> {
        let w = self.pane.as_ref()?.width();
        let r = ui.screen_rect(self.wnd);
        Some(Rect::new(r.x + r.w - w - self.edges[0], r.y + self.edges[1], w, r.h - self.edges[1] - self.edges[3]))
    }

    /// Нажатие в полосе. `true` — забрано.
    fn scroll_press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        let (Some(bar), Some(p)) = (self.bar_rect(ui), self.pane.as_ref()) else { return false };
        if !self.bar.press(p, &bar, x, y) {
            return false;
        }
        self.scroll = self.bar.pos();
        true
    }

    fn scroll_motion(&mut self, ui: &Ui, y: f32) {
        let (Some(bar), Some(p)) = (self.bar_rect(ui), self.pane.as_ref()) else { return };
        if self.bar.motion(p, &bar, y) {
            self.scroll = self.bar.pos();
        }
    }

    /// Наибольшая прокрутка (`UpdateScrollWnd`): всё содержимое, а если оно больше трёх окон —
    /// два окна.
    fn max_scroll(&self, height: f32) -> f32 {
        if self.scrollbar == 0.0 {
            return 0.0;
        }
        let client = height - self.edges[1] - self.edges[3];
        let content = self.size.1 as f32 * self.cell;
        let extent = if content - client <= client * 2.0 { content } else { client * 3.0 };
        (extent - client).max(0.0)
    }

    /// Клетки склада в окне сетки (`GeomToWndBounds`).
    fn to_wnd(&self, b: Bounds) -> Rect {
        Rect::new(self.edges[0] + b.x0 as f32 * self.cell, self.edges[1] + b.y0 as f32 * self.cell - self.scroll, b.w as f32 * self.cell, b.h as f32 * self.cell)
    }

    /// Клетка под точкой окна сетки (`WndToGeomPt`).
    fn to_cell(&self, x: f32, y: f32) -> (i32, i32) {
        (((x - self.edges[0]) / self.cell).floor() as i32, ((y - self.edges[1] + self.scroll) / self.cell).floor() as i32)
    }

    /// Клетка поля — не «вне поля» (у обычного склада — любая в его пределах).
    fn cell_open(&self, x: i32, y: i32) -> bool {
        if !self.izvrat {
            return x >= 0 && y >= 0 && x < self.size.0 && y < self.size.1;
        }
        let (mx, my) = (x + self.offset.0, y + self.offset.1);
        mx >= 0 && my >= 0 && mx < self.max_grid.0 && my < self.max_grid.1 && self.cells[(mx + my * self.max_grid.0) as usize] != -2
    }

    /// Предмет под клеткой (`GetSlotByPlace`).
    fn item_at(&self, cell: (i32, i32)) -> Option<Item> {
        self.items.iter().map(|(it, _)| *it).find(|it| cell.0 >= it.origin.0 && cell.0 < it.origin.0 + it.size.0 && cell.1 >= it.origin.1 && cell.1 < it.origin.1 + it.size.1)
    }

    /// Рамка поля кузова по контуру (`FindPerimeter`, `CalculateSegmentsBounds`).
    fn frame_segments(&self, ui: &Ui) -> Vec<(usize, Rect)> {
        let Some(frame) = ui.panes.get("PaneInventory").and_then(|p| p.frame[0]).map(|f| &ui.frames[f]) else { return Vec::new() };
        let (fw, used, corner) = (frame.bar_width, frame.bar_used, frame.corner);
        let (mx, my) = self.max_grid;
        let dirs = [(-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0)];
        let mut out: Vec<(usize, Rect)> = Vec::new();
        for id in 0..self.cells.len() as i32 {
            if self.cells[id as usize] == -2 {
                continue;
            }
            let (cx, cy) = (id % mx, id / mx);
            let mut side = 0u32;
            for (d, (dx, dy)) in dirs.iter().enumerate() {
                let (nx, ny) = (cx + dx, cy + dy);
                if nx < 0 || nx >= mx || ny < 0 || ny >= my || self.cells[(nx + ny * mx) as usize] == -2 {
                    side |= 1 << d;
                }
            }
            if side == 0 {
                continue;
            }
            let c = self.to_wnd(Bounds::new(cx - self.offset.0, cy - self.offset.1, 1, 1));
            let (right, bottom) = (c.x + c.w, c.y + c.h);
            let r = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::new(x0, y0, x1 - x0, y1 - y0);
            match side {
                7 => out.push((1, r(c.x, c.y - used, right, c.y - used + fw))),
                0x1C => out.push((2, r(right + used - fw, c.y, right + used, bottom))),
                0x70 => out.push((3, r(c.x, bottom + used - fw, right, bottom + used))),
                0xC1 => out.push((0, r(c.x - used, c.y, c.x - used + fw, bottom))),
                0x10 => {
                    out.push((4, r(right, bottom, right + corner, bottom + corner)));
                    out.push((3, r(right + corner, bottom, right + c.w, bottom + fw)));
                    out.push((2, r(right, bottom + corner, right + fw, bottom + c.h)));
                }
                0x40 => {
                    let x0 = c.x - corner;
                    out.push((5, r(x0, bottom, c.x, bottom + corner)));
                    out.push((3, r(c.x - c.w, bottom, x0, bottom + fw)));
                    // В оригинале эта полоса удлинена на ширину клетки, а не высоту — клетки
                    // квадратные, разницы нет.
                    out.push((0, r(c.x - used, bottom + corner, c.x - used + fw, bottom + c.w)));
                }
                1 => {
                    let (x0, y0) = (c.x - corner, c.y - corner);
                    out.push((7, r(x0, y0, c.x, c.y)));
                    out.push((0, r(c.x - fw, c.y - c.h, c.x, y0)));
                    out.push((1, r(c.x - c.w, c.y - fw, x0, c.y)));
                }
                4 => {
                    let y0 = c.y - corner;
                    out.push((6, r(right, y0, right + corner, c.y)));
                    out.push((1, r(right + corner, c.y - fw, c.x + c.w * 2.0, c.y)));
                    out.push((2, r(right, c.y - c.h, right + fw, y0)));
                }
                s if s & 0x83 == 0x83 => {
                    let (x0, y0) = (c.x - used, c.y - used);
                    out.push((4, r(x0, y0, x0 + corner, y0 + corner)));
                    out.push((0, r(x0, y0 + corner, x0 + fw, y0 + corner + c.h)));
                    out.push((1, r(x0 + corner, y0, x0 + corner + c.w, y0 + fw)));
                }
                s if s & 0x0E == 0x0E => {
                    let (x0, y0) = (right + used - corner, c.y - used);
                    out.push((5, r(x0, y0, x0 + corner, y0 + corner)));
                    out.push((1, r(c.x, y0, x0, y0 + fw)));
                    out.push((2, r(right + used - fw, y0 + corner, right + used, bottom)));
                }
                s if s & 0x38 == 0x38 => {
                    let (x0, y0) = (right + used - corner, bottom + used - corner);
                    out.push((7, r(x0, y0, x0 + corner, y0 + corner)));
                    out.push((2, r(right + used - fw, c.y, right + used, y0)));
                    out.push((3, r(c.x, bottom + used - fw, x0, bottom + used)));
                }
                s if s & 0xE0 == 0xE0 => {
                    let (x0, y0) = (c.x - used, bottom + used - corner);
                    out.push((6, r(x0, y0, x0 + corner, y0 + corner)));
                    out.push((3, r(x0 + corner, bottom + used - fw, right, bottom + used)));
                    out.push((0, r(x0, c.y, x0 + fw, y0)));
                }
                _ => {}
            }
        }
        // Полосы сначала, углы — поверх (`std::partition`).
        out.sort_by_key(|(t, _)| *t >= 4);
        out
    }
}

/// Вкладки панели (`MotherPanel::Tab`) в порядке оригинала; кнопка `tabBtn_<имя>`.
const TABS: [&str; 7] = ["Questlog", "Map", "Journal", "Inventory", "Characteristic", "Bar", "AdditionalBuilding"];

/// Кнопка вкладки (`MotherPanelTabButton`): окно и картинки для пути и для города (выбранная и
/// нет: иконка `TabBtn_<вкладка>_<InField|InTown>`, номер 0 и 1). Вкладки журнала, карты и заданий
/// есть только в пути, бара и второго здания — только в городе (`HasMode`).
struct TabButton {
    wnd: usize,
    tab: &'static str,
    field: Option<[Option<PathBuf>; 2]>,
    town: Option<[Option<PathBuf>; 2]>,
}

/// Предмет в руке (`DragSlot`): откуда (склад или гнездо машины `from`), сам предмет и иконка;
/// едет ли уже за курсором.
/// Сеть (`netshop`): покупка гостя, ждущая замка от хоста.
#[derive(Clone)]
enum PendingBuy {
    /// Кабина, кузов или машина мастерской — открыть сделку.
    Garage(i32),
    /// Предмет прилавка орудий — в машину (на клетку или на первое свободное место).
    Counter(i32, i32, Option<(i32, i32)>),
    /// Предмет прилавка орудий — прямо в гнездо машины (№217): предмет, машина, гнездо.
    Slot(i32, i32, String),
    /// Штука товара магазина.
    Ware(String),
}

#[derive(Clone)]
struct Held {
    from: i32,
    slot: Option<String>,
    item: Item,
    icon: Option<PathBuf>,
    started: bool,
    /// Где нажали — для порога сдвига.
    press: (f32, f32),
}

/// Окно из `ws` (или его потомок) — верхнее под мышью (`GetWndForMousePoint`): нажатие получает только оно.
fn on_top(ui: &Ui, x: f32, y: f32, ws: &[Option<usize>]) -> bool {
    ui.window_under(x, y).is_some_and(|t| ws.iter().flatten().any(|&w| ui.is_under(t, w)))
}

/// Места панелей `MotherPanel` (`ChildPanelId`), по порядку оригинала.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Slot {
    Left,
    Right,
    Video,
    TradeRight,
    TradeLeft,
    TradeCommon,
    Town,
    Palm,
    Conversation,
}

/// Что мигает (`RepositoryWnd::TwinkleInfo` — предмет склада, `WareList::TwinkleInfo` — строка товара).
#[derive(Clone, PartialEq, Debug)]
enum TwinkleOf {
    Item(i32),
    Ware(String),
}

/// Мигание пришедшего предмета (`SetItemToTwinkle`): время с первого кадра, где цель на экране (`m_startTime`).
struct Twinkle {
    of: TwinkleOf,
    ms: Option<f32>,
    hidden: bool,
}

/// `AuxInfo::m_twinklePeriod`, `m_numTwinkles`: два раза по 300 мс, первая половина периода — спрятан.
const TWINKLE_PERIOD: f32 = 300.0;
const TWINKLES: f32 = 2.0;

pub struct Inventory {
    pub open: bool,
    panel: usize,
    /// Панели на местах (`m_panels`): и уезжающие, пока не отцепились; отложенный показ (`m_suspendedShow`): что
    /// показать и какие прежние панели оставить.
    panels: std::collections::BTreeMap<Slot, usize>,
    suspended_show: Option<(Vec<(Slot, usize)>, Vec<Slot>)>,
    basket: Option<Grid>,
    ground: Option<Grid>,
    pick_all: Option<usize>,
    exit: Option<usize>,
    /// Надпись с деньгами игрока (`PlayerMoneyWnd::wndValue`).
    money: Option<usize>,
    /// Машина игрока (номер объекта) на время открытого окна.
    vehicle: Option<i32>,
    held: Option<Held>,
    twinkles: Vec<Twinkle>,
    mouse: (f32, f32),
    pressed: Option<usize>,
    /// Иконки клеток (`Cell`, `CellSelected`, `CellSuitable`, `CellUnsuitable`) и красный фон
    /// чужих предметов при переносе (`BgUnsuitable`).
    cell_tex: [Option<PathBuf>; 5],
    /// Картинки кнопок: обычная, нажатая, под мышью, выключенная.
    buttons: std::collections::HashMap<usize, [Option<PathBuf>; 4]>,
    /// Текст для окна сообщения (`RunMsgBoxDlg`), которое окну нужно показать.
    pub message: Option<String>,
    /// Окна вкладки снаряжения (`InventoryWnd`, `GroundWnd`) и площади города (`TownDlg`: название и
    /// герб группировки).
    inv_wnd: Option<usize>,
    ground_wnd: Option<usize>,
    town_dlg: Option<usize>,
    town_name: Option<usize>,
    clan: Option<usize>,
    tabs: Vec<TabButton>,
    /// Город, в котором игрок (номер в `Drive::towns`), и открытая вкладка (`None` — площадь города).
    pub town: Option<usize>,
    cur_tab: Option<&'static str>,
    /// Вкладка, открытая перед тем, как панель ушла (`m_lastTabId`): её открывает меню-книга (`IM_UI_MENUBOOK`).
    last_tab: Option<&'static str>,
    /// Игрок уезжает из города (`MotherPanel::LeaveTown`) — это сделает `Drive::leave_town`;
    /// `true` — сразу в конец пути выезда, без катсцены.
    pub leave_town: Option<bool>,
    /// Шум здания (`TownMusicManager`): играющий (`Some(false)` — магазин, `Some(true)` — мастерская) и смены для
    /// окна (`LaunchAmbientShop`, `LaunchAmbientWorkshop`, `StopAmbient`).
    ambient: Option<bool>,
    pub ambient_changes: Vec<Option<bool>>,
    /// Магазин (`ShopWnd`), его здание в городе, нажатая строка товара и кнопка режима.
    shop: Option<ShopView>,
    shop_building: Option<i32>,
    row_pressed: Option<usize>,
    mode_pressed: bool,
    /// Сетка прилавка орудий, сам прилавок (объект-склад) и значки предметов на нём.
    counter: Option<Grid>,
    counter_owner: Option<i32>,
    /// Предметы, уже отданные энциклопедии (`report_met`).
    met_seen: std::collections::HashSet<i32>,
    /// Сеть: предметы «земли» из ящиков, от которых машина отъехала с открытым окном, — в красной рамке, не берутся.
    far: std::collections::HashSet<i32>,
    badge_tex: [Option<PathBuf>; 2],
    /// Мастерская города (для цен частей машины в окне сведений).
    workshop_building: Option<i32>,
    /// Окно сведений (`ItemInfoWnd`): предмет под курсором, его строки, высота курсора.
    hover: Option<i32>,
    /// Панель модели предмета (`VideoWnd`, `IW_WND_VIDEO`): окно, его `ContextModelWnd` и что в нём показано
    /// (`o<номер>` — предмет склада, `p<прототип>` — строка магазина).
    video: Option<(usize, super::model::ModelWnd)>,
    video_shown: Option<String>,
    info: Vec<super::iteminfo::Row>,
    cursor_h: f32,
    /// Окна кабины и кузова (`CabinWnd`, `BasketWnd`) и гнёзда частей на них (`VehiclePartWnd`).
    cabin_wnd: Option<usize>,
    basket_wnd: Option<usize>,
    slots: super::slots::Slots,
    /// Кузов и кабина игрока на экране (снаряжение, магазин, сделка).
    bags_shown: bool,
    /// Мастерская (`GarageWnd`, характеристики, сделка) и идущая сделка.
    garage: Option<super::garage::GarageView>,
    /// Окно машины игрока справа (`IW_WND_CHARACTERISTICS_RIGHT`, `OnCharacteristics`).
    chars: Option<super::vehicle::VehicleView>,
    trade: Option<crate::garage::Trade>,
    /// Сеть (`netshop`): предмет сделки — его держит этот игрок, пока сделка открыта; гость ждёт замка от хоста
    /// (покупка, ключ, когда просил).
    trade_key: Option<crate::netshop::Key>,
    pending_buy: Option<(PendingBuy, crate::netshop::Key, std::time::Instant)>,
    /// Машина мастерской в сделке (`IW_WND_WORKSHOP_INVENTORY`): окно, кабина, кузов и его сетка.
    ws_inv: Option<usize>,
    ws_cabin: Option<usize>,
    ws_basket_wnd: Option<usize>,
    ws_basket: Option<Grid>,
    /// Вопрос «Да/Нет», который окну нужно задать (перед покупкой с оставленными предметами).
    pub question: Option<String>,
    pub answered: Option<bool>,
    /// Бар (`BarDlg`), окно разговора (`TalkWithNpcDlg`), реплики игры и идущий разговор; бар
    /// города с барменом и без него (`GetBarWithBarmanForTown`, `GetBarWithoutBarmanForTown`);
    /// полоса-украшение панели над баром (`wndDecorBar`, `AdjustDecor`).
    /// Окна бара (`BarDlg`, gui 2) и второго здания (gui 3): у оригинала это два окна — при смене вкладки одно уезжает со
    /// своим списком людей, другое въезжает со своим. Одно общее окно меняло список прямо в уезжающем окне.
    bars: [Option<super::bar::BarView>; 2],
    talk: Option<super::bar::TalkView>,
    replies: crate::dialogs::Replies,
    conversation: Option<crate::dialogs::Conversation>,
    talking: bool,
    /// Разговор в пути (`SHOWTYPE_IN_FIELD`): панель открыта ради него и закроется с ним.
    field_talk: bool,
    bar_building: Option<i32>,
    other_bar: Option<i32>,
    /// В городе одно здание (`MotherPanel::GetOnlyBuilding`: заправка): въезд — сразу в него, `Esc` — выезд.
    only_building: bool,
    decor_bar: Option<usize>,
    /// Журнал заданий (`TakSebeQuestLogWnd`) и журнал игрока (`JournalWnd`).
    questlog: Option<super::journal::QuestLogView>,
    journal: Option<super::journal::JournalView>,
    /// Вкладка карты (`OnMap`): локальная или глобальная карта (`m_bCurMapLocal`, сначала локальная).
    local_map: Option<super::map::LocalMapView>,
    global_map: Option<super::map::GlobalMapView>,
    map_local: bool,
}

/// Размер значка на предмете прилавка (`GeomSlot::AuxInfo::m_icoSz`).
const BADGE: f32 = 15.0;

/// `InventoryWnd::AddCBWindows`: кабина и кузов в окне снаряжения — у левого края и без своих анимаций (в XML кабина
/// въезжает сверху, кузов снизу), панель въезжает и уезжает одним окном.
fn cb_without_animations(ui: &mut Ui, w: usize) {
    let wnd = &mut ui.wnds[w];
    wnd.bounds.x = 0.0;
    wnd.show_anim = None;
    wnd.hide_anim = None;
}

impl Inventory {
    /// Собрать окна (`MotherPanel` и её дети) — спрятанными.
    pub fn new(game: &Game, ui: &mut Ui) -> Option<Inventory> {
        let root = ui.root;
        let panel = ui.load(game, &crate::ui::layout::dialog(game, "motherpanel.xml"), root)?;
        let inventory = ui.load(game, &crate::ui::layout::dialog(game, "inventorywnd.xml"), panel);
        let cabin = inventory.and_then(|i| ui.load(game, &crate::ui::layout::dialog(game, "cabinwnd.xml"), i));
        let basket = inventory.and_then(|i| ui.load(game, &crate::ui::layout::dialog(game, "basketwnd.xml"), i));
        let ground = ui.load(game, &crate::ui::layout::dialog(game, "groundwnd.xml"), panel);
        // `VideoWnd::GameDataSetup`: `wndModel` — образец `ContextModelWnd`.
        let video = ui.load(game, &crate::ui::layout::dialog(game, "videownd.xml"), panel).and_then(|v| {
            let p = ui.find(v, "wndModel")?;
            let m = ui.from_pattern(p, "ContextModelWnd");
            ui.move_first(v, m);
            ui.detach(v);
            Some((v, super::model::ModelWnd::context(m)))
        });
        // Картинка-заглушка и тёмный фон кабины и кузова (`wndDisabledBg`, `wndHidePictureBg`)
        // нужны, когда кабины или кузова нет; у нас они всегда есть.
        for w in [cabin, basket].into_iter().flatten() {
            for name in ["wndDisabledBg", "wndHidePictureBg"] {
                if let Some(x) = ui.find(w, name) {
                    ui.detach(x);
                }
            }
            cb_without_animations(ui, w);
        }
        // Гнёзда гаджетов (`CabinWnd::CreateGadgetWnd`): заготовки — гнёздам, их ставит раскладка.
        let mut slots = super::slots::Slots::new(ui);
        if let Some(c) = cabin {
            slots.register_gadgets(ui, c);
        }
        // Картинка «земли» (`UpdateGroundPicture`): иконка `InventoryGround`.
        if let Some(p) = ground.and_then(|g| ui.find(g, "wndGroundPicture")) {
            ui.wnds[p].image = ui.icon("InventoryGround");
        }
        let basket_grid = basket.and_then(|b| ui.find(b, "wndInventory")).map(|p| Grid::new(ui, game, p, true));
        let ground_grid = ground.and_then(|g| ui.find(g, "wndRepository")).map(|p| Grid::new(ui, game, p, false));
        let pick_all = ground.and_then(|g| ui.find(g, "btnPickUpAll"));
        let exit = ui.find(panel, "btnExit");
        // Площадь города (`TownDlg`): картинка города, название и герб.
        let town_dlg = ui.load(game, &crate::ui::layout::dialog(game, "towndlg.xml"), panel);
        let town_name = town_dlg.and_then(|t| ui.find(t, "lblTownName"));
        let clan = town_dlg.and_then(|t| ui.find(t, "wndClanPicture"));
        // Кнопки вкладок (`MotherPanelTabButton::InitInfo`): картинки вместо рамки.
        let mode_icons = |ui: &Ui, tab: &str, mode: &str| -> [Option<PathBuf>; 2] { [ui.icon_at(&format!("TabBtn_{tab}_{mode}"), 0), ui.icon_at(&format!("TabBtn_{tab}_{mode}"), 1)] };
        let mut tabs = Vec::new();
        for tab in TABS {
            let Some(w) = ui.find(panel, &format!("tabBtn_{tab}")) else { continue };
            ui.wnds[w].style |= super::WS_NOFRAME;
            let field = (!matches!(tab, "Bar" | "AdditionalBuilding")).then(|| mode_icons(ui, tab, "InField"));
            let town = (!matches!(tab, "Questlog" | "Map" | "Journal")).then(|| mode_icons(ui, tab, "InTown"));
            // `UpdateTooltip` в пути: строка `TabBtn_<вкладка>`.
            ui.wnds[w].tip = ui.string(&format!("TabBtn_{tab}"));
            tabs.push(TabButton { wnd: w, tab, field, town });
        }
        // Деньги игрока (`PlayerMoneyWnd`) — отдельное окно, панель берёт его к себе.
        let money = ui.load(game, &crate::ui::layout::dialog(game, "playermoneywnd.xml"), panel).and_then(|m| ui.find(m, "wndValue"));
        // `AdjustChildOrder`: рамки панели и кнопки — поверх вкладок.
        for name in ["wndTopPanel", "wndPlayerMoney", "btnExit", "wndDecor", "wndDecorBar"] {
            if let Some(w) = ui.find(panel, name).filter(|&w| ui.wnds[w].parent == Some(panel)) {
                ui.move_first(panel, w);
            }
        }
        for w in ui.wnds[panel].children.clone() {
            if ui.wnds[w].name.starts_with("tabBtn_") {
                ui.move_first(panel, w);
            }
        }
        // Фон-подложка (`wndDecorBg`) и полоса (`wndDecorBar`) — для бара и других зданий.
        let decor_bar = ui.find(panel, "wndDecorBar");
        for name in ["wndDecorBg", "wndDecorBar"] {
            if let Some(w) = ui.find(panel, name) {
                ui.detach(w);
            }
        }
        // Вкладки бара и второго здания — только в городе (`UpdateTabButtonsOnLeaveTown`).
        for t in tabs.iter().filter(|t| t.field.is_none()) {
            ui.detach(t.wnd);
        }
        if let Some(t) = town_dlg {
            ui.detach(t);
        }
        // Машина мастерской в сделке: такое же окно с кабиной и кузовом справа.
        let ws_inv = ui.load(game, &crate::ui::layout::dialog(game, "inventorywnd_workshop.xml"), panel);
        let ws_cabin = ws_inv.and_then(|i| ui.load(game, &crate::ui::layout::dialog(game, "cabinwnd.xml"), i));
        let ws_basket_wnd = ws_inv.and_then(|i| ui.load(game, &crate::ui::layout::dialog(game, "basketwnd.xml"), i));
        for w in [ws_cabin, ws_basket_wnd].into_iter().flatten() {
            for name in ["wndDisabledBg", "wndHidePictureBg"] {
                if let Some(x) = ui.find(w, name) {
                    ui.detach(x);
                }
            }
            cb_without_animations(ui, w);
        }
        if let Some(c) = ws_cabin {
            slots.register_gadgets(ui, c);
        }
        let ws_basket = ws_basket_wnd.and_then(|b| ui.find(b, "wndInventory")).map(|p| Grid::new(ui, game, p, true));
        if let Some(w) = ws_inv {
            ui.detach(w);
        }
        let garage = super::garage::GarageView::new(game, ui, panel);
        let chars = super::vehicle::VehicleView::new(game, ui, panel, "characteristicwnd_right.xml", true);
        let mut shop = ShopView::new(game, ui, panel);
        // Сетка прилавка орудий из заготовки вкладки; на экран её ставит выбор вкладки.
        let counter = shop.as_mut().and_then(|s| {
            let g = Grid::new(ui, game, s.gun_pattern?, false);
            ui.detach(g.wnd);
            s.gun_wnd = Some(g.wnd);
            Some(g)
        });
        let badge_tex = [ui.icon("ItemUncompatible"), ui.icon("ItemTooRich")];
        let bars = [super::bar::BarView::new(game, ui, panel), super::bar::BarView::new(game, ui, panel)];
        let talk = super::bar::TalkView::new(game, ui, panel);
        let replies = crate::dialogs::Replies::load(game);
        println!("реплики: {}", replies.len());
        let questlog = super::journal::QuestLogView::new(game, ui, panel);
        let journal = super::journal::JournalView::new(game, ui, panel);
        let local_map = super::map::LocalMapView::new(game, ui, panel);
        let global_map = super::map::GlobalMapView::new(game, ui, panel);
        ui.detach(panel);
        let cell_tex = ["Cell", "CellSelected", "CellSuitable", "CellUnsuitable", "BgUnsuitable"].map(|n| ui.icon(n));
        let mut buttons = std::collections::HashMap::new();
        for b in [pick_all, exit].into_iter().flatten() {
            ui.wnds[b].style |= super::WS_NOFRAME;
            let w = &ui.wnds[b];
            let tex = |k: &str| w.attr(k).and_then(|p| super::game_path(game, p)).or_else(|| if k == "btnImage" { w.image.clone() } else { None });
            buttons.insert(b, ["btnImage", "btnImageDown", "btnImageIn", "btnImageDisabled"].map(tex));
        }
        let inv = Inventory { open: false, panel, panels: Default::default(), suspended_show: None, basket: basket_grid, ground: ground_grid, pick_all, exit, money, vehicle: None, held: None, twinkles: Vec::new(), mouse: (0.0, 0.0), pressed: None, cell_tex, buttons, message: None, inv_wnd: inventory, ground_wnd: ground, town_dlg, town_name, clan, tabs, town: None, cur_tab: Some("Inventory"), last_tab: None, leave_town: None, ambient: None, ambient_changes: Vec::new(), shop, shop_building: None, row_pressed: None, mode_pressed: false, counter, counter_owner: None, met_seen: Default::default(), far: Default::default(), badge_tex, workshop_building: None, hover: None, video, video_shown: None, info: Vec::new(), cursor_h: super::iteminfo::cursor_height(game), cabin_wnd: cabin, basket_wnd: basket, slots, bags_shown: false, garage, chars, trade: None, trade_key: None, pending_buy: None, ws_inv, ws_cabin, ws_basket_wnd, ws_basket, question: None, answered: None, bars, talk, replies, conversation: None, talking: false, field_talk: false, bar_building: None, other_bar: None, only_building: false, decor_bar, questlog, journal, local_map, global_map, map_local: true };
        // Панели встают по местам только через `ShowPanels`: из заготовки все уходят.
        for w in inv.panel_windows() {
            ui.detach(w);
        }
        Some(inv)
    }

    /// Открыть (`OnInventory`): «земля» собирается из ящиков в шаре подбора.
    pub fn show(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        if self.open {
            return;
        }
        let Some(script) = drive.script.as_ref() else { return };
        self.vehicle = drive.player_entity();
        let chests = drive.chests_in_reach(game);
        script.shared.borrow_mut().world.open_ground(&chests);
        self.attach_panel(ui);
        self.set_view(ui, drive.script.as_ref(), Some("Inventory"));
        self.open = true;
        self.held = None;
        if let Some(g) = self.ground.as_mut() {
            g.scroll = 0.0;
        }
        self.refresh(ui, drive, game);
    }

    /// Закрыть: «земля» разбирается по ящикам (`GroundWnd::OnAfterRemoveFromWndStation`).
    pub fn hide(&mut self, ui: &mut Ui, drive: &Drive) {
        if !self.open {
            return;
        }
        self.cancel_trade(ui, drive.script.as_ref());
        self.held = None;
        self.stop_twinkles(ui);
        if let Some(g) = self.garage.as_mut() {
            g.close_skins(ui);
        }
        if self.cur_tab == Some("Inventory") && self.town.is_none() {
            if let (Some(script), Some(v)) = (drive.script.as_ref(), self.vehicle) {
                script.shared.borrow_mut().world.close_ground(v);
            }
        }
        self.hide_video(ui);
        if ui.hide_animated(self.panel) {
            self.clear_panels(ui);
        }
        self.open = false;
        self.last_tab = self.cur_tab;
        self.stop_ambient();
    }

    /// Закрытие интерфейса: предмет под курсором уезжает вместе с панелями, и оригинал гасит модель уходом курсора
    /// (`ItemWnd` → `VideoWnd::HideModel`) в первых кадрах анимации. У нас `update_video` при закрытии не идёт — без
    /// этого модель держалась до отцепления панели: на 4:3 (`VideoWnd` без своей анимации) стояла на месте (№214).
    fn hide_video(&mut self, ui: &mut Ui) {
        self.hover = None;
        self.video_shown = None;
        if let Some((_, view)) = self.video.as_mut() {
            view.clear(ui);
        }
    }

    /// `StopAmbient`: шум здания стихает.
    fn stop_ambient(&mut self) {
        if self.ambient.take().is_some() {
            self.ambient_changes.push(None);
        }
    }

    /// Панель — поверх всего (`ShowWindow(IW_DLG_MOTHER_PANEL)`).
    fn attach_panel(&self, ui: &mut Ui) {
        // `ShowWindow(IW_DLG_MOTHER_PANEL)`: панель въезжает (`AnimationOnShow`).
        let root = ui.root;
        ui.show_animated(root, self.panel, true);
    }

    /// Показать вкладку — набор панелей по местам, как экраны `MotherPanel` (`OnInventory`, `OnShop`, `OnWorkshop`,
    /// `OnCharacteristics`, `OnQuestLog`, `OnMap`, `OnJournal`, `OnBar`, `OnAdditionalBuilding`, `OnBuyVehicle`,
    /// `OnStartTrade`, `OnTalkWithNpc`, `OnTown`); `None` — площадь города.
    fn set_view(&mut self, ui: &mut Ui, script: Option<&crate::script::Script>, tab: Option<&'static str>) {
        let in_town = self.town.is_some();
        // В пути «Инвентарь» — кузов и «земля»; в городе — магазин (площадь остаётся панелью `PANEL_TOWN`).
        let field = tab == Some("Inventory") && !in_town;
        let shop = tab == Some("Inventory") && in_town && self.shop_building.is_some();
        // Мастерская (`OnWorkshop`); сделка — машины игрока и мастерской и окно сделки (`OnStartTrade`).
        let workshop = tab == Some("Characteristic") && in_town && self.workshop_building.is_some();
        // `ZnayuKakProdatWnd::OnAfterRemoveFromWndStation`: уход с экрана сделки отменяет её.
        // Вернуть вещи до снимка нового окна; иначе они останутся в примеряемой машине (#97/#98).
        if !workshop || self.talking {
            self.cancel_trade(ui, script);
        }
        let trade = workshop && self.trade.is_some();
        // Характеристики (`OnCharacteristics`): вкладка без мастерской или «Инвентарь» в городе без магазина.
        let chars = (tab == Some("Characteristic") && !workshop) || (tab == Some("Inventory") && in_town && self.shop_building.is_none());
        let bar = in_town && match tab {
            Some("Bar") => self.bar_building.is_some(),
            Some("AdditionalBuilding") => self.other_bar.is_some(),
            _ => false,
        };
        self.bags_shown = field || shop || trade || chars;
        let showroom = workshop && !trade && self.garage.as_ref().is_some_and(|g| g.showroom_open);
        if let Some(g) = self.garage.as_mut() {
            // Мастерская снова открывается с `GarageWnd` (`OnWorkshop`), а не с окна машин.
            if !workshop {
                g.showroom_open = false;
                // Окно скинов уходит с мастерской (`SkinsWnd::OnAfterRemoveFromWndStation`): некупленный скин — прежний.
                g.close_skins(ui);
            }
            if !workshop || showroom {
                g.close_list(ui);
            }
        }
        let (me, town_dlg) = (self.panel, self.town_dlg);
        let present = move |ui: &Ui, w: Option<usize>| w.is_some_and(|w| ui.wnds[w].parent == Some(me));
        // Площадь — в каждом наборе города, если её ещё нет (`!IsPanelPresent(IW_DLG_TOWN)`).
        let mut panels: Vec<(Slot, usize)> = Vec::new();
        let town_first = move |panels: &mut Vec<(Slot, usize)>, ui: &Ui| {
            if let Some(t) = town_dlg.filter(|_| in_town && !present(ui, town_dlg)) {
                panels.push((Slot::Town, t));
            }
        };
        let mut remain = vec![Slot::Town];
        let talk = self.talk.as_ref().map(|t| t.dlg);
        if self.talking {
            // `OnTalkWithNpc`: разговор — один, поверх площади.
            town_first(&mut panels, ui);
            panels.extend(talk.map(|t| (Slot::Conversation, t)));
        } else if trade {
            panels.extend(self.ws_inv.map(|w| (Slot::TradeRight, w)));
            panels.extend(self.inv_wnd.map(|w| (Slot::TradeLeft, w)));
            panels.extend(self.garage.as_ref().and_then(|g| g.trade.as_ref()).map(|t| (Slot::TradeCommon, t.wnd)));
            remain = vec![Slot::Town, Slot::Left, Slot::Right, Slot::Video];
        } else if showroom {
            // `OnBuyVehicle`: окно машин справа, характеристики слева остаются.
            self.remove_panel_by_slot(ui, Slot::Right);
            let (room, left) = self.garage.as_ref().map_or((None, None), |g| (g.showroom_wnd(), g.left));
            panels.extend(room.map(|w| (Slot::Right, w)));
            if !present(ui, left) {
                panels.extend(left.map(|w| (Slot::Left, w)));
            }
            remain.push(Slot::Left);
        } else if workshop {
            // `OnWorkshop`: `GarageWnd` справа; окно машин уходит; характеристики слева — на месте, если стоят.
            town_first(&mut panels, ui);
            let (wnd, left, room) = self.garage.as_ref().map_or((None, None, None), |g| (Some(g.wnd), g.left, g.showroom_wnd()));
            panels.extend(wnd.map(|w| (Slot::Right, w)));
            if present(ui, room) {
                self.remove_panel_by_slot(ui, Slot::Right);
            }
            if let Some(l) = left {
                if !present(ui, left) || ui.is_animating(l) {
                    panels.push((Slot::Left, l));
                } else {
                    remain.push(Slot::Left);
                }
            }
        } else if bar {
            // `OnBar`, `OnAdditionalBuilding`: окно бара справа.
            self.remove_panel_by_slot(ui, Slot::Right);
            town_first(&mut panels, ui);
            panels.extend(self.bars[bar_index(tab)].as_ref().map(|b| (Slot::Right, b.wnd)));
        } else {
            if tab.is_some() {
                town_first(&mut panels, ui);
            }
            let palm = match tab {
                Some("Questlog") => self.questlog.as_ref().map(|q| q.wnd),
                Some("Journal") => self.journal.as_ref().map(|j| j.wnd),
                Some("Map") if self.map_local => self.local_map.as_ref().map(|m| m.wnd),
                Some("Map") => self.global_map.as_ref().map(|m| m.wnd),
                _ => None,
            };
            if let Some(w) = palm {
                panels.push((Slot::Palm, w));
            } else if field {
                panels.extend(self.ground_wnd.map(|w| (Slot::Right, w)));
                panels.extend(self.inv_wnd.map(|w| (Slot::Left, w)));
                panels.extend(self.video.as_ref().map(|v| (Slot::Video, v.0)));
            } else if shop {
                panels.extend(self.shop.as_ref().map(|s| (Slot::Right, s.wnd)));
                panels.extend(self.inv_wnd.map(|w| (Slot::Left, w)));
                panels.extend(self.video.as_ref().map(|v| (Slot::Video, v.0)));
            } else if chars {
                panels.extend(self.inv_wnd.map(|w| (Slot::Left, w)));
                panels.extend(self.chars.as_ref().map(|c| (Slot::Right, c.wnd)));
            } else if tab.is_none() && in_town {
                // `OnTown`: только площадь.
                panels.extend(self.town_dlg.map(|t| (Slot::Town, t)));
            }
        }
        self.show_panels(ui, panels, &remain);
        self.cur_tab = tab;
        // `OnShop`, `OnWorkshop` — шум здания; другая вкладка (`SetCurTab`) и закрытая панель (`OnHidePanel`) — тишина.
        let ambient = if shop && self.open { Some(false) } else if workshop && self.open { Some(true) } else { None };
        if ambient != self.ambient {
            self.ambient = ambient;
            self.ambient_changes.push(ambient);
        }
    }

    /// Все окна, которые бывают панелями (`ChildPanel`).
    fn panel_windows(&self) -> Vec<usize> {
        let g = self.garage.as_ref();
        [
            self.town_dlg,
            self.ground_wnd,
            self.inv_wnd,
            self.video.as_ref().map(|v| v.0),
            self.shop.as_ref().map(|s| s.wnd),
            g.map(|g| g.wnd),
            g.and_then(|g| g.left),
            g.and_then(|g| g.showroom_wnd()),
            g.and_then(|g| g.trade.as_ref()).map(|t| t.wnd),
            self.ws_inv,
            self.chars.as_ref().map(|c| c.wnd),
            self.questlog.as_ref().map(|q| q.wnd),
            self.journal.as_ref().map(|j| j.wnd),
            self.local_map.as_ref().map(|m| m.wnd),
            self.global_map.as_ref().map(|m| m.wnd),
            self.bars[0].as_ref().map(|b| b.wnd),
            self.bars[1].as_ref().map(|b| b.wnd),
            self.talk.as_ref().map(|t| t.dlg),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// `MotherPanel::ShowPanels`: «ладонь», сменяющая «ладонь», — обе без анимации (`AdjustAnimationOnShowPanels`);
    /// прежние панели, кроме оставленных, уходят (`ClearPanels`); если хоть одной новой ещё нельзя встать (место занято
    /// уезжающей или мешающей панелью, `CanChildPanelBeLaunchedNow`), весь набор ждёт (`m_suspendedShow`) и
    /// показывается, когда уезжающие отцепятся (`OnEndWndAnimation`).
    fn show_panels(&mut self, ui: &mut Ui, panels: Vec<(Slot, usize)>, remain: &[Slot]) {
        if std::env::var_os("EXM_DEBUG_PANELS").is_some() {
            let name = |w: usize| ui.wnds[w].name.clone();
            println!("панели: показать {:?}, оставить {remain:?}; на местах {:?}", panels.iter().map(|&(s, w)| (s, name(w))).collect::<Vec<_>>(), self.panels.iter().map(|(s, &w)| (*s, name(w))).collect::<Vec<_>>());
        }
        if let Some(&(_, new)) = panels.iter().find(|(s, _)| *s == Slot::Palm) {
            if let Some(&old) = self.panels.get(&Slot::Palm) {
                ui.set_immediate(new, true, true);
                ui.set_immediate(old, false, true);
            }
        }
        for (slot, w) in self.panels.clone() {
            if !remain.contains(&slot) {
                self.remove_panel(ui, w);
            }
        }
        if panels.iter().any(|&(s, _)| !self.can_launch(s)) {
            self.suspended_show = Some((panels, remain.to_vec()));
            return;
        }
        self.suspended_show = None;
        for (slot, w) in panels {
            self.add_panel(ui, slot, w);
        }
        self.adjust_decor(ui);
        self.adjust_order(ui);
    }

    /// `CanChildPanelBeLaunchedNow`: место свободно; боковые и панели сделки — пока нет «ладони» и разговора;
    /// «ладонь» и разговор — пока нет боковых и панелей сделки.
    fn can_launch(&self, slot: Slot) -> bool {
        let shown = |s: Slot| self.panels.contains_key(&s);
        if shown(slot) {
            return false;
        }
        match slot {
            Slot::Left | Slot::Right | Slot::Video | Slot::TradeRight | Slot::TradeLeft | Slot::TradeCommon => !shown(Slot::Palm) && !shown(Slot::Conversation),
            Slot::Palm | Slot::Conversation => ![Slot::Left, Slot::Right, Slot::Video, Slot::TradeRight, Slot::TradeLeft, Slot::TradeCommon].into_iter().any(shown),
            Slot::Town => true,
        }
    }

    /// `AddChildPanel`: панель уже на этом месте — остаётся; иначе прежняя с места уходит, новая встаёт поверх
    /// остальных (`MoveChildToFirstPosition`) и въезжает.
    fn add_panel(&mut self, ui: &mut Ui, slot: Slot, w: usize) {
        if self.panels.get(&slot) == Some(&w) {
            return;
        }
        self.remove_panel_by_slot(ui, slot);
        self.panels.insert(slot, w);
        ui.show_animated(self.panel, w, true);
    }

    /// `MotherPanel::RemoveChild`: панель уезжает; отцепившаяся сразу уходит с места (у уезжающей — когда доедет).
    fn remove_panel(&mut self, ui: &mut Ui, w: usize) {
        if ui.hide_animated(w) {
            self.panel_removed(ui, w);
        }
    }

    fn remove_panel_by_slot(&mut self, ui: &mut Ui, slot: Slot) {
        if let Some(&w) = self.panels.get(&slot) {
            self.remove_panel(ui, w);
        }
    }

    /// Панель отцепилась: место свободно, «сразу» снято (`AdjustAnimationOnHidePanel`), полоса бара — по месту.
    fn panel_removed(&mut self, ui: &mut Ui, w: usize) {
        self.panels.retain(|_, &mut x| x != w);
        ui.set_immediate(w, true, false);
        ui.set_immediate(w, false, false);
        self.adjust_decor(ui);
    }

    /// Ход анимаций отцепил окна: панели уходят с мест (`RemoveChildForce`), снятая целиком панель снаряжения уходит со
    /// всеми панелями (`OnAfterRemoveFromWndStation` → `ClearPanels`), отложенный показ — снова (`OnEndWndAnimation`).
    pub fn on_removed(&mut self, ui: &mut Ui, removed: &[usize]) {
        for &w in removed {
            if w == self.panel {
                self.clear_panels(ui);
            } else if self.panels.values().any(|&x| x == w) {
                self.panel_removed(ui, w);
            }
        }
        if !removed.is_empty() && self.open {
            if let Some((panels, remain)) = self.suspended_show.take() {
                self.show_panels(ui, panels, &remain);
            }
        }
    }

    /// Панель снаряжения снята: все панели отцепляются сразу, отложенного показа нет.
    fn clear_panels(&mut self, ui: &mut Ui) {
        for (_, w) in std::mem::take(&mut self.panels) {
            ui.detach(w);
            ui.set_immediate(w, true, false);
            ui.set_immediate(w, false, false);
        }
        self.suspended_show = None;
        self.adjust_decor(ui);
    }

    /// `AdjustDecor`: полоса над баром — пока бар на месте.
    fn adjust_decor(&self, ui: &mut Ui) {
        let Some(d) = self.decor_bar else { return };
        let bar = self.bars.iter().flatten().any(|b| ui.wnds[b.wnd].parent == Some(self.panel));
        let here = ui.wnds[d].parent == Some(self.panel);
        if bar && !here {
            ui.wnds[d].parent = Some(self.panel);
            ui.wnds[self.panel].children.insert(0, d);
        } else if !bar && here {
            ui.detach(d);
        }
    }

    /// `AdjustChildOrder`: поверх панелей — рамка (верхняя полоса, деньги, крестик, украшения), выше — кнопки вкладок,
    /// выше всех — разговор.
    pub fn adjust_order(&self, ui: &mut Ui) {
        let panel = self.panel;
        let money = self.money.and_then(|m| std::iter::successors(Some(m), |&w| ui.wnds[w].parent).find(|&w| ui.wnds[w].parent == Some(panel)));
        let frame = [ui.find(panel, "wndTopPanel"), money, self.exit, ui.find(panel, "wndDecor"), self.decor_bar];
        for w in frame.into_iter().flatten() {
            if ui.wnds[w].parent == Some(panel) {
                ui.move_first(panel, w);
            }
        }
        for t in &self.tabs {
            if ui.wnds[t.wnd].parent == Some(panel) {
                ui.move_first(panel, t.wnd);
            }
        }
        if let Some(t) = self.talk.as_ref().map(|t| t.dlg).filter(|&t| ui.wnds[t].parent == Some(panel)) {
            ui.move_first(panel, t);
        }
    }

    /// Открыта вкладка панели.
    pub fn current_tab(&self) -> Option<&'static str> {
        self.cur_tab.filter(|_| self.open)
    }

    /// `SetCurTab` для вкладок «Задания» и «Журнал» (и «Инвентарь» в пути): панель открывается,
    /// если была закрыта; «земля» собирается, когда показывается снаряжение, и разбирается, когда
    /// оно уходит (`GroundWnd::OnAfterRemoveFromWndStation`).
    pub fn open_tab(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, tab: &'static str) {
        let Some(script) = drive.script.as_ref() else { return };
        let was_field_inv = self.open && self.town.is_none() && self.cur_tab == Some("Inventory");
        let field_inv = self.town.is_none() && tab == "Inventory";
        if !self.open {
            self.vehicle = drive.player_entity();
            self.attach_panel(ui);
            self.open = true;
            self.held = None;
        }
        if was_field_inv && !field_inv {
            if let Some(v) = self.vehicle {
                script.shared.borrow_mut().world.close_ground(v);
            }
        } else if field_inv && !was_field_inv {
            let chests = drive.chests_in_reach(game);
            script.shared.borrow_mut().world.open_ground(&chests);
            if let Some(g) = self.ground.as_mut() {
                g.scroll = 0.0;
            }
        }
        self.held = None;
        self.set_view(ui, drive.script.as_ref(), Some(tab));
        match tab {
            "Questlog" => {
                if let Some(q) = self.questlog.as_mut() {
                    q.shown(ui, drive, game);
                }
            }
            "Journal" => {
                if let Some(j) = self.journal.as_mut() {
                    j.shown(ui, drive, game);
                }
            }
            "Map" => self.map_shown(ui, drive, game),
            _ => {}
        }
        self.refresh(ui, drive, game);
    }

    /// Город, где игрок, для карты: объект города и его магазин (живые цены).
    fn town_for_map(&self, drive: &Drive) -> Option<(i32, Option<i32>)> {
        self.town.and_then(|t| drive.towns.get(t)).map(|t| (t.entity, t.shop))
    }

    /// Вкладка карты показана (`OnBeforeAddToWndStation` локальной или глобальной карты).
    fn map_shown(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let town = self.town_for_map(drive);
        if self.map_local {
            if let Some(m) = self.local_map.as_mut() {
                m.shown(ui, drive, game, town);
            }
        } else if let Some(g) = self.global_map.as_mut() {
            g.shown(ui, drive);
        }
    }

    /// Просьба окна карты: глобальная карта (`OnGlobalMap`), локальная карта карты (`OnLocalMap`: только
    /// посещённой — она есть в списке), окно сообщения.
    fn map_action(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, a: super::map::MapAction) {
        use super::map::MapAction;
        match a {
            MapAction::None => return,
            MapAction::Global => self.map_local = false,
            MapAction::Local(level) => {
                if !self.local_map.as_mut().is_some_and(|m| m.set_level(drive, &level)) {
                    return;
                }
                self.map_local = true;
            }
            MapAction::Message(t) => {
                self.message = Some(t);
                return;
            }
        }
        self.set_view(ui, drive.script.as_ref(), Some("Map"));
        self.map_shown(ui, drive, game);
        println!("карта: {}", if self.map_local { "локальная" } else { "глобальная" });
    }

    /// Правая кнопка мыши: на локальной карте — своя метка, иначе — быстрый перенос предмета.
    pub fn right_click(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        if self.current_tab() == Some("Map") && self.map_local {
            let (x, y) = self.mouse;
            if let Some(m) = self.local_map.as_mut() {
                m.right_click(ui, drive, x, y);
            }
            return;
        }
        self.quick_move(ui, drive, game);
    }

    /// Строки вкладки карты — для проверки без окна.
    pub fn map_dump(&self, ui: &Ui) -> String {
        if self.current_tab() != Some("Map") {
            return String::new();
        }
        if self.map_local {
            self.local_map.as_ref().map_or(String::new(), |m| m.dump(ui))
        } else {
            self.global_map.as_ref().map_or(String::new(), |g| g.dump())
        }
    }

    /// `MotherPanel::ToggleTab`: открытая вкладка закрывается (в городе — на площадь), другая
    /// открывается. `true` — панель закрылась.
    pub fn toggle_tab(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, tab: &'static str) -> bool {
        if self.talking {
            return false;
        }
        if !self.open {
            self.prefetch_models(drive, game);
        }
        // Бар и второе здание (`TAB_BAR`, `TAB_ADDITIONAL_BUILDING`): только в городе, где здание есть (`OnBar`,
        // `OnAdditionalBuilding`); открытое — снова площадь (`OnTown`).
        if matches!(tab, "Bar" | "AdditionalBuilding") {
            if self.town.is_none() || !self.open {
                return false;
            }
            if self.cur_tab == Some(tab) {
                self.set_view(ui, drive.script.as_ref(), None);
            } else {
                self.open_bar(ui, drive, tab);
            }
            return false;
        }
        if self.open && self.cur_tab == Some(tab) {
            if self.town.is_some() {
                self.set_view(ui, drive.script.as_ref(), None);
                return false;
            }
            self.hide(ui, drive);
            return true;
        }
        if self.town.is_some() {
            if tab == "Inventory" && self.shop_building.is_some() {
                self.open_shop(ui, drive, game);
                return false;
            }
            // В городе вкладок журнала нет, но клавиши их открывают поверх площади (`OnQuestLog`).
            self.set_view(ui, drive.script.as_ref(), Some(tab));
            if tab == "Questlog" {
                if let Some(q) = self.questlog.as_mut() {
                    q.shown(ui, drive, game);
                }
            } else if tab == "Map" {
                self.map_shown(ui, drive, game);
            } else if let Some(j) = self.journal.as_mut().filter(|_| tab == "Journal") {
                j.shown(ui, drive, game);
            }
            self.refresh(ui, drive, game);
            return false;
        }
        self.open_tab(ui, drive, game, tab);
        false
    }

    /// Строки журнала заданий и журнала — для проверки без окна.
    pub fn journal_dump(&self) -> String {
        let mut s = String::new();
        if let Some(q) = self.questlog.as_ref() {
            s += &q.dump();
        }
        if let Some(j) = self.journal.as_ref() {
            s += &j.dump();
        }
        s
    }

    /// Вкладка «Инвентарь» в городе (`SetCurTab` → `OnShop`): магазин, если он есть.
    fn open_shop(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let (Some(b), Some(t), Some(script)) = (self.shop_building, self.town.and_then(|t| drive.towns.get(t)), drive.script.as_ref()) else { return };
        self.set_view(ui, drive.script.as_ref(), Some("Inventory"));
        self.counter_owner = script.shared.borrow().world.counter(b, crate::world::Counter::GunsAndGadgets);
        if let Some(g) = self.counter.as_mut() {
            g.scroll = 0.0;
        }
        if let Some(s) = self.shop.as_mut() {
            // Режим списка — из профиля (`WareWnd::OnCurProfileChanged`).
            s.full = script.shared.borrow().help.ware_full;
            s.setup(ui, game, &script.shared.borrow().world, b, &t.name);
            super::model::prefetch(s.ware_prototypes().filter_map(|p| game.prototype_model(p)).map(str::to_string).collect::<Vec<_>>());
        }
        self.prefetch_models(drive, game);
        self.refresh(ui, drive, game);
    }

    /// На экране прилавок орудий (выбрана его вкладка).
    fn counter_shown(&self) -> bool {
        self.in_shop() && self.counter_owner.is_some() && self.shop.as_ref().is_some_and(|s| s.current() == super::shop::Tab::Guns)
    }

    /// Выбрать вкладку магазина.
    fn select_shop_tab(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, tab: super::shop::Tab) {
        if let Some(i) = self.shop.as_ref().and_then(|s| s.tab_index(tab)) {
            if let Some(s) = self.shop.as_mut() {
                s.select(ui, i);
            }
            self.refresh(ui, drive, game);
        }
    }

    /// Предметы показанных складов — в энциклопедию (`RepositoryWnd::CreateItems` → `AddInfoToEncyclopaedia`,
    /// `SM_OBJ_MET`): кузов, «земля», прилавок орудий; в мастерской — кабины, кузова и машины прилавков
    /// (`CBList`, `WorkshopVehicleWnd`). Каждый предмет — раз.
    fn report_met(&mut self, drive: &Drive) {
        let Some(script) = drive.script.as_ref() else { return };
        let fresh: Vec<i32> = {
            let sh = script.shared.borrow();
            let mut owners: Vec<i32> = Vec::new();
            if self.bags_shown {
                owners.extend(self.vehicle);
                if self.town.is_none() {
                    owners.push(GROUND);
                }
            }
            if let (Some(c), true) = (self.counter_owner, self.counter_shown()) {
                owners.push(c);
            }
            if let (Some(b), true) = (self.workshop_building, self.in_workshop()) {
                owners.extend(sh.world.counter(b, crate::world::Counter::CabinsAndBaskets));
                owners.extend(sh.world.counter(b, crate::world::Counter::Vehicles));
            }
            owners.iter().filter_map(|o| sh.world.repos.get(o)).flat_map(|r| r.items.iter().map(|it| it.obj)).filter(|o| !self.met_seen.contains(o)).collect()
        };
        if !fresh.is_empty() {
            self.met_seen.extend(fresh.iter().copied());
            script.shared.borrow_mut().world.met_objs.extend(fresh);
        }
    }

    /// Магазин открыт.
    fn in_shop(&self) -> bool {
        self.town.is_some() && self.cur_tab == Some("Inventory") && self.shop_building.is_some()
    }

    /// Въезд в город (`MotherPanel::OnEnterTown` + `OnTown`): площадь города, вкладки зданий,
    /// название и герб группировки (иконка `Belong_<группировка>`).
    pub fn show_town(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, t: usize) {
        let Some(town) = drive.towns.get(t) else { return };
        self.only_building = town.buildings == 1;
        // `OnTown`: группировка города встречена (`UM_BELONG_MET`).
        if let Some(s) = drive.script.as_ref() {
            s.shared.borrow_mut().world.met_clans.push(town.belong);
        }
        self.town = Some(t);
        self.shop_building = town.shop;
        self.workshop_building = town.workshop;
        self.bar_building = town.bar;
        self.other_bar = town.other_bar;
        self.vehicle = drive.player_entity();
        self.held = None;
        self.prefetch_models(drive, game);
        self.attach_panel(ui);
        self.set_view(ui, drive.script.as_ref(), None);
        // `UpdateTabButtonsOnEnterTown`: бар и второе здание — если они есть.
        for tab in &self.tabs {
            let show = match tab.tab {
                "Bar" => town.bar.is_some(),
                "AdditionalBuilding" => town.other_bar.is_some(),
                _ => true,
            };
            let attached = ui.wnds[tab.wnd].parent == Some(self.panel);
            if show && !attached {
                // `MotherPanel::ShowTabButton` добавляет кнопку через `AddChild` с анимацией показа.
                ui.show_animated(self.panel, tab.wnd, true);
            } else if !show && attached {
                ui.detach(tab.wnd);
            }
        }
        if let Some(s) = drive.script.as_ref() {
            self.update_tab_tips(ui, Some(&s.shared.borrow().world), self.town_object(drive));
        }
        if let Some(l) = self.town_name {
            ui.wnds[l].caption = ui.object_names.get(&town.name.to_ascii_lowercase()).cloned().unwrap_or_default();
        }
        if let Some(c) = self.clan {
            ui.wnds[c].image = ui.icon_at(&format!("Belong_{}", town.belong), 1);
        }
        self.open = true;
        // `OnTown`: у города с одним зданием — сразу его вкладка (`SetCurTab(GetTabForBuilding(onlyBuilding))`), без
        // площади: заправка открывается мастерской.
        if self.only_building {
            if self.workshop_building.is_some() {
                self.set_view(ui, drive.script.as_ref(), Some("Characteristic"));
                println!("мастерская открыта");
                self.refresh(ui, drive, game);
            } else if self.shop_building.is_some() {
                self.open_shop(ui, drive, game);
            } else if self.bar_building.is_some() {
                self.open_bar(ui, drive, "Bar");
            } else if self.other_bar.is_some() {
                self.open_bar(ui, drive, "AdditionalBuilding");
            }
        }
    }

    /// `IM_UI_MENUBOOK` (`MotherPanel::GameDataUpdate` 3): открытая панель в пути закрывается (в городе и в разговоре —
    /// ничего), закрытая открывается последней вкладкой (`ValidateLastTab`: без неё — журнал заданий).
    pub fn menubook(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        if self.open {
            if self.town.is_none() && !self.talking {
                self.hide(ui, drive);
            }
            return;
        }
        // `ValidateLastTab` сверяет с баром текущую вкладку, а не последнюю, — у снятой панели её нет, и бар проходит;
        // бар без здания ничего не открывает.
        let tab = self.last_tab.unwrap_or("Questlog");
        if matches!(tab, "Bar" | "AdditionalBuilding") {
            return;
        }
        self.toggle_tab(ui, drive, game, tab);
    }

    /// Крестик и `Esc` (`MotherPanel::OnEscape`): в здании города — на площадь, на площади —
    /// выезд из города; в пути — закрыть панель. `true` — панель закрылась.
    pub fn escape(&mut self, ui: &mut Ui, drive: &Drive) -> bool {
        // Идёт разговор — `Esc` ничего не делает.
        if self.talking {
            return false;
        }
        if self.trade.is_some() {
            self.trade_cancel(ui, drive);
            return false;
        }
        // Окно машин (`IsPanelPresent(IW_WND_BUY_VEHICLE)` → `OnWorkshop`): назад в мастерскую, не на площадь.
        if self.in_workshop() && self.garage.as_mut().is_some_and(|g| g.close_showroom()) {
            self.set_view(ui, drive.script.as_ref(), Some("Characteristic"));
            return false;
        }
        if self.town.is_some() {
            // Из здания — на площадь; у города с одним зданием площади нет — выезд (`hasOnlyBuilding` → `Hide`).
            if self.cur_tab.is_some() && !self.only_building {
                self.set_view(ui, drive.script.as_ref(), None);
                return false;
            }
            self.leave(ui, drive, false);
            return self.town.is_none();
        }
        self.hide(ui, drive);
        true
    }

    /// Выезд из города (`LeaveTown` → `Hide`): панель закрывается, вкладки — снова для пути. У города с условным
    /// выездом (`SetConditionalClosingForTown`) панель остаётся, решает город — кроме выезда с силой (`force`:
    /// `MotherPanel:LeaveTown` скриптов — `Hide(true)`).
    fn leave(&mut self, ui: &mut Ui, drive: &Drive, force: bool) {
        if !force && drive.town_closing_held() {
            self.leave_town = None;
            return;
        }
        self.cancel_trade(ui, drive.script.as_ref());
        self.hide_video(ui);
        if ui.hide_animated(self.panel) {
            self.clear_panels(ui);
        }
        self.open = false;
        self.last_tab = self.cur_tab;
        self.stop_ambient();
        self.town = None;
        self.leave_town = Some(self.leave_town.unwrap_or(false));
        self.talking = false;
        self.conversation = None;
        if let Some(t) = self.talk.as_ref().map(|t| t.dlg) {
            ui.detach(t);
        }
        for t in self.tabs.iter().filter(|t| t.field.is_none()) {
            ui.detach(t.wnd);
        }
        self.cur_tab = Some("Inventory");
        self.update_tab_tips(ui, None, None);
    }

    /// Модели окон (`ui::model`), которые панель вот-вот покажет, — фоном заранее: люди баров города, предметы прилавков,
    /// груз и части машины игрока (у орудий — и ствол). Иначе первое открытие бара и первое наведение на предмет
    /// разбирали модель в кадре (на холодном диске — десятки мс).
    fn prefetch_models(&self, drive: &Drive, game: &Game) {
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let w = &sh.world;
        let mut models: Vec<String> = Vec::new();
        if self.town.is_some() {
            for b in [self.bar_building, self.other_bar].into_iter().flatten() {
                models.extend(w.bar_npcs(b).iter().filter_map(|n| w.npcs.get(n)).map(|n| n.model.clone()));
            }
        }
        let player = drive.player_entity();
        let mut owners: Vec<i32> = player.into_iter().collect();
        if self.town.is_some() {
            for b in [self.shop_building, self.workshop_building].into_iter().flatten() {
                owners.extend(crate::world::Counter::ALL.iter().filter_map(|&c| w.counter(b, c)));
            }
        }
        let mut protos: Vec<&str> = owners.iter().filter_map(|o| w.repos.get(o)).flat_map(|r| r.items.iter()).filter_map(|it| w.get(it.obj)).map(|e| e.prototype.as_str()).collect();
        if let Some(v) = player {
            protos.extend(w.parts_of(v).values().filter_map(|&p| w.get(p)).map(|e| e.prototype.as_str()));
        }
        for p in protos {
            if let Some(m) = game.prototype_model(p) {
                models.push(m.to_string());
                models.push(format!("{m}Gun"));
            }
        }
        super::model::prefetch(models);
    }

    /// Полное имя здания города (`object_names.xml`); нет строки — имя поселения, как у оригинала в игре (хижина
    /// друида r3m2: `AloneDruid_Bar` без строки — у оригинала «Хижина друида», у нас было имя прототипа
    /// `barWithoutBarman`; №332, по наблюдению пользователя — реконструкция `GetObjectFullName` отдала бы пусто).
    fn building_title(ui: &Ui, building: &str, town: Option<&str>) -> Option<String> {
        let get = |n: &str| ui.object_names.get(&n.to_ascii_lowercase()).filter(|s| !s.is_empty()).cloned();
        get(building).or_else(|| town.and_then(get))
    }

    /// Имя города, в котором стоит панель (объект `Town` сцены).
    fn town_object<'a>(&self, drive: &'a Drive) -> Option<&'a str> {
        self.town.and_then(|t| drive.towns.get(t)).map(|t| t.name.as_str())
    }

    /// Подсказки кнопок вкладок (`MotherPanelTabButton::UpdateTooltip`): в городе у вкладки здания — полное имя здания
    /// (`GetFullNameByObjID`; без строки — имя поселения, `building_title`), иначе строка `TabBtn_<вкладка>`. `world` —
    /// `None` вне города.
    fn update_tab_tips(&self, ui: &mut Ui, world: Option<&crate::world::World>, town: Option<&str>) {
        for tab in &self.tabs {
            let building = world.filter(|_| self.town.is_some()).and_then(|w| {
                let b = match tab.tab {
                    "Inventory" => self.shop_building,
                    "Characteristic" => self.workshop_building,
                    "Bar" => self.bar_building,
                    "AdditionalBuilding" => self.other_bar,
                    _ => None,
                }?;
                let name = w.get(b).map(|e| e.name.as_str()).unwrap_or_default();
                Some(Self::building_title(ui, name, town).unwrap_or_else(|| super::bar::full_name(ui, w, b)))
            });
            ui.wnds[tab.wnd].tip = building.unwrap_or_else(|| ui.string(&format!("TabBtn_{}", tab.tab)));
        }
    }

    /// Панель модели предмета (`VideoWnd`): предмет склада или гнезда под курсором (`ItemWnd::ShowVideoWnd` →
    /// `ShowModelByObjId`), иначе строка магазина под курсором (`WareList::ShowVideo` → `ShowModelByPrototypeId`);
    /// ушёл курсор — пусто (`HideModel`). Модель вращается каждый кадр.
    fn update_video(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let Some((wnd, _)) = self.video.as_ref() else { return };
        let shown = ui.wnds[*wnd].parent.is_some();
        // Часть на машине игрока — со своими повреждениями (`ShowImageByObjId0` показывает саму часть).
        let look = drive.player_status().look;
        let mut part_look: Option<crate::drive::PartLook> = None;
        let want: Option<(String, String, i32)> = if !shown {
            None
        } else if let Some(o) = self.hover {
            // Скин: машины — свой, кабины и кузова — машины, на которой стоят, или машины игрока.
            let found = drive.script.as_ref().and_then(|s| {
                let sh = s.shared.borrow();
                let w = &sh.world;
                let e = w.get(o)?;
                let owner = e.parent.filter(|&p| w.get(p).is_some_and(|v| matches!(v.kind, crate::world::Kind::Vehicle(_)))).or_else(|| w.player_vehicle());
                let skin = if matches!(e.kind, crate::world::Kind::Vehicle(_)) { e.skin } else { owner.and_then(|v| w.get(v)).map_or(0, |v| v.skin) };
                let on_player = e.parent.is_some() && e.parent == w.player_vehicle();
                let slot = e.slot.clone().filter(|_| on_player);
                Some((e.prototype.clone(), skin, slot))
            });
            part_look = found.as_ref().and_then(|(p, _, slot)| {
                let slot = slot.as_ref()?;
                let model = game.prototype_model(p)?;
                look.parts.iter().find(|l| l.slot.eq_ignore_ascii_case(slot) && l.model.eq_ignore_ascii_case(model)).cloned()
            });
            let rev = if part_look.is_some() { look.rev } else { 0 };
            found.map(|(p, skin, _)| (format!("o{o}:{skin}:{rev}"), p, skin))
        } else {
            self.shop.as_ref().and_then(|s| s.row_at(ui, self.mouse.0, self.mouse.1)).map(|(_, p)| (format!("p{p}"), p, 0))
        };
        let Some((_, view)) = self.video.as_mut() else { return };
        let key = want.as_ref().map(|w| w.0.clone());
        if key != self.video_shown {
            self.video_shown = key;
            // `ShowImageByObjId0`: машина и орудие — сборкой, кабина и кузов — моделью со скином машины,
            // прочее — по прототипу.
            let ok = want.is_some_and(|(_, p, skin)| view.show_painted(game, &p, skin));
            if !ok {
                view.clear(ui);
            } else if let Some(l) = &part_look {
                view.set_part_look(l);
            }
        }
        view.tick(ui);
    }

    /// Снимки складов под окна.
    pub fn refresh(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        self.net_trade(ui, drive, game);
        // Скины, поставленные окнами мастерской (`Vehicle::SetSkin`).
        if let Some(script) = drive.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            if let Some(g) = self.garage.as_mut() {
                for (v, skin) in g.skin_changes.drain(..) {
                    if let Some(e) = sh.world.get_mut(v) {
                        e.skin = skin;
                    }
                }
            }
            // Примерка скина — только своему экрану: сеть шлёт купленный (№215).
            sh.skin_preview = self.garage.as_ref().and_then(|g| g.skin_preview());
        }
        if !self.open {
            return;
        }
        self.update_video(ui, drive, game);
        // Портреты людей бара и собеседника.
        self.sync_bars(ui, drive);
        for b in self.bars.iter_mut().flatten() {
            if ui.wnds[b.wnd].parent.is_some() {
                b.tick(ui);
            }
        }
        if let Some(t) = self.talk.as_mut().filter(|_| self.talking) {
            t.tick(ui);
        }
        self.report_met(drive);
        match self.cur_tab {
            Some("Questlog") => {
                if let Some(q) = self.questlog.as_mut() {
                    q.refresh(ui, drive, game);
                }
            }
            Some("Journal") => {
                if let Some(j) = self.journal.as_mut() {
                    j.refresh(ui, drive, game);
                }
            }
            Some("Map") if self.map_local => {
                if let Some(m) = self.local_map.as_mut() {
                    m.refresh(ui, drive);
                }
            }
            _ => {}
        }
        if let Some(m) = self.money {
            let money = drive.script.as_ref().and_then(|s| {
                let sh = s.shared.borrow();
                sh.world.player.and_then(|p| sh.world.get(p)).map(|e| e.money)
            });
            ui.wnds[m].caption = format!("{}: {}", ui.string("Money"), money.unwrap_or(0));
            if let Some(tm) = self.talk.as_ref().and_then(|t| t.money) {
                ui.wnds[tm].caption = ui.wnds[m].caption.clone();
            }
        }
        // Окно машины игрока (`VehicleWnd::OnNewFrame`, `DamageInfoWnd`).
        if let (Some(c), Some(script)) = (self.chars.as_mut().filter(|c| c.shown(ui)), drive.script.as_ref()) {
            let st = drive.player_status();
            c.update(ui, game, &script.shared.borrow().world, self.vehicle.unwrap_or(-1), Some(&st), drive.clock_ms());
        }
        if self.in_workshop() && self.trade.is_none() {
            let st = drive.player_status();
            let now = drive.clock_ms();
            if let (Some(g), Some(script), Some(b), Some(v)) = (self.garage.as_mut(), drive.script.as_ref(), self.workshop_building, self.vehicle) {
                g.update(ui, game, &script.shared.borrow().world, b, v, Some(&st), now);
            }
            return;
        }
        if !self.bags_shown {
            return;
        }
        let Some(script) = drive.script.as_ref() else { return };
        // Сеть (№286): выложенное на «землю» — сразу в ящик, а не при закрытии окна (под окном мир идёт).
        if let (true, Some(v)) = (drive.net.is_some() && self.town.is_none() && self.cur_tab == Some("Inventory"), self.vehicle) {
            script.shared.borrow_mut().world.ground_bind_dropped(v);
        }
        let sh = script.shared.borrow();
        if self.in_shop() {
            if let Some(s) = self.shop.as_mut() {
                s.update(ui, game, &sh.world);
            }
        }
        let protos = |obj: i32| sh.world.get(obj).map_or(String::new(), |e| e.prototype.clone());
        if let Some(g) = self.basket.as_mut() {
            let b = g.set(ui, self.vehicle.and_then(|v| sh.world.repos.get(&v)), &protos);
            ui.place(g.wnd, b);
        }
        // Гнёзда частей на кабине и кузове (`CBWnd::FullUpdate`).
        let basket = self.basket.as_ref().filter(|g| g.size.0 > 0).zip(self.basket_wnd).map(|(g, wnd)| super::slots::BasketGeom { wnd, grid: ui.wnds[g.wnd].bounds, max: g.max_grid, size: g.size, cell: g.cell });
        let mut vehicles = vec![(self.vehicle, self.cabin_wnd, basket)];
        // Сделка: машина мастерской справа и подписи стоимости.
        if let Some(t) = self.trade.as_ref() {
            if let Some(g) = self.ws_basket.as_mut() {
                let b = g.set(ui, sh.world.repos.get(&t.hacked), &protos);
                ui.place(g.wnd, b);
            }
            let ws = self.ws_basket.as_ref().filter(|g| g.size.0 > 0).zip(self.ws_basket_wnd).map(|(g, wnd)| super::slots::BasketGeom { wnd, grid: ui.wnds[g.wnd].bounds, max: g.max_grid, size: g.size, cell: g.cell });
            vehicles.push((Some(t.hacked), self.ws_cabin, ws));
            if let Some(g) = self.garage.as_mut() {
                g.update_trade(ui, crate::garage::trade_costs(game, &sh.world, t));
            }
        }
        self.slots.layout(ui, game, &sh.world, &vehicles);
        if let Some(g) = self.ground.as_mut().filter(|_| self.town.is_none()) {
            let b = g.set(ui, sh.world.repos.get(&GROUND), &protos);
            ui.place(g.wnd, b);
        }
        // Сеть: под окном мир идёт, и машина может уехать от ящика — его предметы на «земле» остаются, но взять их
        // нельзя, пока ящик снова не в шаре подбора (issue #21, решение пользователя 27.10.2026). В одиночной игре
        // окно держит мир, и все ящики «земли» в досягаемости.
        self.far.clear();
        if drive.net.is_some() && self.town.is_none() && self.cur_tab == Some("Inventory") {
            let near = drive.chests_in_reach(game);
            if let Some(r) = sh.world.repos.get(&GROUND) {
                let far = r.items.iter().filter(|it| sh.world.ground_origin.get(&it.obj).is_some_and(|c| !near.contains(c)));
                self.far.extend(far.map(|it| it.obj));
            }
        }
        let shown = self.counter_shown();
        if let (Some(g), Some(c), true) = (self.counter.as_mut(), self.counter_owner, shown) {
            let b = g.set(ui, sh.world.repos.get(&c), &protos);
            ui.place(g.wnd, b);
            // `UpdateSlotsStylesCompatibleWithVehicle` и `UpdateSlotsStylesTooRich`: части машины
            // и гаджеты, которые машине не встанут; всё, что дороже денег игрока.
            let (vehicle, parts) = drive.player_parts();
            let money = sh.world.money_of(sh.world.host());
            g.badges.clear();
            for (it, _) in &g.items {
                let part = sh.world.get(it.obj).is_some_and(|e| e.class == "Gadget" || e.class == "CompoundGun" || crate::affix::GUN_CLASSES.contains(&e.class.as_str()) || matches!(e.class.as_str(), "Cabin" | "Basket" | "Chassis" | "Wheel" | "VehiclePart"));
                let unfit = part && (self.vehicle.is_none() || !crate::shop::fits_vehicle(game, &sh.world, it.obj, &vehicle, &parts));
                let price = self.shop_building.map_or(-1, |b| crate::shop::object_sell_price(game, &sh.world, b, it.obj));
                g.badges.insert(it.obj, (unfit, price < 0 || price as i64 > money));
            }
        }
        if let Some(b) = self.pick_all {
            // `UpdatePickupButtonState`: есть что взять и есть куда.
            let enabled = sh.world.repos.get(&GROUND).is_some_and(|r| r.items.iter().any(|it| !self.far.contains(&it.obj))) && self.vehicle.is_some_and(|v| sh.world.repos.contains_key(&v));
            if enabled {
                ui.wnds[b].style &= !super::WS_DISABLE;
            } else {
                ui.wnds[b].style |= super::WS_DISABLE;
            }
        }
    }

    /// Вкладка бара или второго здания (`OnBar`, `OnAdditionalBuilding` → `BarDlg::SetUpForBar`):
    /// список людей, у которых есть что сказать.
    fn open_bar(&mut self, ui: &mut Ui, drive: &Drive, tab: &'static str) {
        let b = if tab == "Bar" { self.bar_building } else { self.other_bar };
        let Some(b) = b.filter(|_| drive.script.is_some()) else { return };
        self.set_view(ui, drive.script.as_ref(), Some(tab));
        let i = bar_index(Some(tab));
        if let Some(v) = self.bars[i].as_mut() {
            v.bar = Some(b);
            v.on_screen = false;
        }
        // `NpcList::SetUpForBar`: список строится сразу, только если окно уже на экране, иначе — когда встанет.
        self.sync_bars(ui, drive);
        println!("бар открыт");
    }

    /// `NpcList::OnBeforeAddToWndStation` → `CreateItems`: список людей строится, когда окно бара встаёт на экран. После
    /// разговора оно возвращается, когда окно разговора уедет, — к этому времени триггер, включённый ответом
    /// (`TActivate('ANTICWAR')` у Жонса в Порто), уже взял квест, и человек без первой реплики из списка уходит. Раньше
    /// список строился в миг конца разговора, до триггера.
    fn sync_bars(&mut self, ui: &mut Ui, drive: &Drive) {
        let Some(script) = drive.script.as_ref() else { return };
        for v in self.bars.iter_mut().flatten() {
            let now = ui.wnds[v.wnd].parent.is_some();
            // Заголовок площади (`lblTownName`): бар встаёт — его полное имя (`BarDlg::OnBeforeAddToWndStation` →
            // `IE_CUST_ENTER_BAR` → `TownDlg::OnEnterBar`), уходит — снова имя города (`OnAfterRemoveFromWndStation` →
            // `IE_CUST_LEAVE_BAR` → `TownDlg::OnLeaveBar`). #100.
            if now != v.on_screen {
                if let Some(l) = self.town_name {
                    // Бар без строки имени — имя поселения (№332, `building_title`).
                    let town = self.town.and_then(|t| drive.towns.get(t)).map(|t| t.name.as_str());
                    let name = if now {
                        let bar = v.bar.and_then(|b| script.shared.borrow().world.get(b).map(|e| e.name.clone()));
                        bar.map(|bar| Self::building_title(ui, &bar, town).unwrap_or_default())
                    } else {
                        town.map(|t| ui.object_names.get(&t.to_ascii_lowercase()).cloned().unwrap_or_default())
                    };
                    if let Some(name) = name {
                        ui.wnds[l].caption = name;
                    }
                }
            }
            if now && !v.on_screen {
                if let Some(b) = v.bar {
                    v.setup(ui, script, &self.replies, b, drive.net_guest());
                    // `NpcList`: каждый человек бара — `UM_BELONG_MET`, у оригинала с номером человека вместо группировки.
                    let npcs: Vec<i32> = v.npcs();
                    script.shared.borrow_mut().world.met_clans.extend(npcs);
                }
            }
            v.on_screen = now;
        }
    }

    /// Подходит ли справка экрану панели (`HelpManager::IsHelpIdValidForCurrentInterfaceState`): окно экрана на виду и
    /// не едет.
    pub fn help_valid(&self, ui: &Ui, id: &str) -> bool {
        if !self.open {
            return false;
        }
        let still = |w: Option<usize>| w.is_some_and(|w| ui.shown_still(w));
        let journal = self.journal.as_ref().map(|j| j.tab_windows()).unwrap_or_default();
        match id {
            "HELP_ID_INVENTORY" => still(self.ground_wnd),
            "HELP_ID_VEHICLE_CHARACTERISTICS" => still(self.chars.as_ref().map(|c| c.wnd)),
            "HELP_ID_QUESTLOG_QUESTS" => still(self.questlog.as_ref().map(|q| q.wnd)) && !still(self.questlog.as_ref().and_then(|q| q.items_window())),
            "HELP_ID_QUESTLOG_QUEST_ITEMS" => still(self.questlog.as_ref().and_then(|q| q.items_window())),
            "HELP_ID_LOCAL_MAP" => still(self.local_map.as_ref().map(|m| m.wnd)),
            "HELP_ID_GLOBAL_MAP" => still(self.global_map.as_ref().map(|m| m.wnd)),
            "HELP_ID_HISTORY" => still(journal[0]),
            "HELP_ID_BOOKS" => still(journal[1]),
            "HELP_ID_RELATIONS" => still(journal[2]),
            "HELP_ID_STATS" => still(journal[3]),
            "HELP_ID_ENCYCLOPAEDIA" => still(journal[4]),
            "HELP_ID_SHOP_GUNS" | "HELP_ID_SHOP_GOODS" => {
                let want = if id == "HELP_ID_SHOP_GUNS" { super::shop::Tab::Guns } else { super::shop::Tab::Goods };
                self.in_shop() && self.shop.as_ref().is_some_and(|s| ui.shown_still(s.wnd) && s.current() == want)
            }
            "HELP_ID_WORKSHOP" | "HELP_ID_WORKSHOP_CABINS" | "HELP_ID_WORKSHOP_BASKETS" | "HELP_ID_WORKSHOP_VEHICLE" | "HELP_ID_WORKSHOP_SKIN" => {
                self.in_workshop() && self.garage.as_ref().and_then(|g| g.help_id(ui)) == Some(id)
            }
            "HELP_ID_BUY_CABIN" | "HELP_ID_BUY_BASKET" | "HELP_ID_BUY_VEHICLE" => {
                let kind = match id {
                    "HELP_ID_BUY_CABIN" => crate::garage::TradeKind::Cabin,
                    "HELP_ID_BUY_BASKET" => crate::garage::TradeKind::Basket,
                    _ => crate::garage::TradeKind::Vehicle,
                };
                self.trade.as_ref().is_some_and(|t| t.kind == kind) && self.garage.as_ref().is_some_and(|g| g.trade_shown(ui))
            }
            // `IsInTownRoot`: площадь города.
            "HELP_ID_TOWN" => self.town.is_some() && self.cur_tab.is_none() && ui.in_tree(self.panel),
            "HELP_ID_BAR" => matches!(self.cur_tab, Some("Bar" | "AdditionalBuilding")) && still(self.bars[bar_index(self.cur_tab)].as_ref().map(|b| b.wnd)),
            "HELP_ID_TALK_WITH_NPC" => self.talking && still(self.talk.as_ref().map(|t| t.dlg)),
            _ => false,
        }
    }

    /// Окно панели (`MotherPanel`).
    pub fn panel_wnd(&self) -> usize {
        self.panel
    }

    /// Разговор идёт (окно `TalkWithNpcDlg` на экране).
    pub fn talking(&self) -> bool {
        self.talking
    }

    /// Начать разговор (`TalkWithNpcDlg::SetupForNpc` → `ConversationWnd::UpdateOnBeginConversation`).
    /// Разговор, о котором попросил мир вне разговора: скрипт (`TalkWithNpcDlg:Show` — в городе и в баре там же,
    /// иначе в пути) или въезд в локацию с людьми (`OnLocationNpc`: первый человек локации, у которого есть первая
    /// реплика). В пути панель открывается только с окном разговора (`M3D_APP->Pause()`).
    pub fn poll_world_talk(&mut self, ui: &mut Ui, drive: &Drive) {
        let Some(script) = drive.script.as_ref() else { return };
        if self.talking {
            let show = {
                let mut sh = script.shared.borrow_mut();
                sh.talk.location = None;
                sh.talk.show.take()
            };
            if let Some(npc) = show {
                self.begin_talk(ui, drive, npc);
            }
            return;
        }
        // `MotherPanel:LeaveTown` из триггера (выезд из Пешта после вопроса о мосте): вне разговора его некому
        // разобрать, кроме панели. Оригинал уезжает, только если игрок в городе на площади (`IsInTownRoot`).
        let leave = script.shared.borrow_mut().talk.leave_town.take();
        if let Some(quick) = leave {
            if self.town.is_some() && self.cur_tab.is_none() && self.trade.is_none() {
                self.leave_town = Some(quick);
                self.leave(ui, drive, true);
                return;
            }
        }
        let (show, location) = {
            let mut sh = script.shared.borrow_mut();
            (sh.talk.show.take(), sh.talk.location.take())
        };
        let npc = show.or_else(|| {
            let loc = location?;
            let kids: Vec<i32> = script.shared.borrow().world.get(loc).map_or(Vec::new(), |e| e.children.clone());
            kids.into_iter().find(|&n| script.shared.borrow().world.npcs.contains_key(&n) && self.replies.first_npc_reply(n, script).is_some())
        });
        let Some(npc) = npc else { return };
        // Сеть: разговор из триггера при открытом снаряжении в пути — окно закрывается, как кнопкой (ящики «земли»
        // разбираются), и разговор открывает панель заново (issue #21, решение пользователя 27.10.2026).
        if self.open && self.town.is_none() && drive.net.is_some() {
            self.escape(ui, drive);
        }
        if !self.open {
            self.vehicle = drive.player_entity();
            self.attach_panel(ui);
            self.open = true;
            self.held = None;
            self.field_talk = true;
            self.cur_tab = None;
            self.set_view(ui, drive.script.as_ref(), None);
        }
        self.begin_talk(ui, drive, npc);
        if self.field_talk && !self.talking {
            // Разговор не начался — панель уходит.
            self.field_talk = false;
            self.hide(ui, drive);
        }
    }

    fn begin_talk(&mut self, ui: &mut Ui, drive: &Drive, npc: i32) {
        let Some(script) = drive.script.as_ref() else { return };
        // Сеть: гость говорит только с барменами (`MULTYPLAYER-TODO.md`, «NPC и квесты»), с остальными — хост; разговор в
        // поле и `TalkWithNpcDlg:Show` из реплики сюда же — не начинаются.
        if drive.net_guest() && !script.shared.borrow().world.npcs.get(&npc).is_some_and(|n| n.barman) {
            println!("сеть: с {} говорит только хост", script.shared.borrow().world.get(npc).map_or("?", |e| e.name.as_str()));
            return;
        }
        if let Some(t) = self.talk.as_mut() {
            t.clear(ui);
        }
        let (c, out) = crate::dialogs::Conversation::begin(&self.replies, script, npc);
        println!("разговор с {}: {out:?}", script.shared.borrow().world.get(npc).map_or("?", |e| e.name.as_str()));
        self.after_step(ui, drive, c, out, true);
    }

    /// Ответ игрока номер `idx` (`UpdateOnSelectPlayerReply`); клавиши 1…0 — тоже сюда.
    pub fn select_answer(&mut self, ui: &mut Ui, drive: &Drive, idx: usize) {
        let (Some(script), Some(mut c)) = (drive.script.as_ref(), self.conversation.take()) else { return };
        if idx >= c.answers.len() {
            self.conversation = Some(c);
            return;
        }
        println!("ответ {}: {}", idx + 1, c.answers[idx].text);
        let out = c.select(&self.replies, script, idx);
        self.after_step(ui, drive, c, out, false);
    }

    /// Итог шага разговора: окно показывает реплику (`CN_BEGIN_CONVERSATION` →
    /// `UpdateOnStartConversation` — окно появляется, если его не было) или разговор уходит по
    /// флагам скрипта (`UpdateOnEndConversation`, `TalkWithNpcDlg::Hide`).
    fn after_step(&mut self, ui: &mut Ui, drive: &Drive, c: crate::dialogs::Conversation, out: crate::dialogs::Outcome, starting: bool) {
        use crate::dialogs::Outcome;
        use crate::script::{TALK_END, TALK_LEAVE_TOWN, TALK_START};
        let Some(script) = drive.script.as_ref() else { return };
        let (show, hide, leave) = {
            let mut sh = script.shared.borrow_mut();
            (sh.talk.show.take(), sh.talk.hide.take(), sh.talk.leave_town.take())
        };
        match out {
            Outcome::NotStarted => {}
            Outcome::Going | Outcome::Abnormal => {
                if let Some(t) = self.talk.as_mut() {
                    if starting {
                        // `UpdateOnStartConversation` обновляет портрет и имя и в открытом окне.
                        t.start(ui, &script.shared.borrow().world, c.npc);
                    }
                    if !self.talking {
                        // `TalkWithNpcDlg::OnAfterAddToWndStation`: группировка собеседника встречена.
                        let belong = script.shared.borrow().world.get(c.npc).map_or(-1, |e| e.belong);
                        script.shared.borrow_mut().world.met_clans.push(belong);
                    }
                    t.show(ui, &c);
                }
                if !self.talking {
                    self.talking = true;
                    self.set_view(ui, drive.script.as_ref(), self.cur_tab);
                }
                self.conversation = Some(c);
            }
            Outcome::Exit => {
                let flags = c.flags;
                if flags & TALK_START != 0 {
                    if let Some(npc) = show {
                        // `TalkWithNpcDlg:Show(id)` из скрипта: разговор с другим человеком.
                        self.begin_talk(ui, drive, npc);
                        return;
                    }
                }
                if flags & TALK_LEAVE_TOWN != 0 {
                    self.hide_talk(ui, drive, true);
                } else if flags & TALK_END != 0 {
                    self.hide_talk(ui, drive, false);
                }
            }
        }
        if let Some(leave_town) = hide {
            self.hide_talk(ui, drive, leave_town);
        }
        if let Some(quick) = leave {
            // `MotherPanel:LeaveTown(быстро)`.
            self.leave_town = Some(quick);
            self.leave(ui, drive, true);
        }
    }

    /// `TalkWithNpcDlg::Hide`: окно уходит; из бара — обратно на вкладку бара (`SetCurTab(TAB_BAR)`
    /// со свежим списком людей), с выездом — из города.
    fn hide_talk(&mut self, ui: &mut Ui, drive: &Drive, leave_town: bool) {
        if !self.talking {
            return;
        }
        self.talking = false;
        self.conversation = None;
        if let Some(t) = self.talk.as_mut() {
            t.clear(ui);
        }
        println!("разговор окончен");
        // В пути панель была открыта ради разговора (`Hide` при `SHOWTYPE_IN_FIELD`: `UM_HIDE_WINDOW`).
        if std::mem::take(&mut self.field_talk) && !leave_town {
            self.hide(ui, drive);
            return;
        }
        if leave_town {
            self.leave_town = Some(false);
            self.leave(ui, drive, true);
            return;
        }
        match self.cur_tab {
            Some(tab @ ("Bar" | "AdditionalBuilding")) => {
                self.cur_tab = None;
                self.open_bar(ui, drive, tab);
            }
            tab => self.set_view(ui, drive.script.as_ref(), tab),
        }
    }

    /// Все сетки складов окна, без условий вкладки — для рисования окна, которое на экране.
    fn all_grids(&self) -> impl Iterator<Item = (i32, &Grid)> {
        let v = self.vehicle.unwrap_or(-1);
        let c = self.counter_owner.unwrap_or(-1);
        let hacked = self.trade.as_ref().map_or(-3, |t| t.hacked);
        self.basket.iter().map(move |g| (v, g)).chain(self.ground.iter().map(|g| (GROUND, g))).chain(self.counter.iter().map(move |g| (c, g))).chain(self.ws_basket.iter().map(move |g| (hacked, g)))
    }

    fn grids(&self) -> impl Iterator<Item = (i32, &Grid)> {
        let v = self.vehicle.unwrap_or(-1);
        let ground = self.ground.iter().filter(|_| self.town.is_none());
        let c = self.counter_owner.unwrap_or(-1);
        let counter = self.counter.iter().filter(|_| self.counter_shown());
        let hacked = self.trade.as_ref().map_or(-3, |t| t.hacked);
        let ws = self.ws_basket.iter().filter(|_| self.trade.is_some());
        self.basket.iter().filter(|_| self.bags_shown).map(move |g| (v, g)).chain(ground.map(|g| (GROUND, g))).chain(counter.map(move |g| (c, g))).chain(ws.map(move |g| (hacked, g)))
    }

    /// Открыта мастерская (вкладка с ключом в городе).
    fn in_workshop(&self) -> bool {
        self.town.is_some() && self.cur_tab == Some("Characteristic") && self.workshop_building.is_some()
    }

    /// Сетка под курсором и точка в её окне. Мышь склад получает, как в оригинале, только через
    /// `FindWndUnderPoint`: сетка на экране и верхнее окно под курсором — она сама, её ребёнок или (у прозрачной для
    /// мыши) её родитель. Окно поверх (разговор из скрипта при открытом инвентаре в пути, issue #8) её закрывает.
    fn grid_at(&self, ui: &Ui, x: f32, y: f32) -> Option<(i32, f32, f32)> {
        self.grids().find_map(|(owner, g)| {
            let r = ui.screen_rect(g.wnd);
            (g.size.0 > 0 && ui.takes_mouse(g.wnd, x, y)).then_some((owner, x - r.x, y - r.y))
        })
    }

    fn grid_mut(&mut self, owner: i32) -> Option<&mut Grid> {
        if owner == GROUND {
            self.ground.as_mut()
        } else if Some(owner) == self.counter_owner {
            self.counter.as_mut()
        } else if self.trade.as_ref().is_some_and(|t| t.hacked == owner) {
            self.ws_basket.as_mut()
        } else {
            self.basket.as_mut()
        }
    }

    /// Предмет годится прилавку орудий (`IsItemCompatibleByResourceType`: `GUN`, `GADGET`).
    fn counter_takes(&self, drive: &Drive, obj: i32) -> bool {
        drive.script.as_ref().is_some_and(|s| crate::shop::fits_gun_counter(&s.shared.borrow().world, obj))
    }

    /// Вкладка под курсором.
    fn tab_at(&self, ui: &Ui, x: f32, y: f32) -> Option<&'static str> {
        self.tabs.iter().find(|t| {
            let r = ui.screen_rect(t.wnd);
            ui.wnds[t.wnd].parent == Some(self.panel) && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
        }).map(|t| t.tab)
    }

    /// Кнопка под курсором.
    fn button_at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        [self.pick_all, self.exit].into_iter().flatten().find(|&b| {
            let r = ui.screen_rect(b);
            ui.wnds[b].style & super::WS_DISABLE == 0 && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
        })
    }

    /// Мышь сдвинулась (координаты интерфейса 1920×1080).
    pub fn mouse_move(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, x: f32, y: f32) {
        self.mouse = (x, y);
        if let Some(j) = self.journal.as_mut() {
            j.motion(x, y);
        }
        if let Some(q) = self.questlog.as_mut() {
            q.model_motion(x, y);
            q.scroll_motion(ui, y);
        }
        if let Some(s) = self.shop.as_mut() {
            s.scroll_motion(ui, y);
        }
        for g in [self.ground.as_mut(), self.counter.as_mut()].into_iter().flatten() {
            g.scroll_motion(ui, y);
        }
        if let Some((_, v)) = self.video.as_mut() {
            v.motion(x, y);
        }
        if let Some(g) = self.garage.as_mut() {
            g.motion(x, y);
        }
        if let Some(c) = self.chars.as_mut() {
            c.motion(x, y);
        }
        if self.talking {
            if let Some(t) = self.talk.as_mut() {
                t.mouse_move(ui, x, y);
            }
            return;
        }
        if let Some(h) = self.held.as_mut() {
            if !h.started && ((x - h.press.0).abs() > DRAG_START || (y - h.press.1).abs() > DRAG_START) {
                h.started = true;
                // `DragDropItemsWnd::StartDrag` → `PlayStartDragSound`.
                ui.play_control("SOUND_START_DRAG_ITEM", Some(false));
            }
        }
        self.update_bunches(ui, drive, game);
    }

    /// Клетки под предметом в руке или под курсором (`UpdateCellBunchWhileDrag`,
    /// `UpdateCellBunchWhileNoDrag`).
    fn update_bunches(&mut self, ui: &Ui, drive: &Drive, game: &Game) {
        self.update_mark(ui, drive);
        self.hover = None;
        let (x, y) = self.mouse;
        let under = self.grid_at(ui, x, y).map(|(o, _, _)| o);
        let held = self.held.clone().filter(|h| h.started);
        let counter = self.counter_owner.filter(|_| self.counter_shown());
        let takes = held.as_ref().is_some_and(|h| self.counter_takes(drive, h.item.obj));
        let owners: Vec<i32> = self.grids().map(|(o, _)| o).collect();
        for owner in owners {
            let Some(screen) = self.grid_mut(owner).map(|g| ui.screen_rect(g.wnd)) else { continue };
            let g = self.grid_mut(owner).unwrap();
            g.bunch = None;
            if under != Some(owner) {
                continue;
            }
            match &held {
                Some(h) => {
                    // Левый верх предмета в руке — курсор минус половина размера; клетка —
                    // ближайшая, в пределах поля.
                    let (w, hh) = (h.item.size.0 as f32 * g.cell, h.item.size.1 as f32 * g.cell);
                    let lx = x - w * 0.5 - screen.x - g.edges[0];
                    let ly = y - hh * 0.5 - screen.y - g.edges[1] + g.scroll;
                    let round = |v: f32| if v - v.floor() >= 0.5 { v.floor() as i32 + 1 } else { v.floor() as i32 };
                    let ox = round(lx / g.cell).clamp(0, (g.size.0 - h.item.size.0).max(0));
                    let oy = round(ly / g.cell).clamp(0, (g.size.1 - h.item.size.1).max(0));
                    let b = Bounds::new(ox, oy, h.item.size.0, h.item.size.1);
                    // Прилавок берёт любое своё из чужой сетки — место не важно.
                    let state = if Some(owner) == counter {
                        if takes && h.from != owner { Bunch::Suitable } else { Bunch::Unsuitable }
                    } else if fits(g, h, owner, (ox, oy)) {
                        Bunch::Suitable
                    } else if h.from == owner && h.item.origin == (ox, oy) {
                        Bunch::OwnPlace
                    } else {
                        Bunch::Unsuitable
                    };
                    g.bunch = Some((b, state));
                }
                None => {
                    let cell = g.to_cell(x - screen.x, y - screen.y);
                    if let Some(it) = g.item_at(cell) {
                        g.bunch = Some((Bounds::new(it.origin.0, it.origin.1, it.size.0, it.size.1), Bunch::Selected));
                        // `ShowInfo`: сведения о предмете под курсором, пока ничего не взято в руку
                        // (`StartDrag` их убирает).
                        if self.held.is_none() {
                            self.hover = Some(it.obj);
                        }
                    }
                }
            }
        }
        self.update_slots(ui, drive, game, held.as_ref());
    }

    /// Состояния гнёзд (`ItemWnd::OnUpdateWhileDrag`, `OnUpdateWhileNoDrag`, `OnDistantMouseIn`):
    /// под курсором без переноса — выделено (и сведения о части), при переносе — встанет ли сюда
    /// предмет; прочие гнёзда, куда он встанет, подсвечены рамкой.
    fn update_slots(&mut self, ui: &Ui, drive: &Drive, game: &Game, held: Option<&Held>) {
        use super::slots::State;
        let under = self.slots.at(ui, self.mouse.0, self.mouse.1);
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let w = &sh.world;
        let sale = self.town.is_some();
        for i in 0..self.slots.list.len() {
            let s = &self.slots.list[i];
            let state = match held {
                Some(h) => {
                    let own = h.from == s.vehicle && h.slot.as_deref() == Some(s.slot.as_str());
                    let fits = !own && crate::garage::fits_slot(game, w, s.vehicle, &s.slot, h.item.obj);
                    if under == Some(i) {
                        // `CanAddDragItem`: в торговле прежней части нужно место в кузове.
                        let room = !sale || s.obj.is_none_or(|o| o == h.item.obj || w.repos.get(&s.vehicle).is_some_and(|r| r.can_place(w.items.size_of(&w.get(o).map_or(String::new(), |e| e.prototype.clone())), 1)));
                        if fits && room {
                            State::Suitable
                        } else if own {
                            State::OwnPlace
                        } else {
                            State::Unsuitable
                        }
                    } else if fits {
                        State::SuitableDistant
                    } else {
                        State::Unselected
                    }
                }
                None if under == Some(i) && s.obj.is_some() => State::Selected,
                None => State::Unselected,
            };
            let obj = s.obj;
            self.slots.list[i].state = state;
            if state == State::Selected && self.held.is_none() {
                self.hover = obj;
            }
        }
    }

    /// Окно сведений о предмете под курсором (`RepositoryWnd::ShowInfo`, `ItemInfoWnd::Update`) —
    /// каждый кадр, как `UpdateCellBunchWhileNoDrag` из `OnUpdateWhileNoDrag`: после покупки или
    /// продажи под курсором уже другой предмет или ничего.
    pub fn update_info(&mut self, ui: &Ui, drive: &Drive, game: &Game) {
        self.info.clear();
        if !self.open {
            self.hover = None;
            return;
        }
        self.update_bunches(ui, drive, game);
        // Строки кабин и кузовов мастерской (`CBButton`) сведений не показывают: их картинка — `RepositoryItemWnd`, но
        // всплывание у `ItemWnd` запускает только склад (`OnUpdateWhileNoDrag` его клеток), а список складом не является.
        let Some(obj) = self.hover else { return };
        let Some(script) = drive.script.as_ref() else { return };
        let sh = script.shared.borrow();
        let (vehicle_proto, parts) = drive.player_parts();
        let money = sh.world.money_of(sh.world.host());
        let ctx = super::iteminfo::Context { town: self.town.map(|_| (self.shop_building, self.workshop_building)), vehicle: self.vehicle, vehicle_proto: &vehicle_proto, parts: &parts, money };
        self.info = super::iteminfo::rows(ui, game, &sh.world, &ctx, obj);
    }

    /// Строка магазина с прототипом предмета под мышью или в руке (`OnDistantMouseIn`).
    fn update_mark(&mut self, ui: &Ui, drive: &Drive) {
        if !self.in_shop() {
            return;
        }
        let (x, y) = self.mouse;
        let obj = match self.held.as_ref().filter(|h| h.started) {
            Some(h) => Some(h.item.obj),
            None => self.grid_at(ui, x, y).and_then(|(o, gx, gy)| self.grids().find(|(owner, _)| *owner == o).and_then(|(_, g)| g.item_at(g.to_cell(gx, gy)))).map(|it| it.obj),
        };
        let proto = obj.and_then(|o| drive.script.as_ref().and_then(|s| s.shared.borrow().world.get(o).map(|e| e.prototype.to_ascii_lowercase())));
        if let Some(s) = self.shop.as_mut() {
            s.mark = proto;
        }
    }

    /// Левая кнопка мыши. Возвращает `true`, если окно надо закрыть.
    pub fn mouse_button(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, down: bool) -> bool {
        let (x, y) = self.mouse;
        // Разговор закрывает собой всю панель: мышь — только ответам.
        if self.talking {
            let Some(t) = self.talk.as_mut() else { return false };
            if down {
                t.press(ui, x, y);
            } else if let Some(i) = t.release(ui, x, y) {
                self.select_answer(ui, drive, i);
            }
            return false;
        }
        if down {
            // Вкладки магазина нарисованы на `TabWnd`, а у оригинала каждая — кнопка: нажатие щёлкает
            // (`ButtonWnd::OnMouseButton0`), выбор — при отпускании.
            if self.in_shop() && self.shop.as_ref().is_some_and(|s| s.tab_at(ui, x, y).is_some()) {
                ui.play_control("CONTROL_SOUND_BUTTON_CLICK_DEFAULT", None);
            }
            if self.bars.iter_mut().flatten().any(|b| ui.wnds[b.wnd].parent.is_some() && b.press(ui, x, y)) {
                return false;
            }
            if self.cur_tab == Some("Questlog") && self.questlog.as_mut().is_some_and(|q| q.model_press(ui, x, y)) {
                return false;
            }
            if self.video.as_mut().is_some_and(|(w, v)| ui.wnds[*w].parent.is_some() && v.press(ui, x, y)) {
                return false;
            }
            if self.cur_tab == Some("Questlog") && self.questlog.as_mut().is_some_and(|q| q.press(ui, x, y)) {
                return false;
            }
            if self.cur_tab == Some("Journal") && self.journal.as_mut().is_some_and(|j| j.press(ui, drive, x, y)) {
                return false;
            }
            if self.cur_tab == Some("Map") {
                let town = self.town_for_map(drive);
                if self.map_local {
                    if self.local_map.as_mut().is_some_and(|m| m.press(ui, drive, game, town, x, y)) {
                        return false;
                    }
                } else if let Some((true, a)) = self.global_map.as_mut().map(|g| g.press(ui, x, y)) {
                    self.map_action(ui, drive, game, a);
                    return false;
                }
            }
            // Мастерская и характеристики под панелями сделки нажатий не получают: мышь — верхнему окну
            // (`GetWndForMousePoint`).
            let garage_top = self.garage.as_ref().is_some_and(|g| on_top(ui, x, y, &[Some(g.wnd), g.left, g.showroom_wnd(), g.trade.as_ref().map(|t| t.wnd)]));
            if self.held.is_none() && garage_top && self.garage.as_mut().is_some_and(|g| g.press(ui, x, y)) {
                return false;
            }
            let chars_top = self.chars.as_ref().is_some_and(|c| on_top(ui, x, y, &[Some(c.wnd)]));
            if self.held.is_none() && chars_top && self.chars.as_mut().is_some_and(|c| c.shown(ui) && c.press(ui, x, y)) {
                return false;
            }
            self.pressed = self.button_at(ui, x, y);
            if self.in_shop() && self.held.is_none() && self.shop.as_mut().is_some_and(|s| s.scroll_press(ui, x, y)) {
                return false;
            }
            if self.in_shop() && self.held.is_none() {
                if let Some(s) = self.shop.as_ref() {
                    self.row_pressed = s.row_at(ui, x, y).map(|(i, _)| i);
                    self.mode_pressed = s.mode_at(ui, x, y);
                }
            }
            if self.held.is_none() {
                if let Some((owner, _, _)) = self.grid_at(ui, x, y) {
                    if self.grid_mut(owner).is_some_and(|g| g.scroll_press(ui, x, y)) {
                        self.update_bunches(ui, drive, game);
                        return false;
                    }
                }
                if let Some((owner, gx, gy)) = self.grid_at(ui, x, y) {
                    let g = self.grid_mut(owner).unwrap();
                    let cell = g.to_cell(gx, gy);
                    let found = g.item_at(cell).map(|item| (item, g.items.iter().find(|(it, _)| it.obj == item.obj).and_then(|(_, i)| i.clone())));
                    // Предмет ящика, от которого машина уехала (сеть), не берётся.
                    if let Some((item, icon)) = found.filter(|(it, _)| !(owner == GROUND && self.far.contains(&it.obj))) {
                        self.held = Some(Held { from: owner, slot: None, item, icon, started: false, press: (x, y) });
                    }
                }
            }
            // Гнездо с частью (`DragDropItemsWnd::OnMouseButton0` → `CreateDragSlotFromWndPt`): кабину и
            // кузов так не снять (`CanChangeItem`).
            if self.held.is_none() {
                if let Some(i) = self.slots.at(ui, x, y) {
                    let s = &self.slots.list[i];
                    if let (Some(obj), false) = (s.obj, crate::garage::is_main_part(&s.slot)) {
                        let item = drive.script.as_ref().and_then(|sc| sc.shared.borrow().world.repo_item(obj));
                        if let Some(item) = item {
                            let icon = drive.script.as_ref().and_then(|sc| sc.shared.borrow().world.get(obj).and_then(|e| ui.icon(&e.prototype)));
                            self.held = Some(Held { from: s.vehicle, slot: Some(s.slot.clone()), item, icon, started: false, press: (x, y) });
                        }
                    }
                }
            }
            return false;
        }
        // Отпущена.
        if let Some(q) = self.questlog.as_mut() {
            q.model_release();
            q.scroll_release();
        }
        if let Some(s) = self.shop.as_mut() {
            s.scroll_release();
        }
        for g in [self.ground.as_mut(), self.counter.as_mut()].into_iter().flatten() {
            g.bar.release();
        }
        if let Some((_, v)) = self.video.as_mut() {
            v.release();
        }
        if let Some(npc) = self.bars.iter_mut().flatten().filter(|b| ui.wnds[b.wnd].parent.is_some()).find_map(|b| b.release(ui, x, y)) {
            self.begin_talk(ui, drive, npc);
            return false;
        }
        if self.cur_tab == Some("Journal") {
            if let Some(j) = self.journal.as_mut() {
                j.release(ui, x, y);
            }
        }
        if self.cur_tab == Some("Map") {
            let town = self.town_for_map(drive);
            let a = if self.map_local { self.local_map.as_mut().map(|m| m.release(ui, drive, game, town, x, y)) } else { self.global_map.as_mut().map(|g| g.release(ui, x, y)) };
            if let Some(a) = a {
                self.map_action(ui, drive, game, a);
            }
        }
        if self.cur_tab == Some("Questlog") {
            let click = self.questlog.as_mut().map(|q| q.release(ui, drive, game, x, y));
            // Кнопка метки (`OnBtnNavPointClick`): нет метки — поставить (игроком), есть — снять.
            if let (Some(click), Some(script)) = (click, drive.script.as_ref()) {
                match click {
                    super::journal::Click::AddPoint(quest, kind) => {
                        script.with_journal(|j, ctx| j.add_for_quest(ctx, ctx.level, kind, quest, true));
                    }
                    super::journal::Click::RemovePoint(np) => {
                        script.with_journal(|j, _| j.remove(np));
                    }
                    super::journal::Click::None => {}
                }
            }
            self.refresh(ui, drive, game);
        }
        if let Some(c) = self.chars.as_mut() {
            if let Some(super::vehicle::Action::Group(slot, g)) = c.release(ui, x, y) {
                weapon_group(drive, &slot, g);
                return false;
            }
        }
        if self.held.is_none() {
            let action = match (self.garage.as_mut(), drive.script.as_ref(), self.workshop_building, self.vehicle) {
                (Some(g), Some(script), Some(b), Some(v)) => g.release(ui, game, &script.shared.borrow().world, b, v, x, y),
                _ => None,
            };
            // Окно машин открылось или закрылось (`OnBuyVehicle`, `OnWorkshop`): окна — по местам.
            if self.garage.as_mut().is_some_and(|g| std::mem::take(&mut g.layout_changed)) {
                self.set_view(ui, drive.script.as_ref(), Some("Characteristic"));
            }
            if let Some(a) = action {
                self.garage_action(ui, drive, game, a);
                return false;
            }
        }
        let button = self.button_at(ui, x, y).filter(|&b| self.pressed == Some(b));
        self.pressed = None;
        let row = self.row_pressed.take();
        let mode = std::mem::take(&mut self.mode_pressed);
        if let Some(h) = self.held.clone() {
            if !h.started {
                // Щелчок по предмету: он едет за курсором до следующего щелчка.
                self.held.as_mut().unwrap().started = true;
                ui.play_control("SOUND_START_DRAG_ITEM", Some(false));
            } else {
                self.drop_held(ui, drive, game);
            }
            self.update_bunches(ui, drive, game);
            return false;
        }
        if self.in_shop() {
            // Вкладки магазина (`TabWnd`: кнопка вкладки — выбор).
            if let Some(i) = self.shop.as_ref().and_then(|s| s.tab_at(ui, x, y)) {
                if let Some(s) = self.shop.as_mut() {
                    s.select(ui, i);
                }
                self.refresh(ui, drive, game);
                self.update_bunches(ui, drive, game);
                return false;
            }
            let hit = self.shop.as_ref().map(|s| (s.row_at(ui, x, y), s.mode_at(ui, x, y)));
            if let Some((Some((i, proto)), _)) = &hit {
                if row == Some(*i) {
                    self.buy(ui, drive, game, proto);
                }
            }
            if let (Some((_, true)), true, Some(script)) = (&hit, mode, drive.script.as_ref()) {
                if let Some(s) = self.shop.as_mut() {
                    s.toggle_mode(ui, game, &script.shared.borrow().world);
                    // `OnModeBtnClicked`: режим пишется в профиль (`PP_WARELIST_MODE`).
                    let mut sh = script.shared.borrow_mut();
                    (sh.help.ware_full, sh.help.dirty) = (s.full, true);
                }
            }
        }
        if button.is_some() && button == self.exit {
            return self.escape(ui, drive);
        }
        // Вкладка (`OnTabBtnClick` → `SetCurTab`): в пути — снаряжение, характеристики, журналы, карта; в городе —
        // магазин или характеристики, мастерская или характеристики, бар, второе здание.
        if let Some(tab) = self.tab_at(ui, x, y) {
            if self.town.is_none() && matches!(tab, "Inventory" | "Characteristic" | "Questlog" | "Journal" | "Map") && self.cur_tab != Some(tab) {
                self.open_tab(ui, drive, game, tab);
            } else if self.town.is_some() && matches!(tab, "Questlog" | "Journal" | "Map") && self.cur_tab != Some(tab) {
                // В городе журнал заданий и журнал ложатся поверх площади (`SetCurTab` → `OnQuestLog`,
                // `OnJournal`) — так же, как по клавише.
                self.toggle_tab(ui, drive, game, tab);
            } else if tab == "Inventory" && self.shop_building.is_some() && !self.in_shop() {
                self.open_shop(ui, drive, game);
            } else if self.town.is_some() && ((tab == "Inventory" && self.shop_building.is_none()) || (tab == "Characteristic" && self.workshop_building.is_none())) && self.cur_tab != Some(tab) {
                self.set_view(ui, drive.script.as_ref(), Some(tab));
                self.refresh(ui, drive, game);
            } else if tab == "Characteristic" && self.workshop_building.is_some() && self.town.is_some() && !self.in_workshop() {
                self.set_view(ui, drive.script.as_ref(), Some("Characteristic"));
                println!("мастерская открыта");
                self.refresh(ui, drive, game);
            } else if matches!(tab, "Bar" | "AdditionalBuilding") && self.town.is_some() && self.cur_tab != Some(tab) {
                self.open_bar(ui, drive, tab);
            }
        }
        if button.is_some() && button == self.pick_all {
            self.pick_up_all(ui, drive, game);
        }
        false
    }

    /// Положить предмет из руки (`DragDropItemsWnd::Drop`): на клетки под ним, если встанет;
    /// иначе он возвращается на место.
    fn drop_held(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let Some(h) = self.held.take() else { return };
        // `DragDropItemsWnd::Drop` → `PlayDropSound`.
        if h.started {
            ui.play_control("SOUND_DROP_ITEM", Some(false));
        }
        // Сеть: пока предмет «земли» был в руке, машина уехала от его ящика — он возвращается на место.
        if h.from == GROUND && self.far.contains(&h.item.obj) {
            self.refresh(ui, drive, game);
            return;
        }
        // На гнездо машины (`ItemWnd::AddItem` после `GiveUpItem` источника).
        if let Some(i) = self.slots.at(ui, self.mouse.0, self.mouse.1) {
            let (vehicle, slot) = (self.slots.list[i].vehicle, self.slots.list[i].slot.clone());
            if self.slots.list[i].state == super::slots::State::Suitable {
                self.install(ui, drive, game, &h, vehicle, &slot);
            }
            self.refresh(ui, drive, game);
            return;
        }
        // `ShopWnd::OnDDDrop`: брошенное на видимую вкладку магазина, которая его не берёт, достаётся первой невидимой,
        // которая возьмёт, и магазин переключается на неё — орудие на окне товаров уходит на прилавок орудий (issue #69).
        let over_wares = self.in_shop() && self.shop.as_ref().is_some_and(|s| s.over_wares(ui, self.mouse.0, self.mouse.1));
        let to_counter = over_wares && self.counter_owner.is_some() && self.counter_takes(drive, h.item.obj);
        // Из гнезда — на склад (`ItemWnd::GiveUpItem`): на клетку кузова или «земли», или на прилавок —
        // продажа.
        if let (Some(slot), true, Some(c), Some(b), Some(script)) = (h.slot.clone(), to_counter, self.counter_owner, self.shop_building, drive.script.as_ref()) {
            self.select_shop_tab(ui, drive, game, super::shop::Tab::Guns);
            let mut sh = script.shared.borrow_mut();
            let who = sh.world.host();
            if crate::garage::sell_from_slot(game, &mut sh.world, who, b, c, h.from, &slot) {
                drop(sh);
                self.twinkle(TwinkleOf::Item(h.item.obj));
            }
            self.refresh(ui, drive, game);
            self.update_bunches(ui, drive, game);
            return;
        }
        if let Some(slot) = h.slot.clone() {
            let target = self.grid_at(ui, self.mouse.0, self.mouse.1).map(|(o, _, _)| o);
            let place = target.and_then(|o| self.grid_mut(o).and_then(|g| g.bunch).filter(|(_, s)| *s == Bunch::Suitable).map(|(b, _)| (o, (b.x0, b.y0))));
            let counter = self.counter_owner.filter(|_| self.counter_shown());
            if let (Some((to, origin)), Some(script)) = (place, drive.script.as_ref()) {
                let mut sh = script.shared.borrow_mut();
                if Some(to) == counter {
                    if let Some(b) = self.shop_building {
                        let who = sh.world.host();
                        if crate::garage::sell_from_slot(game, &mut sh.world, who, b, to, h.from, &slot) {
                            drop(sh);
                            self.twinkle(TwinkleOf::Item(h.item.obj));
                        }
                    }
                } else {
                    crate::garage::uninstall_to(&mut sh.world, h.from, &slot, to, origin);
                }
            }
            self.refresh(ui, drive, game);
            self.update_bunches(ui, drive, game);
            return;
        }
        // Брошен на окно товаров — продажа (`WareWnd::AddItem`); не товар окно не берёт — его берёт прилавок орудий.
        if over_wares && Some(h.from) == self.vehicle {
            if to_counter {
                self.select_shop_tab(ui, drive, game, super::shop::Tab::Guns);
                self.sell_to_counter(ui, drive, game, h.item.obj);
            } else {
                self.sell(ui, drive, game, h.item.obj);
            }
            return;
        }
        let target = self.grid_at(ui, self.mouse.0, self.mouse.1).map(|(o, _, _)| o);
        let place = target.and_then(|o| self.grid_mut(o).and_then(|g| g.bunch).filter(|(_, s)| *s == Bunch::Suitable).map(|(b, _)| (o, (b.x0, b.y0))));
        let counter = self.counter_owner.filter(|_| self.counter_shown());
        // Товар на прилавке орудий: прилавок его не берёт, берёт окно товаров (`OnDDDrop`).
        if counter.is_some() && target == counter && Some(h.from) == self.vehicle {
            let goods = drive.script.as_ref().is_some_and(|s| crate::shop::is_goods(&s.shared.borrow().world, h.item.obj));
            if goods && !self.counter_takes(drive, h.item.obj) && self.shop.as_ref().is_some_and(|s| s.tab_index(super::shop::Tab::Goods).is_some()) {
                self.select_shop_tab(ui, drive, game, super::shop::Tab::Goods);
                self.sell(ui, drive, game, h.item.obj);
                return;
            }
        }
        match place {
            // На прилавок — продажа (`GiveUpItem` кузова, `AddItem` прилавка).
            Some((to, _)) if Some(to) == counter => self.sell_to_counter(ui, drive, game, h.item.obj),
            // С прилавка в кузов — покупка на эту клетку.
            Some((to, origin)) if Some(h.from) == counter => self.buy_from_counter(ui, drive, game, h.item.obj, to, Some(origin)),
            Some((to, origin)) => {
                if let Some(script) = drive.script.as_ref() {
                    script.shared.borrow_mut().world.move_item(h.from, h.item.obj, to, origin);
                }
            }
            None => {}
        }
        self.refresh(ui, drive, game);
    }

    /// Действие мастерской или сделки (`GarageWnd::OnWndNotify`, `ZnayuKakProdatWnd::OnWndNotify`).
    fn garage_action(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, a: super::garage::Action) {
        use super::garage::Action;
        let (Some(script), Some(b), Some(v)) = (drive.script.as_ref(), self.workshop_building, self.vehicle) else { return };
        println!("мастерская: {a:?}");
        let who = script.shared.borrow().world.host();
        match a {
            Action::RefuelAll => crate::garage::max_refuel(&mut script.shared.borrow_mut().world, who, v),
            Action::RepairAll => crate::garage::max_repair(game, &mut script.shared.borrow_mut().world, who, b, v),
            Action::RechargeAll => crate::garage::max_recharge(game, &mut script.shared.borrow_mut().world, who, v),
            Action::Service(s, obj, units) => crate::garage::buy_service(game, &mut script.shared.borrow_mut().world, who, b, v, s, obj, units),
            Action::Buy(obj) => {
                // Сеть: сделку за кабину, кузов или машину ведёт один игрок (`netshop`, решение пользователя 26.10.2026).
                let key = {
                    let mut sh = script.shared.borrow_mut();
                    let sh = &mut *sh;
                    match crate::netshop::key_of(&sh.world, obj).filter(|_| sh.net_shop.on) {
                        Some(key) if sh.net_shop.mine() != Some(&key) => match sh.net_shop.lock(Some(key.clone())) {
                            Err(nick) => {
                                self.message = Some(crate::strings::trf("net.busy", &[("nick", &nick)]));
                                return;
                            }
                            Ok(()) if !sh.net_shop.host => {
                                self.pending_buy = Some((PendingBuy::Garage(obj), key, std::time::Instant::now()));
                                return;
                            }
                            Ok(()) => Some(key),
                        },
                        key => key,
                    }
                };
                let mut t = crate::garage::start_trade(game, &mut script.shared.borrow_mut().world, b, obj, v);
                if let Some(t) = t.as_mut() {
                    t.shop = self.shop_building;
                }
                if t.is_some() {
                    let mut sh = script.shared.borrow_mut();
                    sh.net_shop.trading = Some(b);
                    sh.net_shop.trade_obj = key.clone().map(|k| (k, obj));
                    drop(sh);
                    self.trade_key = key;
                    if let Some(g) = self.garage.as_mut() {
                        g.close_list(ui);
                    }
                    self.trade = t;
                    self.set_view(ui, drive.script.as_ref(), Some("Characteristic"));
                }
            }
            Action::Transfer(to_workshop) => {
                if let Some(t) = self.trade.as_ref() {
                    crate::garage::transfer_all(game, &mut script.shared.borrow_mut().world, t, to_workshop);
                }
            }
            Action::TradeCancel => self.trade_cancel(ui, drive),
            Action::WeaponGroup(slot, g) => weapon_group(drive, &slot, g),
            // `SkinsWnd::BuySkin`: тот же скин — сообщение, не хватает денег — сообщение, иначе −10 и скин остаётся.
            Action::BuySkin(skin, saved) => {
                let mut sh = script.shared.borrow_mut();
                let money = sh.world.money_of(sh.world.host());
                if skin == saved {
                    self.message = Some(ui.string("SkinAlreadySet"));
                } else if money < super::garage::SKIN_PRICE {
                    self.message = Some(ui.string("NotEnoughGold"));
                } else {
                    let who = sh.world.host();
                    sh.world.spend(who, super::garage::SKIN_PRICE);
                    drop(sh);
                    if let Some(g) = self.garage.as_mut() {
                        g.skin_bought(ui);
                    }
                    println!("мастерская: скин {skin} куплен");
                }
            }
            Action::TradeBuy => {
                // `CheckGold`, потом `CheckLeftItems`: остались предметы на продаваемой части — вопрос.
                let Some(t) = self.trade.as_ref() else { return };
                let sh = script.shared.borrow();
                let money = sh.world.money_of(sh.world.host());
                match crate::garage::trade_cost(game, &sh.world, t) {
                    Some(c) if c as i64 > money => self.message = Some(ui.string("NotEnoughGold")),
                    Some(_) if crate::garage::trade_left_items(game, &sh.world, t) => {
                        let id = match t.kind {
                            crate::garage::TradeKind::Vehicle => "LeftItemsInVehicle",
                            crate::garage::TradeKind::Cabin => "LeftItemsInCabin",
                            crate::garage::TradeKind::Basket => "LeftItemsInBasket",
                        };
                        self.question = Some(ui.string(id));
                    }
                    Some(_) => {
                        drop(sh);
                        self.trade_buy(ui, drive, game);
                    }
                    None => {}
                }
            }
        }
        self.refresh(ui, drive, game);
    }

    /// Сеть (`netshop`): замок предмета сделки. Гостю хост дал замок — сделка открывается, отказал — сообщение; сделка
    /// кончилась (купил, отменил, ушёл из города) — замок отпускается. Занятые другими кабины, кузова и машины прилавка —
    /// окну мастерской.
    fn net_trade(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let Some(script) = drive.script.as_ref() else { return };
        if !script.shared.borrow().net_shop.on {
            return;
        }
        if let Some(g) = self.garage.as_mut() {
            g.net = true;
        }
        if let Some((buy, key, asked)) = self.pending_buy.clone() {
            let (granted, denied, sold) = {
                let st = &script.shared.borrow().net_shop;
                (st.mine() == Some(&key), st.denied.clone(), st.sold)
            };
            if granted {
                self.pending_buy = None;
                match buy {
                    PendingBuy::Garage(obj) => self.garage_action(ui, drive, game, super::garage::Action::Buy(obj)),
                    PendingBuy::Counter(obj, vehicle, origin) => self.buy_from_counter(ui, drive, game, obj, vehicle, origin),
                    PendingBuy::Slot(obj, vehicle, slot) => self.buy_into_slot(ui, drive, game, obj, vehicle, &slot),
                    PendingBuy::Ware(proto) => self.buy(ui, drive, game, &proto),
                }
                // Покупка не состоялась (ушёл из магазина, место заняли) — замок не нужен.
                if crate::netshop::quick(&key) && script.shared.borrow().net_shop.mine() == Some(&key) {
                    let _ = script.shared.borrow_mut().net_shop.lock(None);
                }
            } else if sold {
                self.pending_buy = None;
                script.shared.borrow_mut().net_shop.sold = false;
                self.message = Some(crate::strings::tr(if key.counter == crate::netshop::WARES { "net.sold_out" } else { "net.bought" }).into());
            } else if let Some(nick) = denied {
                self.pending_buy = None;
                script.shared.borrow_mut().net_shop.denied = None;
                self.message = Some(crate::strings::trf("net.busy", &[("nick", &nick)]));
            } else if asked.elapsed().as_secs_f32() > 3.0 {
                self.pending_buy = None;
                let _ = script.shared.borrow_mut().net_shop.lock(None);
                self.message = Some(crate::strings::tr("net.no_reply").into());
            }
        }
        if self.trade.is_none() && self.trade_key.is_some() {
            self.trade_key = None;
            let mut sh = script.shared.borrow_mut();
            sh.net_shop.trading = None;
            sh.net_shop.trade_obj = None;
            let _ = sh.net_shop.lock(None);
        }
        if let (Some(g), Some(b)) = (self.garage.as_mut(), self.workshop_building) {
            let sh = script.shared.borrow();
            g.busy.clear();
            for c in [crate::world::Counter::CabinsAndBaskets, crate::world::Counter::Vehicles] {
                let Some(cid) = sh.world.counters.get(&(b, c)) else { continue };
                for it in sh.world.repos.get(cid).map(|r| r.items.as_slice()).unwrap_or_default() {
                    if let Some(nick) = crate::netshop::key_of(&sh.world, it.obj).and_then(|k| sh.net_shop.held_by(&k).map(str::to_string)) {
                        g.busy.insert(it.obj, nick);
                    }
                }
            }
        }
    }

    /// Ответ на вопрос окна: «Да» (1) — покупка.
    pub fn answer(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, yes: bool) {
        if yes && self.trade.is_some() {
            self.trade_buy(ui, drive, game);
        }
        self.refresh(ui, drive, game);
    }

    /// Купить по сделке (`Buy`) и вернуться в мастерскую (`FinishTrade`).
    fn trade_buy(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let (Some(script), Some(t)) = (drive.script.as_ref(), self.trade.take()) else { return };
        let who = script.shared.borrow().world.host();
        let done = {
            let sh = &mut *script.shared.borrow_mut();
            crate::garage::trade_buy(game, &mut sh.world, &mut sh.rand, who, &t)
        };
        match done {
            Ok(()) => {
                println!("мастерская: куплено");
                // Купленная машина — теперь машина игрока, окно машин закрывается
                // (`WorkshopVehicleWnd::OnFinishTrade`); бой пересоберёт её на следующем кадре.
                if t.kind == crate::garage::TradeKind::Vehicle {
                    self.vehicle = script.shared.borrow().world.player_vehicle();
                    if let Some(g) = self.garage.as_mut() {
                        g.showroom_open = false;
                    }
                }
            }
            Err(why) => {
                if !why.is_empty() {
                    self.message = Some(ui.string(why));
                }
                self.trade = Some(t);
                return;
            }
        }
        self.held = None;
        // Машина куплена — окно машин уходит, справа снова мастерская (`OnWorkshop`); кабина или кузов — уходят только
        // панели сделки (`OnFinishTrade`), мастерская под ними остаётся на месте.
        if t.kind == crate::garage::TradeKind::Vehicle {
            self.set_view(ui, drive.script.as_ref(), Some("Characteristic"));
        } else {
            self.finish_trade(ui);
        }
    }

    /// `MotherPanel::OnFinishTrade`: уходят панели сделки (`m_secondPanelLevel`), остальное остаётся.
    fn finish_trade(&mut self, ui: &mut Ui) {
        for slot in [Slot::TradeRight, Slot::TradeLeft, Slot::TradeCommon] {
            self.remove_panel_by_slot(ui, slot);
        }
        self.bags_shown = false;
    }

    /// Отменить сделку (`Cancel`): всё на места, обратно в мастерскую.
    fn trade_cancel(&mut self, ui: &mut Ui, drive: &Drive) {
        self.cancel_trade(ui, drive.script.as_ref());
    }

    fn cancel_trade(&mut self, ui: &mut Ui, script: Option<&crate::script::Script>) {
        let Some(script) = script else { return };
        let Some(t) = self.trade.take() else { return };
        crate::garage::trade_cancel(&mut script.shared.borrow_mut().world, &t);
        self.held = None;
        self.finish_trade(ui);
    }

    /// Поставить предмет из руки в гнездо: со склада или другого гнезда — `garage::install`, с
    /// прилавка — покупка прямо в гнездо; отказ — окно сообщения.
    fn install(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, h: &Held, vehicle: i32, slot: &str) {
        let Some(script) = drive.script.as_ref() else { return };
        let counter = self.counter_owner.filter(|_| self.counter_shown());
        if Some(h.from) == counter && h.slot.is_none() && self.shop_building.is_some() {
            self.buy_into_slot(ui, drive, game, h.item.obj, vehicle, slot);
            return;
        }
        let done = {
            let mut sh = script.shared.borrow_mut();
            crate::garage::install(game, &mut sh.world, vehicle, slot, h.item.obj, self.town.is_some())
        };
        if let Err(why) = done {
            if !why.is_empty() {
                self.message = Some(ui.string(why));
            }
        }
    }

    /// Купить предмет прилавка орудий прямо в гнездо (`garage::buy_into_slot`); в сети — по замку хоста, как покупка в
    /// кузов (`net_quick`, №217: без него гость покупал мимо «кто первый, тот и купил»).
    fn buy_into_slot(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, obj: i32, vehicle: i32, slot: &str) {
        let (Some(script), Some(b), Some(c)) = (drive.script.as_ref(), self.shop_building, self.counter_owner) else { return };
        let who = script.shared.borrow().world.host();
        let key = crate::netshop::key_of(&script.shared.borrow().world, obj);
        if let Some(key) = key.as_ref() {
            let check = {
                let sh = script.shared.borrow();
                let w = &sh.world;
                let price = crate::shop::object_sell_price(game, w, b, obj);
                if !crate::garage::fits_slot(game, w, vehicle, slot, obj) || price < 0 {
                    Err("")
                } else if price as i64 > w.money_of(who) {
                    Err("NotEnoughGold")
                } else {
                    Ok(())
                }
            };
            if !self.net_quick(ui, drive, game, check, PendingBuy::Slot(obj, vehicle, slot.to_string()), key) {
                return;
            }
        }
        let done = crate::garage::buy_into_slot(game, &mut script.shared.borrow_mut().world, who, b, c, obj, vehicle, slot);
        if let Some(key) = key.as_ref() {
            self.net_quick_done(drive, key, done.is_ok());
        }
        if let Err(why) = done {
            if !why.is_empty() {
                self.message = Some(ui.string(why));
            }
        }
        self.refresh(ui, drive, game);
    }

    /// Купить предмет прилавка в кузов (на клетку или на первое свободное место); отказ — окно
    /// сообщения.
    fn buy_from_counter(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, obj: i32, vehicle: i32, origin: Option<(i32, i32)>) {
        let (Some(script), Some(b), Some(c)) = (drive.script.as_ref(), self.shop_building, self.counter_owner) else { return };
        let who = script.shared.borrow().world.host();
        let key = crate::netshop::key_of(&script.shared.borrow().world, obj);
        if let Some(key) = key.as_ref() {
            let check = crate::shop::can_buy_from_counter(game, &script.shared.borrow().world, who, b, c, obj, vehicle, origin).map(|_| ());
            if !self.net_quick(ui, drive, game, check, PendingBuy::Counter(obj, vehicle, origin), key) {
                return;
            }
        }
        let done = crate::shop::buy_from_counter(game, &mut script.shared.borrow_mut().world, who, b, c, obj, vehicle, origin);
        if let Some(key) = key.as_ref() {
            self.net_quick_done(drive, key, done.is_ok());
        }
        if done.is_ok() && origin.is_none() {
            self.twinkle(TwinkleOf::Item(obj));
        }
        if let Err(why) = done {
            if !why.is_empty() {
                self.message = Some(ui.string(why));
            }
        }
        self.refresh(ui, drive, game);
        self.update_bunches(ui, drive, game);
    }

    /// Сеть (`netshop`): покупка с прилавка орудий или штуки товара — «кто первый, тот и купил». `true` — покупать
    /// сейчас: одиночная игра, хост (кроме предмета, который держит гость) или хост уже дал гостю замок; иначе гость
    /// просит замок и покупка ждёт ответа (`net_trade`). Отказ проверок `check` — сразу сообщением, без просьбы.
    fn net_quick(&mut self, ui: &Ui, drive: &Drive, game: &Game, check: Result<(), crate::shop::Refusal>, buy: PendingBuy, key: &crate::netshop::Key) -> bool {
        let Some(script) = drive.script.as_ref() else { return true };
        let mut sh = script.shared.borrow_mut();
        let sh = &mut *sh;
        let st = &mut sh.net_shop;
        if !st.on || st.mine() == Some(key) {
            return true;
        }
        // Товар держат по штуке: хост покупает, если штук больше, чем держат гости; гостю отвечает хост.
        let held = if key.counter == crate::netshop::WARES {
            let stock = if st.host { sh.world.shops.get(&key.building).map_or(0, |s| s.amount(game, &key.proto)) } else { u32::MAX };
            st.held_by(key).filter(|_| stock <= st.reserved(key))
        } else {
            st.held_by(key)
        };
        if let Some(nick) = held {
            self.message = Some(crate::strings::trf("net.busy", &[("nick", &nick)]));
            return false;
        }
        if st.host {
            return true;
        }
        if let Err(why) = check {
            if !why.is_empty() {
                self.message = Some(ui.string(why));
            }
            return false;
        }
        if self.pending_buy.is_none() && st.lock(Some(key.clone())).is_ok() {
            self.pending_buy = Some((buy, key.clone(), std::time::Instant::now()));
        }
        false
    }

    /// Сеть: покупка по замку гостя сделана — замок снимет хост, приняв сделку; не вышло — отпустить его.
    fn net_quick_done(&mut self, drive: &Drive, key: &crate::netshop::Key, done: bool) {
        let Some(script) = drive.script.as_ref() else { return };
        let mut sh = script.shared.borrow_mut();
        let st = &mut sh.net_shop;
        if st.on && !st.host && st.mine() == Some(key) {
            if done {
                st.forget_quick();
            } else {
                let _ = st.lock(None);
            }
        }
    }

    /// Продать орудие или гаджет из кузова на прилавок; места на прилавке нет — «NotEnoughSpace».
    fn sell_to_counter(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, obj: i32) {
        let (Some(script), Some(b), Some(c), Some(v)) = (drive.script.as_ref(), self.shop_building, self.counter_owner, self.vehicle) else { return };
        let who = script.shared.borrow().world.host();
        let done = crate::shop::sell_to_counter(game, &mut script.shared.borrow_mut().world, who, b, c, v, obj);
        if done {
            self.twinkle(TwinkleOf::Item(obj));
        }
        if !done && self.counter_takes(drive, obj) {
            self.message = Some(ui.string("NotEnoughSpace"));
        }
        self.refresh(ui, drive, game);
        self.update_bunches(ui, drive, game);
    }

    /// `SetItemToTwinkle`: предмет склада (`RepositoryWnd::AddItem` — пришёл быстрым переносом или продан на прилавок)
    /// или строка товара (`WareWnd::AddItem`) мигает.
    fn twinkle(&mut self, of: TwinkleOf) {
        self.twinkles.push(Twinkle { of, ms: None, hidden: false });
    }

    /// Предмет спрятан фазой мигания.
    fn twinkle_hidden(&self, obj: i32) -> bool {
        self.twinkles.iter().any(|t| t.hidden && t.of == TwinkleOf::Item(obj))
    }

    /// `OnNewFrame` → `TwinkleItem` на `dt` мс по таймеру без замедления: цели нет на экране — ждёт, не начав; первая
    /// половина каждого периода — спрятана, после всех периодов — на виду, и мигание снято.
    pub fn tick_twinkles(&mut self, ui: &mut Ui, dt: f32) {
        if self.twinkles.is_empty() {
            return;
        }
        let shown: std::collections::HashSet<i32> = self.all_grids().flat_map(|(_, g)| g.items.iter().map(|(it, _)| it.obj)).collect();
        for t in &mut self.twinkles {
            let here = match &t.of {
                TwinkleOf::Item(obj) => shown.contains(obj),
                TwinkleOf::Ware(proto) => self.shop.as_ref().is_some_and(|s| s.show_row(ui, proto, !t.hidden)),
            };
            if !here {
                continue;
            }
            let ms = t.ms.map_or(0.0, |m| m + dt);
            t.ms = Some(ms);
            t.hidden = ms < TWINKLE_PERIOD * TWINKLES && (ms / (TWINKLE_PERIOD * 0.5)) as i32 % 2 == 0;
            if let (TwinkleOf::Ware(proto), Some(s)) = (&t.of, self.shop.as_ref()) {
                s.show_row(ui, proto, !t.hidden);
            }
        }
        self.twinkles.retain(|t| t.ms.is_none_or(|m| m < TWINKLE_PERIOD * TWINKLES));
    }

    /// Окно закрылось: мигание обрывается, строки товаров — на виду.
    fn stop_twinkles(&mut self, ui: &mut Ui) {
        for t in self.twinkles.drain(..) {
            if let (TwinkleOf::Ware(proto), Some(s)) = (&t.of, self.shop.as_ref()) {
                s.show_row(ui, proto, true);
            }
        }
    }

    /// Правая кнопка (`RepositoryWnd::OnMouseButton1` → быстрый перенос): предмет — в другую
    /// сетку, на первое свободное место.
    pub fn quick_move(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        if self.held.is_some() {
            return;
        }
        let (x, y) = self.mouse;
        let Some((owner, gx, gy)) = self.grid_at(ui, x, y) else { return };
        let g = self.grid_mut(owner).unwrap();
        let Some(item) = g.item_at(g.to_cell(gx, gy)) else { return };
        if owner == GROUND && self.far.contains(&item.obj) {
            return;
        }
        // В магазине (`ShopWnd::OnDDItemQuickDrop`): предмет прилавка — в кузов; из кузова товар —
        // в окно товаров, орудие и гаджет — на прилавок, и магазин переключается на ту вкладку.
        if self.in_shop() {
            if Some(owner) == self.counter_owner {
                if let Some(v) = self.vehicle {
                    self.buy_from_counter(ui, drive, game, item.obj, v, None);
                }
                return;
            }
            let goods = drive.script.as_ref().is_some_and(|s| crate::shop::is_goods(&s.shared.borrow().world, item.obj));
            if goods {
                self.select_shop_tab(ui, drive, game, super::shop::Tab::Goods);
                self.sell(ui, drive, game, item.obj);
            } else if self.counter_owner.is_some() && self.counter_takes(drive, item.obj) {
                self.select_shop_tab(ui, drive, game, super::shop::Tab::Guns);
                self.sell_to_counter(ui, drive, game, item.obj);
            }
            return;
        }
        let to = if owner == GROUND { self.vehicle.unwrap_or(-1) } else { GROUND };
        if let Some(script) = drive.script.as_ref() {
            let mut sh = script.shared.borrow_mut();
            let w = &mut sh.world;
            let spot = w.repos.get(&to).and_then(|r| {
                let mut probe = r.clone();
                probe.add(i32::MAX, item.size, 0).then(|| probe.items.last().map(|it| it.origin)).flatten()
            });
            if let Some(origin) = spot {
                w.move_item(owner, item.obj, to, origin);
                drop(sh);
                self.twinkle(TwinkleOf::Item(item.obj));
            }
        }
        self.refresh(ui, drive, game);
        self.update_bunches(ui, drive, game);
    }

    /// Купить штуку товара строки (`WareList::SellWare`): отказ — окно сообщения.
    fn buy(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, proto: &str) {
        let (Some(script), Some(b), Some(v)) = (drive.script.as_ref(), self.shop_building, self.vehicle) else { return };
        let who = script.shared.borrow().world.host();
        let key = crate::netshop::ware_key(b, proto);
        let check = crate::shop::can_sell_to_player(game, &script.shared.borrow().world, who, b, proto, v);
        if !self.net_quick(ui, drive, game, check, PendingBuy::Ware(proto.to_string()), &key) {
            return;
        }
        let done = crate::shop::sell_to_player(game, &mut script.shared.borrow_mut().world, who, b, proto, v);
        self.net_quick_done(drive, &key, done.is_ok());
        if let Ok(obj) = done {
            self.twinkle(TwinkleOf::Item(obj));
        }
        if let Err(why) = done {
            if !why.is_empty() {
                self.message = Some(ui.string(why));
            }
        }
        if let Some(s) = self.shop.as_mut() {
            s.rebuild(ui, game, &script.shared.borrow().world);
        }
        self.refresh(ui, drive, game);
    }

    /// Продать предмет кузова в магазин: только товар (`GOODS`); прочее остаётся на месте.
    fn sell(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, obj: i32) {
        let (Some(script), Some(b), Some(v)) = (drive.script.as_ref(), self.shop_building, self.vehicle) else { return };
        {
            let mut sh = script.shared.borrow_mut();
            let sh = &mut *sh;
            let who = sh.world.host();
            let proto = sh.world.get(obj).map(|e| e.prototype.clone());
            if crate::shop::buy_from_player(game, &mut sh.world, &mut sh.rand, who, b, v, obj) {
                if let Some(proto) = proto {
                    self.twinkles.push(Twinkle { of: TwinkleOf::Ware(proto), ms: None, hidden: false });
                }
            }
        }
        if let Some(s) = self.shop.as_mut() {
            s.rebuild(ui, game, &script.shared.borrow().world);
        }
        self.refresh(ui, drive, game);
        self.update_bunches(ui, drive, game);
    }

    /// «Взять всё» (`GroundWnd::PickUpAll`): не всё влезло — окно сообщения «Недостаточно места
    /// в кузове» (`RunMsgBoxDlg` с кнопкой «ОК»).
    pub fn pick_up_all(&mut self, ui: &mut Ui, drive: &Drive, game: &Game) {
        let (Some(script), Some(v)) = (drive.script.as_ref(), self.vehicle) else { return };
        if self.pick_all.is_some_and(|b| ui.wnds[b].style & super::WS_DISABLE != 0) {
            return;
        }
        let (all, added) = script.shared.borrow_mut().world.ground_pick_all(v, &self.far);
        if all != added {
            self.message = Some(ui.string("NotEnoughSpace"));
        }
        self.refresh(ui, drive, game);
    }

    /// Колесо мыши над «землёй» — прокрутка (`OnMouseWheel`), по клетке за щелчок.
    pub fn wheel(&mut self, ui: &mut Ui, drive: &Drive, game: &Game, steps: f32) {
        let (x, y) = self.mouse;
        match self.cur_tab {
            Some("Questlog") => {
                if let Some(q) = self.questlog.as_mut() {
                    q.wheel(ui, x, y, steps);
                }
                return;
            }
            Some("Journal") => {
                if let Some(j) = self.journal.as_mut() {
                    j.wheel(ui, x, y, steps);
                }
                return;
            }
            Some("Map") => {
                if let Some(m) = self.local_map.as_mut().filter(|_| self.map_local) {
                    m.wheel(ui, x, y, steps);
                }
                return;
            }
            _ => {}
        }
        if let Some(g) = self.garage.as_mut().filter(|g| g.shown(ui)) {
            g.wheel(ui, x, y, steps);
        }
        if self.in_shop() && self.shop.as_mut().is_some_and(|s| s.wheel(ui, x, y, steps)) {
            return;
        }
        if let Some((o, _, _)) = self.grid_at(ui, x, y).filter(|(o, _, _)| *o == GROUND || Some(*o) == self.counter_owner) {
            if let Some(g) = self.grid_mut(o) {
                let h = ui.wnds[g.wnd].bounds.h;
                g.set_scroll(g.scroll - steps * g.cell, h);
            }
        }
        self.update_bunches(ui, drive, game);
    }

    /// Свои рисунки окна поверх фона (`OnPaint` сеток и кнопок).
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        // Рисуется всё, что сейчас на экране (`OnPaint` окна), в том числе уезжающее после смены вкладки или закрытия
        // панели: содержимое уходит вместе с окном, а не в момент нажатия.
        for b in self.bars.iter().flatten() {
            b.paint(ui, id, original, clipped, self.mouse, out);
        }
        if let Some((owner, g)) = self.all_grids().find(|(_, g)| g.wnd == id) {
            if std::env::var_os("EXM_DEBUG_PANELS").is_some() {
                eprintln!("сетка {} владельца {owner}: окно {} под {:?}", g.wnd, ui.wnds[id].name, ui.wnds[id].parent.map(|p| ui.wnds[p].name.clone()));
            }
            self.paint_grid(ui, owner, g, original, clipped, out);
        }
        if let Some(q) = self.questlog.as_ref() {
            q.paint(ui, id, original, clipped, self.mouse, out);
        }
        if let Some(j) = self.journal.as_ref() {
            j.paint(ui, id, original, clipped, self.mouse, out);
        }
        if let Some(m) = self.local_map.as_ref() {
            m.paint(ui, id, original, clipped, self.mouse, out);
        }
        if let Some(g) = self.global_map.as_ref() {
            g.paint(ui, id, original, clipped, self.mouse, out);
        }
        if let Some(g) = self.garage.as_ref() {
            g.paint(ui, id, original, clipped, self.mouse, out);
        }
        if let Some(c) = self.chars.as_ref() {
            c.paint(ui, id, original, clipped, self.mouse, out);
        }
        let hidden = self.held.as_ref().filter(|h| h.started).and_then(|h| Some((h.from, h.slot.as_deref()?)));
        self.slots.paint(ui, id, original, clipped, hidden, out);
        if let Some(s) = self.shop.as_ref() {
            s.paint(ui, id, original, clipped, self.mouse, self.row_pressed, out);
        }
        if let Some(tab) = self.tabs.iter().find(|t| t.wnd == id) {
            // `MotherPanelTabButton::UpdateTex`: картинка режима (город или путь), выбранная или нет.
            let in_town = self.town.is_some() && tab.town.is_some() && match tab.tab {
                "Inventory" | "Characteristic" | "Bar" | "AdditionalBuilding" => true,
                _ => false,
            };
            let images = if in_town { tab.town.as_ref() } else { tab.field.as_ref().or(tab.town.as_ref()) };
            let selected = self.cur_tab == Some(tab.tab);
            if let Some(tex) = images.and_then(|i| i[if selected { 0 } else { 1 }].clone()) {
                let w = &ui.wnds[id];
                ui.imaged(original, clipped, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), 0xFFFF_FFFF, Some(tex), [0.0, 0.0, 1.0, 1.0], out);
            }
        }
        if let Some(images) = self.buttons.get(&id) {
            // `ButtonWnd` с картинками: обычная, нажатая, под мышью, выключенная.
            let w = &ui.wnds[id];
            let r = ui.screen_rect(id);
            let inside = self.mouse.0 >= r.x && self.mouse.1 >= r.y && self.mouse.0 < r.x + r.w && self.mouse.1 < r.y + r.h;
            let state = if w.style & super::WS_DISABLE != 0 {
                3
            } else if inside && self.pressed == Some(id) {
                1
            } else if inside {
                2
            } else {
                0
            };
            let tex = images[state].clone().or_else(|| images[0].clone());
            if tex.is_some() {
                ui.imaged(original, clipped, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), 0xFFFF_FFFF, tex, [0.0, 0.0, 1.0, 1.0], out);
            }
        }
    }

    fn paint_grid(&self, ui: &Ui, owner: i32, g: &Grid, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let white = 0xFFFF_FFFF;
        // `DrawGrid`: у кузова — клетки поля по одной, у «земли» — одна плитка с повтором.
        if g.izvrat {
            for y in 0..g.size.1 {
                for x in 0..g.size.0 {
                    if g.cell_open(x, y) {
                        ui.imaged(original, clipped, &g.to_wnd(Bounds::new(x, y, 1, 1)), white, self.cell_tex[0].clone(), [0.0, 0.0, 1.0, 1.0], out);
                    }
                }
            }
        } else {
            let h = ui.wnds[g.wnd].bounds.h - g.edges[1] - g.edges[3];
            let frac = (g.scroll / g.cell).fract();
            let tiles = h / g.cell + frac;
            let r = Rect::new(g.edges[0], g.edges[1], ui.wnds[g.wnd].bounds.w - (g.edges[0] * 2.0 + g.scrollbar + g.edges[2]), h);
            ui.imaged(original, clipped, &r, white, self.cell_tex[0].clone(), [0.0, frac, g.size.0 as f32, tiles], out);
        }
        // `DrawUnsuitableBg`: при переносе чужие предметы под красным, кроме клеток под рукой.
        if let Some(h) = self.held.as_ref().filter(|h| h.started) {
            let bunch = g.bunch.map(|(b, _)| g.to_wnd(b));
            for (it, _) in &g.items {
                if it.obj == h.item.obj && owner == h.from {
                    continue;
                }
                for cx in 0..it.size.0 {
                    for cy in 0..it.size.1 {
                        let c = g.to_wnd(Bounds::new(it.origin.0 + cx, it.origin.1 + cy, 1, 1));
                        let hit = bunch.is_some_and(|b| overlap(&b, &c));
                        if !hit {
                            ui.imaged(original, clipped, &c, white, self.cell_tex[4].clone(), [0.0, 0.0, 1.0, 1.0], out);
                        }
                    }
                }
            }
        }
        // `DrawBunch`: под курсором — подсветка предмета, при переносе — зелёные или красные клетки.
        if let Some((b, state)) = g.bunch {
            match state {
                Bunch::Selected => ui.imaged(original, clipped, &g.to_wnd(b), white, self.cell_tex[1].clone(), [0.0, 0.0, b.w as f32, b.h as f32], out),
                _ => {
                    let tex = match state {
                        Bunch::Suitable | Bunch::OwnPlace => &self.cell_tex[2],
                        _ => &self.cell_tex[3],
                    };
                    for x in b.x0..b.x0 + b.w {
                        for y in b.y0..b.y0 + b.h {
                            if g.cell_open(x, y) {
                                ui.imaged(original, clipped, &g.to_wnd(Bounds::new(x, y, 1, 1)), white, tex.clone(), [0.0, 0.0, 1.0, 1.0], out);
                            }
                        }
                    }
                }
            }
        }
        // Рамка поля кузова: полосы и углы рамки `PaneInventory`.
        if g.izvrat {
            if let Some(frame) = ui.panes.get("PaneInventory").and_then(|p| p.frame[0]).map(|f| &ui.frames[f]) {
                for (t, r) in &g.frame {
                    ui.imaged(original, &Rect::new(0.0, 0.0, ui.width, ui.height), r, white, frame.textures[*t].clone(), [0.0, 0.0, 1.0, 1.0], out);
                }
            }
        }
        // Предметы (`GeomSlot`): иконка прототипа на своих клетках; взятый в руку — пусто.
        for (it, icon) in &g.items {
            if self.held.as_ref().is_some_and(|h| h.started && h.item.obj == it.obj && h.from == owner) || self.twinkle_hidden(it.obj) {
                continue;
            }
            let r = g.to_wnd(Bounds::new(it.origin.0, it.origin.1, it.size.0, it.size.1));
            ui.imaged(original, clipped, &r, white, icon.clone(), [0.0, 0.0, 1.0, 1.0], out);
            // Значки в правом нижнем углу (`GeomSlot::OnPaint`): «не подходит» — с краю, «не по
            // карману» — левее.
            // Сеть: ящик предмета позади — красная рамка (взять нельзя).
            if owner == GROUND && self.far.contains(&it.obj) {
                for e in [Rect::new(r.x, r.y, r.w, 2.0), Rect::new(r.x, r.y + r.h - 2.0, r.w, 2.0), Rect::new(r.x, r.y, 2.0, r.h), Rect::new(r.x + r.w - 2.0, r.y, 2.0, r.h)] {
                    ui.imaged(original, clipped, &e, FAR_FRAME, None, [0.0, 0.0, 1.0, 1.0], out);
                }
            }
            let (unfit, rich) = g.badges.get(&it.obj).copied().unwrap_or_default();
            for (n, on) in [(0, unfit), (1, rich)] {
                if on {
                    let b = Rect::new(r.x + r.w - BADGE * (n + 1) as f32, r.y + r.h - BADGE, BADGE, BADGE);
                    ui.imaged(original, clipped, &b, white, self.badge_tex[n].clone(), [0.0, 0.0, 1.0, 1.0], out);
                }
            }
        }
        // Полоса прокрутки (`m_scrollVWnd` — ребёнок окна склада, поверх клеток); влезает всё — выключенная.
        if let (Some(bar), Some(p)) = (g.bar_rect(ui), g.pane.as_ref()) {
            let bar = Rect::new(bar.x - ui.screen_rect(g.wnd).x + original.x, bar.y - ui.screen_rect(g.wnd).y + original.y, bar.w, bar.h);
            g.bar.paint(ui, p, &bar, clipped, self.mouse, out);
        }
    }

    /// Поверх всего — предмет в руке, серединой у курсора.
    pub fn paint_over(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        if let Some(s) = self.shop.as_ref() {
            s.paint_over(ui, id, original, clipped, out);
        }
        if id != self.panel || !self.open {
            return;
        }
        if self.held.is_none() {
            super::iteminfo::paint(ui, &self.info, self.mouse, self.cursor_h, out);
        }
        let Some(h) = self.held.as_ref().filter(|h| h.started) else { return };
        let cell = self.grids().find(|(o, _)| *o == h.from).map_or(crate::ui::layout::get().cell, |(_, g)| g.cell);
        let (w, hh) = (h.item.size.0 as f32 * cell, h.item.size.1 as f32 * cell);
        let full = Rect::new(0.0, 0.0, ui.width, ui.height);
        ui.imaged(&full, &full, &Rect::new(self.mouse.0 - w * 0.5, self.mouse.1 - hh * 0.5, w, hh), 0xFFFF_FFFF, h.icon.clone(), [0.0, 0.0, 1.0, 1.0], out);
    }
}

/// Рамка предмета ящика вне досягаемости (сеть).
const FAR_FRAME: u32 = 0xFFE0_2020;

/// Встанет ли предмет из руки на клетки `origin` склада `owner` (`CanAddThingToPlace`).
fn fits(g: &Grid, h: &Held, owner: i32, origin: (i32, i32)) -> bool {
    let (w, hh) = h.item.size;
    for x in origin.0..origin.0 + w {
        for y in origin.1..origin.1 + hh {
            if !g.cell_open(x, y) {
                return false;
            }
            if let Some(it) = g.item_at((x, y)) {
                if !(owner == h.from && it.obj == h.item.obj) {
                    return false;
                }
            }
        }
    }
    true
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    w > 0.001 && h > 0.001
}

/// Кнопка группы оружия в окне машины игрока (`WeaponGroupButtonList::AddWeaponToGroup` →
/// `AddWeaponToWeaponGroup`): орудие гнезда — в группу `g`.
fn weapon_group(drive: &Drive, slot: &str, g: usize) {
    let Some(script) = drive.script.as_ref() else { return };
    let mut sh = script.shared.borrow_mut();
    let w = &mut sh.world;
    let has_gun = w.player_gun_slots().iter().any(|s| s == slot);
    let catalog = w.items.clone();
    w.weapon_groups.add(&catalog, slot, Some(g), has_gun);
}

/// Окно какого здания у вкладки: бар с барменом — первое (`BarDlg` gui 2), второе здание — второе (gui 3).
fn bar_index(tab: Option<&str>) -> usize {
    usize::from(tab != Some("Bar"))
}

#[cfg(test)]
mod tests;
