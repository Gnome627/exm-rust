//! Окно сведений о предмете (`ItemInfoWnd`, `InfoWnd`): всплывает у курсора, когда мышь стоит над
//! предметом сетки склада (`RepositoryWnd::UpdateCellBunchWhileNoDrag` → `ShowInfo`), и пропадает,
//! когда мышь ушла с предметов, предмет взяли в руку или окно закрыли.
//!
//! Строки — по типу ресурса предмета (`ItemInfoWnd::Update`): у всех — полное имя с аффиксами
//! (`Obj::GetFullDescriptionWithAffixes`) и предупреждения «не подходит машине» и «не по карману»;
//! у орудия — «сломано», «нет патронов», тип стрельбы, урон с типом урона, скорострельность,
//! дальность, точность, обойма, запас, перезарядка, прочность и цена; у кабины — мощность,
//! скорость, броня, стойкость, цена; у кузова — вместимость, броня, стойкость, цена; у товара и
//! гаджета — описание (`<прототип>_diz`), у гаджета ещё тип, и цена. Значения — с аффиксами
//! (`affix::get`). Цена — `help::GetPriceSmart`: предмет города — почём город продаёт, предмет
//! игрока в городе — почём покупает, вне города — половина цены («Средняя цена»).
//!
//! Раскладка — `InfoWnd::RecalcLayot`: все строки во всю ширину, поля 15, между строками 10 (после
//! описания 15), ширина — по самой широкой строке (не шире 500 — `infoItemMaxStringW` раскладки HD),
//! окно с рамкой `PaneTooltip` под курсором (на высоту курсора), у края экрана — левее или над ним.
//! Строки, которых нет в файлах игры, выходят как `<id>MISSING!` — как `GetStringByStringId0`.
//!
//! Составные орудия (`CompoundGun`, бортовые установки CR) считаются по половинкам, как у оригинала: урон — сумма,
//! прочие числа — первой (`gun_num`). Стопок (`GetAmount` > 1) в движке пока нет — строки «Количество» нет.

use super::{Rect, Sprite, Ui};
use crate::affix;
use crate::game::Game;
use crate::world::World;
use std::collections::HashMap;

/// Строки окна (`ItemInfoWnd::Property`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    FullName,
    Armor,
    Solidity,
    Speed,
    Power,
    Damage,
    FiringRate,
    FiringRange,
    Price,
    Resistance,
    ShellPool,
    ChargeSize,
    RechargingTime,
    RepositoryCapacity,
    Description,
    GadgetType,
    Uncompatible,
    TooRich,
    Accuracy,
    FiringType,
    Broken,
    NoAmmo,
}

/// Флаги строки (`INFOFLAG_*`).
const FULL_ROW: i32 = 1;
const BIG_FONT: i32 = 2;
const SELECTED_COLOR: i32 = 8;
const WARN_COLOR: i32 = 16;
const BIG_SPACE: i32 = 32;
const TITLE: i32 = 43;
const ROW: i32 = FULL_ROW;
const ROW_SPACED: i32 = FULL_ROW | BIG_SPACE;
const ROW_WARN: i32 = FULL_ROW | WARN_COLOR;

/// Цвета текста (`InfoItem::AuxInfo`): обычный, выбранный (заголовок), предупреждение.
const COLOR_DEFAULT: u32 = 0xFF40_4040;
const COLOR_GREEN: u32 = 0xFF23_961B;
const COLOR_RED: u32 = 0xFF90_4040;

/// Поля окна (`InfoWnd::AuxInfo`): от края, между строками, после строки с `BIG_SPACE`.
const EDGE: f32 = 15.0;
const Y_SPACE: f32 = 10.0;
const TITLE_Y_SPACE: f32 = 15.0;
/// Флаги панели окна (`m_paneFlags` по умолчанию: фон, полосы, углы).
const PANE_FLAGS: i32 = 7;

/// Типы стрельбы (`l_firingType2Str`) и урона (`l_damageType2Str` прототипа и `DamageType2Str` окна).
const FIRING_TYPES: &[&str] = &["MachineGun", "Cannon", "ShotGun", "Laser", "Plasma", "Rocket", "Artillery", "Thunderbolt", "Mine", "Nail", "Turbo", "Oil", "Type_Smoke"];
const DAMAGE_TYPES: [&str; 4] = ["Piercing", "Blast", "Energy", "Water"];

