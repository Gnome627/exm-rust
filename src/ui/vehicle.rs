//! Окно машины (`VehicleWnd`, `PlayerVehicleWnd`, `charwindows/`): модель машины (`ComplexModelWnd`), имя и три
//! вкладки — характеристики машины (`VehicleCharacteristicsWnd`), кабина и кузов (`CabinCharacteristicsWnd`,
//! `BasketCharacteristicsWnd` в `wndCBCharacteristics`) и группы оружия (`WeaponSlotList` из `WeaponSlotWnd` с
//! кнопками групп `WeaponGroupButtonList`). У окон машины игрока (слева в мастерской, справа в поле) — ещё окно
//! повреждений (`DamageInfoWnd`). Вкладка общая у всех окон машины: щелчок в одном переключает все (сообщение
//! 65690 `OnCharacteristicTabSelChanged`).
//!
//! «Примерка» (`VEHICLE_HACKED`, `PlayerVehicleWnd::SetupForHackedVehiclePart`): выбранная в мастерской кабина или
//! кузов встаёт на копию машины игрока (орудия, которым больше не на чем стоять, снимаются), значения сравниваются
//! с машиной игрока — разница в скобках, зелёным лучше, красным хуже (`UpdateValueHacked`). В обычном виде
//! значение сравнивается с базой без гаджетов (`GetBasePropertyValFromVehicle`) и красится целиком
//! (`UpdateValueNormal`).

use super::{Rect, Sprite, Ui, WS_NOFRAME};
use crate::game::Game;
use crate::world::World;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Вкладка всех окон машины (`TAB_ID_VEHICLE_CHARACTERISTICS`, `TAB_ID_CB_CHARACTERISTICS`, `TAB_ID_WEAPON_GROUPS`).
static CUR_TAB: AtomicUsize = AtomicUsize::new(0);
const TAB_NAMES: [&str; 3] = ["tabBtnVehicleCharacteristics", "tabBtnCBCharacteristics", "tabBtnWeaponGroups"];

/// Значения окна характеристик машины (`VehicleCharacteristicsWnd::AuxInfo`).
const VCHAR_VALUES: [&str; 11] = ["wndMaxHealthVal", "wndMaxFuelVal", "wndPiercingVal", "wndBlastVal", "wndEnergyVal", "wndMaxDurabilityVal", "wndBasketCapacityVal", "wndMaxSpeedVal", "wndTorqueVal", "wndWeightVal", "wndControlVal"];
const CB_VALUES: [&str; 9] = ["wndPiercingVal", "wndBlastVal", "wndEnergyVal", "wndMaxDurabilityVal", "wndWeightVal", "wndMaxSpeedVal", "wndTorqueVal", "wndControlVal", "wndBasketCapacityVal"];

/// Цвета сравнения (`CharacteristicsWnd::CAuxInfo`), орудия нет (`m_colorGunNone`).
const RED: u32 = 0xFF90_4040;
const GREEN: u32 = 0xFF23_961B;
const GUN_NONE: u32 = (-7_323_584i32) as u32;
/// Строк орудий (`NUM_WEAPON_SLOTS`), промежуток между ними (`m_space`).
const WEAPON_SLOTS: usize = 6;
const SLOT_SPACE: f32 = -2.0;

/// `GetColorByVal` и `GetDiffValPrefix`: больше базы — зелёный (у «чем меньше, тем лучше» — красный).
fn color_by(val: i32, base: i32, inverted: bool) -> Option<u32> {
    match val.cmp(&base) {
        std::cmp::Ordering::Greater => Some(if inverted { RED } else { GREEN }),
        std::cmp::Ordering::Less => Some(if inverted { GREEN } else { RED }),
        std::cmp::Ordering::Equal => None,
    }
}

/// `CharacteristicsWnd::UpdateValue`: обычный вид — число цветом сравнения (без учёта «наоборот», как у
/// оригинала), примерка — число и разница в скобках.
fn value_text(val: i32, base: i32, inverted: bool, hacked: bool, own_color: u32) -> String {
    if !hacked {
        return match color_by(val, base, false) {
            Some(c) => format!("@{c:08x}{val}"),
            None => val.to_string(),
        };
    }
    let diff = val - base;
    if diff == 0 {
        return val.to_string();
    }
    let c = color_by(diff, 0, inverted).unwrap_or(own_color);
    let sign = if diff > 0 { "+" } else { "" };
    format!("{val}(@{c:08x}{sign}{diff}@{own_color:08x})")
}

