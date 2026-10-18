//! Мастерская города — вкладка с гаечным ключом (`MotherPanel::OnWorkshop`): справа `GarageWnd`
//! (кнопки служб: кабины, кузова, новая машина, покраска, заправка, ремонт, перезарядка — «всё» и
//! список, цены «всего»), слева характеристики машины игрока (`PlayerVehicleWnd`,
//! `CharacteristicWnd_left.xml`: имя и вкладка характеристик `VehicleCharacteristicsWnd`).
//!
//! Кнопки «Кабины» и «Кузова» открывают и закрывают список деталей прилавка, которые встанут
//! машине (`CBList`: строки по заготовке `CabinButton`/`BasketButton` — имя с аффиксами, картинка,
//! прочность, стойкость, масса, цена, у кабины скорость, мощность и управление, у кузова
//! вместимость; кнопки прокрутки и колесо). «Купить» в строке начинает сделку (`ZnayuKakProdatWnd`):
//! слева машина игрока, справа «машина мастерской» с купленной частью, внизу — сумма сделки, что
//! мастерская купит у игрока и что продаст, кнопки «Купить», «Отмена» и «перенести всё» в обе
//! стороны. Предметы между машинами переносит окно снаряжения (`inventory.rs`), логика — `garage.rs`.
//!
//! «Новая машина» (`OnNewVehicle` → `MotherPanel::OnBuyVehicle`) ставит справа вместо `GarageWnd`
//! окно машин мастерской (`WorkshopVehicleWnd`, `workshopvehiclewnd.xml`): имя, цена, характеристики
//! показанной машины, листание машин прилавка, «Выбрать» — сделка за машину целиком, «Отмена» —
//! обратно в мастерскую.

use super::{Rect, Sprite, Ui};
use crate::game::Game;
use crate::garage::{Stats, TradeKind};
use crate::world::World;
use std::path::PathBuf;

/// Промежуток между строками списка и край его подложки (`CBList::AuxInfo`).
const LIST_SPACE: f32 = -2.0;
const LIST_EDGE: f32 = 4.0;

/// Что просит сделать мастерская.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    RefuelAll,
    RepairAll,
    RechargeAll,
    /// Купить деталь прилавка (`CBList::OnBuyCB`).
    Buy(i32),
    TradeBuy,
    TradeCancel,
    /// «Перенести всё»: `true` — от игрока мастерской.
    Transfer(bool),
}

/// Кнопка с картинками: обычная, нажатая, под мышью, выключенная; у кнопки службы — ещё
/// «выбрана» (`ServiceBtn…_selected`, когда открыт её список).
struct Button {
    wnd: usize,
    images: [Option<PathBuf>; 4],
    selected: Option<PathBuf>,
    is_selected: bool,
}

