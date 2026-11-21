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
use crate::garage::{Service, TradeKind};
use crate::world::World;
use std::collections::HashMap;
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
    /// Строка списка службы: купить столько единиц объекту (`AdvancedList::BuyService`).
    Service(Service, i32, i32),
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

/// Строка списка службы (`AdvancedButton`): окна, объект и ползунок (`BuyServiceSlider`: 0…`max`, не дальше
/// `possible` — на что хватает денег). Подробная строка (`MODE_ADVANCED`) — с ползунком, в списке одна.
struct ServiceRow {
    wnd: usize,
    obj: i32,
    /// Окна строки по `SERVICE_PARTS`.
    parts: [usize; 11],
    advanced: bool,
    notch: i32,
    max: i32,
    possible: i32,
}

impl ServiceRow {
    fn part(&self, name: &str) -> usize {
        self.parts[SERVICE_PARTS.iter().position(|(n, _)| *n == name).unwrap_or(0)]
    }
}

/// Список службы (`AdvancedList`: `RefuelList`, `RepairList`, `RechargeList`) из `ServiceList.xml`: встаёт у своей
/// кнопки (`m_switchB`) низом к её низу.
struct ServiceList {
    service: Service,
    button: &'static str,
    wnd: usize,
    /// Заготовка строки (`AdvancedButton::m_pattern`: `wndPattern` и окна по `SERVICE_PARTS`, отцеплены, от угла
    /// `wndPattern`).
    pattern: usize,
    pattern_parts: [usize; 11],
    rows: Vec<ServiceRow>,
}

/// Окна строки службы (`AdvancedButton::AuxInfo`) и их классы — в порядке `CreateChildren` (каждое следующее
/// встаёт первым ребёнком).
const SERVICE_PARTS: [(&str, &str); 11] = [
    ("wndFrame", "Wnd"),
    ("btnActiveZone", "ButtonWnd"),
    ("wndIco", "ImageWnd"),
    ("wndName", "Wnd"),
    ("wndPrice", "Wnd"),
    ("emboss_btnAdvance", "Wnd"),
    ("btnAdvance", "ButtonWnd"),
    ("wndSlider", "BuyServiceSlider"),
    ("btnLeft", "ButtonWnd"),
    ("btnRight", "ButtonWnd"),
    ("wndUnits", "Wnd"),
];

/// Окна подробной строки, которых у простой нет (`RecalcLayot`: высота простой — без них).
const ADVANCED_PARTS: [&str; 5] = ["btnLeft", "btnRight", "wndSlider", "wndUnits", "wndFrame"];

/// Промежуток между строками списка службы (`AdvancedList::AuxInfo::m_space`).
const SERVICE_SPACE: f32 = 6.0;

/// Цвета цены строки (`AdvancedButton::AuxInfo`): обычный, жёлтый, зелёный, красный.
const SERVICE_NORMAL: u32 = 0xFF40_4040;
const SERVICE_YELLOW: u32 = 0xFFFE_D11B;
const SERVICE_GREEN: u32 = 0xFF23_961B;
const SERVICE_RED: u32 = 0xFF90_4040;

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
    /// Открылось или закрылось окно машин: панель снаряжения переставляет окна по местам.
    pub layout_changed: bool,
    /// Списки служб и открытый (номер в `services`).
    services: Vec<ServiceList>,
    svc: Option<usize>,
    /// Картинки ползунка (`TEX_SLIDER_LEFT`, `…RIGHT`, `…BODY`, `…THUMB` схемы) и ширина бегунка к высоте.
    slider_tex: [Option<PathBuf>; 4],
    slider_ratio: f32,
    /// Ползунок, который тянут мышью (`m_tracking`): строка открытого списка и место ползунка на экране.
    dragging: Option<(usize, Rect)>,
    /// Сеть (`netshop`): кабины, кузова и машины прилавка, за которые сейчас идёт сделка у другого игрока, — его ник.
    /// Строка подписана им, кнопка покупки выключена (решение пользователя 26.10.2026). Ставит окно снаряжения.
    pub busy: HashMap<i32, String>,
    /// Сеть (`netshop`): прилавки ведёт хост и они меняются под открытым списком. Ставит окно снаряжения; в одиночной
    /// игре — нет, и список ведёт себя как у оригинала.
    pub net: bool,
}