/// Окно характеристик кабины или кузова (`CBCharacteristicsWnd`).
struct CbView {
    vals: Vec<(&'static str, usize)>,
    name: Option<usize>,
    ico: Option<usize>,
    slot: &'static str,
}

/// Заготовка строки орудия (`WeaponSlotWnd::Pattern`) и кнопок групп (`WeaponGroupButtonList::Pattern`): места
/// детей — от строки.
struct SlotPattern {
    row: usize,
    part_ico: usize,
    name: usize,
    gun_ico: usize,
    inactive: Option<usize>,
    groups: Option<usize>,
    buttons: Vec<usize>,
}

/// Строка орудия: гнездо (пусто — строка-заполнитель), окна, кнопки групп (только у машины игрока).
struct SlotRow {
    slot: String,
    wnd: usize,
    buttons: Vec<usize>,
    /// Состояние кнопок (`WeaponGroupButton::State`): выбрана группа (номер), нет орудия — все выключены.
    group: Option<usize>,
    has_gun: bool,
}

struct SlotList {
    wnd: usize,
    pattern: Option<SlotPattern>,
    rows: Vec<SlotRow>,
    /// Что показано: машина, её гнёзда и части, группы.
    shown: String,
}

/// Что делать по щелчку в окне машины.
pub enum Action {
    /// Орудие гнезда — в группу (`WeaponGroupButtonList::OnBtnWeaponGroupClick`).
    Group(String, usize),
}

pub struct VehicleView {
    pub wnd: usize,
    name: Option<usize>,
    model: Option<super::model::ModelWnd>,
    model_shown: String,
    tabs: [Option<usize>; 3],
    tab_items: [Option<usize>; 3],
    shown_tab: Option<usize>,
    vals: Vec<(&'static str, usize)>,
    cabin: Option<CbView>,
    basket: Option<CbView>,
    slots: Option<SlotList>,
    damage: Option<super::hud::DamageInfo>,
    pressed: Option<usize>,
    /// Показанная машина и примерка (гнездо и часть).
    pub vehicle: i32,
    pub hack: Option<(String, i32)>,
    /// Окно машины игрока (`PlayerVehicleWnd`): только у него группы оружия и примерка.
    pub player: bool,
}

impl VehicleView {
    /// `VehicleWnd::GameDataSetup`: имя, модель из `wndTruckPicture`, вкладки — окна своих файлов
    /// (`IW_WND_*_CHARACTERISTICS_*`, `IW_WND_WEAPON_INFO_LIST_IN_CHAR_WND_*`), окно кабины и кузова внутри
    /// `wndCBCharacteristics`; у окна машины игрока — окно повреждений (`IW_WND_DAMAGEINFO_IN_CHARACTERISTIC_WND_*`).
    pub fn new(game: &Game, ui: &mut Ui, panel: usize, file: &str, player: bool) -> Option<VehicleView> {
        let wnd = ui.load(game, &crate::ui::layout::dialog(game, &file), panel)?;
        let name = ui.find(wnd, "lblName");
        let mut model_wnd = None;
        let model = ui.find(wnd, "wndTruckPicture").map(|p| {
            let m = ui.from_pattern(p, "ComplexModelWnd");
            model_wnd = Some(m);
            let mut view = super::model::ModelWnd::complex(ui, m);
            if player {
                view.environment = ui.wnds[wnd].back.clone().map(crate::render::PreviewBackground::TruckPanel);
            }
            view
        });
        let tabs = TAB_NAMES.map(|n| ui.find(wnd, n));
        for t in tabs.into_iter().flatten() {
            ui.wnds[t].style |= WS_NOFRAME;
        }
        // Вкладка характеристик машины.
        let vchar = ui.load(game, &crate::ui::layout::dialog(game, "vehiclecharacteristicswnd.xml"), wnd);
        let vals = vchar.map_or(Vec::new(), |v| VCHAR_VALUES.iter().filter_map(|&n| Some((n, ui.find(v, n)?))).collect());
        // Кабина и кузов: окна внутри `wndCBCharacteristics`, само оно — вкладка (`RemoveChild` из окна машины).
        let cb = ui.find(wnd, "wndCBCharacteristics");
        let cb_view = |ui: &mut Ui, file: &str, slot: &'static str| -> Option<CbView> {
            let w = ui.load(game, &crate::ui::layout::dialog(game, &file), cb?)?;
            let vals = CB_VALUES.iter().filter_map(|&n| Some((n, ui.find(w, n)?))).collect();
            let ico = ui.find(w, "wndCBIco");
            Some(CbView { vals, name: ui.find(w, "wndCBName"), ico, slot })
        };
        let cabin = cb_view(ui, "cabincharacteristicswnd.xml", "CABIN");
        let basket = cb_view(ui, "basketcharacteristicswnd.xml", "BASKET");
        // Группы оружия (`WeaponSlotList::GameDataSetup`: заготовки строки и кнопок вынимаются).
        let slots = ui.load(game, &crate::ui::layout::dialog(game, "weaponinfolistincharwnd.xml"), wnd).map(|w| {
            let take = |ui: &mut Ui, name: &str, row: Option<usize>| -> Option<usize> {
                let c = ui.find(w, name)?;
                ui.detach(c);
                if let Some(r) = row {
                    let (rx, ry) = (ui.wnds[r].bounds.x, ui.wnds[r].bounds.y);
                    ui.wnds[c].bounds.x -= rx;
                    ui.wnds[c].bounds.y -= ry;
                }
                ui.wnds[c].children.clear();
                Some(c)
            };
            let pattern = (|| {
                // Кнопки групп — от окна групп (`WeaponGroupButtonList::LoadPattern`), само оно — от строки.
                let groups_wnd = ui.find(w, "wndWeaponGroups").filter(|&g| g != w);
                let buttons: Vec<usize> = (1..=5).filter_map(|i| take(ui, &format!("btnWeaponGroup_{i}"), groups_wnd)).collect();
                let row = take(ui, "wndWeaponSlot", None)?;
                let groups = groups_wnd.and_then(|_| take(ui, "wndWeaponGroups", Some(row)));
                let part_ico = take(ui, "wndGunPartIco", Some(row))?;
                let name = take(ui, "wndGunName", Some(row))?;
                let gun_ico = take(ui, "wndGunIco", Some(row))?;
                let inactive = take(ui, "wndInactiveBg", Some(row));
                Some(SlotPattern { row, part_ico, name, gun_ico, inactive, groups, buttons })
            })();
            SlotList { wnd: w, pattern, rows: Vec::new(), shown: String::new() }
        });
        let damage = if player {
            ui.load(game, &crate::ui::layout::dialog(game, "damageinfoincharacteristicwnd.xml"), wnd).map(|d| super::hud::DamageInfo::setup(ui, d, true))
        } else {
            None
        };
        // Модель — под всеми окнами машины (`PlayerVehicleWnd::GameDataSetup`/`SetVehicleType`,
        // `WorkshopVehicleWnd::GameDataSetup`: `MoveChildToLastPosition(m_wndVehicleModel)`): иначе крупная машина
        // закрывала окно повреждений, загруженное после неё (№332).
        if let Some((m, p)) = model_wnd.and_then(|m| Some((m, ui.wnds[m].parent?))) {
            ui.move_last(p, m);
        }
        let tab_items = [vchar, cb, slots.as_ref().map(|s| s.wnd)];
        for t in tab_items.into_iter().flatten() {
            ui.detach(t);
        }
        ui.detach(wnd);
        Some(VehicleView { wnd, name, model, model_shown: String::new(), tabs, tab_items, shown_tab: None, vals, cabin, basket, slots, damage, pressed: None, vehicle: -1, hack: None, player })
    }