/// Строка окна: что это, флаги, текст.
#[derive(Clone, Debug)]
pub struct Row {
    pub prop: Prop,
    pub flags: i32,
    pub text: String,
}

/// Чей предмет (`help::ObjectOwnerType`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Owner {
    Invalid,
    Player,
    Town,
    Other,
}

/// Что окно знает об игре помимо мира: город (магазин и мастерская), машина игрока с частями,
/// деньги игрока.
pub struct Context<'a> {
    pub town: Option<(Option<i32>, Option<i32>)>,
    pub vehicle: Option<i32>,
    pub vehicle_proto: &'a str,
    pub parts: &'a HashMap<String, String>,
    pub money: i64,
}

/// Строка по `id` (`GetStringByStringId0`): нет такой — `<id>MISSING!`.
pub(super) fn loc(ui: &Ui, id: &str) -> String {
    ui.strings.get(id).cloned().unwrap_or_else(|| format!("{id}MISSING!"))
}

/// «<имя>: » (`NamePrefix`; пустое имя — без двоеточия).
fn prefix(name: String) -> String {
    if name.is_empty() {
        name
    } else {
        name + ": "
    }
}

/// «<имя> (<единицы>)» (`NameWithUnits`).
fn with_units(ui: &Ui, name: &str, units: &str) -> String {
    format!("{} ({})", loc(ui, name), loc(ui, units))
}

/// Первая буква заглавной или строчной (`FirstCharToUpper`, `FirstCharToLower`: знак, не байт).
fn first_char(s: &str, upper: bool) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) if upper => f.to_uppercase().chain(c).collect(),
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Полное имя предмета (`Obj::GetFullDescriptionWithAffixes`): своё имя объекта, если оно есть;
/// иначе приставки в форме имени прототипа (первая — с заглавной, прочие — со строчной), имя
/// прототипа с заглавной (и после приставки — так и в оригинале) и окончания в форме 0 со строчной.
pub fn full_name(ui: &Ui, world: &World, obj: i32) -> String {
    let Some(e) = world.get(obj) else { return String::new() };
    if let Some(own) = ui.object_names.get(&e.name.to_ascii_lowercase()).filter(|n| !n.is_empty()) {
        return own.clone();
    }
    let key = e.prototype.to_ascii_lowercase();
    let form = ui.model_forms.get(&key).copied().unwrap_or(0);
    let affixes = world.props.get(&obj);
    let name_of = |i: usize, form: u32| world.affixes.affixes.get(i).map(|a| loc(ui, &format!("{}_localizedform_{form}", a.name)));
    let mut out = String::new();
    for (n, name) in affixes.map_or(&[][..], |p| &p.prefixes[..]).iter().filter_map(|&i| name_of(i, form)).enumerate() {
        out += &first_char(&name, n == 0);
        out.push(' ');
    }
    let proto = ui.model_names.get(&key).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| e.prototype.clone());
    out += &first_char(&proto, true);
    for name in affixes.map_or(&[][..], |p| &p.suffixes[..]).iter().filter_map(|&i| name_of(i, 0)) {
        out.push(' ');
        out += &first_char(&name, false);
    }
    out
}

/// Здание города, которое торгует этим предметом (`Town::GetWorkshopByObject`): товары, гаджеты и
/// орудия — магазин, кабины, кузова, шасси и машины — мастерская.
fn building_for(world: &World, town: (Option<i32>, Option<i32>), obj: i32) -> Option<i32> {
    let class = world.get(obj)?.class.as_str();
    if matches!(class, "Ware" | "Gadget" | "CompoundGun") || affix::GUN_CLASSES.contains(&class) {
        town.0
    } else if matches!(class, "Cabin" | "Basket" | "Vehicle" | "Chassis") {
        town.1
    } else {
        None
    }
}

/// Часть машины (`VehiclePart` и потомки, орудия тоже).
fn is_part(class: &str) -> bool {
    affix::GUN_CLASSES.contains(&class) || matches!(class, "CompoundGun" | "Cabin" | "Basket" | "Chassis" | "Wheel" | "VehiclePart")
}

