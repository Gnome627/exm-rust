//! Гаджеты (`ai::Gadget`, `GadgetPrototypeInfo`, `Vehicle::AddGadget`, `GetValidSlotIdForGadget`, `RecalcGadgets`,
//! `CabinPrototypeInfo::m_gadgetSlots`).
//!
//! Гаджет стоит в гнезде кабины (номер `SlotNum`): у кабины — диапазоны номеров по типам ресурса
//! (`<GadgetDescription><Slot ResourceType MaxAmount>`, номера идут подряд). Поставленный меняет свойства машины и её
//! частей (`Modifications`: `VEHICLE свойство`, `тип_ресурса свойство` — частям этого типа, `тип_стрельбы свойство` —
//! орудиям; `*= проценты` от значения прототипа или `+= число`), снятый — возвращает. В реестре гаджеты отдельно от
//! частей (`World::gadgets`): ребёнок машины без гнезда части.

use crate::game::Game;
use crate::world::World;
use std::collections::{BTreeMap, HashMap};

/// Кому правка (`GadgetApplicationInfo`).
#[derive(Clone, Debug)]
enum Target {
    Vehicle,
    Resource(String),
    Firing(String),
}

/// Правка одного свойства (`ModificationInfo`): множитель — доля от значения прототипа, иначе прибавка.
#[derive(Clone, Debug)]
pub struct Mod {
    target: Target,
    property: String,
    add: bool,
    value: f32,
}

/// Описания гаджетов, типы стрельбы орудий и гнёзда кабин.
#[derive(Default)]
pub struct Db {
    mods: HashMap<String, Vec<Mod>>,
    firing: HashMap<String, String>,
    slots: HashMap<String, Vec<(String, i32, i32)>>,
}

impl Db {
    pub fn load(game: &Game, resources: &crate::generator::Resources) -> Db {
        let mut db = Db::default();
        for name in game.prototype_names() {
            let key = name.to_ascii_lowercase();
            match game.prototype_attr(name, "Class").unwrap_or("") {
                "Gadget" => {
                    let list = game.prototype_attr(name, "Modifications").unwrap_or("");
                    let mods = list.split(';').filter_map(|t| parse(t, resources)).collect();
                    db.mods.insert(key, mods);
                }
                "Cabin" => {
                    // `CabinPrototypeInfo::LoadFromXML`: каждый `<Slot>` берёт следующие `MaxAmount` номеров; без
                    // `MaxAmount` — как у предыдущего.
                    let desc = game.prototype_chain(name).into_iter().find_map(|p| p.child("GadgetDescription"));
                    let mut list: Vec<(String, i32, i32)> = Vec::new();
                    let mut amount = -1;
                    for s in desc.into_iter().flat_map(|d| d.children_named("Slot")) {
                        let res = s.attr("ResourceType").unwrap_or("").to_string();
                        if let Some(a) = s.attr("MaxAmount").and_then(|v| v.trim().parse().ok()) {
                            amount = a;
                        }
                        let first = list.iter().map(|x| x.2).max().unwrap_or(-1) + 1;
                        // Повтор типа ресурса: в словаре оригинала остаётся первый.
                        if !list.iter().any(|x| x.0 == res) {
                            list.push((res, first, first + amount - 1));
                        }
                    }
                    if !list.is_empty() {
                        // Словарь оригинала обходится по имени типа.
                        list.sort_by(|a, b| a.0.cmp(&b.0));
                        db.slots.insert(key, list);
                    }
                }
                _ => {
                    if let Some(f) = game.prototype_attr(name, "FiringType") {
                        db.firing.insert(key, f.trim().to_string());
                    }
                }
            }
        }
        db
    }

    /// Гнёзда гаджетов кабины: тип ресурса, первый и последний номер.
    pub fn cabin_slots(&self, cabin_proto: &str) -> &[(String, i32, i32)] {
        self.slots.get(&cabin_proto.to_ascii_lowercase()).map_or(&[], |v| v.as_slice())
    }
}