    pub fn shown(&self, ui: &Ui) -> bool {
        ui.wnds[self.wnd].parent.is_some()
    }

    /// `VehicleWnd::ShowTab`: окно вкладки — в окно машины, прочие — вон.
    fn show_tab(&mut self, ui: &mut Ui, tab: usize) {
        if self.shown_tab == Some(tab) {
            return;
        }
        self.shown_tab = Some(tab);
        for (i, item) in self.tab_items.iter().enumerate() {
            let Some(w) = *item else { continue };
            let here = ui.wnds[w].parent == Some(self.wnd);
            if i == tab && !here {
                ui.wnds[w].parent = Some(self.wnd);
                ui.wnds[self.wnd].children.push(w);
            } else if i != tab && here {
                ui.detach(w);
            }
        }
        // Модель — снова под всем (`SetVehicleType` → `MoveChildToLastPosition`, №332).
        if let Some(m) = self.model.as_ref().map(|m| m.wnd) {
            if ui.wnds[m].parent == Some(self.wnd) {
                ui.move_last(self.wnd, m);
            }
        }
    }

    /// Кадр (`OnNewFrame` вкладок, `SetVehicleId` при смене машины или частей): вкладка, имя, модель, значения,
    /// кабина и кузов, строки орудий, повреждения (`st` — состояние машины игрока).
    pub fn update(&mut self, ui: &mut Ui, game: &Game, world: &World, vehicle: i32, st: Option<&crate::drive::PlayerStatus>, now: u64) {
        self.vehicle = vehicle;
        self.show_tab(ui, CUR_TAB.load(Ordering::Relaxed));
        let player_vehicle = world.player_vehicle().unwrap_or(-1);
        // Примерка: копия машины игрока с выбранной частью.
        let hacked = self.player && self.hack.is_some() && world.get(vehicle).is_some();
        let parts = if hacked { hacked_parts(game, world, vehicle, self.hack.as_ref()) } else { world.parts_of(vehicle) };
        let base_vehicle = if hacked { player_vehicle } else { vehicle };
        // `UpdateVehicleName`.
        if let Some(n) = self.name {
            let proto = world.get(vehicle).map_or(String::new(), |e| e.prototype.clone());
            ui.wnds[n].caption = if proto.is_empty() { String::new() } else { ui.model_names.get(&proto.to_ascii_lowercase()).filter(|v| !v.is_empty()).cloned().unwrap_or(proto) };
        }
        // Модель (`ComplexModelWnd::SetObjId`).
        if let Some(m) = self.model.as_mut() {
            match world.get(vehicle) {
                Some(e) => {
                    let refit: Vec<(String, String)> = crate::generator::slots(game, &e.prototype)
                        .iter()
                        .filter(|s| s.parent.is_some())
                        .map(|s| (s.id.clone(), parts.get(&s.id).and_then(|&o| world.get(o)).map_or(String::new(), |p| p.prototype.clone())))
                        .collect();
                    // Скин — машины (у примерки — машины игрока: `SetPartSkin(hackedVeh->GetSkin())`).
                    let skin = world.get(base_vehicle).map_or(e.skin, |b| b.skin);
                    let belong = world.get(base_vehicle).map_or(e.belong, |b| b.belong);
                    // Машина игрока — со своими повреждениями (`SetupForVehicle` берёт её узлы); примерка — копия по
                    // прототипам.
                    let look = st.map(|s| &*s.look).filter(|_| !hacked && vehicle == player_vehicle);
                    let key = format!("{vehicle}:{}:{refit:?}:{skin}:{belong}:{}", e.prototype, look.map_or(0, |l| l.rev));
                    if self.model_shown != key {
                        self.model_shown = key;
                        m.set_vehicle(game, &e.prototype, &refit, skin, belong, look);
                    }
                }
                None => {
                    if !self.model_shown.is_empty() {
                        self.model_shown.clear();
                        m.clear(ui);
                    }
                }
            }
            m.tick(ui);
        }
        // Характеристики машины (`VehicleCharacteristicsWnd::UpdateCharacteristics`).
        let s = crate::garage::vehicle_stats_with(game, world, vehicle, &parts);
        let base = crate::garage::vehicle_base_stats(game, world, base_vehicle);
        for &(name, w) in &self.vals {
            if world.get(vehicle).is_none() {
                ui.wnds[w].caption.clear();
                continue;
            }
            let own = ui.resolve(ui.wnds[w].text_color);
            ui.wnds[w].caption = value_text(stat(&s, name), stat(&base, name), name == "wndWeightVal", hacked, own);
        }
        // Кабина и кузов (`CBCharacteristicsWnd`, `CabinCharacteristicsWnd`, `BasketCharacteristicsWnd`).
        for cb in [self.cabin.as_ref(), self.basket.as_ref()].into_iter().flatten() {
            let part = parts.get(cb.slot).copied();
            let base_part = world.part_in(base_vehicle, cb.slot);
            if let Some(i) = cb.ico {
                ui.wnds[i].image = part.and_then(|p| world.get(p)).and_then(|e| ui.icon_at(&e.prototype, 0));
                ui.show(i, part.is_some());
            }
            if let Some(n) = cb.name {
                ui.wnds[n].caption = part.map_or(String::new(), |p| super::iteminfo::full_name(ui, world, p));
            }
            let (v, b) = (part.map(|p| part_stats(game, world, p)), base_part.map(|p| part_stats_with_base(game, world, p, (!hacked).then_some(base_vehicle))));
            for &(name, w) in &cb.vals {
                let Some(v) = v.as_ref() else {
                    ui.wnds[w].caption.clear();
                    continue;
                };
                let own = ui.resolve(ui.wnds[w].text_color);
                // У прочности база — 0 (`baseMaxDurability = 0` у оригинала): своя всегда «лучше».
                let base = if name == "wndMaxDurabilityVal" { 0 } else { b.as_ref().map_or(0, |b| part_stat(b, name)) };
                ui.wnds[w].caption = value_text(part_stat(v, name), base, name == "wndWeightVal", hacked, own);
            }
        }
        // Группы оружия.
        let groups = world.weapon_groups.clone();
        let show_groups = vehicle == player_vehicle && vehicle != -1;
        let mut rebuilt = false;
        if let Some(sl) = self.slots.as_mut() {
            let guns = gun_slots(game, world, vehicle, &parts);
            let key = format!("{vehicle}:{guns:?}:{:?}:{show_groups}", parts.iter().map(|(s, o)| (s.clone(), world.get(*o).map(|e| e.prototype.clone()))).collect::<Vec<_>>());
            if sl.shown != key {
                sl.shown = key;
                rebuild_slots(ui, game, world, sl, &guns, &parts, show_groups);
                rebuilt = true;
            }
            for r in &mut sl.rows {
                r.has_gun = parts.contains_key(&r.slot);
                r.group = groups.group_of(&r.slot);
            }
        }
        if rebuilt {
            self.group_tips(ui);
        }
        // Повреждения машины игрока (`DamageInfoWnd`) — только в обычном виде.
        if let (Some(d), Some(st)) = (self.damage.as_mut(), st) {
            d.update(ui, st, now);
        }
    }