fn is_gun(class: &str) -> bool {
    affix::GUN_CLASSES.contains(&class) || class == "CompoundGun"
}

/// Чей предмет (`help::GetObjectOwnerType`): на складе машины игрока — игрока; в городе на
/// прилавке его здания — города, на другом складе — ничей; вне города на складе — чужой; не на
/// складе — чужой у машин, частей и гаджетов, иначе ничей.
fn owner(world: &World, ctx: &Context, obj: i32) -> Owner {
    let Some(e) = world.get(obj) else { return Owner::Invalid };
    match e.holder {
        Some(h) if ctx.vehicle == Some(h) => Owner::Player,
        Some(h) => match ctx.town {
            Some(town) => {
                let buildings = [town.0, town.1];
                let ours = world.counters.iter().any(|((b, _), &c)| c == h && buildings.contains(&Some(*b)));
                if ours {
                    Owner::Town
                } else {
                    Owner::Invalid
                }
            }
            None => Owner::Other,
        },
        None if e.class == "Vehicle" || e.class == "Gadget" || is_part(&e.class) => Owner::Other,
        None => Owner::Invalid,
    }
}

/// Почём город продаёт предмет игроку (`help::GetBuyPriceByObjId`); здания нет — `NOT_SELLED`.
fn town_sells(game: &Game, world: &World, town: (Option<i32>, Option<i32>), obj: i32) -> i32 {
    match building_for(world, town, obj) {
        Some(b) => crate::shop::object_sell_price(game, world, b, obj),
        None => crate::shop::NOT_SELLED,
    }
}

/// Цена в окне (`help::GetPriceSmart`).
pub fn price_smart(game: &Game, world: &World, ctx: &Context, obj: i32) -> i32 {
    match (owner(world, ctx, obj), ctx.town) {
        (Owner::Player, Some(town)) => match building_for(world, town, obj) {
            Some(b) => crate::shop::object_buy_price(game, world, b, obj),
            None => crate::shop::NOT_BUYED,
        },
        (Owner::Town, Some(town)) => town_sells(game, world, town, obj),
        (Owner::Town, None) => crate::shop::object_price(game, world, obj, 1.0),
        (Owner::Invalid, _) => -1,
        // Игрок вне города и чужое — половина цены по прототипу (`GetBaseBuyPriceByObjId` × 0,5).
        _ => crate::shop::int_price(crate::shop::object_price(game, world, obj, 1.0) as f32 * 0.5),
    }
}

/// Сведения об орудии из прототипа и объекта (`Gun`): заряжается ли, ограничен ли запас, размеры
/// обоймы и запаса, сколько патронов сейчас.
struct GunAmmo {
    charging: bool,
    pool_limit: bool,
    charge: u32,
    pool_size: u32,
    in_charge: u32,
    in_pool: u32,
}

/// Прототип, по которому считаются числа орудия: у составного (`CompoundGun`) — первая половинка (`_GetFirstGun`).
fn gun_proto<'a>(world: &'a World, proto: &'a str) -> &'a str {
    world.items.compound_parts(proto).first().map_or(proto, |(_, p)| p.as_str())
}

/// Свойство орудия (`GetPropertyById`); у составного — по половинкам: урон — сумма (`CompoundGun::GetDamage`), прочее —
/// первой (`GetFiringRate`, `GetFiringRange`, `GetChargeSize`…). Аффиксов у составных нет (`ApplyAffixes="false"`).
fn gun_num(world: &World, obj: i32, proto: &str, id: u8) -> f32 {
    let halves = world.items.compound_parts(proto);
    if !halves.is_empty() {
        if let Some(value) = world.props.get(&obj).and_then(|p| p.values.get(&id)) {
            return *value * if id == affix::DAMAGE { halves.len() as f32 } else { 1.0 };
        }
    }
    let value = |p: &str| affix::default(world, p, id).map_or(0.0, |d| d.0);
    match halves.first() {
        None => affix::get(world, obj, id),
        Some(_) if id == affix::DAMAGE => halves.iter().map(|(_, p)| value(p)).sum(),
        Some((_, first)) => value(first),
    }
}