/// `ModificationInfo::ModificationInfo`: «цель свойство значение» или «цель свойство += значение».
fn parse(text: &str, resources: &crate::generator::Resources) -> Option<Mod> {
    let tokens: Vec<&str> = text.split(|c: char| "(), \t".contains(c)).filter(|t| !t.is_empty()).collect();
    let (add, value) = match tokens.as_slice() {
        [_, _, "+=", v] => (true, v.parse::<f32>().ok()?),
        [_, _, v] => (false, v.parse::<f32>().ok()? * 0.01),
        _ => return None,
    };
    let target = match tokens[0] {
        "VEHICLE" => Target::Vehicle,
        t if resources.id(t) != -1 => Target::Resource(t.to_string()),
        t => Target::Firing(t.to_string()),
    };
    Some(Mod { target, property: tokens[1].to_string(), add, value })
}

/// Гнёзда гаджетов машины по номеру.
pub fn of(world: &World, vehicle: i32) -> BTreeMap<i32, i32> {
    world.gadgets.get(&vehicle).cloned().unwrap_or_default()
}

/// Гаджет в гнезде.
pub fn in_slot(world: &World, vehicle: i32, slot: i32) -> Option<i32> {
    world.gadgets.get(&vehicle).and_then(|g| g.get(&slot)).copied().filter(|&o| world.get(o).is_some_and(|e| e.alive))
}

/// Гнёзда гаджетов кабины машины.
pub fn slots(world: &World, vehicle: i32) -> Vec<(String, i32, i32)> {
    let Some(cabin) = world.part_in(vehicle, "CABIN").and_then(|c| world.get(c)) else { return Vec::new() };
    world.gadget_db.cabin_slots(&cabin.prototype).to_vec()
}

/// `Vehicle::GetValidSlotIdForGadget`: гнездо группы, чей тип ресурса — предок типа гаджета; просимое — если
/// свободно и в группе, иначе первое свободное.
pub fn valid_slot(world: &World, vehicle: i32, gadget: i32, wanted: Option<i32>) -> Option<i32> {
    let res = world.get(gadget).and_then(|e| world.items.resource_of(&e.prototype))?.to_string();
    let taken = of(world, vehicle);
    let (_, first, last) = slots(world, vehicle).into_iter().find(|(r, _, _)| world.items.resources.kind_of(&res, r))?;
    match wanted {
        Some(w) => (w >= first && w <= last && taken.get(&w).is_none_or(|&o| o == gadget)).then_some(w),
        None => (first..=last).find(|s| !taken.contains_key(s)),
    }
}

/// `Vehicle::AddGadget` в гнездо `slot`: ребёнок машины, правки — машине и частям.
pub fn add(world: &mut World, vehicle: i32, gadget: i32, slot: i32) -> bool {
    if valid_slot(world, vehicle, gadget, Some(slot)).is_none() {
        return false;
    }
    world.gadgets.entry(vehicle).or_default().insert(slot, gadget);
    world.adopt(vehicle, gadget);
    if let Some(e) = world.get_mut(gadget) {
        e.holder = None;
    }
    apply(world, vehicle, gadget, true);
    world.parts_changed.insert(vehicle);
    true
}

/// Гаджет машины из сцены не полной загрузки (новая игра, карта впервые): `Obj::LoadFromXML` машины сперва читает детей
/// (`Vehicle::AddChild` — гнездо без правок), потом `ComplexPhysicObj::LoadFromXML` ставит части, и `SetPartByName` при
/// `m_SaveType != SAVE_FULL` накладывает на каждую правки всех гаджетов (`ApplyToVp`). У нас части машины в реестре
/// заводятся раньше детей — правки гаджета её частям здесь. Правки `VEHICLE` так не накладываются и у оригинала, а
/// снятие (`RemoveChild` → `ApplyToVehicle(false)`) их вычтет — странность оригинала, повторена. Мод nekto (№325):
/// двигатель, КПП и бак — гаджеты в сцене, у кабин момент 0,01 и скорость ≤ 0; без этого стартовая машина стояла, а
/// продажа КПП вычитала с кабины неналоженную прибавку.
pub fn apply_loaded(world: &mut World, vehicle: i32, gadget: i32) {
    let Some(proto) = world.get(gadget).map(|e| e.prototype.clone()) else { return };
    let others: Vec<i32> = of(world, vehicle).into_values().filter(|&g| g != gadget).collect();
    for (_, part) in world.parts_of(vehicle) {
        apply_to_part(world, vehicle, &others, &proto, part, true);
    }
}