    /// Кнопка мыши: вкладка, кнопка группы или вращение модели.
    pub fn press(&mut self, ui: &Ui, x: f32, y: f32) -> bool {
        self.pressed = self.hit(ui, x, y);
        if self.pressed.is_some() {
            return true;
        }
        self.model.as_mut().is_some_and(|m| m.press(ui, x, y))
    }

    pub fn motion(&mut self, x: f32, y: f32) {
        if let Some(m) = self.model.as_mut() {
            m.motion(x, y);
        }
    }

    /// Отпускание над нажатым: вкладка — во всех окнах машины (`OnTabBtn…Click`), кнопка группы — орудие в группу.
    pub fn release(&mut self, ui: &Ui, x: f32, y: f32) -> Option<Action> {
        if let Some(m) = self.model.as_mut() {
            m.release();
        }
        let hit = self.hit(ui, x, y).filter(|&h| self.pressed == Some(h));
        self.pressed = None;
        let w = hit?;
        if let Some(t) = self.tabs.iter().position(|&b| b == Some(w)) {
            CUR_TAB.store(t, Ordering::Relaxed);
            return None;
        }
        let sl = self.slots.as_ref()?;
        for r in &sl.rows {
            if let Some(g) = r.buttons.iter().position(|&b| b == w) {
                return Some(Action::Group(r.slot.clone(), g));
            }
        }
        None
    }

