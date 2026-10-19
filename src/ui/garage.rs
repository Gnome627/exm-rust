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
use crate::garage::TradeKind;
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
    /// Орудие гнезда машины игрока — в группу оружия (`WeaponGroupButtonList`).
    WeaponGroup(String, usize),
    /// Купить показанный скин машины игрока (`SkinsWnd::BuySkin`): скин и тот, что был до окна.
    BuySkin(i32, i32),
}

/// Цена скина (`SkinsWnd::GetSkinPrice`, `OnChangeSkin`): всегда 10.
pub const SKIN_PRICE: i64 = 10;

/// Окно скинов мастерской (`SkinsWnd`): листать скины машины игрока, купить показанный.
struct SkinsList {
    wnd: usize,
    prev: Option<usize>,
    next: Option<usize>,
    buy: Option<usize>,
    price: Option<usize>,
    /// Машина, показанный скин (`SkinSwitcher::m_curSkin`) и скин, который вернётся при закрытии без покупки
    /// (`m_savedSkinId`).
    vehicle: i32,
    cur: i32,
    saved: i32,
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
    price: Option<usize>,
    prev: Option<usize>,
    next: Option<usize>,
    buy: Option<usize>,
    exit: Option<usize>,
    /// Машины прилавка (`m_vehicleObjIdList`) и показанная (`m_vehicleId`, −1 — никакой).
    list: Vec<i32>,
    cur: i32,
    /// Кнопки скинов (`btnSkinPrev`, `btnSkinNext`), машина, на которой стоял переключатель, и скин, который
    /// переходит на следующую показанную (`m_curSkin`).
    skin_prev: Option<usize>,
    skin_next: Option<usize>,
    shown: i32,
    skin: i32,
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
    /// Окно машины игрока слева (`IW_WND_CHARACTERISTICS_LEFT`) и окно машин прилавка (`WorkshopVehicleWnd`).
    pub left_view: Option<super::vehicle::VehicleView>,
    room_view: Option<super::vehicle::VehicleView>,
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
    /// Окно скинов и открыто ли оно (список `IW_WND_SKINS` на месте списков кабин и кузовов).
    skins: Option<SkinsList>,
    skins_open: bool,
    /// Скины, которые окна поставили машинам (`Vehicle::SetSkin(CheckSkin(…))`): ставит в реестр окно снаряжения.
    pub skin_changes: Vec<(i32, i32)>,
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
    /// Справка экрана мастерской (`IsHelpIdValidForCurrentInterfaceState`): `GarageWnd` без открытого списка и без
    /// сделки, списки кабин и кузовов, окно машин, скины; окна должны стоять (`IsWindowVisibleAndNotAnimating`).
    pub fn help_id(&self, ui: &Ui) -> Option<&'static str> {
        let trade = self.trade_shown(ui);
        if self.skins_open && self.skins.as_ref().is_some_and(|s| ui.shown_still(s.wnd)) {
            return Some("HELP_ID_WORKSHOP_SKIN");
        }
        if self.showroom_open {
            return (!trade && self.showroom.as_ref().is_some_and(|s| ui.shown_still(s.wnd))).then_some("HELP_ID_WORKSHOP_VEHICLE");
        }
        match self.cur.map(|i| self.lists[i].kind) {
            None => (ui.shown_still(self.wnd) && !trade).then_some("HELP_ID_WORKSHOP"),
            Some(k) => {
                let still = self.cur.is_some_and(|i| ui.shown_still(self.lists[i].wnd));
                (still && !trade).then_some(match k {
                    crate::garage::TradeKind::Cabin => "HELP_ID_WORKSHOP_CABINS",
                    crate::garage::TradeKind::Basket => "HELP_ID_WORKSHOP_BASKETS",
                    crate::garage::TradeKind::Vehicle => "HELP_ID_WORKSHOP_VEHICLE",
                })
            }
        }
    }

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
        // Окно машины игрока слева (`PlayerVehicleWnd`: модель, имя, вкладки, повреждения).
        let left_view = super::vehicle::VehicleView::new(game, ui, panel, "characteristicwnd_left.xml", true);
        let left = left_view.as_ref().map(|v| v.wnd);
        // Сделка.
        let trade = ui.load(game, "data\\if\\dialogs_16_9\\znayukakprodatwnd.xml", panel).map(|t| {
            let f = |n: &str| ui.find(t, n);
            let tw = TradeWnd { wnd: t, cost: f("wndTradeCost"), player_cost: f("wndPlayerItemsCost"), workshop_cost: f("wndWorkshopItemsCost"), buy: f("btnBuy"), cancel: f("btnCancel"), to_workshop: f("btnMoveAllFromPlayerToWorkshop"), to_player: f("btnMoveAllFromWorkshopToPlayer") };
            ui.detach(t);
            tw
        });
        // Машины мастерской (`WorkshopVehicleWnd::GameDataSetup`): окно машины прилавка, кнопки листания и покупки.
        let room_view = super::vehicle::VehicleView::new(game, ui, panel, "workshopvehiclewnd.xml", false);
        let showroom = room_view.as_ref().map(|v| v.wnd).map(|w| {
            for (name, key) in [("btnPrev", "showPrev"), ("btnNext", "showNext"), ("btnSkinPrev", "skinPrev"), ("btnSkinNext", "skinNext")] {
                if let Some(b) = ui.find(w, name) {
                    ui.wnds[b].style |= super::WS_NOFRAME;
                    let images = button_images(game, ui, b);
                    buttons.push((key, Button { wnd: b, images, selected: None, is_selected: false }));
                }
            }
            let f = |n: &str| ui.find(w, n);
            Showroom { wnd: w, price: f("wndPrice"), prev: f("btnPrev"), next: f("btnNext"), buy: f("btnBuy"), exit: f("btnCancel"), list: Vec::new(), cur: -1, skin_prev: f("btnSkinPrev"), skin_next: f("btnSkinNext"), shown: -1, skin: -1 }
        });
        // Окно скинов (`SkinsWnd::GameDataSetup`): листать, купить, цена.
        let skins = ui.load(game, "data\\if\\dialogs_16_9\\skinswnd.xml", wnd).map(|w| {
            let f = |n: &str| ui.find(w, n);
            let (prev, next, buy, price) = (f("btnPrev"), f("btnNext"), f("btnBuy"), f("wndPrice"));
            // Кнопки окна — рамками (`btnIsImaged="0"`): их рисует общая отрисовка окон.
            ui.detach(w);
            SkinsList { wnd: w, prev, next, buy, price, vehicle: -1, cur: -1, saved: -1 }
        });
        ui.detach(wnd);
        Some(GarageView { wnd, left, left_view, room_view, buttons, prices, lists, cur: None, trade, showroom, showroom_open: false, pressed: None, skins, skins_open: false, skin_changes: Vec::new() })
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
        let Some(room) = self.showroom.as_mut() else { return };
        // `WorkshopVehicleWnd::SetVehicleId`: скин прежней показанной машины — следующей; скин, которого у неё нет
        // (у оригинала — `SKIN_LIMIT` 8 и больше), — 0.
        if room.cur != room.shown {
            if let Some(old) = world.get(room.shown).filter(|_| room.shown != -1) {
                room.skin = old.skin;
            }
            room.shown = room.cur;
            if room.cur != -1 && room.skin != -1 {
                let parts = crate::skins::world_parts(game, world, room.cur);
                let skin = if crate::skins::available(game, &parts, room.skin) { crate::skins::check(game, &world.skins_to_load, &parts, room.skin, false) } else { 0 };
                if world.get(room.cur).is_some_and(|e| e.skin != skin) {
                    self.skin_changes.push((room.cur, skin));
                }
            }
        }
        let room = self.showroom.as_ref().unwrap();
        let cur = world.get(room.cur).filter(|_| room.cur != -1);
        if let Some(p) = room.price {
            ui.wnds[p].caption = cur.map_or(String::new(), |_| crate::shop::object_sell_price(game, world, building, room.cur).to_string());
        }
        // Окно машины прилавка (`VehicleWnd::SetVehicleId`): имя, модель, характеристики, кабина и кузов, орудия.
        if let Some(v) = self.room_view.as_mut() {
            v.update(ui, game, world, if cur.is_some() { room.cur } else { -1 }, None, 0);
        }
        // `UpdateNextPrevButtonsStates`, `SkinSwitcher::UpdateSkinButtonsStates`.
        let parts = crate::skins::world_parts(game, world, room.cur);
        let skin = cur.map_or(-1, |e| e.skin);
        let skin_to = |fwd: bool| cur.is_some() && crate::skins::step(game, &world.skins_to_load, &parts, skin, fwd).is_some();
        for (b, on) in [(room.prev, step(&room.list, room.cur, false) != -1), (room.next, step(&room.list, room.cur, true) != -1), (room.buy, room.cur != -1), (room.skin_prev, skin_to(false)), (room.skin_next, skin_to(true))] {
            if let Some(b) = b {
                if on {
                    ui.wnds[b].style &= !super::WS_DISABLE;
                } else {
                    ui.wnds[b].style |= super::WS_DISABLE;
                }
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
        // Примерка кончается со списком: слева снова своя машина.
        if let Some(v) = self.left_view.as_mut() {
            v.hack = None;
        }
        self.close_skins(ui);
        if let Some(i) = self.cur.take() {
            ui.detach(self.lists[i].wnd);
            for (name, b) in &mut self.buttons {
                if (*name == "btnCabins" && self.lists[i].kind == TradeKind::Cabin) || (*name == "btnBaskets" && self.lists[i].kind == TradeKind::Basket) {
                    b.is_selected = false;
                }
            }
        }
    }

    /// Закрыть окно скинов (`SkinsWnd::OnAfterRemoveFromWndStation`): не купленный скин сменяется прежним.
    pub fn close_skins(&mut self, ui: &mut Ui) {
        if !std::mem::take(&mut self.skins_open) {
            return;
        }
        if let Some(s) = self.skins.as_ref() {
            ui.detach(s.wnd);
            if s.vehicle != -1 && s.saved != -1 && s.cur != s.saved {
                self.skin_changes.push((s.vehicle, s.saved));
            }
        }
        for (n, b) in &mut self.buttons {
            if *n == "btnSkin" {
                b.is_selected = false;
            }
        }
    }

    /// Кнопка «Раскраска» (`OnSkin` → `OpenList`, `SkinsWnd::FullUpdate`): окно скинов машины игрока; открытое —
    /// закрывается.
    fn toggle_skins(&mut self, ui: &mut Ui, world: &World, vehicle: i32) {
        if self.skins_open {
            self.close_list(ui);
            return;
        }
        self.close_list(ui);
        let Some(s) = self.skins.as_mut() else { return };
        ui.wnds[s.wnd].parent = Some(self.wnd);
        ui.wnds[self.wnd].children.push(s.wnd);
        self.skins_open = true;
        s.vehicle = vehicle;
        s.cur = world.get(vehicle).map_or(-1, |e| e.skin);
        s.saved = s.cur;
        if let Some(p) = s.price {
            ui.wnds[p].caption = SKIN_PRICE.to_string();
        }
        for (n, b) in &mut self.buttons {
            if *n == "btnSkin" {
                b.is_selected = true;
            }
        }
    }

    /// Скин куплен (`OnBuySkin`): он остаётся, окно закрывается.
    pub fn skin_bought(&mut self, ui: &mut Ui) {
        if let Some(s) = self.skins.as_mut() {
            s.saved = s.cur;
        }
        self.close_skins(ui);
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
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, st: Option<&crate::drive::PlayerStatus>, now: u64) {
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
                "btnSkin" => {
                    let parts = crate::skins::world_parts(game, world, vehicle);
                    (0..crate::skins::count(game, &parts) as i32).any(|s| crate::skins::applicable(game, &world.skins_to_load, &parts, s))
                }
                "btnRefuelAll" | "btnRefuelList" => services[0].0 != 0,
                "btnRepairAll" | "btnRepairList" => services[1].0 != 0,
                "btnRechargeAll" | "btnRechargeList" => services[2].0 != 0,
                _ => true,
            }
        };
        let mut close = false;
        for (name, b) in &self.buttons {
            if matches!(*name, "scroll" | "showPrev" | "showNext" | "skinPrev" | "skinNext") {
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
        // Стрелки окна скинов (`SkinSwitcher::UpdateSkinButtonsStates`): есть куда листать.
        if let Some(s) = self.skins.as_ref().filter(|_| self.skins_open) {
            let parts = crate::skins::world_parts(game, world, s.vehicle);
            for (b, fwd) in [(s.prev, false), (s.next, true)] {
                let on = crate::skins::step(game, &world.skins_to_load, &parts, s.cur, fwd).is_some();
                if let Some(b) = b {
                    if on {
                        ui.wnds[b].style &= !super::WS_DISABLE;
                    } else {
                        ui.wnds[b].style |= super::WS_DISABLE;
                    }
                }
            }
        }
        if self.showroom_open {
            self.refresh_showroom(world, building);
            self.update_showroom(ui, game, world, building);
        }
        // Машина игрока слева (`PlayerVehicleWnd`): своя или примерка выбранной в списке части.
        if let Some(v) = self.left_view.as_mut() {
            v.update(ui, game, world, vehicle, st, now);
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
        if let Some(s) = self.skins.as_ref().filter(|_| self.skins_open) {
            cands.extend([s.prev, s.next, s.buy].into_iter().flatten());
        }
        cands.into_iter().find(|&w| on_screen(ui, w) && ui.wnds[w].style & super::WS_DISABLE == 0 && inside(&ui.screen_rect(w), x, y))
    }

    /// Нажатие левой кнопки над мастерской: `true` — нажатие её.
    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        self.pressed = self.hit(ui, x, y);
        if self.pressed.is_none() {
            // Окна машин: вкладки, кнопки групп, вращение модели (`ComplexModelWnd::OnMouseButton0`).
            for v in [self.left_view.as_mut(), self.room_view.as_mut()].into_iter().flatten() {
                if v.shown(ui) && v.press(ui, x, y) {
                    return true;
                }
            }
        }
        self.pressed.is_some()
    }

    /// `ComplexModelWnd::OnMouseMove` при вращении мышью.
    pub fn motion(&mut self, x: f32, y: f32) {
        for v in [self.left_view.as_mut(), self.room_view.as_mut()].into_iter().flatten() {
            v.motion(x, y);
        }
    }

    /// Отпускание: щелчок по кнопке, нажатой над ней же, — действие (`OnWndNotify`).
    #[allow(clippy::too_many_arguments)]
    pub fn release(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, x: f32, y: f32) -> Option<Action> {
        let mut group = None;
        for v in [self.left_view.as_mut(), self.room_view.as_mut()].into_iter().flatten() {
            if let Some(super::vehicle::Action::Group(slot, g)) = v.release(ui, x, y) {
                group = Some(Action::WeaponGroup(slot, g));
            }
        }
        if group.is_some() {
            self.pressed = None;
            return group;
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
        if let Some(s) = self.skins.as_mut().filter(|_| self.skins_open) {
            // `SkinsWnd::OnWndNotify`: листать — машина сразу в этом скине, купить.
            if Some(w) == s.prev || Some(w) == s.next {
                let parts = crate::skins::world_parts(game, world, s.vehicle);
                if let Some(to) = crate::skins::step(game, &world.skins_to_load, &parts, s.cur, Some(w) == s.next) {
                    s.cur = to;
                    self.skin_changes.push((s.vehicle, to));
                }
                return None;
            }
            if Some(w) == s.buy {
                return (s.cur != -1).then_some(Action::BuySkin(s.cur, s.saved));
            }
        }
        if let Some(r) = self.showroom.as_mut() {
            // Скины машины прилавка (`SkinSwitcher` окна машин).
            if Some(w) == r.skin_prev || Some(w) == r.skin_next {
                let parts = crate::skins::world_parts(game, world, r.cur);
                let cur = world.get(r.cur).map_or(-1, |e| e.skin);
                if let Some(to) = crate::skins::step(game, &world.skins_to_load, &parts, cur, Some(w) == r.skin_next) {
                    self.skin_changes.push((r.cur, crate::skins::check(game, &world.skins_to_load, &parts, to, false)));
                }
                return None;
            }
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
                // `CBList::SelectItem`: выбранная строка — своей панелью; машина слева показывает её на себе
                // (`GarageWnd::OnWndNotify(107)` → `PlayerVehicleWnd::SetVehicleId(VEHICLE_HACKED)`).
                let l = &mut self.lists[i];
                l.sel = Some(k);
                let slot = if l.kind == TradeKind::Cabin { "CABIN" } else { "BASKET" };
                if let Some(v) = self.left_view.as_mut() {
                    v.hack = Some((slot.to_string(), l.rows[k].obj));
                }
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
            "btnSkin" => self.toggle_skins(ui, world, vehicle),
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
        for v in [self.left_view.as_ref(), self.room_view.as_ref()].into_iter().flatten() {
            v.paint(ui, id, original, clipped, mouse, out);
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