/// `Vehicle::RemoveChild` гаджета: правки снимаются, гаджет без родителя (его кладёт тот, кто снял).
pub fn remove(world: &mut World, vehicle: i32, slot: i32) -> Option<i32> {
    let gadget = world.gadgets.get_mut(&vehicle)?.remove(&slot)?;
    apply(world, vehicle, gadget, false);
    world.orphan(gadget);
    world.parts_changed.insert(vehicle);
    Some(gadget)
}

/// `Vehicle::RecalcGadgets` (после смены частей): гаджет, чьё гнездо стало негодным (другая кабина), — в кузов.
pub fn recalc(world: &mut World, vehicle: i32) {
    for (slot, g) in of(world, vehicle) {
        if valid_slot(world, vehicle, g, Some(slot)) != Some(slot) {
            if let Some(g) = remove(world, vehicle, slot) {
                world.add_thing(vehicle, g);
            }
        }
    }
}

/// Правки гаджета частям после смены части (`Vehicle::SetPartByName`: со старой — снять, на новую — наложить).
pub fn part_changed(world: &mut World, vehicle: i32, old: Option<i32>, new: Option<i32>) {
    let gs: Vec<i32> = of(world, vehicle).into_values().collect();
    // Сложный процент (№239): снимая со старой части, «прочие» — ещё не снятые; кладя на новую — уже положенные.
    for (i, &g) in gs.iter().enumerate() {
        let Some(proto) = world.get(g).map(|e| e.prototype.clone()) else { continue };
        if let Some(o) = old {
            apply_to_part(world, vehicle, &gs[i + 1..], &proto, o, false);
        }
    }
    for (i, &g) in gs.iter().enumerate() {
        let Some(proto) = world.get(g).map(|e| e.prototype.clone()) else { continue };
        if let Some(n) = new {
            apply_to_part(world, vehicle, &gs[..i], &proto, n, true);
        }
    }
}

/// `GadgetPrototypeInfo::ApplyToVehicle`. Прочие гаджеты машины (для сложного процента) — все, кроме этого: при
/// установке он уже в гнезде, при снятии — уже вынут.
fn apply(world: &mut World, vehicle: i32, gadget: i32, enable: bool) {
    let Some(proto) = world.get(gadget).map(|e| e.prototype.clone()) else { return };
    let others: Vec<i32> = of(world, vehicle).into_values().filter(|&g| g != gadget).collect();
    let mods = world.gadget_db.mods.get(&proto.to_ascii_lowercase()).cloned().unwrap_or_default();
    for m in mods.iter().filter(|m| matches!(m.target, Target::Vehicle)) {
        apply_obj(world, vehicle, &others, vehicle, m, enable);
    }
    for (_, part) in world.parts_of(vehicle) {
        apply_to_part(world, vehicle, &others, &proto, part, enable);
    }
}

/// `GadgetPrototypeInfo::ApplyToVp`: правки по типу ресурса части и по типу стрельбы орудия (у составного — его
/// орудиям).
fn apply_to_part(world: &mut World, vehicle: i32, others: &[i32], gadget_proto: &str, part: i32, enable: bool) {
    let mods = world.gadget_db.mods.get(&gadget_proto.to_ascii_lowercase()).cloned().unwrap_or_default();
    for m in mods.iter().filter(|m| !matches!(m.target, Target::Vehicle)) {
        if fits(world, m, part, vehicle) {
            apply_obj(world, vehicle, others, part, m, enable);
        }
    }
}