    fn hit(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        let on = |w: usize| on_screen(ui, w) && inside(&ui.screen_rect(w), x, y);
        if let Some(t) = self.tabs.iter().flatten().copied().find(|&t| on(t)) {
            return Some(t);
        }
        let sl = self.slots.as_ref()?;
        sl.rows.iter().flat_map(|r| r.buttons.iter().copied()).find(|&b| on(b))
    }

    /// Свой рисунок: кнопки вкладок (`SelectTabButton`: иконка по имени, выбрана — вторая), кнопки групп
    /// (`WeaponGroupButton::GetTexturesByState`), значки гнёзд и орудий строк.
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, mouse: (f32, f32), out: &mut Vec<Sprite>) {
        let local = |w: usize| Rect::new(0.0, 0.0, ui.wnds[w].bounds.w, ui.wnds[w].bounds.h);
        if let Some(k) = self.tabs.iter().position(|&t| t == Some(id)) {
            let sel = CUR_TAB.load(Ordering::Relaxed) == k;
            ui.imaged(original, clipped, &local(id), 0xFFFF_FFFF, ui.icon_at(TAB_NAMES[k], sel as usize), [0.0, 0.0, 1.0, 1.0], out);
            return;
        }
        let Some(sl) = self.slots.as_ref() else { return };
        for r in &sl.rows {
            if let Some(g) = r.buttons.iter().position(|&b| b == id) {
                let tex = if !r.has_gun {
                    ui.icon("WeaponGroupBtnDisabled")
                } else if r.group == Some(g) {
                    ui.icon(&format!("WeaponGroupBtnSel_{}", g + 1))
                } else if inside(original, mouse.0, mouse.1) {
                    ui.icon("WeaponGroupBtnUnselIn")
                } else {
                    ui.icon("WeaponGroupBtnUnselOut")
                };
                ui.imaged(original, clipped, &local(id), 0xFFFF_FFFF, tex, [0.0, 0.0, 1.0, 1.0], out);
            }
        }
    }

