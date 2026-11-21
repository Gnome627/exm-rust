//! Магазин города (`ShopWnd`, `SaleWnd`, `WareWnd`, `WareList`, `WareItem` оригинала): правая
//! половина панели на вкладке «Инвентарь» в городе, слева — кабина и кузов игрока.
//!
//! Окно — `WorkshopWnd.xml`: картинка города, вкладки (`TabWnd` с кнопками-картинками 149×70 через
//! 17, `saleTabBtnSz`/`saleTabBtnSpace` раскладки HD) — «Товары» первой и выбрана при входе, за ней
//! «Оружие и гаджеты», если у магазина есть прилавок орудий (`SaleWnd::AddTabItem`). Выбранная
//! вкладка рисуется своей картинкой, прочие — «выключенной» (`AddTabWndPaneIzvrat`). Вкладка
//! орудий — сетка прилавка (`RepositoryWnd` типа «магазин»), её ведёт окно снаряжения
//! (`inventory.rs`). Вкладка товаров — список строк
//! по заготовке `wndItemPattern`: иконка, название, цена продажи городом, цена покупки, сколько
//! есть. Строки — все прототипы `GOODS` по номерам (у оригинала не больше 10, `MAX_WARE_ITEMS`; решение
//! пользователя 21.11.2026, №331: моды заводят больше — не влезающие в высоту списка из XML прокручиваются
//! полосой справа, строки на это время уже; влезающие — как у оригинала); в режиме «только продаваемое»
//! (`MODE_ONLY_SELLED`) — лишь то, что город вывозит и имеет. Режим переключает кнопка `btnMode`
//! и хранит профиль (`PP_WARELIST_MODE`: 0 — все, 1 — продаваемое).
//!
//! Строка активна (обычные картинки кнопки), если город товар продаёт и он есть; иначе все
//! состояния — картинка «выключено», но щелчок всё равно доходит: игрок покупает штуку, а отказ
//! объясняет окно сообщения. Продать — бросить товар из кузова на окно товаров или щёлкнуть по нему
//! правой кнопкой. Предмет кузова под мышью подсвечивает строку своего прототипа.

use super::{Rect, Sprite, Ui};
use crate::game::Game;
use crate::world::World;
use std::path::PathBuf;

/// Строк заводится сразу (`MAX_WARE_ITEMS` оригинала; больше — по мере надобности, №331) и промежуток между
/// ними (`WareList::AuxInfo::m_space`).
const MAX_ROWS: usize = 10;
const ROW_SPACE: f32 = 2.0;
/// Зазор между суженными строками и полосой прокрутки (№331).
const BAR_GAP: f32 = 4.0;
/// Подсветка строки прототипа под мышью (`m_markByPrototypeColor`).
const MARK_COLOR: u32 = 0x5500_7700;

/// Строка товара (`WareItem`): окна и прототип.
struct Row {
    wnd: usize,
    name: Option<usize>,
    ico: Option<usize>,
    cannot_sell: Option<usize>,
    cannot_buy: Option<usize>,
    buy: Option<usize>,
    sell: Option<usize>,
    amount: Option<usize>,
    proto: Option<String>,
    active: bool,
}

/// Вкладка магазина (`WorkshopTabType`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Goods,
    Guns,
}