/// Подпись детали или машины прилавка, за которую идёт сделка у другого игрока (сеть).
pub const BUSY: &str = "net.garage_busy";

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
            None => (ui.shown_still(self.wnd) && !trade && self.svc.is_none()).then_some("HELP_ID_WORKSHOP"),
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
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, "garagewnd.xml"), panel)?;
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
            let Some(l) = ui.load(game, &crate::ui::layout::dialog(game, "cblist.xml"), wnd) else { continue };
            let Some(pattern) = ui.load(game, &crate::ui::layout::dialog(game, &file), l) else { continue };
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
        let trade = ui.load(game, &crate::ui::layout::dialog(game, "znayukakprodatwnd.xml"), panel).map(|t| {
            // Кнопки, цены и значки нижней полосы едут вместе с ней: анимации показа и скрытия в заготовке есть только у
            // её фона (`wndBottomPanel`), и без этого они стояли бы на месте, пока фон уезжает, и пропадали в конце.
            if let Some(bottom) = ui.find(t, "wndBottomPanel") {
                let band = ui.wnds[bottom].bounds;
                let riders: Vec<usize> = ui.wnds[t].children.iter().copied().filter(|&c| {
                    let b = ui.wnds[c].bounds;
                    c != bottom && b.y >= band.y && b.y + b.h <= band.y + band.h + 0.5
                }).collect();
                for c in riders {
                    ui.reparent(c, bottom);
                }
            }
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
        let skins = ui.load(game, &crate::ui::layout::dialog(game, "skinswnd.xml"), wnd).map(|w| {
            let f = |n: &str| ui.find(w, n);
            let (prev, next, buy, price) = (f("btnPrev"), f("btnNext"), f("btnBuy"), f("wndPrice"));
            // Кнопки окна — рамками (`btnIsImaged="0"`): их рисует общая отрисовка окон.
            ui.detach(w);
            SkinsList { wnd: w, prev, next, buy, price, vehicle: -1, cur: -1, saved: -1 }
        });
        // Списки служб (`GarageWnd::GameDataSetup`, `AdvancedList::GameDataSetup`): заготовка строки вынимается из
        // окна, угол списка — в координаты `GarageWnd` (`ToWindow`), остальное ставит `RecalcLayot`.
        let origin = (ui.wnds[wnd].bounds.x, ui.wnds[wnd].bounds.y);
        let mut services = Vec::new();
        for (service, button) in [(Service::Refuel, "btnRefuelList"), (Service::Repair, "btnRepairList"), (Service::Recharge, "btnRechargeList")] {
            let Some(l) = ui.load(game, &crate::ui::layout::dialog(game, "servicelist.xml"), wnd) else { continue };
            let Some(pattern) = ui.find(l, "wndPattern") else { continue };
            let base = ui.wnds[pattern].bounds;
            let mut pattern_parts = [0; 11];
            let mut ok = true;
            for (k, (name, _)) in SERVICE_PARTS.iter().enumerate() {
                match ui.find(l, name) {
                    Some(c) => {
                        ui.detach(c);
                        ui.wnds[c].bounds.x -= base.x;
                        ui.wnds[c].bounds.y -= base.y;
                        pattern_parts[k] = c;
                    }
                    None => ok = false,
                }
            }
            for c in ui.wnds[l].children.clone() {
                ui.detach(c);
            }
            ui.detach(l);
            if !ok {
                println!("интерфейс: ServiceList.xml: нет окон заготовки строки");
                continue;
            }
            ui.wnds[l].bounds.x -= origin.0;
            ui.wnds[l].bounds.y -= origin.1;
            services.push(ServiceList { service, button, wnd: l, pattern, pattern_parts, rows: Vec::new() });
        }
        let schema = crate::formats::xml::load(&game.root.join("data/if/frames/uiSchema2.xml")).ok().and_then(|r| r.child("schema").cloned());
        let tex = |k: &str| schema.as_ref().and_then(|s| s.attr(k)).and_then(|p| super::game_path(game, p));
        let slider_tex = [tex("sliderLeft"), tex("sliderRight"), tex("sliderBody"), tex("sliderThumb")];
        let slider_ratio = schema.as_ref().and_then(|s| s.attr("sliderNotchWidthRatio")).and_then(|v| v.trim().parse().ok()).unwrap_or(1.0);
        ui.detach(wnd);
        Some(GarageView { wnd, left, left_view, room_view, buttons, prices, lists, cur: None, trade, showroom, showroom_open: false, pressed: None, skins, skins_open: false, skin_changes: Vec::new(), layout_changed: false, services, svc: None, slider_tex, slider_ratio, dragging: None, busy: HashMap::new(), net: false })
    }

    /// Мастерская на экране (`OnWorkshop`, `OnBuyVehicle`): справа `GarageWnd` или окно машин,
    /// характеристики слева — под рамками панели.
    /// Окно машин прилавка (`IW_WND_BUY_VEHICLE`).
    pub fn showroom_wnd(&self) -> Option<usize> {
        self.showroom.as_ref().map(|s| s.wnd)
    }

    /// Закрыть окно машин (`MotherPanel::OnEscape`: при `IW_WND_BUY_VEHICLE` — `OnWorkshop`). `true` — было открыто;
    /// окна по местам ставит панель.
    pub fn close_showroom(&mut self) -> bool {
        std::mem::take(&mut self.showroom_open)
    }

    pub fn shown(&self, ui: &Ui) -> bool {
        ui.wnds[self.wnd].parent.is_some() || self.showroom.as_ref().is_some_and(|s| ui.wnds[s.wnd].parent.is_some())
    }

    /// Открыть или закрыть окно машин (`OnBuyVehicle` и `UM_HIDE_WINDOW` 67 → `OnWorkshop`) на месте
    /// `GarageWnd`.
    fn set_showroom(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, on: bool) {
        self.showroom_open = on && self.showroom.is_some();
        if self.showroom_open {
            self.refresh_showroom(world, building);
            self.close_list(ui);
        }
        // Окна по местам ставит панель (`OnBuyVehicle`, `OnWorkshop`).
        self.layout_changed = true;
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
        let busy = self.busy.get(&room.cur).filter(|_| cur.is_some());
        if let Some(p) = room.price {
            ui.wnds[p].caption = match busy {
                Some(nick) => format!("{}: {nick}", crate::strings::tr(BUSY)),
                None => cur.map_or(String::new(), |_| crate::shop::object_sell_price(game, world, building, room.cur).to_string()),
            };
        }
        // Окно машины прилавка (`VehicleWnd::SetVehicleId`): имя, модель, характеристики, кабина и кузов, орудия.
        if let Some(v) = self.room_view.as_mut() {
            v.update(ui, game, world, if cur.is_some() { room.cur } else { -1 }, None, 0);
        }
        // `UpdateNextPrevButtonsStates`, `SkinSwitcher::UpdateSkinButtonsStates`.
        let parts = crate::skins::world_parts(game, world, room.cur);
        let skin = cur.map_or(-1, |e| e.skin);
        let skin_to = |fwd: bool| cur.is_some() && crate::skins::step(game, &world.skins_to_load, &parts, skin, fwd).is_some();
        for (b, on) in [(room.prev, step(&room.list, room.cur, false) != -1), (room.next, step(&room.list, room.cur, true) != -1), (room.buy, room.cur != -1 && busy.is_none()), (room.skin_prev, skin_to(false)), (room.skin_next, skin_to(true))] {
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
        self.dragging = None;
        if let Some(i) = self.svc.take() {
            let l = &self.services[i];
            ui.detach(l.wnd);
            for (name, b) in &mut self.buttons {
                if *name == l.button {
                    b.is_selected = false;
                }
            }
        }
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

    /// Идёт примерка скина (окно скинов открыто): машина и скин, что был до окна (`m_savedSkinId`) — его видят
    /// другие игроки сети, пока скин не куплен (№215).
    pub fn skin_preview(&self) -> Option<(i32, i32)> {
        self.skins.as_ref().filter(|s| self.skins_open && s.vehicle != -1 && s.saved != -1).map(|s| (s.vehicle, s.saved))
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

    /// Открыть или закрыть список службы (`OnRefuelList`, `OnRepairList`, `OnRechargeList` → `OpenList`).
    fn toggle_service(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, i: usize) {
        if self.svc == Some(i) {
            self.close_list(ui);
            return;
        }
        self.close_list(ui);
        let l = self.services[i].wnd;
        ui.wnds[l].parent = Some(self.wnd);
        ui.wnds[self.wnd].children.push(l);
        self.svc = Some(i);
        let name = self.services[i].button;
        for (n, b) in &mut self.buttons {
            if *n == name {
                b.is_selected = true;
            }
        }
        self.create_service_rows(ui, game, world, building, vehicle, i);
    }

    /// Строки списка службы (`AdvancedList::CreateItems`, `AdvancedButton::SetupForObj`): копии заготовки, имя и
    /// значок службы, значения, простой режим.
    fn create_service_rows(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, i: usize) {
        self.dragging = None;
        let service = self.services[i].service;
        let objs = crate::garage::service_objs(game, world, vehicle, service);
        let list = &mut self.services[i];
        for r in list.rows.drain(..) {
            ui.detach(r.wnd);
        }
        for obj in objs {
            let wnd = ui.clone_under(list.pattern, "AdvancedButton", list.wnd);
            // `AdvancedList::AddItem` → `AddChild`: строка — в конец.
            ui.wnds[list.wnd].children.retain(|&c| c != wnd);
            ui.wnds[list.wnd].children.push(wnd);
            let mut parts = [0; 11];
            for (k, (_, class)) in SERVICE_PARTS.iter().enumerate() {
                parts[k] = ui.clone_under(list.pattern_parts[k], class, wnd);
            }
            let row = ServiceRow { wnd, obj, parts, advanced: false, notch: 0, max: 0, possible: 0 };
            // `UpdateServiceName`, `UpdateServiceIco`.
            let (name, ico) = service_label(ui, game, world, vehicle, service, obj);
            ui.wnds[row.part("wndName")].caption = name;
            ui.wnds[row.part("wndIco")].image = ico;
            list.rows.push(row);
        }
        for k in 0..self.services[i].rows.len() {
            self.service_row_update(ui, game, world, building, vehicle, i, k);
            self.service_mode(ui, i, k);
        }
        self.service_layout(ui, i);
    }

    /// Значения строки за кадр (`AdvancedButton::FullUpdate`): сколько выбрано, сколько недостаёт, на сколько
    /// хватит денег, цена; ползунок (`UpdateSlider`: у простой строки — на всё, что по карману), стрелки, число
    /// «выбрано/недостаёт», цена цветом доли, подсказка.
    #[allow(clippy::too_many_arguments)]
    fn service_row_update(&mut self, ui: &mut Ui, game: &Game, world: &World, building: i32, vehicle: i32, i: usize, k: usize) {
        use crate::garage as g;
        let service = self.services[i].service;
        let row = &mut self.services[i].rows[k];
        let money = world.money_of(world.host()) as i32;
        let units = row.notch;
        let max = g::service_max_units(game, world, service, row.obj);
        let unit_price = g::service_unit_price(game, world, building, vehicle, service, row.obj);
        let possible = g::service_possible(max, unit_price, money);
        let summary = g::service_price(unit_price, units);
        // `SetMinMax(0, max)`, `SetMaxPossible`: выбранное не дальше наибольшего и того, что по карману.
        row.max = max.max(0);
        row.notch = row.notch.clamp(0, row.max);
        row.possible = possible.clamp(0, row.max);
        row.notch = row.notch.min(row.possible);
        if !row.advanced {
            row.notch = row.possible;
        }
        let (left, right) = (row.part("btnLeft"), row.part("btnRight"));
        for (b, on) in [(left, row.notch > 0), (right, row.notch < row.possible)] {
            if on {
                ui.wnds[b].style &= !super::WS_DISABLE;
            } else {
                ui.wnds[b].style |= super::WS_DISABLE;
            }
        }
        ui.wnds[row.part("wndUnits")].caption = format!("{units}/{max}");
        let price = row.part("wndPrice");
        ui.wnds[price].caption = summary.to_string();
        ui.wnds[price].text_color = if max == 0 {
            SERVICE_NORMAL
        } else {
            match (units as f32 / max as f32 * 100.0) as i32 {
                p if p >= 100 => SERVICE_GREEN,
                p if p >= 50 => SERVICE_YELLOW,
                _ => SERVICE_RED,
            }
        };
        // `UpdateTooltip`: служба, состояние покупки; у подробной — цена единицы, сколько и почём.
        let ids = match service {
            Service::Refuel => ["Refuel", "RefuelNotNeed", "RefuelUnavailable", "RefuelPartial", "RefuelFull"],
            Service::Repair => ["Repair", "RepairNotNeed", "RepairUnavailable", "RepairPartial", "RepairFull"],
            Service::Recharge => ["Recharge", "RechargeNotNeed", "RechargeUnavailable", "RechargePartial", "RechargeFull"],
        };
        let state = if max == 0 {
            Some(ids[1])
        } else if possible == 0 {
            Some(ids[2])
        } else if units != 0 && units < max {
            Some(ids[3])
        } else if units == max {
            Some(ids[4])
        } else {
            None
        };
        let mut tip = ui.string(ids[0]);
        if let Some(s) = state {
            tip += &format!("|{}: {}", ui.string("State"), ui.string(s));
        }
        if row.advanced {
            let precision = game.config_str("guiFloatPrecision").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(2).clamp(0, 10) as usize;
            tip += &format!("||{}: {unit_price:.precision$}", ui.string("OneUnitPrice"));
            tip += &format!("|{}: {units}", ui.string("NumUnitsToBuy"));
            tip += &format!("|{}: {summary}", ui.string("SummaryPrice"));
        }
        ui.wnds[row.part("btnActiveZone")].tip = tip;
    }

    /// Режим строки сменился (`AdvancedButton::OnChangeMode`): ползунок — на всё, что по карману; рамка — у
    /// подробной; высота (`RecalcLayot`: по нижнему краю окон, у простой — без окон ползунка, плюс край и рамка
    /// панели); кнопка режима — плюс или минус и подсказка (`UpdateAdvanceButtonState`).
    fn service_mode(&mut self, ui: &mut Ui, i: usize, k: usize) {
        let row = &mut self.services[i].rows[k];
        row.notch = row.possible;
        let frame = row.part("wndFrame");
        if row.advanced {
            ui.wnds[frame].style |= super::WS_IS_VISIBLE;
        } else {
            ui.wnds[frame].style &= !super::WS_IS_VISIBLE;
        }
        let skip: Vec<usize> = if row.advanced { Vec::new() } else { ADVANCED_PARTS.iter().map(|n| row.part(n)).collect() };
        let bottom = ui.wnds[row.wnd].children.iter().filter(|c| !skip.contains(c)).map(|&c| ui.wnds[c].bounds.y + ui.wnds[c].bounds.h).fold(0.0, f32::max);
        let w = &ui.wnds[row.wnd];
        let mut edge = w.client_edges[3];
        if w.style & super::WS_NOFRAME == 0 && w.pane_flags & 2 != 0 {
            edge += ui.pane_bar_used(&w.pane, 0);
        }
        ui.wnds[row.wnd].bounds.h = edge + bottom;
        let advance = row.part("btnAdvance");
        ui.wnds[advance].pane = if row.advanced { "PaneMinusArrow1" } else { "PanePlusArrow1" }.into();
        ui.wnds[advance].tip = ui.string(if row.advanced { "ToSimpleMode" } else { "ToAdvancedMode" });
    }

    /// Кнопка режима строки (`OnBtnAdvanceClick` → `AdvancedList::OnAdvancedModeChanged`): простая становится
    /// подробной, прочие — простыми; подробная — простой.
    fn toggle_advanced(&mut self, ui: &mut Ui, i: usize, k: usize) {
        let to = (!self.services[i].rows[k].advanced).then_some(k);
        for n in 0..self.services[i].rows.len() {
            let on = to == Some(n);
            if self.services[i].rows[n].advanced != on {
                self.services[i].rows[n].advanced = on;
                self.service_mode(ui, i, n);
            }
        }
        self.dragging = None;
        self.service_layout(ui, i);
    }

    /// `AdvancedList::RecalcLayot`: строки сверху вниз через промежуток; список — по ним, низом к низу своей кнопки,
    /// но не ниже края интерфейса.
    fn service_layout(&mut self, ui: &mut Ui, i: usize) {
        let l = &self.services[i];
        let w = &ui.wnds[l.wnd];
        let frame = if w.style & super::WS_NOFRAME == 0 && w.pane_flags & 2 != 0 { ui.pane_bar_used(&w.pane, 0) } else { 0.0 };
        let (top_edge, bottom_edge) = (w.client_edges[1], w.client_edges[3]);
        let mut y = top_edge + frame;
        for (n, r) in l.rows.iter().enumerate() {
            ui.wnds[r.wnd].bounds.y = y;
            y += ui.wnds[r.wnd].bounds.h;
            if n + 1 != l.rows.len() {
                y += SERVICE_SPACE;
            }
        }
        let total = l.rows.last().map_or(0.0, |r| {
            let b = ui.wnds[r.wnd].bounds;
            b.y + b.h + frame + bottom_edge
        });
        let switch = self.buttons.iter().find(|(n, _)| *n == l.button).map_or(Rect::default(), |(_, b)| ui.wnds[b.wnd].bounds);
        let mut top = switch.y + switch.h - total;
        if top + total > ui.height {
            top = ui.height - total;
        }
        let w = &mut ui.wnds[l.wnd];
        w.bounds.h = total;
        w.bounds.y = top;
    }

    /// Ползунок строки — к точке мыши (`SliderWnd::OnMouseMove`: доля по ширине без бегунка; `BuyServiceSlider::SetNotch`:
    /// не дальше того, что по карману).
    fn drag_service(&mut self, x: f32) {
        let (Some(i), Some((k, r))) = (self.svc, self.dragging) else { return };
        let notch = self.slider_ratio * r.h;
        let Some(row) = self.services[i].rows.get_mut(k) else { return };
        let t = ((x - r.x - notch * 0.5) / (r.w - notch)).clamp(0.0, 1.0);
        row.notch = ((row.max as f32 * t) as i32).clamp(0, row.possible);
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
            // Сеть: за деталь идёт сделка у другого игрока — его ник у имени, купить нельзя.
            let busy = self.busy.get(&row.obj);
            if let (Some(nick), Some(&(_, w))) = (busy, row.vals.iter().find(|(n, _)| *n == "wndName")) {
                ui.wnds[w].caption = format!("{} ({}: {nick})", ui.wnds[w].caption, crate::strings::tr(BUSY));
            }
            if let Some(b) = row.buy {
                if busy.is_some() {
                    ui.wnds[b].style |= super::WS_DISABLE;
                } else {
                    ui.wnds[b].style &= !super::WS_DISABLE;
                }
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
            (g::units_to_refuel(world, vehicle), g::possible_refuel(world, world.host(), vehicle)),
            (g::units_to_repair(world, vehicle), g::possible_repair(game, world, world.host(), building, vehicle)),
            (g::units_to_recharge(game, world, vehicle), g::possible_recharge(game, world, world.host(), vehicle)),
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
        // Открытый список деталей: прилавок сменился (сеть: прилавки хоста, `netshop`; у оригинала список строится при
        // открытии, и прилавок под ним не меняется) — строки заново. Только в сети.
        if let Some(i) = self.cur.filter(|_| self.net) {
            let resource = if self.lists[i].kind == TradeKind::Cabin { "CABIN" } else { "BASKET" };
            if g::compatible_parts(game, world, building, vehicle, resource) != self.lists[i].rows.iter().map(|r| r.obj).collect::<Vec<_>>() {
                self.lists[i].sel = None;
                self.create_rows(ui, game, world, building, vehicle, i);
                self.layout(ui, i);
            }
        }
        self.update_rows(ui, game, world, building);
        // Открытый список службы (`AdvancedList::GameDataUpdate`): сменились части машины — строки заново
        // (`OnVehiclePartChanged`), иначе — значения строк (`OnNewFrame`).
        if let Some(i) = self.svc {
            let objs = g::service_objs(game, world, vehicle, self.services[i].service);
            if objs != self.services[i].rows.iter().map(|r| r.obj).collect::<Vec<_>>() {
                self.create_service_rows(ui, game, world, building, vehicle, i);
            } else {
                for k in 0..self.services[i].rows.len() {
                    self.service_row_update(ui, game, world, building, vehicle, i, k);
                }
            }
        }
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
        // Окна строки службы — в пределах строки: у простой ползунок и стрелки срезаны её высотой.
        if let Some(i) = self.svc {
            for r in &self.services[i].rows {
                if inside(&ui.screen_rect(r.wnd), x, y) {
                    cands.extend(["btnActiveZone", "btnAdvance", "btnLeft", "btnRight", "wndSlider"].map(|n| r.part(n)));
                }
            }
        }
        cands.into_iter().find(|&w| on_screen(ui, w) && ui.wnds[w].style & super::WS_DISABLE == 0 && inside(&ui.screen_rect(w), x, y))
    }

    /// Нажатие левой кнопки над мастерской: `true` — нажатие её.
    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        self.pressed = self.hit(ui, x, y);
        // Ползунок строки службы (`SliderWnd::OnMouseButton0`): тянется, пока кнопка зажата.
        if let (Some(i), Some(w)) = (self.svc, self.pressed) {
            if let Some(k) = self.services[i].rows.iter().position(|r| r.part("wndSlider") == w) {
                self.dragging = Some((k, ui.screen_rect(w)));
                self.drag_service(x);
            }
        }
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
        self.drag_service(x);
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
        if self.dragging.take().is_some() {
            self.pressed = None;
            return None;
        }
        let hit = self.hit(ui, x, y).filter(|&w| self.pressed == Some(w));
        self.pressed = None;
        let w = hit?;
        // Строка службы (`AdvancedButton::OnWndNotify`): купить выбранное, режим, меньше, больше.
        if let Some(i) = self.svc {
            if let Some(k) = self.services[i].rows.iter().position(|r| r.parts.contains(&w)) {
                let service = self.services[i].service;
                let r = &mut self.services[i].rows[k];
                if w == r.part("btnActiveZone") {
                    return (r.notch != 0).then_some(Action::Service(service, r.obj, r.notch));
                }
                if w == r.part("btnLeft") {
                    r.notch = (r.notch - 1).clamp(0, r.possible);
                } else if w == r.part("btnRight") {
                    r.notch = (r.notch + 1).clamp(0, r.possible);
                } else if w == r.part("btnAdvance") {
                    self.toggle_advanced(ui, i, k);
                }
                return None;
            }
        }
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
            "btnRefuelList" | "btnRepairList" | "btnRechargeList" => {
                if let Some(i) = self.services.iter().position(|l| l.button == name) {
                    self.toggle_service(ui, game, world, building, vehicle, i);
                }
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
        if let Some(r) = self.svc.and_then(|i| self.services[i].rows.iter().find(|r| r.part("wndSlider") == id)) {
            self.paint_service_slider(ui, id, r, original, clipped, out);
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

    /// `BuyServiceSlider::OnPaint`: края, полоса, бегунок; то, на что не хватает денег (от `possible` до конца), —
    /// полоса красным, правый край притушен.
    fn paint_service_slider(&self, ui: &Ui, id: usize, r: &ServiceRow, original: &Rect, clipped: &Rect, out: &mut Vec<Sprite>) {
        let w = &ui.wnds[id];
        let clr = if w.style & super::WS_DISABLE != 0 || w.style & super::WS_GRAYED != 0 { ui.resolve(3) } else { 0xFFFF_FFFF };
        let side = self.slider_tex[0].as_ref().map_or(0.0, |t| ui.texture_size(t).0);
        let (sw, h) = (w.bounds.w, w.bounds.h);
        let notch = self.slider_ratio * h;
        let capped = r.possible < r.max;
        ui.imaged(original, clipped, &Rect::new(0.0, 0.0, side, h), clr, self.slider_tex[0].clone(), [0.0, 0.0, 1.0, 1.0], out);
        ui.imaged(original, clipped, &Rect::new(sw - side, 0.0, side, h), if capped { 0x8100_0000 } else { clr }, self.slider_tex[1].clone(), [0.0, 0.0, 1.0, 1.0], out);
        let mut body = Rect::new(side, 0.0, sw - side * 2.0, h);
        if capped {
            let frac = r.possible as f32 / r.max as f32;
            let split = if frac == 0.0 { side } else { notch * 0.5 + (sw - notch) * frac };
            let off = Rect::new(split, 0.0, sw - split - side, h);
            ui.imaged(original, clipped, &off, 0x80FF_0000, self.slider_tex[2].clone(), [0.0, 0.0, off.w / h, 1.0], out);
            body.w = split - body.x;
        }
        ui.imaged(original, clipped, &body, clr, self.slider_tex[2].clone(), [0.0, 0.0, body.w / h, 1.0], out);
        // Без недостачи (0 из 0) доля бегунка у оригинала — 0/0: бегунок не виден.
        if r.max > 0 {
            let t = r.notch as f32 / r.max as f32;
            ui.imaged(original, clipped, &Rect::new((sw - notch) * t, 0.0, notch, h), clr, self.slider_tex[3].clone(), [0.0, 0.0, 1.0, 1.0], out);
        }
    }

}

/// Имя и значок строки службы (`GetServiceName`, `GetServiceIco`): заправка — «Заправка»; ремонт — машина
/// («Конструкция»), кабина, кузов или орудие (полное имя прототипа, значок типа стрельбы); перезарядка — орудие.
fn service_label(ui: &Ui, game: &Game, world: &World, vehicle: i32, s: Service, obj: i32) -> (String, Option<PathBuf>) {
    let gun = |obj: i32| {
        let Some(e) = world.get(obj).filter(|e| crate::affix::GUN_CLASSES.contains(&e.class.as_str()) || e.class == "CompoundGun") else { return (String::new(), None) };
        // `GetPrototypeFullName`: ключи `model_names` — в нижнем регистре (бортовые `mrakSideGun` и спецоружие с
        // заглавной выходили именем прототипа, #110).
        let name = ui.model_names.get(&e.prototype.to_ascii_lowercase()).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| e.prototype.clone());
        // Значок составного — по типу стрельбы первой половинки (`CompoundGunPrototypeInfo::GetFiringType`).
        let fire = world.items.compound_parts(&e.prototype).first().map_or(e.prototype.as_str(), |(_, p)| p.as_str());
        (name, super::iteminfo::firing_type(game, fire).and_then(|t| ui.icon(t)))
    };
    let named = |id: &str| (ui.string(id), ui.icon(id));
    match s {
        Service::Refuel => named("Refuelling"),
        Service::Recharge => gun(obj),
        Service::Repair if obj == vehicle => named("Construction"),
        Service::Repair => match world.get(obj).and_then(|e| e.slot.clone()) {
            Some(slot) if slot.eq_ignore_ascii_case("CABIN") => named("Cabin"),
            Some(slot) if slot.eq_ignore_ascii_case("BASKET") => named("Basket"),
            _ => gun(obj),
        },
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

#[cfg(test)]
mod tests {
    use super::*;

    /// #110: строки перезарядки бортовых орудий и спецоружия (прототипы `hailSideGun`, `engineOilPusher` с заглавной
    /// внутри) — полным именем из `model_names.xml`, как `GetPrototypeFullName`, а не именем прототипа.
    #[test]
    fn recharge_rows_use_full_names_for_mixed_case_prototypes() {
        let game = Game::open(Game::locate(None).unwrap()).unwrap();
        let mut world = World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let ui = Ui::new(&game, "r1m1", 1920.0, 1080.0);
        for proto in ["hailSideGun", "mrakSideGun", "engineOilPusher", "nailsPusher", "minePusher", "hornet01"] {
            let gun = world.create(proto);
            let want = ui.model_names.get(&proto.to_ascii_lowercase()).cloned().filter(|v| !v.is_empty()).expect(proto);
            let (name, _) = service_label(&ui, &game, &world, -1, Service::Recharge, gun);
            assert_eq!(name, want, "{proto}");
        }
    }
}