    /// Подсказки кнопок групп (`CreateTooltipForWeaponGroup` → `CreateTooltipForImpulse`): клавиши импульса группы.
    fn group_tips(&self, ui: &mut Ui) {
        let Some(sl) = self.slots.as_ref() else { return };
        for r in &sl.rows {
            for (g, &b) in r.buttons.iter().enumerate() {
                ui.wnds[b].tip = ui.impulse_tip(crate::weapongroups::IMPULSES[g]);
            }
        }
    }
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

fn on_screen(ui: &Ui, mut w: usize) -> bool {
    loop {
        match ui.wnds[w].parent {
            Some(p) if p == ui.root => return true,
            Some(p) => w = p,
            None => return w == ui.root,
        }
    }
}

/// Значение характеристики машины по имени окна.
fn stat(s: &crate::garage::Stats, name: &str) -> i32 {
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

/// Числа кабины или кузова: стойкость, прочность, масса, скорость, мощность, управление, вместимость.
struct PartStats {
    coeffs: [i32; 3],
    durability: i32,
    weight: i32,
    speed: i32,
    torque: i32,
    control: i32,
    capacity: i32,
}

fn part_stats(game: &Game, world: &World, part: i32) -> PartStats {
    part_stats_with_base(game, world, part, None)
}

fn part_stats_with_base(game: &Game, world: &World, part: i32, base_vehicle: Option<i32>) -> PartStats {
    use crate::affix::{CONTROL, MAX_DURABILITY, MAX_SPEED, MAX_TORQUE};
    let proto = world.get(part).map_or(String::new(), |e| e.prototype.clone());
    let c = crate::garage::dur_coeffs(game, &proto);
    let get = |id| base_vehicle.map_or_else(|| crate::affix::get(world, part, id), |v| crate::gadgets::base_value(world, v, part, id));
    PartStats {
        coeffs: [c[0] as i32, c[1] as i32, c[2] as i32],
        durability: get(MAX_DURABILITY) as i32,
        weight: game.prototype_f32(&proto, "Mass").unwrap_or(0.0) as i32,
        speed: (get(MAX_SPEED) * 3.6) as i32,
        torque: get(MAX_TORQUE) as i32,
        control: (get(CONTROL) as i32).clamp(0, 100),
        capacity: world.items.basket_capacity(&proto),
    }
}

fn part_stat(p: &PartStats, name: &str) -> i32 {
    match name {
        "wndPiercingVal" => p.coeffs[0],
        "wndBlastVal" => p.coeffs[1],
        "wndEnergyVal" => p.coeffs[2],
        "wndMaxDurabilityVal" => p.durability,
        "wndWeightVal" => p.weight,
        "wndMaxSpeedVal" => p.speed,
        "wndTorqueVal" => p.torque,
        "wndControlVal" => p.control,
        _ => p.capacity,
    }
}

#[cfg(test)]
mod gadget_color_tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn cabin_torque_compares_against_value_without_gadget() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut w = World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let v = w.player_vehicle().unwrap();
        let cabin = w.create("bugCab02");
        w.set_part(v, "CABIN", Some(cabin));
        let g = w.create("additional_torque");
        let slot = crate::gadgets::valid_slot(&w, v, g, None).unwrap();
        assert!(crate::gadgets::add(&mut w, v, g, slot));
        let current = part_stats(&game, &w, cabin);
        let base = part_stats_with_base(&game, &w, cabin, Some(v));
        assert!(current.torque > base.torque);
        assert!(value_text(current.torque, base.torque, false, false, 0xffffffff).starts_with(&format!("@{GREEN:08x}")));
        crate::gadgets::remove(&mut w, v, slot);
        let after = part_stats(&game, &w, cabin);
        assert_eq!(after.torque, base.torque);
        assert!(!value_text(after.torque, base.torque, false, false, 0xffffffff).starts_with('@'));
    }
}