pub struct ShopView {
    /// `wndWorkshop`, вкладки, окно товаров (`WareWnd`), список, кнопка режима, картинка города.
    pub wnd: usize,
    pub tab: Option<usize>,
    /// Заготовка сетки прилавка орудий (уже под `TabWnd`) и окно сетки, которое из неё сделало
    /// окно снаряжения.
    pub gun_pattern: Option<usize>,
    pub gun_wnd: Option<usize>,
    /// Вкладки этого магазина по порядку и выбранная.
    tabs: Vec<Tab>,
    pub cur: usize,
    /// Иконки вкладки орудий: выбрана и нет.
    guns_tab: [Option<PathBuf>; 2],
    ware: usize,
    list: usize,
    mode_btn: Option<usize>,
    town_picture: Option<usize>,
    rows: Vec<Row>,
    /// Картинки строки: обычная, нажатая, под мышью, выключенная.
    row_images: [Option<PathBuf>; 4],
    /// Иконки вкладки «Товары»: выбрана и нет.
    goods_tab: [Option<PathBuf>; 2],
    /// Все товары (`MODE_FULL`) или только продаваемые.
    pub full: bool,
    /// Магазин (номер здания) и прототип, строку которого подсветить.
    pub building: Option<i32>,
    pub mark: Option<String>,
    /// Заготовка строки (отцеплена): по ней заводятся строки сверх десяти и берутся исходные места столбцов.
    item: usize,
    /// Высота списка из XML — сколько видно без прокрутки (№331).
    view_h: f32,
    /// Значки-шапки столбцов (окно и исходная рамка): при прокрутке едут за столбцами.
    heads: Vec<(usize, Rect)>,
    /// Полоса прокрутки списка и её панель (`scrollPaneName` списка).
    bar: super::scroll::ScrollBar,
    bar_pane: Option<super::menu::ScrollPane>,
}

impl ShopView {
    /// Прототипы товаров в списке (модели окон для них читаются заранее — `Inventory::prefetch_models`).
    pub fn ware_prototypes(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().filter_map(|r| r.proto.as_deref())
    }