fn gun_ammo(game: &Game, world: &World, obj: i32, proto: &str) -> GunAmmo {
    let charge = gun_num(world, obj, proto, affix::CHARGE_SIZE).max(0.0) as u32;
    let proto = gun_proto(world, proto);
    let flag = |k: &str| game.prototype_attr(proto, k).map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0"));
    let (pool_size, pool_limit) = affix::shells_pool(game, proto);
    let (in_pool, in_charge) = world.props.get(&obj).and_then(|p| p.shells).unwrap_or((pool_size, charge));
    GunAmmo { charging: flag("WithCharging").unwrap_or(true), pool_limit, charge, pool_size, in_charge, in_pool }
}

/// Тип стрельбы орудия (`Str2FiringType` по `FiringType` прототипа; без него или неизвестный — нет).
pub(crate) fn firing_type(game: &Game, proto: &str) -> Option<&'static str> {
    let name = game.prototype_attr(proto, "FiringType").unwrap_or("");
    FIRING_TYPES.iter().copied().find(|t| *t == name)
}

/// Строки окна для предмета (`ItemInfoWnd::Update` первым проходом). Нет предмета или типа
/// ресурса — пусто.
pub fn rows(ui: &Ui, game: &Game, world: &World, ctx: &Context, obj: i32) -> Vec<Row> {
    let Some(e) = world.get(obj) else { return Vec::new() };
    let Some(res) = world.items.resource_of(&e.prototype) else { return Vec::new() };
    let kind = |r: &str| world.items.resources.kind_of(res, r);
    use Prop::*;
    let props: &[Prop] = if kind("cabin") {
        &[Power, Speed, Armor, Resistance, Price]
    } else if kind("basket") {
        &[RepositoryCapacity, Armor, Resistance, Price]
    } else if kind("gun") {
        &[Broken, NoAmmo, FiringType, Damage, FiringRate, FiringRange, Accuracy, ChargeSize, ShellPool, RechargingTime, Solidity, Price]
    } else if kind("goods") {
        &[Description, Price]
    } else if kind("gold") {
        &[]
    } else if kind("gadget") {
        &[Description, GadgetType, Price]
    } else {
        &[]
    };
    let mut out = vec![Row { prop: FullName, flags: TITLE, text: full_name(ui, world, obj) }];
    for p in [Uncompatible, TooRich].iter().chain(props) {
        // Обойма — только у орудий, где она что-то значит (`NeedShowChargeSize`: не мины, не
        // ускорители, не дым).
        if *p == ChargeSize && !firing_type(game, &e.prototype).is_some_and(|t| !matches!(t, "Mine" | "Turbo" | "Type_Smoke")) {
            continue;
        }
        if let Some(r) = row(ui, game, world, ctx, obj, *p) {
            out.push(r);
        }
    }
    out
}