/// `PrepareHackedVehicleForVehiclePart`: части копии машины игрока — выбранная часть в своё гнездо, орудия, которым
/// больше не на чем стоять, сняты.
fn hacked_parts(game: &Game, world: &World, vehicle: i32, hack: Option<&(String, i32)>) -> BTreeMap<String, i32> {
    let mut parts = world.parts_of(vehicle);
    let Some((slot, obj)) = hack else { return parts };
    let Some(v) = world.get(vehicle) else { return parts };
    let guns: Vec<(String, i32)> = parts.iter().filter(|(_, o)| world.get(**o).is_some_and(|e| crate::affix::GUN_CLASSES.contains(&e.class.as_str()) || e.class == "CompoundGun")).map(|(s, o)| (s.clone(), *o)).collect();
    for (s, _) in &guns {
        parts.remove(s);
    }
    parts.insert(slot.clone(), *obj);
    let slots = crate::generator::slots(game, &v.prototype);
    for (s, o) in guns {
        let protos: std::collections::HashMap<String, String> = parts.iter().filter_map(|(s, o)| Some((s.clone(), world.get(*o)?.prototype.clone()))).collect();
        if crate::generator::can_attach(game, &slots, &protos, &s) {
            parts.insert(s, o);
        }
    }
    parts
}