    /// Собрать окно из `WorkshopWnd.xml` (`SaleWnd::GameDataSetup`, `CreateTabItem`,
    /// `WareWnd::CreateFromPattern`, `WareItem::LoadPattern`) — отцепленным.
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<ShopView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "workshopwnd.xml"), panel)?;
        let tab = ui.find(wnd, "wndTab");
        // Заготовка сетки орудий — под `TabWnd` на то же место экрана (`CreateTabItem`).
        let gun_pattern = ui.find(wnd, "wndRepositoryTabItem");
        if let (Some(r), Some(t)) = (gun_pattern, tab) {
            ui.reparent(r, t);
        }
        let pattern = ui.find(wnd, "wndGoodsTabItem")?;
        let ware = ui.from_pattern(pattern, "WareWnd");
        ui.wnds[ware].style |= super::WS_IS_VISIBLE;
        // Список и подписи столбцов переезжают в окно товаров на те же места экрана.
        let list_pattern = ui.find(wnd, "wndWareList")?;
        // Панель полосы прокрутки (№331) — из заготовки: окно класса её атрибутов не наследует.
        let bar_pane = ui.wnds[list_pattern].attr("scrollPaneName").and_then(|n| super::menu::ScrollPane::load(game, n.trim()));
        let list = ui.from_pattern(list_pattern, "WareList");
        ui.reparent(list, ware);
        for name in ["btnMode", "wndSellPricesIco", "wndBuyPricesIco", "wndAmountsIco", "emboss_btnMode"] {
            if let Some(w) = ui.find(wnd, name).filter(|&w| ui.wnds[w].parent == Some(wnd)) {
                ui.reparent(w, ware);
            }
        }
        let mode_btn = ui.find(ware, "btnMode");
        // Окно товаров — рабочее окно вкладки: под `TabWnd`, на том же месте экрана.
        if let Some(t) = tab {
            ui.reparent(ware, t);
        }
        // Заготовка строки: кнопка и её семь окон, место кнопки — 0,0.
        let item = ui.find(wnd, "wndItemPattern")?;
        let parts = ["wndWareName", "wndWareIco", "wndCannotBuyIco", "wndCannotSellIco", "wndWareBuyPrice", "wndWareSellPrice", "wndWareAmount"];
        for name in parts {
            if let Some(w) = ui.find(wnd, name).filter(|&w| ui.wnds[w].parent == Some(wnd)) {
                ui.reparent(w, item);
            }
        }
        ui.detach(item);
        ui.wnds[item].bounds.x = 0.0;
        ui.wnds[item].bounds.y = 0.0;
        let row_images = {
            let w = &ui.wnds[item];
            ["btnImage", "btnImageDown", "btnImageIn", "btnImageDisabled"].map(|k| w.attr(k).and_then(|p| super::game_path(game, p)))
        };
        let rows = (0..MAX_ROWS).map(|_| Self::make_row(ui, item, list)).collect();
        let town_picture = ui.find(wnd, "wndTownPicture");
        let goods_tab = [ui.icon_at("Goods", 0), ui.icon_at("Goods", 1)];
        let guns_tab = [ui.icon_at("GunsAndGadgets", 0), ui.icon_at("GunsAndGadgets", 1)];
        let full = false;
        let view_h = ui.wnds[list].bounds.h;
        let heads = ["wndSellPricesIco", "wndBuyPricesIco", "wndAmountsIco"].iter().filter_map(|n| ui.find(ware, n)).map(|w| (w, ui.wnds[w].bounds)).collect();
        if std::env::var_os("EXM_DEBUG_PANELS").is_some() {
            eprintln!("магазин: список {} высотой {view_h}, полоса {:?}", ui.wnds[list].name, bar_pane.as_ref().map(|p| p.width()));
        }
        ui.detach(wnd);
        let mut view = ShopView {
            wnd,
            tab,
            gun_pattern,
            gun_wnd: None,
            tabs: vec![Tab::Goods],
            cur: 0,
            guns_tab,
            ware,
            list,
            mode_btn,
            town_picture,
            rows,
            row_images,
            goods_tab,
            full,
            building: None,
            mark: None,
            item,
            view_h,
            heads,
            bar: Default::default(),
            bar_pane,
        };
        view.update_mode_button(ui);
        Some(view)
    }

    /// Строка по заготовке (`WareItem::LoadPattern`): кнопка и её окна, отцепленная.
    fn make_row(ui: &mut Ui, item: usize, list: usize) -> Row {
        let r = ui.clone_under(item, "WareItem", list);
        ui.wnds[r].style |= super::WS_NOFRAME;
        for &c in ui.wnds[item].children.clone().iter().rev() {
            let class = ui.wnds[c].class.clone();
            ui.clone_under(c, &class, r);
        }
        ui.detach(r);
        Row {
            wnd: r,
            name: ui.find(r, "wndWareName"),
            ico: ui.find(r, "wndWareIco"),
            cannot_sell: ui.find(r, "wndCannotSellIco"),
            cannot_buy: ui.find(r, "wndCannotBuyIco"),
            buy: ui.find(r, "wndWareBuyPrice"),
            sell: ui.find(r, "wndWareSellPrice"),
            amount: ui.find(r, "wndWareAmount"),
            proto: None,
            active: false,
        }
    }

    /// Открыть магазин здания (`SetUpForWorkshop`): картинка города (`UpdateTownPicture`: по
    /// имени здания, города или `InventoryTown`) и строки.
    pub fn setup(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, town_name: &str) {
        self.building = Some(building);
        self.bar.set_pos(0.0);
        // Вкладки (`CreateTabItems`): товары всегда, орудия — если есть прилавок; выбрана первая.
        self.tabs = vec![Tab::Goods];
        if world.counter(building, crate::world::Counter::GunsAndGadgets).is_some() && self.gun_wnd.is_some() {
            self.tabs.push(Tab::Guns);
        }
        self.select(ui, 0);
        self.update_mode_button(ui);
        if let Some(p) = self.town_picture {
            let name = world.get(building).map(|e| e.name.clone()).unwrap_or_default();
            ui.wnds[p].image = ui.icon(&name).or_else(|| ui.icon(town_name)).or_else(|| ui.icon("InventoryTown"));
        }
        self.rebuild(ui, game, world);
    }

    /// Строки заново (`WareList::CreateItems`, `RecalcLayot`): по одной на прототип `GOODS` (у оригинала
    /// первые 10, у нас все — №331); в режиме продаваемого — только вывозимое и имеющееся. Строки встают
    /// сверху вниз через 2 точки, список растёт под последнюю; не влезающие в высоту списка из XML —
    /// прокрутка (`layout_scroll`).
    pub fn rebuild(&mut self, ui: &mut Ui, game: &Game, world: &World) {
        let Some(shop) = self.building.and_then(|b| world.shops.get(&b)) else { return };
        let goods: Vec<String> = crate::shop::goods(game, world);
        let shown: Vec<String> = goods.into_iter().filter(|g| self.full || shop.article(game, g).is_some_and(|a| a.sellable && a.amount > 0)).collect();
        while self.rows.len() < shown.len() {
            let row = Self::make_row(ui, self.item, self.list);
            self.rows.push(row);
        }
        let mut top = 0.0;
        for (i, row) in self.rows.iter_mut().enumerate() {
            let here = ui.wnds[row.wnd].parent == Some(self.list);
            match shown.get(i) {
                Some(proto) => {
                    if !here {
                        ui.wnds[row.wnd].parent = Some(self.list);
                        ui.wnds[self.list].children.push(row.wnd);
                    }
                    row.proto = Some(proto.clone());
                    ui.wnds[row.wnd].bounds.y = top;
                    top += ui.wnds[row.wnd].bounds.h + ROW_SPACE;
                    // `UpdateName`, `UpdateIco`: полное имя прототипа (`GetPrototypeFullName`: без
                    // него — само имя прототипа) и его иконка (номер 1).
                    if let Some(n) = row.name {
                        ui.wnds[n].caption = ui.model_names.get(proto).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| proto.clone());
                    }
                    if let Some(c) = row.ico {
                        ui.wnds[c].image = ui.icon_at(proto, 1);
                    }
                }
                None => {
                    row.proto = None;
                    if here {
                        ui.detach(row.wnd);
                    }
                }
            }
        }
        if !shown.is_empty() {
            ui.wnds[self.list].bounds.h = top - ROW_SPACE;
        }
        self.layout_scroll(ui, (top - ROW_SPACE).max(0.0));
        self.update(ui, game, world);
    }

    /// Прокрутка списка (№331, у оригинала нет): содержимое выше списка из XML — список этой высоты, полоса
    /// справа, строки уже на её ширину. Столбцы строк и шапки над ними сдвигаются серединами в той же доле,
    /// что строка (фон строки с разделителями растягивается), подписи не сжимаются. Влезает — всё на
    /// исходных местах.
    fn layout_scroll(&mut self, ui: &mut Ui, content: f32) {
        let pane_w = self.bar_pane.as_ref().map(|p| p.width());
        let scrolls = pane_w.is_some() && content > self.view_h + 0.001;
        self.bar.set_content(if scrolls { self.view_h } else { content }, content);
        let list_w = ui.wnds[self.list].bounds.w;
        let item_w = ui.wnds[self.item].bounds.w;
        let k = match pane_w.filter(|_| scrolls) {
            Some(w) => ((list_w - w - BAR_GAP) / item_w).clamp(0.1, 1.0),
            None => 1.0,
        };
        let shift = |r: Rect, origin: f32| -> f32 {
            let c = r.x + r.w * 0.5 - origin;
            origin + c * k - r.w * 0.5
        };
        if scrolls {
            ui.wnds[self.list].bounds.h = self.view_h;
        }
        self.place_rows(ui);
        let patterns: Vec<(String, Rect)> = ui.wnds[self.item].children.iter().map(|&c| (ui.wnds[c].name.clone(), ui.wnds[c].bounds)).collect();
        for row in self.rows.iter().filter(|r| r.proto.is_some()) {
            ui.wnds[row.wnd].bounds.w = item_w * k;
            for &c in &ui.wnds[row.wnd].children.clone() {
                if let Some((_, r)) = patterns.iter().find(|(n, _)| *n == ui.wnds[c].name) {
                    ui.wnds[c].bounds.x = shift(*r, 0.0);
                }
            }
        }
        let list_x = ui.wnds[self.list].bounds.x;
        for &(w, r) in &self.heads {
            ui.wnds[w].bounds.x = shift(r, list_x);
        }
    }

    /// Полоса прокрутки на экране (справа в списке, его высотой), если список прокручивается.
    fn bar_rect(&self, ui: &Ui) -> Option<Rect> {
        let p = self.bar_pane.as_ref().filter(|_| self.bar.enabled())?;
        let l = ui.screen_rect(self.list);
        Some(Rect::new(l.x + l.w - p.width(), l.y, p.width(), l.h))
    }

    /// Строки на места по сдвигу полосы.
    fn place_rows(&self, ui: &mut Ui) {
        let pos = self.bar.pos();
        let step = ui.wnds[self.item].bounds.h + ROW_SPACE;
        for (i, row) in self.rows.iter().filter(|r| r.proto.is_some()).enumerate() {
            ui.wnds[row.wnd].bounds.y = i as f32 * step - pos;
        }
    }

    /// Нажатие в полосе прокрутки. `true` — забрано.
    pub fn scroll_press(&mut self, ui: &mut Ui, x: f32, y: f32) -> bool {
        if !self.wares_shown(ui) {
            return false;
        }
        let (Some(bar), Some(p)) = (self.bar_rect(ui), self.bar_pane.as_ref()) else { return false };
        let hit = self.bar.press(p, &bar, x, y);
        self.place_rows(ui);
        hit
    }

    /// Мышь двигается: тянущийся бегунок — за ней.
    pub fn scroll_motion(&mut self, ui: &mut Ui, y: f32) {
        let (Some(bar), Some(p)) = (self.bar_rect(ui), self.bar_pane.as_ref()) else { return };
        if self.bar.motion(p, &bar, y) {
            self.place_rows(ui);
        }
    }

    pub fn scroll_release(&mut self) {
        self.bar.release();
    }

    /// Колесо над списком: по строке за щелчок. `true` — список прокручивается и мышь над ним.
    pub fn wheel(&mut self, ui: &mut Ui, x: f32, y: f32, steps: f32) -> bool {
        if !self.wares_shown(ui) || !self.bar.enabled() || !inside(&ui.screen_rect(self.list), x, y) {
            return false;
        }
        let step = ui.wnds[self.item].bounds.h + ROW_SPACE;
        self.bar.set_pos(self.bar.pos() - steps * step);
        self.place_rows(ui);
        true
    }

    /// Цены и запасы строк (`WareItem::OnNewFrame`): «продаёт» — цена города или пусто со значком
    /// «не продаёт», «покупает» — цена или пусто со значком, запас — число или «-»; строка активна,
    /// если город продаёт и товар есть.
    pub fn update(&mut self, ui: &mut Ui, game: &Game, world: &World) {
        let Some(b) = self.building else { return };
        for row in &mut self.rows {
            let Some(proto) = row.proto.as_deref() else { continue };
            let sell = crate::shop::town_sells_for(game, world, b, proto);
            let buy = crate::shop::town_buys_for(game, world, b, proto);
            let amount = world.shops.get(&b).map_or(0, |s| s.amount(game, proto));
            let price = |p: i32| if p >= 0 { p.to_string() } else { "-".into() };
            if let Some(w) = row.sell {
                ui.wnds[w].caption = if sell == crate::shop::NOT_SELLED { String::new() } else { price(sell) };
            }
            if let Some(w) = row.cannot_sell {
                ui.show(w, sell == crate::shop::NOT_SELLED);
            }
            if let Some(w) = row.buy {
                ui.wnds[w].caption = if buy == crate::shop::NOT_BUYED { String::new() } else { price(buy) };
            }
            if let Some(w) = row.cannot_buy {
                ui.show(w, buy == crate::shop::NOT_BUYED);
            }
            if let Some(w) = row.amount {
                ui.wnds[w].caption = if amount > 0 { amount.to_string() } else { "-".into() };
            }
            // Подсказка строки (`UpdateTooltip`): отказы города — «не покупает», затем через пробел «не продаёт».
            let mut tip = if buy == crate::shop::NOT_BUYED { ui.string("NotBuyedByTown") } else { String::new() };
            if sell == crate::shop::NOT_SELLED {
                let sep = if tip.is_empty() { "" } else { " " };
                tip = format!("{tip}{sep}{}", ui.string("NotSelledByTown"));
            }
            ui.wnds[row.wnd].tip = tip;
            row.active = sell >= 0 && amount > 0;
        }
    }

    /// Мигание строки (`WareList::TwinkleItem`): строка прототипа снимается со списка и возвращается (`RemoveChild`,
    /// `AddChild`); `false` — строки нет.
    pub fn show_row(&self, ui: &mut Ui, proto: &str, show: bool) -> bool {
        let Some(row) = self.rows.iter().find(|r| r.proto.as_deref() == Some(proto)) else { return false };
        let here = ui.wnds[row.wnd].parent == Some(self.list);
        if show && !here {
            ui.wnds[row.wnd].parent = Some(self.list);
            ui.wnds[self.list].children.push(row.wnd);
        } else if !show && here {
            ui.detach(row.wnd);
        }
        true
    }

    /// Кнопка режима (`UpdateModeButtonState`): «плюс» — показать все, «минус» — только продаваемые.
    fn update_mode_button(&self, ui: &mut Ui) {
        if let Some(b) = self.mode_btn {
            ui.wnds[b].pane = if self.full { "PaneMinusArrow1" } else { "PanePlusArrow1" }.to_string();
        }
    }

    /// Щелчок по кнопке режима (`OnModeBtnClicked`).
    pub fn toggle_mode(&mut self, ui: &mut Ui, game: &Game, world: &World) {
        self.full = !self.full;
        self.update_mode_button(ui);
        self.rebuild(ui, game, world);
    }

    /// Выбрать вкладку (`TabWnd::SetCurSel`): под `TabWnd` — только её рабочее окно.
    pub fn select(&mut self, ui: &mut Ui, i: usize) {
        let Some(t) = self.tab else { return };
        self.cur = i.min(self.tabs.len().saturating_sub(1));
        let cur = self.tabs[self.cur];
        for (w, on) in [(Some(self.ware), cur == Tab::Goods), (self.gun_wnd, cur == Tab::Guns)] {
            let Some(w) = w else { continue };
            let here = ui.wnds[w].parent == Some(t);
            if on && !here {
                ui.wnds[w].parent = Some(t);
                ui.wnds[t].children.push(w);
            } else if !on && here {
                ui.detach(w);
            }
        }
    }

    /// Выбранная вкладка.
    pub fn current(&self) -> Tab {
        self.tabs.get(self.cur).copied().unwrap_or(Tab::Goods)
    }

    /// Номер вкладки по виду, если она у этого магазина есть.
    pub fn tab_index(&self, tab: Tab) -> Option<usize> {
        self.tabs.iter().position(|&t| t == tab)
    }

    /// Кнопка вкладки в окне `TabWnd` (`GetButtonOrigin`: слева направо через промежуток).
    fn tab_rect(i: usize) -> Rect {
        Rect::new(i as f32 * (crate::ui::layout::get().sale_tab_btn.0 + crate::ui::layout::get().sale_tab_space), 0.0, crate::ui::layout::get().sale_tab_btn.0, crate::ui::layout::get().sale_tab_btn.1)
    }

    /// Кнопка вкладки под точкой экрана.
    pub fn tab_at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        let t = self.tab?;
        if ui.wnds[self.wnd].parent.is_none() {
            return None;
        }
        let o = ui.screen_rect(t);
        (0..self.tabs.len()).find(|&i| {
            let r = Self::tab_rect(i);
            inside(&Rect::new(o.x + r.x, o.y + r.y, r.w, r.h), x, y)
        })
    }

    /// Строка под точкой экрана интерфейса и её прототип.
    pub fn row_at(&self, ui: &Ui, x: f32, y: f32) -> Option<(usize, String)> {
        // Строки, срезанные рамкой прокручиваемого списка, мышь не ловят.
        if !self.wares_shown(ui) || (self.bar.enabled() && !inside(&ui.screen_rect(self.list), x, y)) {
            return None;
        }
        self.rows.iter().enumerate().find_map(|(i, r)| {
            let proto = r.proto.clone()?;
            (ui.wnds[r.wnd].parent.is_some() && ui.takes_mouse(r.wnd, x, y)).then_some((i, proto))
        })
    }

    pub fn mode_at(&self, ui: &Ui, x: f32, y: f32) -> bool {
        self.wares_shown(ui) && self.mode_btn.is_some_and(|b| inside(&ui.screen_rect(b), x, y))
    }

    /// Окно товаров на экране: магазин открыт и выбрана вкладка товаров.
    fn wares_shown(&self, ui: &Ui) -> bool {
        ui.wnds[self.wnd].parent.is_some() && ui.wnds[self.ware].parent.is_some()
    }

    /// Над окном товаров (сюда бросают товар на продажу).
    pub fn over_wares(&self, ui: &Ui, x: f32, y: f32) -> bool {
        self.wares_shown(ui) && inside(&ui.screen_rect(self.ware), x, y)
    }

    /// Свои рисунки: картинки строк по состоянию (`WareItem::GetBtnImages`), подсветка строки
    /// прототипа (`OnPaintOverChildren`) и кнопка вкладки «Товары» (`AddTabWndPaneIzvrat`).
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), pressed: Option<usize>, out: &mut Vec<Sprite>) {
        let white = 0xFFFF_FFFF;
        if id == self.list {
            if let (Some(bar), Some(p)) = (self.bar_rect(ui), self.bar_pane.as_ref()) {
                self.bar.paint(ui, p, &bar, clipped, mouse, out);
            }
        }
        if let Some((i, row)) = self.rows.iter().enumerate().find(|(_, r)| r.wnd == id) {
            let w = &ui.wnds[id];
            let local = Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h);
            let state = if !row.active {
                3
            } else if inside(original, mouse.0, mouse.1) && pressed == Some(i) {
                1
            } else if inside(original, mouse.0, mouse.1) {
                2
            } else {
                0
            };
            let tex = self.row_images[state].clone().or_else(|| self.row_images[0].clone());
            ui.imaged(original, clipped, &local, white, tex, [0.0, 0.0, 1.0, 1.0], out);
        }
        if Some(id) == self.tab {
            // Невыбранные — «выключенной» картинкой, выбранная — своей и поверх.
            let image = |t: Tab, sel: bool| {
                let set = if t == Tab::Goods { &self.goods_tab } else { &self.guns_tab };
                set[if sel { 0 } else { 1 }].clone()
            };
            for (i, &t) in self.tabs.iter().enumerate().filter(|(i, _)| *i != self.cur) {
                ui.imaged(original, clipped, &Self::tab_rect(i), white, image(t, false), [0.0, 0.0, 1.0, 1.0], out);
            }
            if let Some(&t) = self.tabs.get(self.cur) {
                ui.imaged(original, clipped, &Self::tab_rect(self.cur), white, image(t, true), [0.0, 0.0, 1.0, 1.0], out);
            }
        }
    }

    pub fn paint_over(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let Some(mark) = self.mark.as_deref() else { return };
        if let Some(row) = self.rows.iter().find(|r| r.wnd == id && r.proto.as_deref() == Some(mark)) {
            let w = &ui.wnds[row.wnd];
            ui.imaged(original, clipped, &Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h), MARK_COLOR, None, [0.0, 0.0, 1.0, 1.0], out);
        }
    }
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