/// Одна строка (`ShowPropertyInfo`); `None` — строки нет.
fn row(ui: &Ui, game: &Game, world: &World, ctx: &Context, obj: i32, prop: Prop) -> Option<Row> {
    let e = world.get(obj)?;
    let class = e.class.as_str();
    let proto = e.prototype.as_str();
    let (cur, max) = e.health.unwrap_or((0.0, 0.0));
    let name = |id: &str| prefix(loc(ui, id));
    let units = |id: &str, u: &str| prefix(with_units(ui, id, u));
    let gun = is_gun(class);
    // Износ орудия (решение пользователя 11.11.2026, №238, `gunwear.rs`): числа — как в бою, сниженное — красным.
    let k = if gun { crate::gunwear::factor(cur, max) } else { 1.0 };
    let worn = |whole: String, now: String| if now != whole { format!("@{COLOR_RED:08x}{now}") } else { now };
    let text = match prop {
        Prop::FullName => return None,
        Prop::Armor if is_part(class) => format!("{}{}/{}", units("Armor", "CurMax"), cur as i32, max as i32),
        Prop::Solidity if gun || class == "Ware" => format!("{}{}/{}", units("Solidity", "CurMax"), cur as i32, max as i32),
        Prop::Speed if class == "Cabin" => format!("{}{}", units("MaxSpeed", "KmInSec"), affix::get(world, obj, affix::MAX_SPEED) as i32),
        Prop::Power if class == "Cabin" => format!("{}{}", name("EnginePower"), game.prototype_f32(proto, "MaxPower").unwrap_or(1.0) as i32),
        Prop::Damage if gun => {
            let damage = gun_num(world, obj, proto, affix::DAMAGE);
            if damage == 0.0 {
                return None;
            }
            let kind = DAMAGE_TYPES[crate::vehicle::weapon_damage_type(game, gun_proto(world, proto))];
            format!("{}{}", prefix(format!("{} ({})", loc(ui, "Damage"), loc(ui, kind))), worn((damage as i32).to_string(), ((damage * k) as i32).to_string()))
        }
        Prop::FiringRate if gun => {
            let rate = gun_num(world, obj, proto, affix::FIRING_RATE);
            format!("{}{}", units("FiringRate", "ShotInMinute"), worn((rate as i32).to_string(), ((rate * k) as i32).to_string()))
        }
        Prop::FiringRange if gun => format!("{}{}", units("FiringRange", "Meter"), gun_num(world, obj, proto, affix::FIRING_RANGE) as i32),
        Prop::Price => {
            let price = price_smart(game, world, ctx, obj);
            let value = match price {
                -2 => loc(ui, "NotSellable"),
                -3 => loc(ui, "NotBuyable"),
                p if p < 0 => "0".to_string(),
                p => p.to_string(),
            };
            // Вне города цены торговли нет — только средняя.
            let caption = if ctx.town.is_some() { "Price" } else { "BasePrice" };
            format!("{}{value}", name(caption))
        }
        Prop::Resistance if is_part(class) => {
            let coeffs: Vec<f32> = game.prototype_attr(proto, "DurCoeffsForDamageTypes").map(|v| crate::generator::tokens(v, "(), ;\t").map(|t| t.parse().unwrap_or(0.0)).collect()).unwrap_or_default();
            let kinds: Vec<String> = DAMAGE_TYPES[..3].iter().map(|kind| loc(ui, kind)).collect();
            let values: Vec<String> = (0..3).map(|i| format!("{:.3}", coeffs.get(i).copied().unwrap_or(0.0))).collect();
            format!("{}{}", prefix(format!("{} ({})", loc(ui, "Resistance"), kinds.join("/"))), values.join("/"))
        }
        Prop::ShellPool if gun => {
            let a = gun_ammo(game, world, obj, proto);
            if !a.charging || !a.pool_limit {
                return None;
            }
            format!("{}{}/{}", units("ShellPool", "CurMax"), a.in_pool, a.pool_size)
        }
        Prop::ChargeSize if gun => {
            let a = gun_ammo(game, world, obj, proto);
            if !a.charging {
                return None;
            }
            format!("{}{}/{}", units("ChargeSize", "CurMax"), a.in_charge, a.charge)
        }
        Prop::RechargingTime if gun => {
            let a = gun_ammo(game, world, obj, proto);
            if !a.charging {
                return None;
            }
            // `Gun::GetRechargingTime`: на каждый недостающий в обойме снаряд (сколько есть в запасе)
            // — ещё `ReChargingTimePerShell`.
            let missing = a.charge.saturating_sub(a.in_charge);
            let shells = if a.pool_limit { missing.min(a.in_pool) } else { missing };
            let per_shell = game.prototype_f32(gun_proto(world, proto), "ReChargingTimePerShell").unwrap_or(0.0);
            let time = shells as f32 * per_shell + gun_num(world, obj, proto, affix::RECHARGING_TIME);
            let precision = game.config_str("guiFloatPrecision").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(2).clamp(0, 10) as usize;
            format!("{}{}", units("RechargingTime", "Secunde"), worn(format!("{time:.precision$}"), format!("{:.precision$}", time / k)))
        }
        Prop::RepositoryCapacity if class == "Basket" => format!("{}{}", name("BasketCapacity"), world.items.basket_capacity(proto)),
        Prop::Description => return Some(Row { prop, flags: ROW_SPACED, text: loc(ui, &format!("{proto}_diz")) }),
        Prop::GadgetType if class == "Gadget" => {
            let r = world.items.resources.name(world.items.resource_of(proto)?);
            if r.is_empty() {
                return None;
            }
            format!("{}{}", name("GadgetType"), loc(ui, r))
        }
        Prop::Uncompatible => {
            ctx.vehicle?;
            if !(is_part(class) || class == "Gadget") || crate::shop::fits_vehicle(game, world, obj, ctx.vehicle_proto, ctx.parts) {
                return None;
            }
            return Some(Row { prop, flags: ROW_WARN, text: loc(ui, "NotCompatible") });
        }
        Prop::TooRich => {
            let town = ctx.town?;
            if owner(world, ctx, obj) != Owner::Town {
                return None;
            }
            let price = town_sells(game, world, town, obj);
            if price < 0 || price as i64 <= ctx.money {
                return None;
            }
            return Some(Row { prop, flags: ROW_WARN, text: loc(ui, "TooRich") });
        }
        Prop::Accuracy => {
            // `help::GetGunAccuracy`: точность есть только у пулемётов, у прочих — 100.
            let accuracy = if class == "BulletLauncher" { affix::get(world, obj, affix::ACCURACY).clamp(0.0, 100.0) } else { 100.0 };
            // Износ — только у пулемётов: разброс есть только у них (как в бою, `gunwear::grouping_angle`).
            let now = if class == "BulletLauncher" { accuracy * k } else { accuracy };
            format!("{}{}", units("Accuracy", "percent"), worn((accuracy as i32).to_string(), (now as i32).to_string()))
        }
        // `CompoundGunPrototypeInfo::GetFiringType` — тип первой половинки.
        Prop::FiringType if gun => format!("{}{}", name("GunType"), loc(ui, firing_type(game, gun_proto(world, proto)).unwrap_or(""))),
        Prop::Broken if gun => {
            if cur > 0.0 {
                return None;
            }
            return Some(Row { prop, flags: ROW_WARN, text: loc(ui, "Broken") });
        }
        Prop::NoAmmo if gun => {
            let a = gun_ammo(game, world, obj, proto);
            if !a.charging || !a.pool_limit || a.in_pool + a.in_charge > 0 {
                return None;
            }
            return Some(Row { prop, flags: ROW_WARN, text: loc(ui, "NoAmmo") });
        }
        _ => return None,
    };
    Some(Row { prop, flags: ROW, text })
}