/// `GetGunPartNamesThatCanBeAttached` и `SortGunPartNames`: гнёзда орудий, которые можно занять при этих частях, —
/// по типу (малые, большие, огромные, боковые, особые), внутри типа — сначала на кабине.
fn gun_slots(game: &Game, world: &World, vehicle: i32, parts: &BTreeMap<String, i32>) -> Vec<String> {
    let Some(v) = world.get(vehicle) else { return Vec::new() };
    let slots = crate::generator::slots(game, &v.prototype);
    let protos: std::collections::HashMap<String, String> = parts.iter().filter_map(|(s, o)| Some((s.clone(), world.get(*o)?.prototype.clone()))).collect();
    let r = &world.items.resources;
    let kind = |s: &str| world.items.part_resource(s).map(|res| res.to_string());
    let mut guns: Vec<String> = slots.iter().filter(|s| s.parent.is_some() && crate::generator::can_attach(game, &slots, &protos, &s.id)).filter(|s| kind(&s.id).is_some_and(|res| r.kind_of(&res, "GUN"))).map(|s| s.id.clone()).collect();
    let order = ["SMALL_GUN", "BIG_GUN", "GIANT_GUN", "SIDE_GUN", "SPECIAL_WEAPON"];
    let pos = |s: &str| kind(s).and_then(|res| order.iter().position(|o| r.kind_of(&res, o)));
    guns.sort_by(|a, b| match (pos(a), pos(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        _ => std::cmp::Ordering::Equal,
    });
    // На кабине — потомки гнезда `CABIN` (`GetChildByNameDeep`).
    let cabin = slots.iter().position(|s| s.id == "CABIN");
    let on_cabin = |s: &str| {
        let Some(mut i) = slots.iter().position(|x| x.id == s) else { return false };
        while let Some(p) = slots[i].parent {
            if Some(p) == cabin {
                return true;
            }
            i = p;
        }
        false
    };
    guns.sort_by(|a, b| {
        if kind(a) != kind(b) {
            return std::cmp::Ordering::Equal;
        }
        on_cabin(b).cmp(&on_cabin(a))
    });
    guns
}

/// `WeaponSlotList::CreateItems`: строка на каждое гнездо орудия, до шести строками-заполнителями; у машины игрока
/// — кнопки групп (`NeedShowWeaponGroups`). Строки — друг под другом (`RecalcLayot`).
fn rebuild_slots(ui: &mut Ui, game: &Game, world: &World, sl: &mut SlotList, guns: &[String], parts: &BTreeMap<String, i32>, show_groups: bool) {
    for r in sl.rows.drain(..) {
        ui.detach(r.wnd);
    }
    let Some(p) = sl.pattern.as_ref() else { return };
    let _ = game;
    let mut list: Vec<String> = guns.to_vec();
    while list.len() < WEAPON_SLOTS {
        list.push(String::new());
    }
    if guns.is_empty() && parts.is_empty() {
        return;
    }
    let mut y = ui.wnds[p.row].bounds.y;
    for slot in list {
        let wnd = ui.clone_under(p.row, "WeaponSlotWnd", sl.wnd);
        ui.wnds[wnd].bounds.y = y;
        y += ui.wnds[wnd].bounds.h + SLOT_SPACE;
        // `CreateChildren`: значок гнезда, имя, значок орудия, подложка пустой строки — каждый первым ребёнком.
        let gun = parts.get(&slot).copied().filter(|_| !slot.is_empty());
        let part_ico = ui.clone_under(p.part_ico, "ImageWnd", wnd);
        let name = ui.clone_under(p.name, "Wnd", wnd);
        let gun_ico = ui.clone_under(p.gun_ico, "ImageWnd", wnd);
        let inactive = p.inactive.map(|i| ui.clone_under(i, "Wnd", wnd));
        for c in [part_ico, name, gun_ico].into_iter().chain(inactive) {
            ui.move_first(wnd, c);
        }
        // `GetIcoByGunPartName`: `GunSlot_<ш>x<в>` по размеру типа гнезда; с орудием — первая картинка.
        ui.wnds[part_ico].image = if slot.is_empty() {
            ui.icon_at("GunSlot_None", 0)
        } else {
            world.items.slot_geom(&slot).and_then(|(w, h)| ui.icon_at(&format!("GunSlot_{w}x{h}"), if gun.is_some() { 0 } else { 1 }))
        };
        // `UpdateGunName`: пустая строка — «---», нет орудия — «Не установлено» своим цветом.
        let text_color = ui.wnds[p.name].text_color;
        let (caption, color) = if slot.is_empty() {
            ("---".to_string(), text_color)
        } else {
            match gun.and_then(|g| world.get(g)) {
                Some(e) => (ui.model_names.get(&e.prototype.to_ascii_lowercase()).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| e.prototype.clone()), text_color),
                None => (ui.string("NotInstalled"), GUN_NONE),
            }
        };
        ui.wnds[name].caption = caption;
        ui.wnds[name].text_color = color;
        ui.wnds[gun_ico].image = gun.and_then(|g| world.get(g)).and_then(|e| ui.icon_at(&e.prototype, 1));
        ui.show(gun_ico, gun.is_some());
        if let Some(i) = inactive {
            ui.show(i, slot.is_empty());
        }
        let mut buttons = Vec::new();
        if show_groups && !slot.is_empty() {
            let host = p.groups.map(|g| ui.clone_under(g, "WeaponGroupButtonList", wnd)).unwrap_or(wnd);
            for &b in &p.buttons {
                let bw = ui.clone_under(b, "WeaponGroupButton", host);
                ui.wnds[bw].style |= WS_NOFRAME;
                buttons.push(bw);
            }
        }
        sl.rows.push(SlotRow { has_gun: gun.is_some(), group: None, slot, wnd, buttons });
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn only_player_reflects_truck_panel() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut ui = Ui::new(&game, "r1m1", 1920.0, 1080.0);
        let root = ui.root;
        for (file, player) in [("characteristicwnd_right.xml", true), ("characteristicwnd_left.xml", true), ("workshopvehiclewnd.xml", false)] {
            let view = VehicleView::new(&game, &mut ui, root, file, player).expect(file);
            match view.model.expect(file).environment {
                Some(crate::render::PreviewBackground::TruckPanel(path)) if player => {
                    assert_eq!(Some(path), ui.wnds[view.wnd].back, "{file}");
                }
                None if !player => {}
                other => panic!("{file}: {other:?}"),
            }
        }
    }

    /// №332: модель окна характеристик машины игрока — под окном повреждений (`MoveChildToLastPosition`), а его
    /// индикаторы здоровья, бензина, кабины и кузова подписаны «подпись: тек/макс».
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn characteristic_model_under_damage_and_gauge_tips() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let mut ui = Ui::new(&game, "r1m1", 1920.0, 1080.0);
        let root = ui.root;
        let mut v = VehicleView::new(&game, &mut ui, root, "characteristicwnd_right.xml", true).expect("окно машины");
        let m = v.model.as_ref().expect("модель").wnd;
        let parent = ui.wnds[m].parent.expect("модель в окне");
        let kids = &ui.wnds[parent].children;
        assert_eq!(kids.last(), Some(&m), "модель — последним ребёнком (под остальными)");
        let st = crate::drive::PlayerStatus {
            alive: true,
            health: (1234.4, 2500.0),
            fuel: (99.6, 600.0),
            velocity: glam::Vec3::ZERO,
            forward: glam::Vec3::Z,
            max_speed: 0.0,
            cabin: Some((70.9, 100.0)),
            basket: Some((50.0, 80.0)),
            position: glam::Vec3::ZERO,
            look: Default::default(),
        };
        v.damage.as_mut().expect("повреждения").update(&mut ui, &st, 0);
        let tips: Vec<String> = ui.wnds.iter().map(|w| w.tip.clone()).filter(|t| t.contains('/')).collect();
        let has = |s: &str| tips.iter().any(|t| t.ends_with(s));
        assert!(has(": 1234/2500"), "здоровье: {tips:?}");
        assert!(has(": 100/600"), "бензин: {tips:?}");
        assert!(has(": 70/100"), "кабина: {tips:?}");
        assert!(has(": 50/80"), "кузов: {tips:?}");
    }
}