/// Касается ли правка объекта: машины — правка машины; части — по типу ресурса части и по типу стрельбы орудия (у
/// составной установки — первой половинки; половинки боя читают свойства общего гнезда, `apply_part_values`).
fn fits(world: &World, m: &Mod, obj: i32, vehicle: i32) -> bool {
    let Some(e) = world.get(obj) else { return false };
    match &m.target {
        Target::Vehicle => obj == vehicle,
        // Правки по типу — только частям (`ApplyToVp`), саму машину они не трогают (`ApplyToVehicle`).
        _ if obj == vehicle => false,
        Target::Resource(r) => world.items.resource_of(&e.prototype).is_some_and(|x| world.items.resources.kind_of(x, r)),
        Target::Firing(f) => {
            let firing = if crate::affix::GUN_CLASSES.contains(&e.class.as_str()) {
                world.gadget_db.firing.get(&e.prototype.to_ascii_lowercase())
            } else if e.class == "CompoundGun" {
                world.items.compound_parts(&e.prototype).first().and_then(|(_, p)| world.gadget_db.firing.get(&p.to_ascii_lowercase()))
            } else {
                None
            };
            firing == Some(f)
        }
    }
}

/// Правки гаджетов `gadgets` свойству `id` объекта: произведение множителей `1 + доля` и сумма прибавок.
fn stacked(world: &World, vehicle: i32, gadgets: &[i32], obj: i32, class: &str, id: u8) -> (f32, f32) {
    let (mut factor, mut add) = (1.0, 0.0);
    for &g in gadgets {
        let Some(gp) = world.get(g).map(|x| x.prototype.to_ascii_lowercase()) else { continue };
        for m in world.gadget_db.mods.get(&gp).into_iter().flatten() {
            if crate::affix::property_id(class, &m.property) != Some(id) || !fits(world, m, obj, vehicle) {
                continue;
            }
            if m.add {
                add += m.value;
            } else {
                factor *= 1.0 + m.value;
            }
        }
    }
    (factor, add)
}

/// `ModificationInfo::ApplyToObj`: множитель — доля значения прототипа (у наибольшей прочности и
/// наибольшего здоровья текущее растёт в той же доле), прибавка — к значению (и к текущему).
///
/// Отступление от оригинала (решение пользователя 11.11.2026, №239): множители гаджетов — сложным процентом.
/// У оригинала каждый прибавлял долю прототипа, и три гаджета −40% перезарядки давали −120% (мгновенная
/// перезарядка). Теперь правка гаджетов в сумме — `база · (Π(1 + доля) − 1)`: эта правка добавляет
/// `база · П · доля`, где П — произведение множителей прочих гаджетов на свойстве (`others`), и итог не зависит
/// от порядка установки и снятия.
fn apply_obj(world: &mut World, vehicle: i32, others: &[i32], obj: i32, m: &Mod, enable: bool) {
    use crate::affix::{get, set, DURABILITY, HEALTH, MAX_DURABILITY, MAX_HEALTH};
    let Some((proto, class)) = property_target(world, obj, &m.property) else { return };
    let Some(id) = crate::affix::property_id(&class, &m.property) else {
        println!("Error: attempt to apply gadget for property '{}' of {proto}", m.property);
        return;
    };
    let Some((base, true)) = crate::affix::default(world, &proto, id) else {
        println!("Error: attempt to apply gadget to non-float property '{}' of {proto}", m.property);
        return;
    };
    let paired = match id {
        MAX_DURABILITY => Some(DURABILITY),
        MAX_HEALTH => Some(HEALTH),
        _ => None,
    };
    let sign = if enable { 1.0 } else { -1.0 };
    let old = get(world, obj, id);
    let new = if !m.add {
        let (factor, _) = stacked(world, vehicle, others, obj, &class, id);
        let new = base * factor * m.value * sign + old;
        if let Some(p) = paired.filter(|_| old.abs() > 0.000_01) {
            let other = new * (get(world, obj, p) / old);
            set(world, obj, p, other);
        }
        new
    } else {
        if let Some(p) = paired {
            let other = get(world, obj, p) + m.value * sign;
            set(world, obj, p, other);
        }
        old + m.value * sign
    };
    set(world, obj, id, new);
}

/// У составной установки свойства орудия — первой половинки (`CompoundGun::_GetFirstGun`).
/// В бою обе половинки используют значения общего объекта установки.
fn property_target(world: &World, obj: i32, property: &str) -> Option<(String, String)> {
    let e = world.get(obj)?;
    if crate::affix::property_id(&e.class, property).is_some() {
        return Some((e.prototype.clone(), e.class.clone()));
    }
    let proto = world.items.compound_parts(&e.prototype).first().map_or(e.prototype.as_str(), |(_, p)| p.as_str());
    let class = world.classes.get(&proto.to_ascii_lowercase()).cloned().unwrap_or_else(|| e.class.clone());
    Some((proto.to_string(), class))
}