/// Шрифт строки (`(~(flags >> 1)) & 1`): с `BIG_FONT` — шрифт 0, иначе 1.
fn font(flags: i32) -> i32 {
    if flags & BIG_FONT != 0 {
        0
    } else {
        1
    }
}

/// Высота курсора интерфейса (`WndStation::GetCurrentCursor().m_sz.y`, `data\cursors\default.cursor`).
pub fn cursor_height(game: &Game) -> f32 {
    let doc = crate::formats::xml::load(&game.root.join("data/cursors/default.cursor")).ok();
    let key = doc.as_ref().and_then(|d| d.children_named("Section").find(|s| s.attr("name") == Some("CURSOR"))).and_then(|s| s.children_named("Key").find(|k| k.attr("name") == Some("SIZE_Y")));
    key.and_then(|k| k.text.trim().parse().ok()).unwrap_or(48.0)
}

/// Раскладка (`InfoWnd::RecalcLayot`): место окна на экране и места строк (в координатах экрана),
/// размеры текста строк. Окно — под курсором `mouse`, у края экрана — левее или над курсором.
pub fn layout(ui: &Ui, rows: &[Row], mouse: (f32, f32), cursor_h: f32) -> Option<(Rect, Vec<(Rect, (f32, f32))>)> {
    if rows.is_empty() {
        return None;
    }
    let sizes: Vec<(f32, f32)> = rows.iter().map(|r| if r.text.is_empty() { (0.0, 0.0) } else { ui.measure(&r.text, font(r.flags), 1, crate::ui::layout::get().info_item_max_w) }).collect();
    // Все строки — во всю ширину: столбец один, ширина — по самой широкой строке.
    let mut h = EDGE * 2.0;
    let mut tops = Vec::new();
    for (i, (r, s)) in rows.iter().zip(&sizes).enumerate() {
        tops.push(h - EDGE);
        h += s.1;
        if i + 1 < rows.len() {
            h += if r.flags & BIG_SPACE != 0 { TITLE_Y_SPACE } else { Y_SPACE };
        }
    }
    let w = EDGE * 2.0 + sizes.iter().map(|s| s.0).fold(0.0, f32::max);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    // Окно больше на рамку панели с двух сторон (`m_barUsedWidth`).
    let bar = ui.panes.get("PaneTooltip").and_then(|p| p.frame[0]).and_then(|f| ui.frames.get(f)).map_or(0.0, |f| f.bar_used);
    let (bw, bh) = (w + bar * 2.0, h + bar * 2.0);
    let (x, y) = mouse;
    let x0 = if x + bw >= ui.width { ui.width - bw } else { x };
    let y0 = if y + cursor_h + bh >= ui.height { y - bh } else { y + cursor_h };
    let places = tops.iter().zip(&sizes).map(|(&top, &s)| (Rect::new(x0 + EDGE, y0 + top, bw - EDGE * 2.0, s.1), s)).collect();
    Some((Rect::new(x0, y0, bw, bh), places))
}