/// Строка списка деталей (`CBButton`): окна значений и деталь.
struct Row {
    wnd: usize,
    obj: i32,
    buy: Option<usize>,
    picture: Option<usize>,
    icon: Option<PathBuf>,
    /// Размер детали в клетках — картинка вписывается с его пропорциями.
    geom: (i32, i32),
    vals: Vec<(&'static str, usize)>,
}

/// Список деталей (`CBList`, `CabinList`, `BasketList`).
struct CbList {
    kind: TradeKind,
    wnd: usize,
    list_bg: Option<usize>,
    prev: Option<usize>,
    next: Option<usize>,
    /// Заготовка строки (отцеплена) и её панель.
    pattern: usize,
    pattern_pane: String,
    rows: Vec<Row>,
    first: i32,
    last: i32,
    /// Место строк (`m_listBounds`: подложка `wndList` без края).
    bounds: Rect,
    sel: Option<usize>,
}

/// Окно машин мастерской (`WorkshopVehicleWnd`).
struct Showroom {
    wnd: usize,
    name: Option<usize>,
    price: Option<usize>,
    prev: Option<usize>,
    next: Option<usize>,
    buy: Option<usize>,
    exit: Option<usize>,
    vals: Vec<(&'static str, usize)>,
    /// Машины прилавка (`m_vehicleObjIdList`) и показанная (`m_vehicleId`, −1 — никакой).
    list: Vec<i32>,
    cur: i32,
}

/// Окно сделки (`ZnayuKakProdatWnd`).
pub struct TradeWnd {
    pub wnd: usize,
    cost: Option<usize>,
    player_cost: Option<usize>,
    workshop_cost: Option<usize>,
    buy: Option<usize>,
    cancel: Option<usize>,
    to_workshop: Option<usize>,
    to_player: Option<usize>,
}

pub struct GarageView {
    /// `GarageWnd` (справа) и окно характеристик (слева).
    pub wnd: usize,
    pub left: Option<usize>,
    left_name: Option<usize>,
    vchar: Option<usize>,
    vals: Vec<(&'static str, usize)>,
    tabs: [Option<usize>; 3],
    buttons: Vec<(&'static str, Button)>,
    /// Цены «всего»: заправка, ремонт, перезарядка.
    prices: [Option<usize>; 3],
    lists: Vec<CbList>,
    /// Открытый список (номер в `lists`).
    cur: Option<usize>,
    pub trade: Option<TradeWnd>,
    showroom: Option<Showroom>,
    /// Справа окно машин, а не `GarageWnd` (`OnBuyVehicle`; закрывает «Отмена» и покупка машины).
    pub showroom_open: bool,
    /// Нажатое окно (ждёт отпускания над собой).
    pressed: Option<usize>,
    /// Машина в окне характеристик и в окне машин (`wndTruckPicture` → `ComplexModelWnd`) и что в них показано.
    left_model: Option<super::model::ModelWnd>,
    left_shown: String,
    room_model: Option<super::model::ModelWnd>,
    room_shown: String,
}

/// Кнопки `GarageWnd` (`AuxInfo`) и картинки кнопок служб со списком (`ServiceBtn…_`).
const GARAGE_BUTTONS: [(&str, Option<&str>); 10] = [
    ("btnCabins", Some("ServiceBtnCabins_")),
    ("btnBaskets", Some("ServiceBtnBaskets_")),
    ("btnNewVehicle", None),
    ("btnSkin", Some("ServiceBtnSkin_")),
    ("btnRefuelAll", None),
    ("btnRefuelList", Some("ServiceBtnRefuelList_")),
    ("btnRepairAll", None),
    ("btnRepairList", Some("ServiceBtnRepairList_")),
    ("btnRechargeAll", None),
    ("btnRechargeList", Some("ServiceBtnRechargeList_")),
];

/// Значения окна характеристик машины (`VehicleCharacteristicsWnd::AuxInfo`).
const VCHAR_VALUES: [&str; 11] = ["wndMaxHealthVal", "wndMaxFuelVal", "wndPiercingVal", "wndBlastVal", "wndEnergyVal", "wndMaxDurabilityVal", "wndBasketCapacityVal", "wndMaxSpeedVal", "wndTorqueVal", "wndWeightVal", "wndControlVal"];

/// Значения строки детали (`CBButton::AuxInfo`, `CabinButton`, `BasketButton`).
const ROW_VALUES: [&str; 10] = ["wndName", "wndDurabilityVal", "wndResistPiercingVal", "wndResistBlastVal", "wndResistEnergyVal", "wndWeightVal", "wndPrice", "wndSpeedVal", "wndTorqueVal", "wndControlVal"];

fn button_images(game: &Game, ui: &Ui, w: usize) -> [Option<PathBuf>; 4] {
    let wnd = &ui.wnds[w];
    ["btnImage", "btnImageDown", "btnImageIn", "btnImageDisabled"].map(|k| wnd.attr(k).and_then(|p| super::game_path(game, p)))
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

impl GarageView {
    /// Собрать окна — отцепленными от панели.
    pub fn new(game: &Game, ui: &mut Ui, panel: usize) -> Option<GarageView> {
        let wnd = ui.load(game, "data\\if\\dialogs_16_9\\garagewnd.xml", panel)?;
        let mut buttons = Vec::new();
        for (name, tex) in GARAGE_BUTTONS {
            let Some(b) = ui.find(wnd, name) else { continue };
            ui.wnds[b].style |= super::WS_NOFRAME;
            // `UpdateServiceSelectState(false)`: у кнопок со списком — свои четыре картинки.
            let images = match tex {
                Some(t) => ["enabled", "pressed", "overrolled", "disabled"].map(|s| ui.icon(&format!("{t}{s}"))),
                None => button_images(game, ui, b),
            };
            let selected = tex.and_then(|t| ui.icon(&format!("{t}selected")));
            buttons.push((name, Button { wnd: b, images, selected, is_selected: false }));
        }
        let prices = ["wndRefuelPrice", "wndRepairPrice", "wndRechargePrice"].map(|n| ui.find(wnd, n));
        // Списки кабин и кузовов: окно `CBList` и заготовка строки (`CBButton::LoadPattern`).
        let mut lists = Vec::new();
        for (kind, file) in [(TradeKind::Cabin, "cabinbutton.xml"), (TradeKind::Basket, "basketbutton.xml")] {
            let Some(l) = ui.load(game, "data\\if\\dialogs_16_9\\cblist.xml", wnd) else { continue };
            let Some(pattern) = ui.load(game, &format!("data\\if\\dialogs_16_9\\{file}"), l) else { continue };
            ui.detach(pattern);
            ui.detach(l);
            let (prev, next) = (ui.find(l, "btnPrev"), ui.find(l, "btnNext"));
            for b in [prev, next].into_iter().flatten() {
                ui.wnds[b].style |= super::WS_NOFRAME;
                let images = button_images(game, ui, b);
                buttons.push(("scroll", Button { wnd: b, images, selected: None, is_selected: false }));
            }
            let list_bg = ui.find(l, "wndList");
            let mut bounds = list_bg.map_or(Rect::default(), |b| ui.wnds[b].bounds);
            (bounds.x, bounds.y, bounds.w, bounds.h) = (bounds.x + LIST_EDGE, bounds.y + LIST_EDGE, bounds.w - LIST_EDGE * 2.0, bounds.h - LIST_EDGE * 2.0);
            let pattern_pane = ui.wnds[pattern].pane.clone();
            lists.push(CbList { kind, wnd: l, list_bg, prev, next, pattern, pattern_pane, rows: Vec::new(), first: -1, last: -1, bounds, sel: None });
        }
        // Характеристики машины: модель машины (`VehicleWnd::GameDataSetup`: `wndTruckPicture` → `ComplexModelWnd`),
        // вкладка — характеристики.
        let left = ui.load(game, "data\\if\\dialogs_16_9\\characteristicwnd_left.xml", panel);
        let (mut left_name, mut vchar, mut tabs) = (None, None, [None; 3]);
        let mut left_model = None;
        if let Some(l) = left {
            if let Some(w) = ui.find(l, "wndTruckPicture") {
                let m = ui.from_pattern(w, "ComplexModelWnd");
                left_model = Some(super::model::ModelWnd::complex(ui, m));
            }
            if let Some(w) = ui.find(l, "wndCBCharacteristics") {
                ui.detach(w);
            }
            left_name = ui.find(l, "lblName");
            vchar = ui.load(game, "data\\if\\dialogs_16_9\\vehiclecharacteristicswnd.xml", l);
            tabs = ["tabBtnVehicleCharacteristics", "tabBtnCBCharacteristics", "tabBtnWeaponGroups"].map(|n| ui.find(l, n));
            for t in tabs.into_iter().flatten() {
                ui.wnds[t].style |= super::WS_NOFRAME;
            }
            ui.detach(l);
        }
        let vals = vchar.map_or(Vec::new(), |v| VCHAR_VALUES.iter().filter_map(|&n| Some((n, ui.find(v, n)?))).collect());
        // Сделка.
        let trade = ui.load(game, "data\\if\\dialogs_16_9\\znayukakprodatwnd.xml", panel).map(|t| {
            let f = |n: &str| ui.find(t, n);
            let tw = TradeWnd { wnd: t, cost: f("wndTradeCost"), player_cost: f("wndPlayerItemsCost"), workshop_cost: f("wndWorkshopItemsCost"), buy: f("btnBuy"), cancel: f("btnCancel"), to_workshop: f("btnMoveAllFromPlayerToWorkshop"), to_player: f("btnMoveAllFromWorkshopToPlayer") };
            ui.detach(t);
            tw
        });
        // Машины мастерской (`WorkshopVehicleWnd::GameDataSetup`): модель машины, вкладка — характеристики
        // (`ShowTab(TAB_ID_VEHICLE_CHARACTERISTICS)`), окно кабины и кузова — отцеплено.
        let mut room_model = None;
        let showroom = ui.load(game, "data\\if\\dialogs_16_9\\workshopvehiclewnd.xml", panel).map(|w| {
            if let Some(c) = ui.find(w, "wndTruckPicture") {
                let m = ui.from_pattern(c, "ComplexModelWnd");
                room_model = Some(super::model::ModelWnd::complex(ui, m));
            }
            if let Some(c) = ui.find(w, "wndCBCharacteristics") {
                ui.detach(c);
            }
            for (name, key) in [("btnPrev", "showPrev"), ("btnNext", "showNext"), ("btnSkinPrev", "showSkin"), ("btnSkinNext", "showSkin")] {
                if let Some(b) = ui.find(w, name) {
                    ui.wnds[b].style |= super::WS_NOFRAME;
                    let images = button_images(game, ui, b);
                    buttons.push((key, Button { wnd: b, images, selected: None, is_selected: false }));
                }
            }
            let vchar = ui.load(game, "data\\if\\dialogs_16_9\\vehiclecharacteristicswnd.xml", w);
            let vals = vchar.map_or(Vec::new(), |v| VCHAR_VALUES.iter().filter_map(|&n| Some((n, ui.find(v, n)?))).collect());
            let f = |n: &str| ui.find(w, n);
            let room = Showroom { wnd: w, name: f("lblName"), price: f("wndPrice"), prev: f("btnPrev"), next: f("btnNext"), buy: f("btnBuy"), exit: f("btnCancel"), vals, list: Vec::new(), cur: -1 };
            ui.detach(w);
            room
        });
        ui.detach(wnd);
        Some(GarageView { wnd, left, left_name, vchar, vals, tabs, buttons, prices, lists, cur: None, trade, showroom, showroom_open: false, pressed: None, left_model, left_shown: String::new(), room_model, room_shown: String::new() })
    }

    /// Мастерская на экране (`OnWorkshop`, `OnBuyVehicle`): справа `GarageWnd` или окно машин,
    /// характеристики слева — под рамками панели.
    pub fn show(&mut self, ui: &mut Ui, panel: usize, on: bool) {
        let room = self.showroom.as_ref().map(|s| s.wnd);
        let right = if self.showroom_open { room } else { Some(self.wnd) };
        // Окно справа сменяет другое на его месте в детях панели — выше площади города.
        let slot = [Some(self.wnd), room].into_iter().flatten().filter(|&w| Some(w) != right).find_map(|w| ui.wnds[panel].children.iter().position(|&c| c == w));
        for w in [Some(self.wnd), room, self.left].into_iter().flatten() {
            let want = on && (w == self.left.unwrap_or(usize::MAX) || Some(w) == right);
            let here = ui.wnds[w].parent == Some(panel);
            if !want && here {
                ui.detach(w);
            }
        }
        for w in [right, self.left].into_iter().flatten().filter(|_| on) {
            if ui.wnds[w].parent != Some(panel) {
                ui.wnds[w].parent = Some(panel);
                let c = &mut ui.wnds[panel].children;
                match slot.filter(|&i| Some(w) == right && i <= c.len()) {
                    Some(i) => c.insert(i, w),
                    None => c.push(w),
                }
            }
        }
        if !on || self.showroom_open {
            self.close_list(ui);
        }
    }

    pub fn shown(&self, ui: &Ui) -> bool {
        ui.wnds[self.wnd].parent.is_some() || self.showroom.as_ref().is_some_and(|s| ui.wnds[s.wnd].parent.is_some())
    }

    /// Открыть или закрыть окно машин (`OnBuyVehicle` и `UM_HIDE_WINDOW` 67 → `OnWorkshop`) на месте
    /// `GarageWnd`.
    fn set_showroom(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, on: bool) {
        let panel = ui.wnds[self.wnd].parent.or_else(|| self.showroom.as_ref().and_then(|s| ui.wnds[s.wnd].parent));
        self.showroom_open = on && self.showroom.is_some();
        if self.showroom_open {
            self.refresh_showroom(world, building);
        }
        if let Some(p) = panel {
            self.show(ui, p, true);
        }
        self.update_showroom(ui, game, world, building);
    }

    /// Прилавок машин изменился (`WorkshopVehicleWnd::OnRepositoryChanged`): список заново, показанная
    /// остаётся, если она ещё там; иначе — следующая за ней (или предыдущая), иначе — первая.
    fn refresh_showroom(&mut self, world: &World, building: i32) {
        let Some(room) = self.showroom.as_mut() else { return };
        let fallback = step(&room.list, room.cur, true);
        let fallback = if fallback == -1 { step(&room.list, room.cur, false) } else { fallback };
        room.list = crate::garage::workshop_vehicles(world, building);
        room.cur = if room.list.is_empty() {
            -1
        } else if room.list.contains(&room.cur) {
            room.cur
        } else if room.list.contains(&fallback) {
            fallback
        } else {
            room.list[0]
        };
    }

    /// Значения окна машин (`WorkshopVehicleWnd::SetVehicleId`, `VehicleWnd::UpdateVehicleName`,
    /// `VehicleCharacteristicsWnd::UpdateCharacteristics` без сравнения — окно «обычное»): имя
    /// прототипа, цена города (`GetBuyPriceByObjId`), характеристики, можно ли листать.
    fn update_showroom(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32) {
        let Some(room) = self.showroom.as_ref() else { return };
        let cur = world.get(room.cur).filter(|_| room.cur != -1);
        if let Some(n) = room.name {
            ui.wnds[n].caption = cur.map_or(String::new(), |e| ui.model_names.get(&e.prototype.to_ascii_lowercase()).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| e.prototype.clone()));
        }
        if let Some(p) = room.price {
            ui.wnds[p].caption = cur.map_or(String::new(), |_| crate::shop::object_sell_price(game, world, building, room.cur).to_string());
        }
        let s: Stats = if cur.is_some() { crate::garage::vehicle_stats(game, world, room.cur) } else { Stats::default() };
        for &(name, w) in &room.vals {
            ui.wnds[w].caption = if cur.is_none() { String::new() } else { stat(&s, name).to_string() };
        }
        // `UpdateNextPrevButtonsStates`; раскрасок нет — кнопки скинов выключены.
        for (b, on) in [(room.prev, step(&room.list, room.cur, false) != -1), (room.next, step(&room.list, room.cur, true) != -1), (room.buy, room.cur != -1)] {
            if let Some(b) = b {
                if on {
                    ui.wnds[b].style &= !super::WS_DISABLE;
                } else {
                    ui.wnds[b].style |= super::WS_DISABLE;
                }
            }
        }
        for (name, b) in &self.buttons {
            if *name == "showSkin" {
                ui.wnds[b.wnd].style |= super::WS_DISABLE;
            }
        }
    }

    /// Окно сделки на экране (поверх кузовов).
    pub fn show_trade(&mut self, ui: &mut Ui, panel: usize, on: bool) {
        let Some(t) = self.trade.as_ref().map(|t| t.wnd) else { return };
        let here = ui.wnds[t].parent == Some(panel);
        if on && !here {
            ui.wnds[t].parent = Some(panel);
            ui.wnds[panel].children.insert(0, t);
        } else if !on && here {
            ui.detach(t);
        }
    }

    pub fn trade_shown(&self, ui: &Ui) -> bool {
        self.trade.as_ref().is_some_and(|t| ui.wnds[t.wnd].parent.is_some())
    }

    /// Закрыть открытый список (`CloseCurrentList`).
    pub fn close_list(&mut self, ui: &mut Ui) {
        if let Some(i) = self.cur.take() {
            ui.detach(self.lists[i].wnd);
            for (name, b) in &mut self.buttons {
                if (*name == "btnCabins" && self.lists[i].kind == TradeKind::Cabin) || (*name == "btnBaskets" && self.lists[i].kind == TradeKind::Basket) {
                    b.is_selected = false;
                }
            }
        }
    }

    /// Открыть или закрыть список деталей (`OnCabins`, `OnBaskets` → `OpenList`): строки заново
    /// (`CBList::OnBeforeAddToWndStation` → `CreateItems`).
    fn toggle_list(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, kind: TradeKind) {
        let Some(i) = self.lists.iter().position(|l| l.kind == kind) else { return };
        if self.cur == Some(i) {
            self.close_list(ui);
            return;
        }
        self.close_list(ui);
        let l = self.lists[i].wnd;
        ui.wnds[l].parent = Some(self.wnd);
        ui.wnds[self.wnd].children.push(l);
        self.cur = Some(i);
        let name = if kind == TradeKind::Cabin { "btnCabins" } else { "btnBaskets" };
        for (n, b) in &mut self.buttons {
            if *n == name {
                b.is_selected = true;
            }
        }
        self.create_rows(ui, game, world, building, vehicle, i);
    }

    /// Строки списка (`CBList::CreateItems`, `CBButton::SetupForCB`): копии заготовки со значениями
    /// детали.
    fn create_rows(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, i: usize) {
        let resource = if self.lists[i].kind == TradeKind::Cabin { "CABIN" } else { "BASKET" };
        let objs = crate::garage::compatible_parts(game, world, building, vehicle, resource);
        let list = &mut self.lists[i];
        for r in list.rows.drain(..) {
            ui.detach(r.wnd);
        }
        for obj in objs {
            let r = ui.clone_under(list.pattern, "CBButton", list.wnd);
            for &c in ui.wnds[list.pattern].children.clone().iter().rev() {
                let class = ui.wnds[c].class.clone();
                ui.clone_under(c, &class, r);
            }
            let buy = ui.find(r, "btnBuy");
            let picture = ui.find(r, "wndPicture");
            let mut vals: Vec<(&'static str, usize)> = ROW_VALUES.iter().filter_map(|&n| Some((n, ui.find(r, n)?))).collect();
            if let Some(c) = ui.find(r, "wndRepositoryCapacityVal") {
                vals.push(("wndRepositoryCapacityVal", c));
            }
            let e = world.get(obj);
            let icon = e.and_then(|e| ui.icon(&e.prototype));
            let geom = e.map_or((1, 1), |e| world.items.size_of(&e.prototype));
            list.rows.push(Row { wnd: r, obj, buy, picture, icon, geom, vals });
        }
        list.first = if list.rows.is_empty() { -1 } else { 0 };
        list.sel = None;
        self.update_rows(ui, game, world, building);
        self.layout(ui, i);
    }

    /// Значения строк (`CBButton::FullUpdate`, `CabinButton::FullUpdate`, `BasketButton::FullUpdate`).
    fn update_rows(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32) {
        use crate::affix::{CONTROL, MAX_DURABILITY, MAX_SPEED, MAX_TORQUE};
        let Some(i) = self.cur else { return };
        for row in &self.lists[i].rows {
            let Some(e) = world.get(row.obj) else { continue };
            let coeffs = {
                let mut c = [0.0f32; 4];
                if let Some(text) = game.prototype_attr(&e.prototype, "DurCoeffsForDamageTypes") {
                    for (v, t) in c.iter_mut().zip(text.split(|ch: char| "(), ;\t".contains(ch)).filter(|t| !t.is_empty())) {
                        *v = t.parse().unwrap_or(0.0);
                    }
                }
                c
            };
            let get = |id| crate::affix::get(world, row.obj, id);
            for &(name, w) in &row.vals {
                ui.wnds[w].caption = match name {
                    "wndName" => super::iteminfo::full_name(ui, world, row.obj),
                    "wndDurabilityVal" => (get(MAX_DURABILITY) as i32).to_string(),
                    "wndResistPiercingVal" => (coeffs[0] as i32).to_string(),
                    "wndResistBlastVal" => (coeffs[1] as i32).to_string(),
                    "wndResistEnergyVal" => (coeffs[2] as i32).to_string(),
                    "wndWeightVal" => (game.prototype_f32(&e.prototype, "Mass").unwrap_or(0.0) as i32).to_string(),
                    // `CBButton::GetPrice`: почём город продаёт.
                    "wndPrice" => crate::shop::object_sell_price(game, world, building, row.obj).max(0).to_string(),
                    "wndSpeedVal" => ((get(MAX_SPEED) * 3.6) as i32).to_string(),
                    "wndTorqueVal" => (get(MAX_TORQUE) as i32).to_string(),
                    "wndControlVal" => (get(CONTROL).clamp(0.0, 100.0) as i32).to_string(),
                    "wndRepositoryCapacityVal" => world.items.basket_capacity(&e.prototype).to_string(),
                    _ => continue,
                };
            }
        }
    }

    /// `CBList::RecalcLayot`: строки с первой видимой сверху вниз, сколько влезет; подложка — вокруг
    /// видимых; кнопки прокрутки — можно ли листать.
    fn layout(&mut self, ui: &mut Ui, i: usize) {
        let list = &mut self.lists[i];
        let count = list.rows.len() as i32;
        for r in &list.rows {
            ui.detach(r.wnd);
        }
        if list.first < 0 || list.first >= count {
            if let Some(bg) = list.list_bg {
                ui.wnds[bg].bounds = Rect::default();
            }
        } else {
            let mut top = list.bounds.y;
            list.last = list.first;
            for k in list.first..count {
                let r = list.rows[k as usize].wnd;
                let h = ui.wnds[r].bounds.h;
                if h + top > list.bounds.y + list.bounds.h {
                    break;
                }
                ui.wnds[r].bounds.y = top;
                top += h + LIST_SPACE;
                list.last = k;
            }
            for k in list.first..=list.last {
                let r = list.rows[k as usize].wnd;
                ui.wnds[r].parent = Some(list.wnd);
                ui.wnds[list.wnd].children.insert(0, r);
            }
            let (a, b) = (ui.wnds[list.rows[list.first as usize].wnd].bounds, ui.wnds[list.rows[list.last as usize].wnd].bounds);
            if let Some(bg) = list.list_bg {
                ui.wnds[bg].bounds = Rect::new(a.x - LIST_EDGE, a.y - LIST_EDGE, a.w + LIST_EDGE * 2.0, b.y + b.h + LIST_EDGE - (a.y - LIST_EDGE));
            }
        }
        let (can_prev, can_next) = (list.first > 0, list.last < count - 1 && list.last != -1);
        for (b, on) in [(list.prev, can_prev), (list.next, can_next)] {
            if let Some(b) = b {
                if on {
                    ui.wnds[b].style &= !super::WS_DISABLE;
                } else {
                    ui.wnds[b].style |= super::WS_DISABLE;
                }
            }
        }
    }

    /// Прокрутить открытый список (`ScrollNext`, `ScrollPrev`, `OnMouseWheel`).
    fn scroll(&mut self, ui: &mut Ui, next: bool) {
        let Some(i) = self.cur else { return };
        let l = &mut self.lists[i];
        let count = l.rows.len() as i32;
        if next {
            if l.last < count - 1 && l.last != -1 {
                l.first = (l.first + 1).min(count - 1);
            }
        } else if l.first > 0 {
            l.first -= 1;
        }
        self.layout(ui, i);
    }

    /// Колесо над списком.
    pub fn wheel(&mut self, ui: &mut Ui, x: f32, y: f32, steps: f32) {
        let Some(i) = self.cur else { return };
        if inside(&ui.screen_rect(self.lists[i].wnd), x, y) {
            self.scroll(ui, steps < 0.0);
        }
    }

    /// Кадр: цены и доступность служб (`GarageWnd::OnNewFrame`, `UpdateActiveStates`), значения
    /// открытого списка, характеристики машины.
    pub fn update(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32) {
        use crate::garage as g;
        let services = [
            (g::units_to_refuel(world, vehicle), g::possible_refuel(world, vehicle)),
            (g::units_to_repair(world, vehicle), g::possible_repair(game, world, building, vehicle)),
            (g::units_to_recharge(game, world, vehicle), g::possible_recharge(game, world, vehicle)),
        ];
        for (k, (needed, (possible, price))) in services.iter().enumerate() {
            if let Some(w) = self.prices[k] {
                ui.wnds[w].caption = price.to_string();
                ui.wnds[w].text_color = g::value_color(*possible, *needed);
            }
        }
        let has = |kind: &str| !g::compatible_parts(game, world, building, vehicle, kind).is_empty();
        let enabled = |name: &str| -> bool {
            match name {
                "btnCabins" => has("CABIN"),
                "btnBaskets" => has("BASKET"),
                // `UpdateNewVehicleActiveState`: на прилавке машин что-то есть. Раскрасок пока нет.
                "btnNewVehicle" => !g::workshop_vehicles(world, building).is_empty(),
                "btnSkin" => false,
                "btnRefuelAll" | "btnRefuelList" => services[0].0 != 0,
                "btnRepairAll" | "btnRepairList" => services[1].0 != 0,
                "btnRechargeAll" | "btnRechargeList" => services[2].0 != 0,
                _ => true,
            }
        };
        let mut close = false;
        for (name, b) in &self.buttons {
            if matches!(*name, "scroll" | "showPrev" | "showNext" | "showSkin") {
                continue;
            }
            let on = enabled(name);
            if on {
                ui.wnds[b.wnd].style &= !super::WS_DISABLE;
            } else {
                ui.wnds[b.wnd].style |= super::WS_DISABLE;
                // `UpdateServiceActiveState`: недоступная служба закрывает свой список.
                close |= b.is_selected;
            }
        }
        if close {
            self.close_list(ui);
        }
        self.update_rows(ui, game, world, building);
        if self.showroom_open {
            self.refresh_showroom(world, building);
            self.update_showroom(ui, game, world, building);
        }
        // Характеристики (`VehicleWnd::UpdateVehicleName`, `VehicleCharacteristicsWnd::UpdateCharacteristics`):
        // у своей машины разницы нет — значения без цвета.
        if let Some(n) = self.left_name {
            let proto = world.get(vehicle).map_or(String::new(), |e| e.prototype.clone());
            ui.wnds[n].caption = ui.model_names.get(&proto.to_ascii_lowercase()).filter(|v| !v.is_empty()).cloned().unwrap_or(proto);
        }
        let s: Stats = g::vehicle_stats(game, world, vehicle);
        for &(name, w) in &self.vals {
            ui.wnds[w].caption = stat(&s, name).to_string();
        }
        let _ = self.vchar;
        // Модели машин: своя слева, показанная в окне машин справа (`SetObjId`; смена частей — `SetupModel`).
        if let Some(m) = self.left_model.as_mut() {
            m.show_vehicle(game, world, vehicle, &mut self.left_shown);
            m.tick(ui);
        }
        if let (Some(m), Some(room)) = (self.room_model.as_mut(), self.showroom.as_ref()) {
            m.show_vehicle(game, world, room.cur, &mut self.room_shown);
            m.tick(ui);
        }
    }

    /// Подписи сделки (`UpdateOnCurTradeStateChanged`): сумма для игрока со знаком (платит — минус,
    /// получает — плюс), что купит мастерская («+»), что продаст («−»).
    pub fn update_trade(&mut self, ui: &mut Ui, costs: (i32, i32)) {
        let Some(t) = self.trade.as_ref() else { return };
        let summary = if costs.0 == -1 || costs.1 == -1 { -1 } else { costs.1 - costs.0 };
        if let Some(w) = t.cost {
            ui.wnds[w].caption = format!("{}{}", if summary < 0 { "+" } else { "" }, -summary);
        }
        if let Some(w) = t.player_cost {
            ui.wnds[w].caption = format!("+{}", costs.0);
        }
        if let Some(w) = t.workshop_cost {
            ui.wnds[w].caption = format!("-{}", costs.1);
        }
    }

    /// Кнопки, которые сейчас на экране и включены.
    fn hit(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        let mut cands: Vec<usize> = self.buttons.iter().map(|(_, b)| b.wnd).collect();
        if let Some(i) = self.cur {
            cands.extend(self.lists[i].rows.iter().filter_map(|r| r.buy));
            cands.extend(self.lists[i].rows.iter().map(|r| r.wnd));
        }
        if let Some(t) = self.trade.as_ref() {
            cands.extend([t.buy, t.cancel, t.to_workshop, t.to_player].into_iter().flatten());
        }
        if let Some(r) = self.showroom.as_ref() {
            cands.extend([r.buy, r.exit].into_iter().flatten());
        }
        cands.into_iter().find(|&w| on_screen(ui, w) && ui.wnds[w].style & super::WS_DISABLE == 0 && inside(&ui.screen_rect(w), x, y))
    }

    /// Нажатие левой кнопки над мастерской: `true` — нажатие её.
    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        self.pressed = self.hit(ui, x, y);
        if self.pressed.is_none() {
            // Вращение машины мышью (`ComplexModelWnd::OnMouseButton0`).
            for m in [self.left_model.as_mut(), self.room_model.as_mut()].into_iter().flatten() {
                if on_screen(ui, m.wnd) && m.press(ui, x, y) {
                    return true;
                }
            }
        }
        self.pressed.is_some()
    }

    /// `ComplexModelWnd::OnMouseMove` при вращении мышью.
    pub fn motion(&mut self, x: f32, y: f32) {
        for m in [self.left_model.as_mut(), self.room_model.as_mut()].into_iter().flatten() {
            m.motion(x, y);
        }
    }

    /// Отпускание: щелчок по кнопке, нажатой над ней же, — действие (`OnWndNotify`).
    #[allow(clippy::too_many_arguments)]
    pub fn release(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, x: f32, y: f32) -> Option<Action> {
        for m in [self.left_model.as_mut(), self.room_model.as_mut()].into_iter().flatten() {
            m.release();
        }
        let hit = self.hit(ui, x, y).filter(|&w| self.pressed == Some(w));
        self.pressed = None;
        let w = hit?;
        if let Some(t) = self.trade.as_ref() {
            if Some(w) == t.buy {
                return Some(Action::TradeBuy);
            }
            if Some(w) == t.cancel {
                return Some(Action::TradeCancel);
            }
            if Some(w) == t.to_workshop {
                return Some(Action::Transfer(true));
            }
            if Some(w) == t.to_player {
                return Some(Action::Transfer(false));
            }
        }
        if let Some(r) = self.showroom.as_mut() {
            // `WorkshopVehicleWnd::OnWndNotify`: листать, «Выбрать» — сделка, «Отмена» — в мастерскую.
            if Some(w) == r.prev || Some(w) == r.next {
                let to = step(&r.list, r.cur, Some(w) == r.next);
                if to != -1 {
                    r.cur = to;
                }
                self.update_showroom(ui, game, world, building);
                return None;
            }
            if Some(w) == r.buy {
                return (r.cur != -1).then_some(Action::Buy(r.cur));
            }
            if Some(w) == r.exit {
                self.set_showroom(ui, game, world, building, false);
                return None;
            }
        }
        if let Some(i) = self.cur {
            if let Some(r) = self.lists[i].rows.iter().find(|r| r.buy == Some(w)) {
                return Some(Action::Buy(r.obj));
            }
            if let Some(k) = self.lists[i].rows.iter().position(|r| r.wnd == w) {
                // `CBList::SelectItem`: выбранная строка — своей панелью.
                let l = &mut self.lists[i];
                l.sel = Some(k);
                for (n, r) in l.rows.iter().enumerate() {
                    ui.wnds[r.wnd].pane = if n == k { "PaneCBButtonSel".into() } else { l.pattern_pane.clone() };
                }
                return None;
            }
            if Some(w) == self.lists[i].prev {
                self.scroll(ui, false);
                return None;
            }
            if Some(w) == self.lists[i].next {
                self.scroll(ui, true);
                return None;
            }
        }
        let name = self.buttons.iter().find(|(_, b)| b.wnd == w).map(|(n, _)| *n)?;
        match name {
            "btnCabins" => self.toggle_list(ui, game, world, building, vehicle, TradeKind::Cabin),
            "btnBaskets" => self.toggle_list(ui, game, world, building, vehicle, TradeKind::Basket),
            "btnNewVehicle" => {
                self.close_list(ui);
                self.set_showroom(ui, game, world, building, true);
            }
            "btnRefuelAll" => {
                self.close_list(ui);
                return Some(Action::RefuelAll);
            }
            "btnRepairAll" => {
                self.close_list(ui);
                return Some(Action::RepairAll);
            }
            "btnRechargeAll" => {
                self.close_list(ui);
                return Some(Action::RechargeAll);
            }
            _ => {}
        }
        None
    }

    /// Свои рисунки: кнопки с картинками по состоянию, вкладки характеристик, картинка детали в
    /// строке (`RepositoryItemWnd`: иконка с пропорциями детали посередине).
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        let white = 0xFFFF_FFFF;
        let local = |id: usize| Rect::new(0.0, 0.0, ui.wnds[id].bounds.w, ui.wnds[id].bounds.h);
        if let Some((_, b)) = self.buttons.iter().find(|(_, b)| b.wnd == id) {
            let w = &ui.wnds[id];
            let over = inside(original, mouse.0, mouse.1);
            let tex = if b.is_selected {
                b.selected.clone()
            } else {
                let state = if w.style & super::WS_DISABLE != 0 {
                    3
                } else if over && self.pressed == Some(id) {
                    1
                } else if over {
                    2
                } else {
                    0
                };
                b.images[state].clone().or_else(|| b.images[0].clone())
            };
            ui.imaged(original, clipped, &local(id), white, tex, [0.0, 0.0, 1.0, 1.0], out);
        }
        if let Some(k) = self.tabs.iter().position(|&t| t == Some(id)) {
            // `SelectTabButton`: выбрана первая вкладка — характеристики.
            let name = ["tabBtnVehicleCharacteristics", "tabBtnCBCharacteristics", "tabBtnWeaponGroups"][k];
            ui.imaged(original, clipped, &local(id), white, ui.icon_at(name, if k == 0 { 1 } else { 0 }), [0.0, 0.0, 1.0, 1.0], out);
        }
        if let Some(i) = self.cur {
            if let Some(r) = self.lists[i].rows.iter().find(|r| r.picture == Some(id)) {
                let b = local(id);
                let (gw, gh) = (r.geom.0.max(1) as f32, r.geom.1.max(1) as f32);
                let scale = (b.w / gw).min(b.h / gh);
                let (w, h) = (gw * scale, gh * scale);
                ui.imaged(original, clipped, &Rect::new((b.w - w) * 0.5, (b.h - h) * 0.5, w, h), white, r.icon.clone(), [0.0, 0.0, 1.0, 1.0], out);
            }
        }
    }

    /// Деталь строки под курсором (для окна сведений).
    pub fn row_obj_at(&self, ui: &Ui, x: f32, y: f32) -> Option<i32> {
        let i = self.cur?;
        self.lists[i].rows.iter().find(|r| r.picture.is_some_and(|p| on_screen(ui, p) && inside(&ui.screen_rect(p), x, y))).map(|r| r.obj)
    }
}

/// Значение характеристики по имени окна (`VehicleCharacteristicsWnd::AuxInfo`).
fn stat(s: &Stats, name: &str) -> i32 {
    match name {
        "wndMaxHealthVal" => s.max_health,
        "wndMaxFuelVal" => s.max_fuel,
        "wndPiercingVal" => s.piercing,
        "wndBlastVal" => s.blast,
        "wndEnergyVal" => s.energy,
        "wndMaxDurabilityVal" => s.max_durability,
        "wndBasketCapacityVal" => s.basket_capacity,
        "wndMaxSpeedVal" => s.max_speed,
        "wndTorqueVal" => s.torque,
        "wndWeightVal" => s.weight,
        _ => s.control,
    }
}

/// Соседняя машина списка (`GetNextObjId`, `GetPrevObjId`): −1 — нет такой.
fn step(list: &[i32], cur: i32, next: bool) -> i32 {
    let Some(i) = list.iter().position(|&o| o == cur).filter(|_| cur != -1) else { return -1 };
    if next {
        list.get(i + 1).copied().unwrap_or(-1)
    } else if i > 0 {
        list[i - 1]
    } else {
        -1
    }
}

/// Окно на экране: цепочка родителей доходит до корня.
fn on_screen(ui: &Ui, mut w: usize) -> bool {
    loop {
        if w == ui.root {
            return true;
        }
        match ui.wnds[w].parent {
            Some(p) => w = p,
            None => return false,
        }
    }
}