/// Значение свойства без правок гаджетов машины (`GetBasePropertyValFromObjImpl`): из значения вычитается каждая
/// применимая правка (множители — сложным процентом от значения прототипа, №239).
pub fn base_value(world: &World, vehicle: i32, obj: i32, id: u8) -> f32 {
    let value = crate::affix::get(world, obj, id);
    let Some((proto, class)) = property_target(world, obj, crate::affix::property_name(id)) else { return value };
    let base = crate::affix::default(world, &proto, id).map_or(0.0, |d| d.0);
    let gs: Vec<i32> = of(world, vehicle).into_values().collect();
    let (factor, add) = stacked(world, vehicle, &gs, obj, &class, id);
    value - base * (factor - 1.0) - add
}

/// Метка гаджета в сейве движка: правки его машины — сложным процентом (№239). Свой атрибут `Exm*` в узле объекта —
/// оригинал его не читает.
pub const STACK_MARK: &str = "ExmCompound";

/// Сейв без метки (оригинал, движок до 0.0.15.23): гаджеты-множители одного свойства могли быть сложены суммой
/// (`ModificationInfo::ApplyToObj` оригинала и движок до №239), а снимаются сложным процентом — после снятия всех
/// оставалось вечное улучшение (два −40% перезарядки — на 16% быстрее). Пересчёт к сложному проценту (решение
/// пользователя 23.11.2026, №349).
///
/// Какое сложение в сейве, видно по самому значению: значение без гаджетов — прототип, а с аффиксами объекта —
/// интервал `база · (1 + [low, high])` (`affix::share_range`, доля аффикса случайная). Свойство пересчитывается,
/// только если «сложный процент» в интервал не попадает, а «сумма» попадает: сейв движка со сложным процентом всегда
/// попадает (его значение без гаджетов — настоящее), его не трогает; не попало ни то ни другое (скрипт менял
/// свойство) — тоже.
pub fn convert_summed(world: &mut World, unmarked: &std::collections::BTreeSet<i32>) {
    use crate::affix::{get, set, DURABILITY, HEALTH, MAX_DURABILITY, MAX_HEALTH};
    let vehicles: Vec<i32> = world.gadgets.iter().filter(|(_, m)| m.values().any(|g| unmarked.contains(g))).map(|(&v, _)| v).collect();
    for vehicle in vehicles {
        let gadgets: Vec<i32> = of(world, vehicle).into_values().collect();
        let mut objs = vec![vehicle];
        objs.extend(world.parts_of(vehicle).into_values());
        for obj in objs {
            // Свойство → (прототип базы, доли множителей, сумма прибавок).
            let mut props: BTreeMap<u8, (String, Vec<f32>, f32)> = BTreeMap::new();
            for &g in &gadgets {
                let Some(gp) = world.get(g).map(|e| e.prototype.to_ascii_lowercase()) else { continue };
                for m in world.gadget_db.mods.get(&gp).into_iter().flatten() {
                    if !fits(world, m, obj, vehicle) {
                        continue;
                    }
                    let Some((proto, class)) = property_target(world, obj, &m.property) else { continue };
                    let Some(id) = crate::affix::property_id(&class, &m.property) else { continue };
                    let p = props.entry(id).or_insert_with(|| (proto, Vec::new(), 0.0));
                    if m.add {
                        p.2 += m.value;
                    } else {
                        p.1.push(m.value);
                    }
                }
            }
            for (id, (proto, shares, add)) in props {
                if shares.len() < 2 {
                    continue;
                }
                let Some((base, true)) = crate::affix::default(world, &proto, id) else { continue };
                let summed: f32 = shares.iter().sum();
                let compound = shares.iter().map(|d| 1.0 + d).product::<f32>() - 1.0;
                let old = get(world, obj, id);
                let (lo, hi) = crate::affix::share_range(world, obj, id);
                let (a, b) = (base * (1.0 + lo), base * (1.0 + hi));
                // Сейв пишет свойства с тремя знаками.
                let tol = 0.002 + 1e-4 * base.abs();
                let inside = |free: f32| free >= a.min(b) - tol && free <= a.max(b) + tol;
                if inside(old - add - base * compound) || !inside(old - add - base * summed) {
                    continue;
                }
                let new = old + base * (compound - summed);
                let paired = match id {
                    MAX_DURABILITY => Some(DURABILITY),
                    MAX_HEALTH => Some(HEALTH),
                    _ => None,
                };
                if let Some(p) = paired.filter(|_| old.abs() > 0.000_01) {
                    let other = new * (get(world, obj, p) / old);
                    set(world, obj, p, other);
                }
                // Бой ещё не собран — соберёт машину по реестру, пересборка не нужна.
                set(world, obj, id, new);
                println!("сейв: гаджеты машины {vehicle} на свойстве {} объекта {obj} сложены суммой — {old:.3} → {new:.3} (сложный процент)", crate::affix::property_name(id));
            }
        }
    }
}