/// Нарисовать окно (`InfoWnd::OnPaint`): рамка-панель цветом схемы по умолчанию, строки слева —
/// цветом по флагам, с переносом по ширине строки.
pub fn paint(ui: &Ui, rows: &[Row], mouse: (f32, f32), cursor_h: f32, out: &mut Vec<Sprite>) {
    let Some((wnd, places)) = layout(ui, rows, mouse, cursor_h) else { return };
    let full = Rect::new(0.0, 0.0, ui.width, ui.height);
    ui.paint_pane("PaneTooltip", PANE_FLAGS, &Rect::new(0.0, 0.0, wnd.w, wnd.h), ui.resolve(0), &wnd, &full.intersect(&wnd), out);
    for (r, (rc, size)) in rows.iter().zip(places) {
        if r.text.is_empty() {
            continue;
        }
        let Some(f) = ui.fonts.get(font(r.flags) as usize).or(ui.fonts.first()) else { continue };
        let color = if r.flags & SELECTED_COLOR != 0 {
            COLOR_GREEN
        } else if r.flags & WARN_COLOR != 0 {
            COLOR_RED
        } else {
            COLOR_DEFAULT
        };
        let y = (rc.h - size.1) * 0.5 + rc.y;
        // Текст обрезан шириной `infoItemMaxStringW` от своего начала.
        let clip = Rect::new(rc.x, wnd.y, (wnd.x + wnd.w - rc.x).min(crate::ui::layout::get().info_item_max_w), wnd.h).intersect(&full);
        for l in super::text::wrap(f, &format!("@{color:08x}{}", r.text), rc.x, y, crate::ui::layout::get().info_item_max_w) {
            super::text::draw_line(f, &l, super::text::TF_LEFT, &clip, out);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn compound_tooltip_uses_modified_reload() {
        let game = crate::game::Game::open(crate::test_snapshot()).unwrap();
        let mut world = crate::world::World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let gun = world.create("hailSideGun");
        crate::affix::set(&mut world, gun, crate::affix::RECHARGING_TIME, 2.75);
        assert_eq!(super::gun_num(&world, gun, "hailSideGun", crate::affix::RECHARGING_TIME), 2.75);
    }
    use super::*;
    use crate::combat::Rand;
    use crate::world::Counter;

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn rocket_tooltip_shows_blast_damage() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut world = World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let ui = Ui::new(&game, "r1m1", 1920.0, 1080.0);
        let parts = HashMap::new();
        let ctx = Context { town: None, vehicle: None, vehicle_proto: "", parts: &parts, money: 0 };
        for (prototype, damage_type) in [("hurricane01", "Blast"), ("pkt01", "Piercing")] {
            let gun = world.create(prototype);
            let damage = row(&ui, &game, &world, &ctx, gun, Prop::Damage).expect(prototype);
            assert!(damage.text.contains(&format!("({})", loc(&ui, damage_type))), "{}", damage.text);
        }
    }

    /// №238: у изношенного пулемёта урон, темп, точность ниже, перезарядка дольше — числа × k (k = 0,75 при половине
    /// прочности) и красным; у целого — прежние строки без цвета.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn worn_gun_rows_are_lower_and_red() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let mut world = World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let ui = Ui::new(&game, "r1m1", 1920.0, 1080.0);
        let parts = HashMap::new();
        let ctx = Context { town: None, vehicle: None, vehicle_proto: "", parts: &parts, money: 0 };
        let gun = world.create("pkt01");
        assert_eq!(world.get(gun).unwrap().class, "BulletLauncher");
        let max = world.get(gun).unwrap().health.expect("прочность орудия").1;
        let text = |w: &World, p: Prop| row(&ui, &game, w, &ctx, gun, p).map(|r| r.text).unwrap_or_default();
        let props = [Prop::Damage, Prop::FiringRate, Prop::Accuracy, Prop::RechargingTime];
        let red = format!("@{COLOR_RED:08x}");
        let whole: Vec<String> = props.iter().map(|&p| text(&world, p)).collect();
        assert!(whole.iter().all(|t| !t.is_empty() && !t.contains(&red)), "{whole:?}");
        world.get_mut(gun).unwrap().health = Some((max * 0.5, max));
        // Около 0,75: недостача — целыми единицами ремонта (№245).
        let k = crate::gunwear::factor(max * 0.5, max);
        assert!((k - 0.75).abs() < 0.03, "{k}");
        let worn: Vec<String> = props.iter().map(|&p| text(&world, p)).collect();
        let num = |t: &str| t.replace(&red, " ").rsplit(|c: char| !(c.is_ascii_digit() || c == '.')).find(|s| !s.is_empty()).unwrap().parse::<f32>().unwrap();
        for (i, (a, b)) in whole.iter().zip(&worn).enumerate() {
            assert!(b.contains(&red), "{b}");
            let (a, b) = (num(a), num(b));
            if props[i] == Prop::RechargingTime {
                assert!((b - a / k).abs() < 0.02, "перезарядка {a} -> {b}");
            } else {
                assert!((b - (a * k).floor()).abs() <= 1.0, "{:?} {a} -> {b}", props[i]);
            }
        }
    }

    /// Прилавок орудий Южного: у орудия с аффиксом имя — приставка в форме прототипа и имя, цена —
    /// почём город продаёт; у гаджета — описание и тип.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn south_counter_info() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let towns = crate::towns::load(&game, &dir, &mut world, &mut Rand::new(1));
        let south = towns.iter().find(|t| t.name == "TheTown").expect("Южный");
        let shop = south.shop.expect("магазин");
        let counter = world.counter(shop, Counter::GunsAndGadgets).expect("прилавок орудий");
        let ui = Ui::new(&game, "r1m1", 1920.0, 1080.0);
        let parts = HashMap::new();
        let ctx = Context { town: Some((south.shop, south.workshop)), vehicle: None, vehicle_proto: "", parts: &parts, money: 300 };
        let mut named = 0;
        for it in world.repos[&counter].items.clone() {
            let rows = rows(&ui, &game, &world, &ctx, it.obj);
            let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
            println!("{}", texts.join(" | "));
            assert!(texts.iter().all(|t| !t.contains("MISSING!")), "{texts:?}");
            let price = crate::shop::object_sell_price(&game, &world, shop, it.obj);
            assert!(texts.last().unwrap().ends_with(&format!(": {price}")), "цена {price}: {texts:?}");
            if !crate::affix::names(&world, it.obj).is_empty() {
                named += 1;
                assert!(texts[0].contains(' '), "имя без приставки: {}", texts[0]);
            }
            // Не по карману — дороже 300.
            assert_eq!(rows.iter().any(|r| r.prop == Prop::TooRich), price > 300);
        }
        assert!(named > 0);
        assert!(layout(&ui, &rows(&ui, &game, &world, &ctx, world.repos[&counter].items[0].obj), (1900.0, 1000.0), 48.0).is_some_and(|(r, _)| r.x + r.w <= 1920.0 && r.y + r.h <= 1000.0));
    }

    #[test]
    fn first_letters() {
        assert_eq!(first_char("отличный", true), "Отличный");
        assert_eq!(first_char("С лазерным прицелом", false), "с лазерным прицелом");
    }
}