/// Гнездо гаджета в окне: `GADGET<номер>`.
pub fn slot_name(slot: i32) -> String {
    format!("GADGET{slot}")
}

/// Номер гнезда гаджета по имени гнезда окна.
pub fn slot_of(name: &str) -> Option<i32> {
    name.strip_prefix("GADGET").and_then(|n| n.parse().ok())
}

#[cfg(test)]
mod tests {
    use crate::affix::RECHARGING_TIME;

    /// Сейв с машиной: кабина с двумя гнёздами гаджетов орудий, пулемёт с перезарядкой `value` и два гаджета −20%
    /// перезарядки (`mark` — с меткой сложного процента или без). Перезарядка пулемёта после загрузки и по прототипу.
    fn load_saved_gun(value: impl Fn(f32) -> f32, mark: bool) -> (f32, f32) {
        let game = crate::game::Game::open(crate::test_snapshot()).unwrap();
        let w = crate::world::World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let vproto = w.get(w.player_vehicle().unwrap()).unwrap().prototype.clone();
        let cabin = game.prototype_names().into_iter().find(|n| w.gadget_db.cabin_slots(n).iter().any(|(r, a, b)| r.eq_ignore_ascii_case("GADGET_WEAPON") && b > a)).unwrap().to_string();
        let first = w.gadget_db.cabin_slots(&cabin).iter().find(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON")).unwrap().1;
        let mut parts = crate::generator::default_parts(&game, &vproto);
        parts.insert("CABIN".into(), cabin);
        let gun = parts["CABIN_SMALL_GUN"].clone();
        let base = crate::affix::default(&w, &gun, RECHARGING_TIME).unwrap().0;
        let mut xml = String::new();
        for (slot, p) in &parts {
            let extra = if slot == "CABIN_SMALL_GUN" { format!(r#" {}="{:.3}""#, crate::affix::property_name(RECHARGING_TIME), value(base)) } else { String::new() };
            xml += &format!(r#"<{slot} Prototype="{p}" present="1"{extra}/>"#);
        }
        let m = if mark { format!(r#" {}="1""#, super::STACK_MARK) } else { String::new() };
        let scene = format!(
            r#"<DynamicScene><Object ObjectId="1" Name="TestCar" Prototype="{vproto}" Belong="1100" Pos="0 0 0"><Parts>{xml}</Parts>
            <Object ObjectId="2" Prototype="cooling_system_guns" SlotNum="{first}"{m}/><Object ObjectId="3" Prototype="cooling_system_guns" SlotNum="{}"{m}/></Object></DynamicScene>"#,
            first + 1
        );
        let dir = std::env::temp_dir().join(format!("exm_test_gadget_sum_{}_{}", std::process::id(), mark as u8));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dynamicscene.xml"), scene).unwrap();
        let w = crate::world::World::load(&game, &dir, "test", 4096.0);
        std::fs::remove_dir_all(&dir).unwrap();
        let car = w.find("TestCar").unwrap();
        assert_eq!(super::of(&w, car).len(), 2, "оба гаджета в гнёздах");
        let g = w.part_in(car, "CABIN_SMALL_GUN").unwrap();
        (crate::affix::get(&w, g, RECHARGING_TIME), base)
    }

    /// №349: сейв оригинала (без метки) с двумя −20% перезарядки, сложенными суммой (×0,6), загружается со сложным
    /// процентом (×0,64) — снятие гаджетов вернёт ровно прототип. Сложный процент без метки (сейв движка
    /// 0.0.7.2…0.0.15.22), значение «ни то ни другое» (скрипт) и сейв с меткой — не трогаются.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn summed_gadgets_of_old_saves_become_compound() {
        let (now, base) = load_saved_gun(|b| b * 0.6, false);
        assert!((now - base * 0.64).abs() < 2e-3, "сумма → сложный процент: {now}, ждали {}", base * 0.64);
        let (now, base) = load_saved_gun(|b| b * 0.64, false);
        assert!((now - base * 0.64).abs() < 2e-3, "сложный процент без метки: {now}");
        let (now, base) = load_saved_gun(|b| b * 0.5, false);
        assert!((now - base * 0.5).abs() < 2e-3, "чужое значение: {now}");
        let (now, base) = load_saved_gun(|b| b * 0.6, true);
        assert!((now - base * 0.6).abs() < 2e-3, "с меткой не трогается: {now}");
    }

    /// №350: убранный из мира стоящий гаджет (`Vehicle::RemoveChild`) снимает правки; убранное орудие уходит из гнезда.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn removed_gadget_takes_its_mods() {
        let game = crate::game::Game::open(crate::test_snapshot()).unwrap();
        let mut w = crate::world::World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let v = w.player_vehicle().unwrap();
        let proto = w.get(v).unwrap().prototype.clone();
        for (slot, p) in crate::generator::default_parts(&game, &proto) {
            let o = w.create(&p);
            w.set_part(v, &slot, Some(o));
        }
        let (slot, gun) = w.parts_of(v).into_iter().find(|(s, _)| s.contains("GUN")).unwrap();
        let before = crate::affix::get(&w, gun, RECHARGING_TIME);
        let g = w.create("cooling_system_guns");
        let gs = super::valid_slot(&w, v, g, None).unwrap();
        assert!(super::add(&mut w, v, g, gs));
        w.remove(g);
        assert!(super::of(&w, v).is_empty());
        assert!((crate::affix::get(&w, gun, RECHARGING_TIME) - before).abs() < 1e-3);
        // Орудие: уходит из гнезда и с правками гаджета машины.
        let g2 = w.create("cooling_system_guns");
        assert!(super::add(&mut w, v, g2, gs));
        w.parts_changed.clear();
        w.remove(gun);
        assert_eq!(w.part_in(v, &slot), None);
        assert!(w.parts_changed.contains(&v));
        assert!((crate::affix::get(&w, gun, RECHARGING_TIME) - before).abs() < 1e-3);
    }

    /// №326: управляемость объекта кабины — 50 (`Cabin::Cabin`), база правок — `Control` прототипа или 50
    /// (`CabinPrototypeInfo`): прибавка и множитель дают то же, что у оригинала, а не долю от нуля.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn cabin_control_starts_at_fifty() {
        let game = crate::game::Game::open(crate::test_snapshot()).unwrap();
        let mut w = crate::world::World::load(&game, &game.root.join("data/maps/r1m1"), "r1m1", 4096.0);
        let car = w.player_vehicle().unwrap();
        let cabin = w.part_in(car, "CABIN").unwrap();
        let proto = w.get(cabin).unwrap().prototype.clone();
        assert_eq!(crate::affix::get(&w, cabin, crate::affix::CONTROL), 50.0);
        assert_eq!(crate::affix::default(&w, &proto, crate::affix::CONTROL), Some((50.0, true)));
        for text in ["CABIN Control += 10", "CABIN Control 20"] {
            let m = super::parse(text, &w.items.resources).unwrap();
            super::apply_obj(&mut w, car, &[], cabin, &m, true);
            assert!((crate::affix::get(&w, cabin, crate::affix::CONTROL) - 60.0).abs() < 1e-4, "{text}");
            super::apply_obj(&mut w, car, &[], cabin, &m, false);
            assert!((crate::affix::get(&w, cabin, crate::affix::CONTROL) - 50.0).abs() < 1e-4, "{text}");
        }
    }
}
