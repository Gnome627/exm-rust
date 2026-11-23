//! Части машины в гнёздах и мастерская города: что куда встаёт (`VehiclePartWnd`, `ItemWnd`,
//! `Vehicle::SetPartByName`, `_ValidateVehicleParts`), ремонт (`GarageWnd::GetPossibleRepair`,
//! `Repair`, `Workshop::GetHealthPriceForOneUnit`, `GetObjectRepairPrice`).
//!
//! Части машины игрока — объекты реестра с гнездом (`Entity::slot`, ребёнок машины), поэтому всё
//! здесь работает с `World`; бой пересобирает машину по реестру (`Drive::rebuild_player`).

use crate::combat::Rand;
use crate::game::Game;
use crate::generator::{self, Slot};
use crate::shop::{self, Refusal};
use crate::world::World;
use std::collections::{BTreeMap, HashMap};

/// Гнёзда кабины и кузова, которые меняются только в мастерской (`VehiclePartWnd::CanChangeItem`).
pub fn is_main_part(slot: &str) -> bool {
    slot.eq_ignore_ascii_case("CABIN") || slot.eq_ignore_ascii_case("BASKET") || slot.eq_ignore_ascii_case("CHASSIS")
}

/// Прототипы частей машины по гнёздам (для `can_attach`).
pub fn part_protos(world: &World, vehicle: i32) -> HashMap<String, String> {
    world.parts_of(vehicle).into_iter().filter_map(|(slot, o)| Some((slot, world.get(o)?.prototype.clone()))).collect()
}

/// Можно ли сейчас поставить часть в гнездо (`ComplexPhysicObj::CanPartBeAttached`): все части
/// выше по дереву стоят и дают точки крепления гнезда.
pub fn attachable(game: &Game, world: &World, vehicle: i32, slot: &str) -> bool {
    let Some(v) = world.get(vehicle) else { return false };
    let slots = generator::slots(game, &v.prototype);
    generator::can_attach(game, &slots, &part_protos(world, vehicle), slot)
}

/// Тип ресурса гнезда (`GetPartDescriptionByName(…)->GetPartResourceId`).
pub fn slot_resource(game: &Game, vehicle_proto: &str, slot: &str) -> Option<String> {
    generator::slots(game, vehicle_proto).into_iter().find(|s| s.id.eq_ignore_ascii_case(slot)).map(|s| s.resource)
}

/// Годится ли предмет гнезду (`ItemWnd::CanAddDragItemDistant`): его тип ресурса — потомок типа
/// гнезда, гнездо можно занять сейчас, и это не кабина и не кузов.
pub fn fits_slot(game: &Game, world: &World, vehicle: i32, slot: &str, obj: i32) -> bool {
    // Гнездо гаджета (`GadgetWnd`): гаджет, чьё гнездо в группе кабины свободно.
    if let Some(g) = crate::gadgets::slot_of(slot) {
        return world.get(obj).is_some_and(|e| e.class == "Gadget") && crate::gadgets::valid_slot(world, vehicle, obj, Some(g)).is_some();
    }
    if is_main_part(slot) {
        return false;
    }
    let (Some(v), Some(e)) = (world.get(vehicle), world.get(obj)) else { return false };
    let (Some(res), Some(slot_res)) = (world.items.resource_of(&e.prototype), slot_resource(game, &v.prototype, slot)) else { return false };
    world.items.resources.kind_of(res, &slot_res) && attachable(game, world, vehicle, slot)
}

/// Гнёзда орудий кабины в окне кабины (`CabinWnd::SetupChildVehicleParts`): дети гнезда `CABIN`,
/// которые можно занять, не больше двух; первое место — у большого орудия (`BIG_GUN`), иначе у
/// первого по порядку. Возвращает гнёзда и встают ли они на первое место.
pub fn cabin_gun_slots(game: &Game, world: &World, vehicle: i32) -> Vec<(Slot, bool)> {
    let Some(v) = world.get(vehicle) else { return Vec::new() };
    let slots = generator::slots(game, &v.prototype);
    let protos = part_protos(world, vehicle);
    let Some(cabin) = slots.iter().position(|s| s.id.eq_ignore_ascii_case("CABIN")) else { return Vec::new() };
    let mut guns: Vec<Slot> = slots.iter().filter(|s| s.parent == Some(cabin) && generator::can_attach(game, &slots, &protos, &s.id)).cloned().collect();
    if guns.len() > 2 {
        eprintln!("окно кабины: показываются только два орудия");
        guns.truncate(2);
    }
    let first = guns.iter().position(|s| world.items.resources.kind_of(&s.resource, "BIG_GUN")).unwrap_or(0);
    guns.into_iter().enumerate().map(|(i, s)| (s, i == first)).collect()
}

/// Гнёзда орудий кузова (`BasketWnd::SetupChildVehicleParts`): места из прототипа кузова (угол в
/// клетках сетки наибольшего размера), по имени гнезда.
pub fn basket_gun_slots(world: &World, vehicle: i32) -> Vec<(String, (i32, i32))> {
    let Some(basket) = world.part_in(vehicle, "BASKET").and_then(|b| world.get(b)) else { return Vec::new() };
    world.items.basket(&basket.prototype).map_or(Vec::new(), |b| b.slots.iter().map(|(s, &at)| (s.clone(), at)).collect())
}

/// Поставить предмет в гнездо машины (`ItemWnd::AddItem` после `GiveUpItem` источника): предмет
/// снимается оттуда, где был (склад или другое гнездо), прежняя часть гнезда уходит в машину
/// (`CBWnd::GameDataUpdate` 32 → `Vehicle::AddThing`: в кузов или на «землю»). В режиме торговли
/// прежней части должно найтись место в кузове (`ItemWnd::CanAddDragItem`) — иначе
/// «NotEnoughSpace».
pub fn install(game: &Game, world: &mut World, vehicle: i32, slot: &str, obj: i32, sale: bool) -> Result<(), Refusal> {
    if !fits_slot(game, world, vehicle, slot, obj) {
        return Err("");
    }
    let old = world.part_in(vehicle, slot).filter(|&o| o != obj);
    if let (true, Some(o)) = (sale, old) {
        let size = world.get(o).map_or((0, 0), |e| world.items.size_of(&e.prototype));
        if !world.repos.get(&vehicle).is_some_and(|r| r.can_place(size, 1)) {
            return Err("NotEnoughSpace");
        }
    }
    if let Some(g) = crate::gadgets::slot_of(slot) {
        // `GadgetWnd::GiveUpItem` (`RemoveChild`) → `SetItemObjId` → `Vehicle::AddGadget`; из гнезда в гнездо той же
        // машины бак не теряет бензина (№329).
        keeping_fuel(world, &[vehicle], |world| {
            take_from_slot(world, obj);
            if let Some(h) = world.get(obj).and_then(|e| e.holder) {
                world.repo_take(h, obj);
            }
            crate::gadgets::add(world, vehicle, obj, g);
        });
        return Ok(());
    }
    take_from_slot(world, obj);
    if let Some(o) = world.set_part(vehicle, slot, Some(obj)) {
        world.add_thing(vehicle, o);
    }
    validate_parts(game, world, vehicle);
    Ok(())
}

/// Бензин машин `vehicles` после операции — не меньше, чем был до неё, но в пределах нынешнего бака.
///
/// Отступление от оригинала (решение пользователя 21.11.2026, №329): снятие гаджета-бака (`RemoveChild` →
/// `ApplyToVehicle(false)`) урезает бензин до меньшего бака, а возврат поднимает только бак. У оригинала так терялся
/// бензин и там, где бак лишь переставляли: из гнезда в гнездо, при переносе гаджетов на новую кабину в сделке. Здесь
/// теряется только то, что в итоговый бак не влезает. Окончательное снятие бака (продажа, в кузов) — без этого.
fn keeping_fuel<R>(world: &mut World, vehicles: &[i32], f: impl FnOnce(&mut World) -> R) -> R {
    let before: Vec<(i32, f32)> = vehicles.iter().filter_map(|&v| Some((v, world.fuel.get(&v)?.0))).collect();
    let result = f(world);
    restore_fuel(world, &before);
    result
}

/// Вернуть бензин `(машина, сколько было)` в пределах нынешнего бака, не убавляя (`keeping_fuel`).
fn restore_fuel(world: &mut World, before: &[(i32, f32)]) {
    for &(v, fuel) in before {
        if let Some(f) = world.fuel.get_mut(&v) {
            f.0 = f.0.max(crate::cpp::clamp(fuel, 0.0, f.1));
        }
    }
}

/// Предмет в гнезде машины: часть или гаджет (`GADGET<номер>`).
pub fn slot_obj(world: &World, vehicle: i32, slot: &str) -> Option<i32> {
    match crate::gadgets::slot_of(slot) {
        Some(g) => crate::gadgets::in_slot(world, vehicle, g),
        None => world.part_in(vehicle, slot),
    }
}

/// Освободить гнездо машины (часть — `SetPartByName(None)`, гаджет — `RemoveChild`).
fn clear_slot(world: &mut World, vehicle: i32, slot: &str) -> Option<i32> {
    match crate::gadgets::slot_of(slot) {
        Some(g) => crate::gadgets::remove(world, vehicle, g),
        None => world.set_part(vehicle, slot, None),
    }
}

/// Снять предмет с гнезда, если он там стоит (`GiveUpItem` гнезда при переносе).
pub(crate) fn take_from_slot(world: &mut World, obj: i32) {
    // Гаджет — из своего гнезда кабины.
    if let Some((v, g)) = world.gadgets.iter().find_map(|(&v, m)| m.iter().find(|(_, &o)| o == obj).map(|(&s, _)| (v, s))) {
        crate::gadgets::remove(world, v, g);
        return;
    }
    let Some((parent, slot)) = world.get(obj).and_then(|e| Some((e.parent?, e.slot.clone()?))) else { return };
    world.set_part(parent, &slot, None);
}

/// Снять часть с гнезда на клетку `origin` склада `to` (`ItemWnd::GiveUpItem` и `AddThingToPlace`
/// склада). Не встаёт — остаётся в гнезде.
pub fn uninstall_to(world: &mut World, vehicle: i32, slot: &str, to: i32, origin: (i32, i32)) -> bool {
    let Some(obj) = slot_obj(world, vehicle, slot) else { return false };
    let Some(item) = world.repo_item(obj) else { return false };
    if !world.repos.get(&to).is_some_and(|r| r.fits(item.size, origin, None)) {
        return false;
    }
    let fuel: Vec<(i32, f32)> = world.fuel.get(&vehicle).map(|f| (vehicle, f.0)).into_iter().collect();
    clear_slot(world, vehicle, slot);
    if !world.repos.get_mut(&to).is_some_and(|r| r.put_at(crate::repository::Item { origin, ..item })) {
        match crate::gadgets::slot_of(slot) {
            Some(g) => {
                // Не снялся — бензин как был (№329).
                crate::gadgets::add(world, vehicle, obj, g);
                restore_fuel(world, &fuel);
            }
            None => {
                world.set_part(vehicle, slot, Some(obj));
            }
        }
        return false;
    }
    if let Some(e) = world.get_mut(obj) {
        e.holder = Some(to);
    }
    if world.get(to).is_some_and(|e| e.kind == crate::world::Kind::Chest) {
        world.adopt(to, obj);
    }
    true
}

/// Продать часть из гнезда на прилавок орудий (`ItemWnd::GiveUpItem` к прилавку: деньги по цене,
/// почём город покупает; `AddItem` прилавка — первое место, починка и заряд).
pub fn sell_from_slot(game: &Game, world: &mut World, who: i32, building: i32, counter: i32, vehicle: i32, slot: &str) -> bool {
    let Some(obj) = slot_obj(world, vehicle, slot) else { return false };
    if !shop::fits_gun_counter(world, obj) {
        return false;
    }
    let Some(item) = world.repo_item(obj) else { return false };
    if !world.repos.get(&counter).is_some_and(|r| r.can_place(item.size, 1)) {
        return false;
    }
    let price = shop::object_buy_price(game, world, building, obj);
    clear_slot(world, vehicle, slot);
    if price >= 0 {
        world.add_money(who, price as i64);
    }
    world.repo_add_object(counter, obj);
    shop::repair(world, obj);
    validate_parts(game, world, vehicle);
    true
}

/// Купить предмет прилавка прямо в гнездо (`RepositoryWnd::GiveUpItem` прилавка: цена города, денег
/// мало — «NotEnoughGold»; затем `ItemWnd::AddItem` гнезда).
pub fn buy_into_slot(game: &Game, world: &mut World, who: i32, building: i32, counter: i32, obj: i32, vehicle: i32, slot: &str) -> Result<(), Refusal> {
    if !fits_slot(game, world, vehicle, slot, obj) {
        return Err("");
    }
    // `CanAddDragItem` гнезда — до списания денег.
    if let Some(o) = slot_obj(world, vehicle, slot) {
        let size = world.get(o).map_or((0, 0), |e| world.items.size_of(&e.prototype));
        if !world.repos.get(&vehicle).is_some_and(|r| r.can_place(size, 1)) {
            return Err("NotEnoughSpace");
        }
    }
    let price = shop::object_sell_price(game, world, building, obj);
    if price < 0 {
        return Err("");
    }
    if world.get(who).is_none() {
        return Err("");
    }
    if price as i64 > world.money_of(who) {
        return Err("NotEnoughGold");
    }
    world.spend(who, price as i64);
    world.repo_take(counter, obj);
    install(game, world, vehicle, slot, obj, true)
}

/// Снять части, которые больше не держатся (`Vehicle::_ValidateVehicleParts` после смены кабины
/// или кузова): у игрока они уходят в машину (`AddThing`).
pub fn validate_parts(game: &Game, world: &mut World, vehicle: i32) {
    loop {
        let Some(v) = world.get(vehicle) else { return };
        let slots = generator::slots(game, &v.prototype);
        let protos = part_protos(world, vehicle);
        let loose = world.parts_of(vehicle).into_iter().find(|(s, _)| !generator::can_attach(game, &slots, &protos, s));
        // Части держатся — гаджеты, чьё гнездо пропало с кабиной, уходят в машину (`RecalcGadgets`).
        let Some((slot, _)) = loose else {
            crate::gadgets::recalc(world, vehicle);
            return;
        };
        if let Some(o) = world.set_part(vehicle, &slot, None) {
            world.add_thing(vehicle, o);
        }
    }
}

/// Цена единицы здоровья машины в мастерской (`Workshop::GetHealthPriceForOneUnit`): множитель
/// города для шасси × `HealthUnitPrice` × `RepairCoef` шасси.
pub fn health_unit_price(game: &Game, world: &World, building: i32, vehicle: i32) -> f32 {
    let Some(chassis) = world.part_in(vehicle, "CHASSIS") else { return -1.0 };
    let proto = world.get(chassis).map_or(String::new(), |e| e.prototype.clone());
    shop::town_coeff(world, building, chassis) * game.death.health_unit_price * game.prototype_f32(&proto, "RepairCoef").unwrap_or(1.0)
}

/// `GetIntRepairPrice`: меньше 0,0001 — даром, меньше 1 — 1, иначе — до ближайшего целого.
fn int_repair_price(price: f32) -> i32 {
    if price < 0.0001 {
        0
    } else if price >= 1.0 {
        price.round_ties_even() as i32
    } else {
        1
    }
}

/// Цена починки части (`Workshop::GetObjectRepairPrice` → `VehiclePart::GetRepairPrice`): доля
/// износа × 0,75 × `RepairCoef` × цена (не меньше 1) × множитель города.
pub fn part_repair_price(game: &Game, world: &World, building: i32, obj: i32) -> i32 {
    let Some(e) = world.get(obj) else { return 0 };
    let Some((cur, max)) = e.health.filter(|h| h.1 >= 0.001) else { return 0 };
    let price = crate::affix::get(world, obj, crate::affix::PRICE).max(1.0);
    let coeff = (max - cur) / max * 0.75;
    let own = int_repair_price(coeff * game.prototype_f32(&e.prototype, "RepairCoef").unwrap_or(1.0) * price);
    int_repair_price(own as f32 * shop::town_coeff(world, building, obj))
}

/// Нечиненые единицы части или машины (`lrintf(max - cur)`).
fn missing(h: Option<(f32, f32)>) -> i32 {
    h.map_or(0, |(cur, max)| (max - cur).round_ties_even() as i32)
}

/// Сколько всего чинить (`GarageWnd::GetUnitsToRepair`): здоровье машины и прочность всех частей,
/// кроме шасси.
pub fn units_to_repair(world: &World, vehicle: i32) -> i32 {
    let own = missing(world.get(vehicle).and_then(|e| e.health));
    own + world.parts_of(vehicle).iter().filter(|(s, _)| !s.eq_ignore_ascii_case("CHASSIS")).map(|(_, &o)| missing(world.get(o).and_then(|e| e.health))).sum::<i32>()
}

/// Сколько можно починить на деньги игрока и почём (`GarageWnd::GetPossibleRepair`): сначала
/// здоровье машины, потом части по порядку гнёзд; на какой части деньги кончились — та чинится
/// на остаток.
pub fn possible_repair(game: &Game, world: &World, who: i32, building: i32, vehicle: i32) -> (i32, i32) {
    let money = world.money_of(who) as i32;
    let mut per_unit = health_unit_price(game, world, building, vehicle);
    if per_unit <= 0.0 {
        per_unit = 1.0;
    }
    let health_units = missing(world.get(vehicle).and_then(|e| e.health));
    let mut units = health_units;
    let mut price = (health_units as f32 * per_unit).round_ties_even() as i32;
    if units != 0 && money < price {
        units = (money as f32 / per_unit) as i32;
        price = (units as f32 * per_unit).round_ties_even() as i32;
    } else {
        // В оригинале перебираются все части, и шасси тоже (его прочности нет — 0 единиц).
        for (_, &o) in &world.parts_of(vehicle) {
            let part_price = part_repair_price(game, world, building, o);
            let left = money - price;
            let part_units = missing(world.get(o).and_then(|e| e.health));
            if left >= part_price {
                if part_units != 0 {
                    units += part_units;
                    price += part_price;
                }
            } else if part_units != 0 {
                let affordable = (part_units as f32 * left as f32 / part_price as f32) as i32;
                if affordable != 0 {
                    units += affordable;
                    price += affordable * (part_price / part_units);
                }
                break;
            }
        }
    }
    if money == 0 {
        (0, 0)
    } else if units != 0 && price == 0 {
        (units, 1)
    } else {
        (units, price)
    }
}

/// Починить `units` единиц (`GarageWnd::Repair`): сначала здоровье машины, остаток — частям по
/// порядку гнёзд, кроме шасси.
pub fn repair(world: &mut World, vehicle: i32, units: i32) {
    // Единицы ремонта — целые (`lrintf` недостачи), а значение прочности не выходит за наибольшее: без этого недостача
    // 0,6 чинилась единицей, прочность становилась больше наибольшей, и индикатор части в интерфейсе езды белел.
    let add = |(cur, max): (f32, f32), n: i32| ((cur + n as f32).min(max), max);
    let health = world.get(vehicle).and_then(|e| e.health);
    let own = missing(health);
    if let (Some(h), Some(e)) = (health, world.get_mut(vehicle)) {
        e.health = Some(add(h, own.min(units)));
    }
    world.parts_changed.insert(vehicle);
    if own > units {
        return;
    }
    let mut left = units - own;
    for (slot, o) in world.parts_of(vehicle) {
        if slot.eq_ignore_ascii_case("CHASSIS") {
            continue;
        }
        let Some(e) = world.get_mut(o) else { continue };
        let Some(h) = e.health else { continue };
        let n = missing(Some(h));
        if n > left {
            e.health = Some(add(h, left));
            return;
        }
        e.health = Some(add(h, n));
        left -= n;
    }
}

/// Починить всё, на что хватит денег (`GarageWnd::MaxRepair`).
pub fn max_repair(game: &Game, world: &mut World, who: i32, building: i32, vehicle: i32) {
    let (units, price) = possible_repair(game, world, who, building, vehicle);
    if units == 0 {
        return;
    }
    repair(world, vehicle, units);
    world.spend(who, price as i64);
}

/// Сколько не хватает топлива (`GarageWnd::GetUnitsToRefuel`).
pub fn units_to_refuel(world: &World, vehicle: i32) -> i32 {
    missing(world.fuel.get(&vehicle).copied())
}

/// Сколько топлива можно купить и почём (`GetPossibleRefuel`): единица — 1 (`help::GetFuelPriceForOneUnit`).
pub fn possible_refuel(world: &World, who: i32, vehicle: i32) -> (i32, i32) {
    let money = world.money_of(who) as i32;
    let per_unit = 1;
    let mut units = units_to_refuel(world, vehicle);
    let mut price = 0;
    if units != 0 {
        price = per_unit * units;
        if money < price {
            units = money / per_unit;
            price = per_unit * units;
        }
    }
    finish_price(money, units, price)
}

/// Без денег — ничего, а ненулевое — хотя бы за 1 (общий хвост `GetPossible*`).
fn finish_price(money: i32, units: i32, price: i32) -> (i32, i32) {
    if money == 0 {
        (0, 0)
    } else if units != 0 && price == 0 {
        (units, 1)
    } else {
        (units, price)
    }
}

/// Заправить всё, на что хватит денег (`MaxRefuel`).
pub fn max_refuel(world: &mut World, who: i32, vehicle: i32) {
    let (units, price) = possible_refuel(world, who, vehicle);
    if units == 0 {
        return;
    }
    if let Some(f) = world.fuel.get_mut(&vehicle) {
        f.0 += units as f32;
    }
    world.parts_changed.insert(vehicle);
    world.spend(who, price as i64);
}

/// Орудие машины, которое можно перезарядить (`CanGunBeReloaded`): с перезарядкой и ограниченным
/// запасом. Обойма и запас: размер и сколько сейчас.
fn gun_ammo(game: &Game, world: &World, obj: i32) -> Option<(i32, i32, i32, i32)> {
    let e = world.get(obj)?;
    // Составное орудие (`CompoundGun`) — по первой половинке (`_GetFirstGun`): обойма и запас считаются один раз, а
    // перезарядка раздаёт их обеим (`SetShellsInPool` — как у оригинала, вторая половинка заряжается даром).
    let first = world.items.compound_parts(&e.prototype).first().map(|(_, p)| p.as_str());
    let proto = match first {
        Some(p) => p,
        None if crate::affix::GUN_CLASSES.contains(&e.class.as_str()) => e.prototype.as_str(),
        None => return None,
    };
    let flag = |k: &str| !matches!(game.prototype_attr(proto, k).map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("false" | "0"));
    // Без предела запаса (`IsWithShellsPoolLimit`: у пулемётов без `ShellsPoolSize`) перезаряжать нечего.
    let (pool, limited) = crate::affix::shells_pool(game, proto);
    if !flag("WithCharging") || !limited {
        return None;
    }
    let charge = match first {
        Some(p) => crate::affix::default(world, p, crate::affix::CHARGE_SIZE).map_or(0.0, |d| d.0) as i32,
        None => crate::affix::get(world, obj, crate::affix::CHARGE_SIZE) as i32,
    };
    let pool = pool as i32;
    let (in_pool, in_charge) = world.props.get(&obj).and_then(|p| p.shells).map_or((pool, charge), |(p, c)| (p as i32, c as i32));
    Some((charge, in_charge, pool, in_pool))
}

/// Сколько снарядов не хватает всем орудиям (`GetUnitsToRecharge`).
pub fn units_to_recharge(game: &Game, world: &World, vehicle: i32) -> i32 {
    world.parts_of(vehicle).values().filter_map(|&o| gun_ammo(game, world, o)).map(|(c, ic, p, ip)| p + c - ip - ic).sum()
}

/// Цена снаряда орудия (`GetShellPrice`: цена прототипа снаряда).
fn shell_price(game: &Game, world: &World, obj: i32) -> i32 {
    let Some(e) = world.get(obj) else { return 0 };
    // У составного орудия — снаряд первой половинки (`CompoundGun::GetShellPrototypeId`).
    let proto = world.items.compound_parts(&e.prototype).first().map_or(e.prototype.as_str(), |(_, p)| p.as_str());
    let Some(shell) = game.prototype_attr(proto, "BulletPrototype") else { return 0 };
    generator::price(game, shell).max(0.0) as i32
}

/// Сколько снарядов можно купить и почём (`GetPossibleRecharge`): орудие за орудием; на каком
/// деньги кончились — за него берётся цена всего набранного (причуда оригинала).
pub fn possible_recharge(game: &Game, world: &World, who: i32, vehicle: i32) -> (i32, i32) {
    let money = world.money_of(who) as i32;
    let (mut units, mut price) = (0, 0);
    for (_, &o) in &world.parts_of(vehicle) {
        let Some((c, ic, p, ip)) = gun_ammo(game, world, o) else { continue };
        let needed = c - ic + p - ip;
        if needed == 0 {
            continue;
        }
        let each = shell_price(game, world, o);
        if each <= 0 {
            units += needed;
            continue;
        }
        let left = money - price;
        if left < needed * each {
            units += left / each;
            price += each * units;
            break;
        }
        units += needed;
        price += needed * each;
    }
    finish_price(money, units, price)
}

/// Перезарядить `units` снарядов (`GarageWnd::Recharge`): сначала обойма, потом запас, орудие за
/// орудием.
pub fn recharge(game: &Game, world: &mut World, vehicle: i32, units: i32) {
    let mut left = units;
    for (_, o) in world.parts_of(vehicle) {
        if left <= 0 {
            break;
        }
        let Some((c, ic, p, ip)) = gun_ammo(game, world, o) else { continue };
        let into_charge = (c - ic).min(left).max(0);
        left -= into_charge;
        let into_pool = (p - ip).min(left).max(0);
        left -= into_pool;
        let (ip, ic) = (ip + into_pool, ic + into_charge);
        world.props.entry(o).or_default().shells = if ip == p && ic == c { None } else { Some((ip as u32, ic as u32)) };
    }
    world.parts_changed.insert(vehicle);
}

/// Перезарядить всё, на что хватит денег (`MaxRecharge`).
pub fn max_recharge(game: &Game, world: &mut World, who: i32, vehicle: i32) {
    let (units, price) = possible_recharge(game, world, who, vehicle);
    if units == 0 {
        return;
    }
    recharge(game, world, vehicle, units);
    world.spend(who, price as i64);
}

/// Служба со списком (`AdvancedList`: `RefuelList`, `RepairList`, `RechargeList`) — строка на объект, купить
/// сколько выбрано.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Refuel,
    Repair,
    Recharge,
}

/// Строки списка службы (`GetObjIds`): заправка — машина игрока; ремонт — машина (её здоровье — за шасси), кабина,
/// кузов, потом прочие части по гнёздам; перезарядка — орудия, которые можно перезарядить (`CanGunBeReloaded`).
pub fn service_objs(game: &Game, world: &World, vehicle: i32, s: Service) -> Vec<i32> {
    if world.get(vehicle).is_none() {
        return Vec::new();
    }
    match s {
        Service::Refuel => vec![vehicle],
        Service::Repair => {
            let mut ids = vec![vehicle];
            ids.extend(["CABIN", "BASKET"].iter().filter_map(|slot| world.part_in(vehicle, slot)));
            for (slot, o) in world.parts_of(vehicle) {
                if !["CHASSIS", "CABIN", "BASKET"].iter().any(|n| slot.eq_ignore_ascii_case(n)) {
                    ids.push(o);
                }
            }
            ids
        }
        Service::Recharge => world.parts_of(vehicle).into_values().filter(|&o| gun_ammo(game, world, o).is_some()).collect(),
    }
}

/// Сколько единиц не хватает объекту строки (`GetMaxUnitsToBuy`): топлива, здоровья машины или прочности части,
/// снарядов в обойме и запасе.
pub fn service_max_units(game: &Game, world: &World, s: Service, obj: i32) -> i32 {
    match s {
        Service::Refuel => missing(world.fuel.get(&obj).copied()),
        Service::Repair => missing(world.get(obj).and_then(|e| e.health)),
        Service::Recharge => gun_ammo(game, world, obj).map_or(0, |(c, ic, p, ip)| c - ic + p - ip),
    }
}

/// Цена единицы (`GetPriceForOneUnit`): топливо — 1 (`GetFuelPriceForOneUnit`); здоровье машины — по мастерской
/// (`GetHealthPriceForOneUnit`), часть — цена её починки на недостачу; снаряд — цена его прототипа, без множителей.
pub fn service_unit_price(game: &Game, world: &World, building: i32, vehicle: i32, s: Service, obj: i32) -> f32 {
    match s {
        Service::Refuel => 1.0,
        Service::Repair if obj == vehicle => health_unit_price(game, world, building, vehicle).max(0.0),
        Service::Repair => {
            let units = service_max_units(game, world, s, obj);
            if units == 0 {
                return 0.0;
            }
            (part_repair_price(game, world, building, obj) as f64 / units as f64) as f32
        }
        Service::Recharge => shell_price(game, world, obj) as f32,
    }
}

/// Цена `units` единиц (`AdvancedButton::GetUnitsPrice` → `GetIntRepairPrice`).
pub fn service_price(unit_price: f32, units: i32) -> i32 {
    int_repair_price(unit_price * units as f32)
}

/// Сколько единиц хватит денег купить (`GetMaxPossibleUnitsToBuy`): всё — если хватает или единица почти даром,
/// иначе деньги на цену единицы.
pub fn service_possible(max_units: i32, unit_price: f32, money: i32) -> i32 {
    if service_price(unit_price, max_units) <= money || unit_price <= 0.001 {
        return max_units;
    }
    (money as f32 / unit_price) as i32
}

/// Купить `units` единиц службы объекту строки (`RefuelList::BuyService`, `RepairList::BuyService`,
/// `RechargeList::BuyService`): денег мало или нечего — ничего; снаряды — сначала в обойму, остаток — в запас.
pub fn buy_service(game: &Game, world: &mut World, who: i32, building: i32, vehicle: i32, s: Service, obj: i32, units: i32) {
    let money = world.money_of(who);
    let price = service_price(service_unit_price(game, world, building, vehicle, s, obj), units);
    if price as i64 > money || units == 0 {
        return;
    }
    match s {
        Service::Refuel => {
            let Some(f) = world.fuel.get_mut(&obj) else { return };
            f.0 += units as f32;
        }
        // Значение не выходит за наибольшее (см. `repair`).
        Service::Repair => {
            let Some(e) = world.get_mut(obj) else { return };
            let Some((cur, max)) = e.health else { return };
            e.health = Some(((cur + units as f32).min(max), max));
        }
        Service::Recharge => {
            let Some((c, ic, p, ip)) = gun_ammo(game, world, obj) else { return };
            let into_charge = units.min(c - ic);
            let into_pool = units - into_charge;
            let (ip, ic) = (ip + into_pool, ic + into_charge);
            world.props.entry(obj).or_default().shells = if ip == p && ic == c { None } else { Some((ip as u32, ic as u32)) };
        }
    }
    world.parts_changed.insert(vehicle);
    world.spend(who, price as i64);
}

/// Цвет цены службы (`GarageWnd::GetValueColor` → `EnumColor2Color`): нечего — обычный (0), можно
/// меньше половины — красный, меньше всего — жёлтый, всё — зелёный.
pub fn value_color(possible: i32, needed: i32) -> u32 {
    if needed == 0 {
        return 0;
    }
    let percent = (possible as f32 / needed as f32 * 100.0) as i32;
    if percent < 50 {
        0xFFFF_0000
    } else if percent < 100 {
        0xFFFF_FF00
    } else {
        0xFF00_FF00
    }
}

/// Характеристики машины для окна характеристик (`VehicleCharacteristicsWnd::UpdateCharacteristics`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub max_health: i32,
    pub max_fuel: i32,
    pub piercing: i32,
    pub blast: i32,
    pub energy: i32,
    pub max_durability: i32,
    pub basket_capacity: i32,
    /// км/ч.
    pub max_speed: i32,
    pub torque: i32,
    pub weight: i32,
    pub control: i32,
}

/// Коэффициенты прочности части против видов урона (`DurCoeffsForDamageTypes`).
pub fn dur_coeffs(game: &Game, proto: &str) -> [f32; 4] {
    let mut out = [0.0; 4];
    if let Some(text) = game.prototype_attr(proto, "DurCoeffsForDamageTypes") {
        for (c, t) in out.iter_mut().zip(text.split(|ch: char| "(), ;\t".contains(ch)).filter(|t| !t.is_empty())) {
            *c = t.parse().unwrap_or(0.0);
        }
    }
    out
}

/// Характеристики машины по реестру: здоровье (`MaxHealth` шасси), бак, стойкость и прочность кабины
/// с кузовом (`GetFullDurabilityCoeffForDamageType`, `GetMaxFullDurability`), вместимость кузова,
/// скорость, мощность и управление кабины, масса (части, груз, колёса — `Vehicle::GetMass`).
pub fn vehicle_stats(game: &Game, world: &World, vehicle: i32) -> Stats {
    vehicle_stats_with(game, world, vehicle, &world.parts_of(vehicle))
}

/// База для сравнения (`GetBasePropertyValFromVehicle`): характеристики без изменений гаджетов.
pub fn vehicle_base_stats(game: &Game, world: &World, vehicle: i32) -> Stats {
    stats_of(game, world, vehicle, &world.parts_of(vehicle), true)
}

/// То же с другими частями в гнёздах (примерка кабины или кузова — `VEHICLE_HACKED`).
pub fn vehicle_stats_with(game: &Game, world: &World, vehicle: i32, parts: &std::collections::BTreeMap<String, i32>) -> Stats {
    stats_of(game, world, vehicle, parts, false)
}

/// Характеристики; `base` — без правок гаджетов (`GetBasePropertyValFromVehicle`).
fn stats_of(game: &Game, world: &World, vehicle: i32, parts: &std::collections::BTreeMap<String, i32>, base: bool) -> Stats {
    use crate::affix::{CONTROL, MAX_DURABILITY, MAX_FUEL, MAX_SPEED, MAX_TORQUE};
    let Some(v) = world.get(vehicle) else { return Stats::default() };
    let val = |o: i32, id: u8| if base { crate::gadgets::base_value(world, vehicle, o, id) } else { crate::affix::get(world, o, id) };
    let cabin = parts.get("CABIN").copied();
    let basket = parts.get("BASKET").copied();
    let mut s = Stats {
        max_health: v.health.map_or(0.0, |h| h.1) as i32,
        max_fuel: world.fuel.get(&vehicle).map_or_else(|| world.part_in(vehicle, "CHASSIS").and_then(|c| world.get(c)).and_then(|e| game.prototype_f32(&e.prototype, "MaxFuel")).unwrap_or(0.0), |f| f.1) as i32,
        ..Default::default()
    };
    let mut coeffs = [0.0f32; 4];
    let mut durability = 0.0;
    for o in [cabin, basket].into_iter().flatten() {
        let Some(e) = world.get(o) else { continue };
        for (c, d) in coeffs.iter_mut().zip(dur_coeffs(game, &e.prototype)) {
            *c += d;
        }
        durability += val(o, MAX_DURABILITY);
    }
    (s.piercing, s.blast, s.energy) = (coeffs[0] as i32, coeffs[1] as i32, coeffs[2] as i32);
    s.max_durability = durability as i32;
    s.basket_capacity = basket.and_then(|b| world.get(b)).map_or(0, |e| world.items.basket_capacity(&e.prototype));
    if let Some(c) = cabin {
        s.max_speed = (val(c, MAX_SPEED) * 3.6) as i32;
        s.torque = val(c, MAX_TORQUE) as i32;
        s.control = (val(c, CONTROL) as i32).clamp(0, 100);
    }
    // Объём бака — свойство шасси (гаджеты его меняют).
    if let Some(ch) = parts.get("CHASSIS").copied() {
        s.max_health = val(ch, crate::affix::MAX_HEALTH) as i32;
        s.max_fuel = val(ch, MAX_FUEL) as i32;
    }
    let parts: f32 = parts.values().filter_map(|&o| world.get(o)).map(|e| game.prototype_f32(&e.prototype, "Mass").unwrap_or(0.0)).sum();
    let wheels: f32 = game
        .prototype_chain(&v.prototype)
        .iter()
        .find_map(|p| p.child("Wheels"))
        .map_or(0.0, |w| w.children_named("Wheel").filter_map(|w| w.attr("Prototype")).map(|p| game.prototype_f32(p, "Mass").unwrap_or(0.0)).sum());
    s.weight = (parts + world.repo_mass(vehicle) + wheels) as i32;
    s
}

/// Встанет ли часть машине (`help::IsVehiclePartCompatibleWithVehicle`): у машины есть гнездо, которое
/// можно занять сейчас и чей тип ресурса — предок типа части.
pub fn part_fits_vehicle(game: &Game, world: &World, obj: i32, vehicle: i32) -> bool {
    let (Some(v), Some(e)) = (world.get(vehicle), world.get(obj)) else { return false };
    let Some(res) = world.items.resource_of(&e.prototype) else { return false };
    let slots = generator::slots(game, &v.prototype);
    let protos = part_protos(world, vehicle);
    slots.iter().any(|s| generator::can_attach(game, &slots, &protos, &s.id) && world.items.resources.kind_of(res, &s.resource))
}

/// Кабины или кузова на прилавке мастерской, которые встанут машине, в порядке склада
/// (`help::GetCompatibleVehiclePartsFromWorkshop`).
pub fn compatible_parts(game: &Game, world: &World, building: i32, vehicle: i32, resource: &str) -> Vec<i32> {
    let Some(repo) = world.counter(building, crate::world::Counter::CabinsAndBaskets).and_then(|c| world.repos.get(&c)) else { return Vec::new() };
    repo.items
        .iter()
        .map(|it| it.obj)
        .filter(|&o| world.get(o).and_then(|e| world.items.resource_of(&e.prototype)).is_some_and(|r| world.items.resources.kind_of(r, resource)))
        .filter(|&o| part_fits_vehicle(game, world, o, vehicle))
        .collect()
}

/// Новая машина прототипа (`help::CreateVehicleFromPrototype`, `Vehicle::LoadFromXML`): части из
/// `<Parts>` прототипа с наследованием, поверх — `over` (гнездо, прототип); ставятся по дереву
/// гнёзд, от корня. Здоровье и бак — полные (по шасси, с его свойствами).
pub fn create_vehicle(game: &Game, world: &mut World, proto: &str, over: &[(String, String)]) -> i32 {
    let v = world.create(proto);
    let mut parts: Vec<(String, String)> = generator::default_parts(game, proto).into_iter().collect();
    for (slot, p) in over {
        match parts.iter_mut().find(|(s, _)| s.eq_ignore_ascii_case(slot)) {
            Some(x) => x.1 = p.clone(),
            None => parts.push((slot.clone(), p.clone())),
        }
    }
    let tree = generator::slots(game, proto);
    parts.sort_by_key(|(s, _)| (tree.iter().position(|t| t.id.eq_ignore_ascii_case(s)).unwrap_or(usize::MAX), s.clone()));
    for (slot, p) in parts {
        if world.classes.contains_key(&p.to_ascii_lowercase()) {
            // Машина из сейва: часть встаёт на свой номер.
            if let Some(&id) = world.part_ids.get(&slot.to_ascii_uppercase()) {
                world.want(id);
            }
            let o = world.create(&p);
            world.set_part(v, &slot, Some(o));
        }
    }
    world.parts_changed.remove(&v);
    if let Some(c) = world.part_in(v, "CHASSIS") {
        let (health, fuel) = (crate::affix::get(world, c, crate::affix::MAX_HEALTH), crate::affix::get(world, c, crate::affix::MAX_FUEL));
        if let Some(e) = world.get_mut(v) {
            e.health = Some((health, health));
        }
        world.fuel.insert(v, (fuel, fuel));
    }
    v
}

/// Машина — мастерской (`help::RepairVehicle`): полное здоровье, все части починены.
fn repair_vehicle(world: &mut World, vehicle: i32) {
    if let Some(e) = world.get_mut(vehicle) {
        if let Some((_, max)) = e.health {
            e.health = Some((max, max));
        }
    }
    for (_, o) in world.parts_of(vehicle) {
        shop::repair(world, o);
    }
}

/// Машины на прилавке мастерской (`WorkshopVehicleWnd::MakeVehiclesList`), в порядке склада.
pub fn workshop_vehicles(world: &World, building: i32) -> Vec<i32> {
    world.counter(building, crate::world::Counter::Vehicles).and_then(|c| world.repos.get(&c)).map_or(Vec::new(), |r| r.items.iter().map(|it| it.obj).filter(|&o| world.get(o).is_some_and(|e| e.alive)).collect())
}

/// Что продаётся в мастерской (`ZnayuKakProdatWnd::TradeType`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TradeKind {
    Vehicle,
    Cabin,
    Basket,
}

impl TradeKind {
    /// Гнездо продаваемой части; у машины целиком — шасси.
    pub fn slot(self) -> &'static str {
        match self {
            TradeKind::Vehicle => "CHASSIS",
            TradeKind::Cabin => "CABIN",
            TradeKind::Basket => "BASKET",
        }
    }
}

/// Где предмет стоял в начале сделки (`ItemSaveInfo`): главная часть, часть под кабиной или
/// кузовом (гнездо), предмет склада (клетка).
#[derive(Clone, Debug, PartialEq)]
enum Spot {
    Main,
    Cabin(String),
    Basket(String),
    Repo((i32, i32)),
    /// Гаджет в гнезде кабины (`SetupAsGadget`, номер гнезда `SlotNum`).
    Gadget(i32),
}

/// Сделка мастерской (`ZnayuKakProdatWnd`): слева машина игрока, справа «машина мастерской» — за
/// кабину или кузов это копия прототипа машины игрока с одним шасси и купленной частью
/// (`CreateHackedWorkshopVehicle`, `RemoveAllPartsFromVehicle`), за машину целиком — сама машина с
/// прилавка (`m_workshopVehicleId` из события `OnStartTrade`). Игрок переносит предметы между ними;
/// цена — то, что мастерская продаёт из оставшегося на её машине на своих местах, минус то, что она
/// покупает из оставшегося на машине игрока на своих местах (`CalcItemsCostByBelong`).
pub struct Trade {
    pub kind: TradeKind,
    pub building: i32,
    /// Магазин того же города (`Town::GetShop`): ему уходят проданные орудия, гаджеты и товары
    /// (`GetWorkshopByObject`); нет — они пропадают. Ставит окно после `start_trade`.
    pub shop: Option<i32>,
    /// Прилавок (кабин и кузовов или машин) и клетка, на которой лежала покупка.
    pub counter: i32,
    pub obj: i32,
    origin: (i32, i32),
    pub player: i32,
    pub hacked: i32,
    original_player: BTreeMap<i32, Spot>,
    original_workshop: BTreeMap<i32, Spot>,
    /// Текущие значения машин в начале сделки (`m_playerCurValues`, `m_workshopCurValues`): отмена их возвращает.
    player_values: CurValues,
    workshop_values: CurValues,
}

/// `ZnayuKakProdatWnd::CurValues`: здоровье и топливо машины, прочность частей и патроны орудий по гнёздам. Снятие и
/// возврат гаджетов и частей при отмене двигают наибольшие (бак-гаджет — наибольшее топливо), а текущие урезаются до
/// них; оригинал после возврата предметов ставит их как были (`RestoreCurValues`, №329).
#[derive(Clone, Debug, Default)]
struct CurValues {
    hp: Option<f32>,
    fuel: Option<f32>,
    durability: BTreeMap<String, f32>,
    shells: BTreeMap<String, Option<(u32, u32)>>,
}

/// `SaveCurValues`.
fn save_values(world: &World, vehicle: i32) -> CurValues {
    let mut v = CurValues { hp: world.get(vehicle).and_then(|e| e.health).map(|h| h.0), fuel: world.fuel.get(&vehicle).map(|f| f.0), ..Default::default() };
    for (slot, part) in world.parts_of(vehicle) {
        let Some(e) = world.get(part) else { continue };
        if let Some((cur, _)) = e.health {
            v.durability.insert(slot.clone(), cur);
        }
        if crate::affix::GUN_CLASSES.contains(&e.class.as_str()) || e.class == "CompoundGun" {
            v.shells.insert(slot, world.props.get(&part).and_then(|p| p.shells));
        }
    }
    v
}

/// `RestoreCurValues`: `Numeric::set` — в пределах нынешних наибольших.
fn restore_values(world: &mut World, vehicle: i32, v: &CurValues) {
    if let (Some(hp), Some(e)) = (v.hp, world.get_mut(vehicle)) {
        if let Some((cur, max)) = e.health.as_mut() {
            *cur = crate::cpp::clamp(hp, 0.0, *max);
        }
    }
    if let (Some(fuel), Some(f)) = (v.fuel, world.fuel.get_mut(&vehicle)) {
        f.0 = crate::cpp::clamp(fuel, 0.0, f.1);
    }
    for (slot, part) in world.parts_of(vehicle) {
        if let (Some(&d), Some((cur, max))) = (v.durability.get(&slot), world.get_mut(part).and_then(|e| e.health.as_mut())) {
            *cur = crate::cpp::clamp(d, 0.0, *max);
        }
        if let Some(&shells) = v.shells.get(&slot) {
            world.props.entry(part).or_default().shells = shells;
        }
    }
}

/// Гнездо-родитель гнезда (`GetPartDescriptionByName(…)->GetParent()`).
fn parent_slot(game: &Game, world: &World, vehicle: i32, slot: &str) -> Option<String> {
    let proto = world.get(vehicle)?.prototype.clone();
    let tree = generator::slots(game, &proto);
    let s = tree.iter().find(|s| s.id.eq_ignore_ascii_case(slot))?;
    Some(tree[s.parent?].id.clone())
}

/// Части под гнездом `parent` (`GetChildVehiclePartNamesByParentPart`).
fn child_parts(game: &Game, world: &World, vehicle: i32, parent: &str) -> Vec<(String, i32)> {
    world.parts_of(vehicle).into_iter().filter(|(s, _)| parent_slot(game, world, vehicle, s).is_some_and(|p| p.eq_ignore_ascii_case(parent))).collect()
}

/// Состояние сделки одной стороны (`SaveVehicleItemsState`, `SaveCabinItemsState`,
/// `SaveBasketItemsState`): у игрока — всё, у мастерской — только сторона сделки.
fn save_state(game: &Game, world: &World, vehicle: i32, whole: bool, kind: TradeKind) -> BTreeMap<i32, Spot> {
    let mut out = BTreeMap::new();
    if whole {
        if let Some(c) = world.part_in(vehicle, "CHASSIS") {
            out.insert(c, Spot::Main);
        }
    }
    let cabin = whole || kind == TradeKind::Cabin;
    let basket = whole || kind == TradeKind::Basket;
    if let (true, Some(c)) = (cabin, world.part_in(vehicle, "CABIN")) {
        out.insert(c, Spot::Main);
        for (s, o) in child_parts(game, world, vehicle, "CABIN") {
            out.insert(o, Spot::Cabin(s));
        }
        // `SaveGadgetsState`.
        for (slot, g) in crate::gadgets::of(world, vehicle) {
            out.insert(g, Spot::Gadget(slot));
        }
    }
    if let (true, Some(b)) = (basket, world.part_in(vehicle, "BASKET")) {
        out.insert(b, Spot::Main);
        for (s, o) in child_parts(game, world, vehicle, "BASKET") {
            out.insert(o, Spot::Basket(s));
        }
        for it in world.repos.get(&vehicle).map_or(Vec::new(), |r| r.items.clone()) {
            out.insert(it.obj, Spot::Repo(it.origin));
        }
    }
    out
}

/// Начать сделку с прилавка мастерской (`MotherPanel::OnStartTrade`): за кабину или кузов
/// (`CBList::OnBuyCB`) или за машину (`WorkshopVehicleWnd::LaunchNewVehicleInventoryWnd`).
pub fn start_trade(game: &Game, world: &mut World, building: i32, obj: i32, player: i32) -> Option<Trade> {
    let class = world.get(obj)?.class.clone();
    let kind = match class.as_str() {
        "Vehicle" => TradeKind::Vehicle,
        "Cabin" => TradeKind::Cabin,
        "Basket" => TradeKind::Basket,
        _ => return None,
    };
    let counter = world.counter(building, if kind == TradeKind::Vehicle { crate::world::Counter::Vehicles } else { crate::world::Counter::CabinsAndBaskets })?;
    let origin = world.repos.get(&counter)?.items.iter().find(|it| it.obj == obj)?.origin;
    if kind == TradeKind::Vehicle {
        // `SaveTradeState`: обе машины целиком.
        let original_player = save_state(game, world, player, true, kind);
        let original_workshop = save_state(game, world, obj, true, kind);
        let (player_values, workshop_values) = (save_values(world, player), save_values(world, obj));
        return Some(Trade { kind, building, shop: None, counter, obj, origin, player, hacked: obj, original_player, original_workshop, player_values, workshop_values });
    }
    // «Машина мастерской»: прототип машины игрока, одно шасси (как у игрока) и купленная часть.
    let proto = world.get(player)?.prototype.clone();
    let hacked = world.create(&proto);
    world.set_basket(hacked, None);
    if let Some(chassis) = world.part_in(player, "CHASSIS").and_then(|c| world.get(c)).map(|e| e.prototype.clone()) {
        let c = world.create(&chassis);
        world.set_part(hacked, "CHASSIS", Some(c));
    }
    let original_player = save_state(game, world, player, true, kind);
    world.set_part(hacked, kind.slot(), Some(obj));
    world.parts_changed.remove(&hacked);
    let original_workshop = save_state(game, world, hacked, false, kind);
    let (player_values, workshop_values) = (save_values(world, player), save_values(world, hacked));
    Some(Trade { kind, building, shop: None, counter, obj, origin, player, hacked, original_player, original_workshop, player_values, workshop_values })
}

/// Подходит ли предмет сделке (`IsItemRelevantForCurTradeState`): при сделке за кабину — кабина и
/// её части, за кузов — кузов, его части и склад, за машину — всё это и шасси.
fn relevant(world: &World, kind: TradeKind, obj: i32, spot: &Spot) -> bool {
    match spot {
        Spot::Cabin(_) | Spot::Gadget(_) => kind != TradeKind::Basket,
        Spot::Basket(_) | Spot::Repo(_) => kind != TradeKind::Cabin,
        Spot::Main => match world.get(obj).map(|e| e.class.as_str()) {
            Some("Chassis") => kind == TradeKind::Vehicle,
            Some("Cabin") => kind != TradeKind::Basket,
            Some("Basket") => kind != TradeKind::Cabin,
            _ => false,
        },
    }
}

/// Стоимость сделки по сторонам (`CalcItemsCostByBelong`): что мастерская купит у игрока
/// (`GetSellPriceByObjId`) и почём продаст своё (`GetBuyPriceByObjId`) — из того, что стоит там же,
/// где было в начале; −1 — цену не узнать.
pub fn trade_costs(game: &Game, world: &World, t: &Trade) -> (i32, i32) {
    let side = |vehicle: i32, whole: bool, original: &BTreeMap<i32, Spot>, player: bool| -> i32 {
        let mut cost = 0;
        for (obj, spot) in save_state(game, world, vehicle, whole, t.kind) {
            if !original.contains_key(&obj) || !relevant(world, t.kind, obj, &spot) {
                continue;
            }
            let price = if player { shop::object_buy_price(game, world, t.building, obj) } else { shop::object_sell_price(game, world, t.building, obj) };
            if price < 0 {
                return -1;
            }
            cost += price;
        }
        cost
    };
    (side(t.player, true, &t.original_player, true), side(t.hacked, t.kind == TradeKind::Vehicle, &t.original_workshop, false))
}

/// Итог сделки для игрока (`GetCurTradeCost`): сколько он платит (меньше нуля — получает).
pub fn trade_cost(game: &Game, world: &World, t: &Trade) -> Option<i32> {
    match trade_costs(game, world, t) {
        (-1, _) | (_, -1) => None,
        (sell, buy) => Some(buy - sell),
    }
}

/// Осталось ли что-то на продаваемом у игрока (`CabinHasItems`, `BasketHasItems`, у машины —
/// `VehicleHasItems`: то или другое) — об этом спрашивают перед покупкой.
pub fn trade_left_items(game: &Game, world: &World, t: &Trade) -> bool {
    let cabin = || !child_parts(game, world, t.player, "CABIN").is_empty() || !crate::gadgets::of(world, t.player).is_empty();
    let basket = || world.part_in(t.player, "BASKET").is_some() && (!child_parts(game, world, t.player, "BASKET").is_empty() || world.repos.get(&t.player).is_some_and(|r| !r.items.is_empty()));
    match t.kind {
        TradeKind::Cabin => cabin(),
        TradeKind::Basket => basket(),
        TradeKind::Vehicle => cabin() || basket(),
    }
}

/// Части под гнездом `parent` — в те же гнёзда другой машины, если они там свободны и держатся;
/// не вставшее (кроме сделки за кабину) — на её склад (`TransferVehicleParts`).
fn transfer_parts(game: &Game, world: &mut World, kind: TradeKind, src: i32, dst: i32, parent: &str) {
    for (slot, obj) in child_parts(game, world, src, parent) {
        if attachable(game, world, dst, &slot) && world.part_in(dst, &slot).is_none() {
            world.set_part(src, &slot, None);
            world.set_part(dst, &slot, Some(obj));
        } else if kind != TradeKind::Cabin && world.repos.contains_key(&dst) {
            world.set_part(src, &slot, None);
            if !world.repo_add_object(dst, obj) {
                world.set_part(src, &slot, Some(obj));
            }
        }
    }
}

/// Гаджеты — в первые подходящие свободные гнёзда другой машины; не вставший — на её склад только в сделке за
/// машину целиком (`TransferGadgets`).
fn transfer_gadgets(world: &mut World, kind: TradeKind, src: i32, dst: i32) {
    for (slot, g) in crate::gadgets::of(world, src) {
        // Не перенёсся и вернулся — бензин как был (№329).
        let fuel: Vec<(i32, f32)> = world.fuel.get(&src).map(|f| (src, f.0)).into_iter().collect();
        if let Some(to) = crate::gadgets::valid_slot(world, dst, g, None) {
            crate::gadgets::remove(world, src, slot);
            if !crate::gadgets::add(world, dst, g, to) {
                crate::gadgets::add(world, src, g, slot);
                restore_fuel(world, &fuel);
            }
        } else if kind == TradeKind::Vehicle && world.repos.contains_key(&dst) {
            crate::gadgets::remove(world, src, slot);
            if !world.repo_add_object(dst, g) {
                crate::gadgets::add(world, src, g, slot);
                restore_fuel(world, &fuel);
            }
        }
    }
}

/// Склад — на склад другой машины, что влезет (`TransferToRepository`).
fn transfer_repository(world: &mut World, src: i32, dst: i32) {
    let items = world.repos.get(&src).map_or(Vec::new(), |r| r.items.clone());
    for it in items {
        let fits = world.repos.get(&dst).is_some_and(|r| r.can_place(it.size, 1));
        if fits {
            world.repo_take(src, it.obj);
            world.repo_add_object(dst, it.obj);
        }
    }
}

/// «Перенести всё» (`TransferCabinItems`, `TransferBasketItems`, `TransferVehicleItems`): части под
/// стороной сделки — на другую машину, у кузова ещё и склад; у машины целиком — части кабины, а если
/// кузов есть у обеих — и кузова со складом.
pub fn transfer_all(game: &Game, world: &mut World, t: &Trade, to_workshop: bool) {
    let (src, dst) = if to_workshop { (t.player, t.hacked) } else { (t.hacked, t.player) };
    match t.kind {
        TradeKind::Cabin => {
            transfer_parts(game, world, t.kind, src, dst, "CABIN");
            transfer_gadgets(world, t.kind, src, dst);
        }
        TradeKind::Basket => {
            transfer_parts(game, world, t.kind, src, dst, "BASKET");
            transfer_repository(world, src, dst);
        }
        TradeKind::Vehicle => {
            transfer_parts(game, world, t.kind, src, dst, "CABIN");
            transfer_gadgets(world, t.kind, src, dst);
            if world.part_in(src, "BASKET").is_some() && world.part_in(dst, "BASKET").is_some() {
                transfer_parts(game, world, t.kind, src, dst, "BASKET");
                transfer_repository(world, src, dst);
            }
        }
    }
}

/// Предмет — городу (`ZnayuKakProdatWnd::AddItemToWorkshop`). Здание — по классу (`Town::GetWorkshopByObject`):
/// товары, гаджеты и орудия — магазину, кабины, кузова и машины — мастерской; товар ложится на склад
/// (`BuyArticle`) и пропадает, прочее — на прилавок по типу ресурса (`GetRepositoryTypeByResourceId`), починенным
/// (`RepairThing`). Здания или прилавка нет — пропадает (у оригинала без здания объект остаётся ничьим — то же).
fn add_to_workshop(game: &Game, world: &mut World, rand: &mut Rand, t: &Trade, obj: i32) {
    let class = world.get(obj).map(|e| e.class.clone()).unwrap_or_default();
    let building = match class.as_str() {
        "Ware" | "Gadget" | "CompoundGun" => t.shop,
        c if crate::affix::GUN_CLASSES.contains(&c) => t.shop,
        "Cabin" | "Basket" | "Vehicle" | "Chassis" => Some(t.building),
        _ => None,
    };
    if let Some(h) = world.get(obj).and_then(|e| e.holder) {
        world.repo_take(h, obj);
    }
    let Some(building) = building else {
        world.remove(obj);
        return;
    };
    if shop::is_goods(world, obj) {
        shop::buy_article(game, world, rand, building, obj);
        world.remove(obj);
        return;
    }
    let kind = |k: &str| world.get(obj).and_then(|e| world.items.resource_of(&e.prototype)).is_some_and(|r| world.items.resources.kind_of(r, k));
    let counter = if kind("gun") || kind("gadget") {
        world.counter(building, crate::world::Counter::GunsAndGadgets)
    } else if kind("vehicle_part") {
        world.counter(building, crate::world::Counter::CabinsAndBaskets)
    } else if kind("vehicle") {
        world.counter(building, crate::world::Counter::Vehicles)
    } else {
        None
    };
    match counter {
        Some(c) if world.repo_add_object(c, obj) => {
            if class == "Vehicle" {
                repair_vehicle(world, obj);
            } else {
                shop::repair(world, obj);
            }
        }
        _ => world.remove(obj),
    }
}

/// Отдать мастерской склад машины игрока (`SellRepository`): то, что было в нём в начале сделки, —
/// на прилавки, прочее пропадает со склада (`Clear`).
fn sell_repository(game: &Game, world: &mut World, rand: &mut Rand, t: &Trade) {
    for it in world.repos.get(&t.player).map_or(Vec::new(), |r| r.items.clone()) {
        world.repo_take(t.player, it.obj);
        if t.original_player.contains_key(&it.obj) {
            add_to_workshop(game, world, rand, t, it.obj);
        } else {
            world.remove(it.obj);
        }
    }
}

/// Купить машину (`BuyVehicle`): склад прежней машины — мастерской, машина с прилавка — игроку на
/// место прежней (`ChangeVehicleByExisting`), прежняя со всем, что на ней осталось, — на прилавок
/// машин, починенной.
fn buy_vehicle(game: &Game, world: &mut World, rand: &mut Rand, who: i32, t: &Trade) {
    if world.part_in(t.player, "BASKET").is_some() {
        sell_repository(game, world, rand, t);
    }
    world.repo_take(t.counter, t.hacked);
    world.change_player_vehicle_of(who, t.hacked);
    add_to_workshop(game, world, rand, t, t.player);
}

/// Купить (`ZnayuKakProdatWnd::Buy` → `ReplaceParentPart`): денег мало — «NotEnoughGold». Части
/// игрока под стороной сделки и сама его часть уходят мастерской (у кузова — и склад, кроме
/// перенесённого на новый кузов), части с машины мастерской встают игроку на те же гнёзда.
pub fn trade_buy(game: &Game, world: &mut World, rand: &mut Rand, who: i32, t: &Trade) -> Result<(), Refusal> {
    let Some(cost) = trade_cost(game, world, t) else { return Err("") };
    let money = world.money_of(who);
    if cost as i64 > money {
        return Err("NotEnoughGold");
    }
    // Бензин машины, с которой игрок уходит, — как в начале сделки, если влезает в итоговый бак: гаджеты в сделке
    // ездили между машинами, и бак-гаджет урезал его по пути (№329, отступление — `keeping_fuel`).
    let (kept, start) = if t.kind == TradeKind::Vehicle { (t.hacked, &t.workshop_values) } else { (t.player, &t.player_values) };
    let fuel: Vec<(i32, f32)> = start.fuel.map(|f| (kept, f)).into_iter().collect();
    if t.kind == TradeKind::Vehicle {
        buy_vehicle(game, world, rand, who, t);
        world.spend(who, cost as i64);
        restore_fuel(world, &fuel);
        return Ok(());
    }
    let slot = t.kind.slot();
    let (Some(new_part), Some(old_part)) = (world.part_in(t.hacked, slot), world.part_in(t.player, slot)) else { return Err("") };
    let new_guns = child_parts(game, world, t.hacked, slot);
    for (s, _) in &new_guns {
        world.set_part(t.hacked, s, None);
    }
    for (s, o) in child_parts(game, world, t.player, slot) {
        world.set_part(t.player, &s, None);
        add_to_workshop(game, world, rand, t, o);
    }
    // Кабина: гаджеты новой — с «машины мастерской», прежние гаджеты игрока — мастерской.
    let mut new_gadgets = Vec::new();
    if t.kind == TradeKind::Cabin {
        for (s, _) in crate::gadgets::of(world, t.hacked) {
            new_gadgets.extend(crate::gadgets::remove(world, t.hacked, s).map(|g| (s, g)));
        }
        for (s, _) in crate::gadgets::of(world, t.player) {
            if let Some(g) = crate::gadgets::remove(world, t.player, s) {
                add_to_workshop(game, world, rand, t, g);
            }
        }
    }
    let mut moved = Vec::new();
    if t.kind == TradeKind::Basket {
        // №352, решение пользователя 23.11.2026: прицеп уходит со старым кузовом.
        // Мод nekto при выезде сам цепляет прицеп, если он положен новому кузову.
        world.detach_trailer(t.player);
        sell_repository(game, world, rand, t);
        for it in world.repos.get(&t.hacked).map_or(Vec::new(), |r| r.items.clone()) {
            world.repo_take(t.hacked, it.obj);
            moved.push(it);
        }
    }
    world.set_part(t.hacked, slot, None);
    world.set_part(t.player, slot, Some(new_part));
    for (s, o) in new_guns {
        world.set_part(t.player, &s, Some(o));
    }
    for (s, g) in new_gadgets {
        crate::gadgets::add(world, t.player, g, s);
    }
    // Склад «машины мастерской» — на новый кузов игрока, на те же клетки, а нет — куда влезет.
    for it in moved {
        let placed = world.repos.get_mut(&t.player).is_some_and(|r| r.put_at(it));
        if placed {
            if let Some(e) = world.get_mut(it.obj) {
                e.holder = Some(t.player);
            }
        } else {
            world.repo_add_object(t.player, it.obj);
        }
    }
    validate_parts(game, world, t.player);
    add_to_workshop(game, world, rand, t, old_part);
    world.spend(who, cost as i64);
    world.remove(t.hacked);
    restore_fuel(world, &fuel);
    Ok(())
}

/// Отменить (`ZnayuKakProdatWnd::Cancel`): всё — на свои места начала сделки, часть — обратно на
/// прилавок, «машина мастерской» — прочь; машина с прилавка остаётся на нём.
pub fn trade_cancel(world: &mut World, t: &Trade) {
    for v in [t.player, t.hacked] {
        for (s, _) in world.parts_of(v) {
            if !is_main_part(&s) {
                world.set_part(v, &s, None);
            }
        }
        for (s, _) in crate::gadgets::of(world, v) {
            crate::gadgets::remove(world, v, s);
        }
        for it in world.repos.get(&v).map_or(Vec::new(), |r| r.items.clone()) {
            world.repo_take(v, it.obj);
        }
    }
    for (v, original) in [(t.player, &t.original_player), (t.hacked, &t.original_workshop)] {
        for (&obj, spot) in original {
            match spot {
                Spot::Cabin(s) | Spot::Basket(s) => {
                    world.set_part(v, s, Some(obj));
                }
                Spot::Gadget(s) => {
                    if let Some(h) = world.get(obj).and_then(|e| e.holder) {
                        world.repo_take(h, obj);
                    }
                    crate::gadgets::add(world, v, obj, *s);
                }
                Spot::Repo(at) => {
                    if let Some(item) = world.repo_item(obj) {
                        if world.repos.get_mut(&v).is_some_and(|r| r.put_at(crate::repository::Item { origin: *at, ..item })) {
                            if let Some(e) = world.get_mut(obj) {
                                e.holder = Some(v);
                            }
                        }
                    }
                }
                Spot::Main => {}
            }
        }
    }
    // `RestoreTradeState`: после предметов — текущие значения начала сделки (№329).
    restore_values(world, t.player, &t.player_values);
    restore_values(world, t.hacked, &t.workshop_values);
    if t.kind == TradeKind::Vehicle {
        return;
    }
    // Часть — на свою клетку прилавка.
    world.set_part(t.hacked, t.kind.slot(), None);
    if let Some(item) = world.repo_item(t.obj) {
        let placed = world.repos.get_mut(&t.counter).is_some_and(|r| r.put_at(crate::repository::Item { origin: t.origin, ..item }) || r.put(item, 0));
        if placed {
            if let Some(e) = world.get_mut(t.obj) {
                e.holder = Some(t.counter);
            }
        }
    }
    world.remove(t.hacked);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::Rand;

    /// Машина игрока `r1m1` с частями прототипа по гнёздам — как их заводит бой.
    /// Гаджет охлаждения орудий в гнезде кабины машины игрока: перезарядка пулемёта −20 % от прототипа, база без
    /// гаджета — прежняя; снятый — всё как было.
    #[test]
    fn gadget_on_cabin() {
        let (game, mut w, v) = world_with_parts();
        let (_, first, _) = crate::gadgets::slots(&w, v).into_iter().find(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON")).expect("гнездо гаджета орудий");
        let gun = w.parts_of(v).into_iter().find(|(s, _)| s.contains("GUN")).map(|(_, o)| o).expect("орудие");
        let before = crate::affix::get(&w, gun, crate::affix::RECHARGING_TIME);
        let g = w.create("cooling_system_guns");
        w.add_thing(v, g);
        install(&game, &mut w, v, &crate::gadgets::slot_name(first), g, false).expect("гаджет встал");
        assert_eq!(crate::gadgets::in_slot(&w, v, first), Some(g));
        let after = crate::affix::get(&w, gun, crate::affix::RECHARGING_TIME);
        assert!((after - before * 0.8).abs() < 1e-3, "{before} -> {after}");
        assert!((crate::gadgets::base_value(&w, v, gun, crate::affix::RECHARGING_TIME) - before).abs() < 1e-3);
        crate::gadgets::remove(&mut w, v, first);
        assert!((crate::affix::get(&w, gun, crate::affix::RECHARGING_TIME) - before).abs() < 1e-3);
    }

    /// №348: орудие, снятое с остова в ящик (`take_dead_part`, `_DropChests` → `SetPartByName(…, nullptr)`), теряет
    /// правки гаджетов погибшей машины, а оставшиеся на ней — без изменений.
    #[test]
    fn dead_part_loses_gadget_mods() {
        use crate::affix::RECHARGING_TIME;
        let (_game, mut w, v) = world_with_parts();
        let (slot, gun) = w.parts_of(v).into_iter().find(|(s, _)| s.contains("GUN")).expect("орудие");
        let before = crate::affix::get(&w, gun, RECHARGING_TIME);
        let g = w.create("cooling_system_guns");
        let gs = crate::gadgets::valid_slot(&w, v, g, None).expect("гнездо гаджета");
        assert!(crate::gadgets::add(&mut w, v, g, gs));
        assert!((crate::affix::get(&w, gun, RECHARGING_TIME) - before * 0.8).abs() < 1e-3);
        assert_eq!(w.take_dead_part(v, &slot), Some(gun));
        let now = crate::affix::get(&w, gun, RECHARGING_TIME);
        assert!((now - before).abs() < 1e-3, "орудие из ящика с перезарядкой {now} вместо {before}");
        // Гаджет снимается с машины — с ушедшего орудия второй раз не вычитается.
        crate::gadgets::remove(&mut w, v, gs);
        assert!((crate::affix::get(&w, gun, RECHARGING_TIME) - before).abs() < 1e-3);
    }

    /// Все перестановки `0..n`.
    fn permutations(n: usize) -> Vec<Vec<usize>> {
        if n == 0 {
            return vec![Vec::new()];
        }
        let mut out = Vec::new();
        for p in permutations(n - 1) {
            for i in 0..=p.len() {
                let mut q = p.clone();
                q.insert(i, n - 1);
                out.push(q);
            }
        }
        out
    }

    /// №239 (решение пользователя): гаджеты одного свойства — сложным процентом. −20% и −40% вместе — ×0,8·0,6 =
    /// ×0,48 (−52%, а не −60%), третий −20% — ×0,384. Каждый порядок установки и каждый порядок снятия: на любом шаге
    /// значение — исходное × произведение стоящих, база без гаджетов — исходная, после снятия всех — ровно исходное.
    /// Смена орудия в гнезде с гаджетами переносит правки тем же итогом.
    #[test]
    fn gadgets_stack_as_compound_percent() {
        use crate::affix::RECHARGING_TIME;
        let (game, mut w, v) = world_with_parts();
        let big = game.prototype_names().into_iter().find(|n| w.gadget_db.cabin_slots(n).iter().any(|(r, a, b)| r.eq_ignore_ascii_case("GADGET_WEAPON") && b - a >= 2)).expect("кабина с тремя гнёздами").to_string();
        let cab = w.create(&big);
        w.set_part(v, "CABIN", Some(cab));
        let (_, first, _) = crate::gadgets::slots(&w, v).into_iter().find(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON")).unwrap();
        let gun = w.parts_of(v).into_iter().find(|(s, _)| s.contains("GUN")).map(|(_, o)| o).expect("орудие");
        let before = crate::affix::get(&w, gun, RECHARGING_TIME);
        let check = |w: &World, gun: i32, factor: f32, what: &str| {
            let now = crate::affix::get(w, gun, RECHARGING_TIME);
            assert!((now - before * factor).abs() < 1e-3, "{what}: {now}, ждали {} (×{factor})", before * factor);
            assert!((crate::gadgets::base_value(w, v, gun, RECHARGING_TIME) - before).abs() < 1e-3, "{what}: база");
        };
        for set in [&["cooling_system_guns", "cooling_system_guns2"][..], &["cooling_system_guns", "cooling_system_guns2", "cooling_system_guns"][..]] {
            let gs: Vec<(i32, f32)> = set.iter().map(|p| (w.create(p), if p.ends_with('2') { 0.6 } else { 0.8 })).collect();
            for put in permutations(gs.len()) {
                for take in permutations(gs.len()) {
                    let mut on = Vec::new();
                    for &i in &put {
                        assert!(crate::gadgets::add(&mut w, v, gs[i].0, first + i as i32));
                        on.push(i);
                        check(&w, gun, on.iter().map(|&j| gs[j].1).product(), &format!("{set:?} ставим {put:?}, стоят {on:?}"));
                    }
                    if set.len() == 2 {
                        check(&w, gun, 0.48, "−20% и −40%");
                    }
                    for &i in &take {
                        crate::gadgets::remove(&mut w, v, first + i as i32);
                        on.retain(|&j| j != i);
                        check(&w, gun, on.iter().map(|&j| gs[j].1).product(), &format!("{set:?} ставили {put:?}, снимаем {take:?}, стоят {on:?}"));
                    }
                }
            }
        }
        // Другое орудие в то же гнездо при −20% и −40%: правки уходят со старого и ложатся на новое.
        let g20 = w.create("cooling_system_guns");
        let g40 = w.create("cooling_system_guns2");
        assert!(crate::gadgets::add(&mut w, v, g40, first));
        assert!(crate::gadgets::add(&mut w, v, g20, first + 1));
        let slot = w.get(gun).and_then(|e| e.slot.clone()).unwrap();
        let other = w.create(&w.get(gun).unwrap().prototype.clone());
        w.set_part(v, &slot, Some(other));
        check(&w, other, 0.48, "новое орудие");
        assert!((crate::affix::get(&w, gun, RECHARGING_TIME) - before).abs() < 1e-3, "снятое орудие не вернулось");
        crate::gadgets::remove(&mut w, v, first);
        check(&w, other, 0.8, "сняли −40%");
        crate::gadgets::remove(&mut w, v, first + 1);
        check(&w, other, 1.0, "сняли всё");
    }

    fn world_with_parts() -> (Game, World, i32) {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let v = world.player_vehicle().expect("машина игрока");
        let proto = world.get(v).unwrap().prototype.clone();
        let mut parts: Vec<(String, String)> = generator::default_parts(&game, &proto).into_iter().collect();
        parts.sort();
        for (slot, p) in parts {
            let obj = world.create(&p);
            world.set_part(v, &slot, Some(obj));
        }
        world.parts_changed.clear();
        (game, world, v)
    }

    #[test]
    fn construction_gadget_changes_live_health_and_removal_clamps_it() {
        let (game, mut w, v) = world_with_parts();
        let cabin = w.create("bugCab02");
        w.set_part(v, "CABIN", Some(cabin));
        let chassis = w.part_in(v, "CHASSIS").unwrap();
        let base = crate::affix::get(&w, chassis, crate::affix::MAX_HEALTH);
        w.get_mut(v).unwrap().health = Some((base, base));
        let g = w.create("additional_stability");
        let slot = crate::gadgets::valid_slot(&w, v, g, None).unwrap();
        assert!(crate::gadgets::add(&mut w, v, g, slot));
        assert_eq!(w.get(v).unwrap().health, Some((base + 50.0, base + 50.0)));
        assert_eq!(vehicle_stats(&game, &w, v).max_health, (base + 50.0) as i32);
        assert_eq!(vehicle_base_stats(&game, &w, v).max_health, base as i32);
        // Реальный урон живёт у машины, а не в старом значении Props шасси.
        w.get_mut(v).unwrap().health = Some((25.0, base + 50.0));
        crate::gadgets::remove(&mut w, v, slot);
        assert_eq!(w.get(v).unwrap().health, Some((0.0, base)));
        assert_eq!(crate::affix::get(&w, chassis, crate::affix::HEALTH), 0.0);
    }

    #[test]
    fn tank_gadget_leaves_fuel_on_add_and_clamps_on_remove() {
        let (_game, mut w, v) = world_with_parts();
        let cabin = w.create("bugCab02");
        w.set_part(v, "CABIN", Some(cabin));
        let chassis = w.part_in(v, "CHASSIS").unwrap();
        let base = crate::affix::get(&w, chassis, crate::affix::MAX_FUEL);
        w.fuel.insert(v, (base * 0.5, base));
        let g = w.create("additional_fuel_tank");
        let slot = crate::gadgets::valid_slot(&w, v, g, None).unwrap();
        assert!(crate::gadgets::add(&mut w, v, g, slot));
        assert_eq!(w.fuel[&v], (base * 0.5, base * 1.5));
        w.fuel.insert(v, (base * 1.5, base * 1.5));
        crate::gadgets::remove(&mut w, v, slot);
        assert_eq!(w.fuel[&v], (base, base));
    }

    #[test]
    fn vehicle_gadgets_compare_speed_torque_armor_and_construction_to_base() {
        let (game, mut w, v) = world_with_parts();
        let cabin = w.create("bugCab02");
        w.set_part(v, "CABIN", Some(cabin));
        let chassis = w.part_in(v, "CHASSIS").unwrap();
        let max = crate::affix::get(&w, chassis, crate::affix::MAX_HEALTH);
        w.get_mut(v).unwrap().health = Some((max, max));
        let original = vehicle_stats(&game, &w, v);
        for proto in ["add_speed_and_torque", "additional_durability", "additional_stability"] {
            let g = w.create(proto);
            let slot = crate::gadgets::valid_slot(&w, v, g, None).unwrap();
            assert!(crate::gadgets::add(&mut w, v, g, slot));
            let current = vehicle_stats(&game, &w, v);
            let base = vehicle_base_stats(&game, &w, v);
            assert_eq!((base.max_speed, base.torque, base.max_durability, base.max_health), (original.max_speed, original.torque, original.max_durability, original.max_health));
            match proto {
                "add_speed_and_torque" => { assert!(current.max_speed > base.max_speed); assert!(current.torque > base.torque); }
                "additional_durability" => assert!(current.max_durability > base.max_durability),
                _ => assert!(current.max_health > base.max_health),
            }
            crate::gadgets::remove(&mut w, v, slot);
            let after = vehicle_stats(&game, &w, v);
            assert_eq!((after.max_speed, after.torque, after.max_durability, after.max_health), (original.max_speed, original.torque, original.max_durability, original.max_health));
        }
    }

    #[test]
    fn gadget_fuzz_probe() {
        use crate::affix::RECHARGING_TIME;
        let (game, mut w, v) = world_with_parts();
        let big = game.prototype_names().into_iter().find(|n| w.gadget_db.cabin_slots(n).iter().any(|(r, a, b)| r.eq_ignore_ascii_case("GADGET_WEAPON") && b > a)).expect("кабина с двумя гнёздами").to_string();
        let cab = w.create(&big);
        w.set_part(v, "CABIN", Some(cab));
        let gun_slots: Vec<String> = vec!["CABIN_SMALL_GUN".into(), "TEST_GUN_2".into()];
        let (_, first, last) = crate::gadgets::slots(&w, v).into_iter().find(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON")).unwrap();
        let proto = w.parts_of(v).into_iter().find(|(s, _)| s.contains("GUN")).map(|(_, o)| w.get(o).unwrap().prototype.clone()).unwrap();
        let mut guns: Vec<i32> = w.parts_of(v).into_iter().filter(|(s, _)| s.contains("GUN")).map(|(_, o)| o).collect();
        for _ in 0..2 { let g = w.create(&proto); w.add_thing(v, g); guns.push(g); }
        let mut gadgets = Vec::new();
        for _ in 0..3 { let g = w.create("cooling_system_guns"); w.add_thing(v, g); gadgets.push(g); }
        let mut rand = Rand::new(7);
        let mut log = Vec::new();
        for step in 0..4000 {
            let r = rand.next() as usize;
            let op = r % 6;
            let gun = guns[(r / 7) % guns.len()];
            let gad = gadgets[(r / 11) % gadgets.len()];
            let gs = &gun_slots[(r / 13) % gun_slots.len()];
            let gslot = first + ((r / 17) as i32 % (last - first + 1));
            let desc = match op {
                0 => {
                    // Как `install` без проверки гнезда: снять, откуда было, прежнее гнезда — в кузов.
                    take_from_slot(&mut w, gun);
                    if let Some(h) = w.get(gun).and_then(|e| e.holder) { w.repo_take(h, gun); }
                    if let Some(o) = w.set_part(v, gs, Some(gun)) { w.add_thing(v, o); }
                    format!("орудие {gun} в {gs}")
                }
                1 => { if let Some(s) = w.get(gun).and_then(|e| e.slot.clone()) { w.set_part(v, &s, None); w.add_thing(v, gun); } format!("орудие {gun} в кузов") }
                2 => { let ok = install(&game, &mut w, v, &crate::gadgets::slot_name(gslot), gad, false).is_ok(); format!("гаджет {gad} в {gslot}: {ok}") }
                3 => { take_from_slot(&mut w, gad); if w.get(gad).unwrap().holder.is_none() { w.add_thing(v, gad); } format!("гаджет {gad} в кузов") }
                4 => { let s = w.get(gun).and_then(|e| e.slot.clone()); let ok = s.is_some_and(|s| uninstall_to(&mut w, v, &s, v, (0, 0))); format!("орудие {gun} uninstall_to: {ok}") }
                _ => { let ok = uninstall_to(&mut w, v, &crate::gadgets::slot_name(gslot), v, (0, 0)); format!("гаджет из {gslot} uninstall_to: {ok}") }
            };
            log.push(desc);
            let k = crate::gadgets::of(&w, v).len() as f32;
            for &g in &guns {
                let base = crate::affix::default(&w, &proto, RECHARGING_TIME).unwrap().0;
                let installed = w.get(g).unwrap().slot.is_some();
                // Сложный процент (№239): −20% k раз — ×0,8^k.
                let want = if installed { base * 0.8f32.powf(k) } else { base };
                let now = crate::affix::get(&w, g, RECHARGING_TIME);
                assert!((now - want).abs() < 1e-3, "шаг {step}: орудие {g} ({}) {now} вместо {want}\n{}", if installed { "в гнезде" } else { "снято" }, log[log.len().saturating_sub(12)..].join("\n"));
            }
        }
    }

    #[test]
    fn combined_cooling_gadget_changes_reload_and_restores_it() {
        let (_game, mut world, vehicle) = world_with_parts();
        let gun = world.parts_of(vehicle).into_iter().find(|(s, _)| s.contains("GUN")).unwrap().1;
        let before = crate::affix::get(&world, gun, crate::affix::RECHARGING_TIME);
        let gadget = world.create("cooling_system_guns_and_firing_rate_guns");
        let slot = crate::gadgets::valid_slot(&world, vehicle, gadget, None).unwrap();
        assert!(crate::gadgets::add(&mut world, vehicle, gadget, slot));
        let after = crate::affix::get(&world, gun, crate::affix::RECHARGING_TIME);
        assert!((after - before * 0.7).abs() < 0.001, "{before} -> {after}");
        assert!((crate::gadgets::base_value(&world, vehicle, gun, crate::affix::RECHARGING_TIME) - before).abs() < 0.001);
        crate::gadgets::remove(&mut world, vehicle, slot);
        assert!((crate::affix::get(&world, gun, crate::affix::RECHARGING_TIME) - before).abs() < 0.001);
    }

    #[test]
    fn cooling_gadget_changes_compound_reload() {
        let (_game, mut world, vehicle) = world_with_parts();
        let gun = world.create("hailSideGun");
        world.set_part(vehicle, "BASKET_SIDE_GUN_0", Some(gun));
        let first = world.items.compound_parts("hailSideGun")[0].1.clone();
        let base = crate::affix::default(&world, &first, crate::affix::RECHARGING_TIME).unwrap().0;
        let gadget = world.create("cooling_system_explosion");
        let slot = crate::gadgets::valid_slot(&world, vehicle, gadget, None).unwrap();
        assert!(crate::gadgets::add(&mut world, vehicle, gadget, slot));
        let after = crate::affix::get(&world, gun, crate::affix::RECHARGING_TIME);
        assert!((after - base * 0.8).abs() < 0.001, "{base} -> {after}");
        let mut saved = crate::formats::xml::Element::new("Part");
        crate::save::write_props(&world, gun, &mut saved);
        let restored = world.create("hailSideGun");
        world.load_props(&saved, restored);
        assert!((crate::affix::get(&world, restored, crate::affix::RECHARGING_TIME) - after).abs() < 0.001, "перезарядка сохраняется и загружается");
        assert!((crate::gadgets::base_value(&world, vehicle, gun, crate::affix::RECHARGING_TIME) - base).abs() < 0.001);
        crate::gadgets::remove(&mut world, vehicle, slot);
        assert!((crate::affix::get(&world, gun, crate::affix::RECHARGING_TIME) - base).abs() < 0.001);
    }

    /// Орудие из кузова встаёт в гнездо кабины, прежнее уходит в кузов; снятое ложится на клетку.
    #[test]
    fn gun_into_cabin_slot() {
        let (game, mut world, v) = world_with_parts();
        let cabin = cabin_gun_slots(&game, &world, v);
        println!("гнёзда кабины: {:?}", cabin.iter().map(|(s, first)| (s.id.clone(), *first)).collect::<Vec<_>>());
        let (slot, _) = cabin.first().expect("гнездо орудия кабины");
        let old = world.part_in(v, &slot.id).expect("орудие кабины");
        let gun = world.create("hornet01");
        assert!(world.repo_add_object(v, gun), "Шершень в кузов");
        assert!(fits_slot(&game, &world, v, &slot.id, gun));
        assert!(!fits_slot(&game, &world, v, "CABIN", gun), "кабину так не сменить");
        install(&game, &mut world, v, &slot.id, gun, false).expect("поставить");
        assert_eq!(world.part_in(v, &slot.id), Some(gun));
        assert_eq!(world.get(gun).unwrap().holder, None);
        assert_eq!(world.get(old).unwrap().holder, Some(v), "прежнее орудие — в кузове");
        assert!(world.parts_changed.contains(&v));
        let at = world.repos[&v].items.iter().find(|it| it.obj == old).unwrap().origin;
        world.repo_take(v, old);
        assert!(uninstall_to(&mut world, v, &slot.id, v, at), "снять на освободившееся место");
        assert_eq!(world.part_in(v, &slot.id), None);
        assert_eq!(world.get(gun).unwrap().holder, Some(v));
    }

    /// Ремонт в мастерской Южного: здоровье машины, потом части; денег хватает — всё.
    #[test]
    fn repair_in_south_workshop() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).expect("мастерская Южного");
        let cabin = world.part_in(v, "CABIN").unwrap();
        let (_, max) = world.get(cabin).unwrap().health.expect("прочность кабины");
        world.get_mut(cabin).unwrap().health = Some((max * 0.5, max));
        let full = world.get(v).unwrap().health.map_or(850.0, |h| h.1);
        world.get_mut(v).unwrap().health = Some((full - 100.0, full));
        let player = world.player.unwrap();
        world.get_mut(player).unwrap().money = 100_000;
        let units = units_to_repair(&world, v);
        let (can, price) = possible_repair(&game, &world, player, ws, v);
        println!("чинить {units}, можно {can} за {price}; единица здоровья {:.2}, кабина {}", health_unit_price(&game, &world, ws, v), part_repair_price(&game, &world, ws, cabin));
        assert_eq!(units, can);
        assert!(price > 0);
        max_repair(&game, &mut world, player, ws, v);
        assert_eq!(units_to_repair(&world, v), 0);
        assert_eq!(world.get(player).unwrap().money, 100_000 - price as i64);
    }

    /// Списки служб мастерской Южного (`RefuelList`, `RepairList`, `RechargeList`): строки, недостача, цена единицы,
    /// покупка выбранного; снаряды — сначала в обойму, остаток — в запас; дороже денег — ничего.
    #[test]
    fn service_lists_in_south_workshop() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).expect("мастерская Южного");
        let player = world.player.unwrap();
        world.get_mut(player).unwrap().money = 1000;
        // Заправка: одна строка — машина, единица — 1.
        assert_eq!(service_objs(&game, &world, v, Service::Refuel), vec![v]);
        world.fuel.insert(v, (100.0, 220.0));
        assert_eq!(service_max_units(&game, &world, Service::Refuel, v), 120);
        assert_eq!(service_unit_price(&game, &world, ws, v, Service::Refuel, v), 1.0);
        buy_service(&game, &mut world, player, ws, v, Service::Refuel, v, 50);
        assert_eq!(service_max_units(&game, &world, Service::Refuel, v), 70);
        assert_eq!(world.get(player).unwrap().money, 950);
        // Ремонт: машина, кабина, кузов, потом прочее — без шасси.
        let rows = service_objs(&game, &world, v, Service::Repair);
        assert_eq!(rows[..3], [v, world.part_in(v, "CABIN").unwrap(), world.part_in(v, "BASKET").unwrap()]);
        assert!(!rows.contains(&world.part_in(v, "CHASSIS").unwrap()));
        // Перезарядка: орудия с ограниченным запасом — у пулемёта «Шершень» запас не ограничен, на его место — ракеты.
        assert!(service_objs(&game, &world, v, Service::Recharge).is_empty());
        let rockets = world.create("hurricane01");
        world.set_part(v, "BIG_GUN_TEST", Some(rockets));
        let guns = service_objs(&game, &world, v, Service::Recharge);
        println!("ремонт {rows:?}, перезарядка {guns:?}");
        let gun = *guns.first().expect("орудие, которое можно перезарядить");
        let (c, _, p, _) = gun_ammo(&game, &world, gun).unwrap();
        world.props.entry(gun).or_default().shells = Some(((p - 10) as u32, (c - 3).max(0) as u32));
        let missing_charge = c.min(3);
        assert_eq!(service_max_units(&game, &world, Service::Recharge, gun), 10 + missing_charge);
        let each = service_unit_price(&game, &world, ws, v, Service::Recharge, gun);
        world.get_mut(player).unwrap().money = 100_000;
        buy_service(&game, &mut world, player, ws, v, Service::Recharge, gun, missing_charge + 2);
        let (_, ic, _, ip) = gun_ammo(&game, &world, gun).unwrap();
        assert_eq!((ic, ip), (c, p - 8));
        assert_eq!(world.get(player).unwrap().money, 100_000 - service_price(each, missing_charge + 2) as i64);
        // Дороже денег — ничего.
        world.get_mut(player).unwrap().money = 0;
        buy_service(&game, &mut world, player, ws, v, Service::Refuel, v, 10);
        assert_eq!(service_max_units(&game, &world, Service::Refuel, v), 70);
        assert_eq!(service_possible(70, 1.0, 0), 0);
    }

    /// №206: проданное в сделке уходит не в мастерскую, а в магазин города (`Town::GetWorkshopByObject`): орудие
    /// старой кабины — на прилавок орудий магазина, починенным; товар из кузова — единицей на склад (`BuyArticle`).
    #[test]
    fn sold_items_go_to_town_shop() {
        let (game, mut world, v) = world_with_parts();
        let mut rand = Rand::new(1);
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut rand);
        let south = towns.iter().find(|t| t.name == "TheTown").expect("Южный");
        let (ws, shop_b) = (south.workshop.expect("мастерская"), south.shop.expect("магазин"));
        let guns = world.counter(shop_b, crate::world::Counter::GunsAndGadgets).expect("прилавок орудий магазина");
        let player = world.player.unwrap();
        world.get_mut(player).unwrap().money = 1_000_000;
        // Кабина: орудие остаётся на старой — продаётся.
        let cabin = *compatible_parts(&game, &world, ws, v, "CABIN").first().expect("кабина");
        let (_, gun) = child_parts(&game, &world, v, "CABIN").into_iter().next().expect("орудие кабины");
        world.get_mut(gun).unwrap().health = world.get(gun).unwrap().health.map(|(_, m)| (1.0, m));
        let mut t = start_trade(&game, &mut world, ws, cabin, v).expect("сделка");
        t.shop = Some(shop_b);
        trade_buy(&game, &mut world, &mut rand, player, &t).expect("купить кабину");
        let e = world.get(gun).expect("орудие живо");
        assert!(e.alive, "орудие не пропало");
        assert_eq!(e.holder, Some(guns), "орудие — на прилавке магазина");
        assert_eq!(e.health.map(|h| h.0 == h.1), Some(true), "починено");
        // Кузов: товар из кузова — на склад магазина.
        let basket = *compatible_parts(&game, &world, ws, v, "BASKET").first().expect("кузов");
        let potato = world.create("potato");
        assert!(world.repo_add_object(v, potato));
        let had = world.shops[&shop_b].article(&game, "potato").map_or(0, |a| a.amount);
        let mut t = start_trade(&game, &mut world, ws, basket, v).expect("сделка кузова");
        t.shop = Some(shop_b);
        trade_buy(&game, &mut world, &mut rand, player, &t).expect("купить кузов");
        assert_eq!(world.shops[&shop_b].article(&game, "potato").map(|a| a.amount), Some(had + 1), "товар — на склад магазина");
        assert!(!world.get(potato).unwrap().alive);
    }

    #[test]
    fn basket_purchase_removes_trailer() {
        let (game, mut world, vehicle) = world_with_parts();
        let mut rand = Rand::new(1);
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut rand);
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).expect("мастерская Южного");
        let basket = compatible_parts(&game, &world, ws, vehicle, "BASKET")[0];
        let player = world.player.unwrap();
        let trailer = world.create("MolokovozTrailer");
        world.adopt(vehicle, trailer);
        world.trailers.insert(vehicle, trailer);

        let trade = start_trade(&game, &mut world, ws, basket, vehicle).expect("примерка кузова");
        trade_cancel(&mut world, &trade);
        assert_eq!(world.trailers.get(&vehicle), Some(&trailer));
        assert!(world.get(trailer).unwrap().alive);

        world.get_mut(player).unwrap().money = 1_000_000;
        let trade = start_trade(&game, &mut world, ws, basket, vehicle).expect("сделка кузова");
        trade_buy(&game, &mut world, &mut rand, player, &trade).expect("купить кузов");
        assert_eq!(world.part_in(vehicle, "BASKET"), Some(basket));
        assert!(!world.trailers.contains_key(&vehicle));
        assert!(!world.get(trailer).unwrap().alive);
        assert!(world.commands.iter().any(|command| matches!(command, crate::world::Command::Kill(id) if *id == trailer)),
            "бой уберёт тело прицепа и шарнир");
    }

    /// Сделка за кабину в мастерской Южного: орудие игрока переезжает на новую кабину и не
    /// продаётся, старая кабина — на прилавок, деньги — разница цен.
    #[test]
    fn cabin_trade_in_south_workshop() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).expect("мастерская Южного");
        let counter = world.counter(ws, crate::world::Counter::CabinsAndBaskets).expect("прилавок кабин");
        let all: Vec<String> = world.repos[&counter].items.iter().map(|it| world.get(it.obj).unwrap().prototype.clone()).collect();
        let cabins = compatible_parts(&game, &world, ws, v, "CABIN");
        println!("прилавок кабин и кузовов: {all:?}; кабины машине: {:?}", cabins.iter().map(|&o| world.get(o).unwrap().prototype.clone()).collect::<Vec<_>>());
        let Some(&cabin) = cabins.first() else { panic!("нет кабины для машины игрока") };
        let player = world.player.unwrap();
        world.get_mut(player).unwrap().money = 100_000;
        let old_cabin = world.part_in(v, "CABIN").unwrap();
        let t = start_trade(&game, &mut world, ws, cabin, v).expect("сделка");
        assert_eq!(world.part_in(t.hacked, "CABIN"), Some(cabin));
        assert!(world.part_in(t.hacked, "CHASSIS").is_some());
        let before = trade_costs(&game, &world, &t);
        // Орудие кабины игрока — на новую кабину.
        let (slot, gun) = child_parts(&game, &world, v, "CABIN").into_iter().next().expect("орудие кабины");
        install(&game, &mut world, t.hacked, &slot, gun, true).expect("перенести орудие");
        let after = trade_costs(&game, &world, &t);
        println!("до переноса: игроку {} / мастерской {}; после: {} / {}", before.0, before.1, after.0, after.1);
        assert!(after.0 < before.0, "перенесённое орудие не продаётся");
        assert_eq!(after.1, before.1);
        let cost = trade_cost(&game, &world, &t).unwrap();
        trade_buy(&game, &mut world, &mut Rand::new(1), player, &t).expect("купить");
        assert_eq!(world.part_in(v, "CABIN"), Some(cabin));
        assert_eq!(world.part_in(v, &slot), Some(gun), "орудие на новой кабине");
        assert_eq!(world.get(old_cabin).unwrap().holder, Some(counter), "старая кабина — на прилавке");
        assert_eq!(world.get(player).unwrap().money, 100_000 - cost as i64);
        assert!(!world.get(t.hacked).unwrap().alive);
    }

    /// Машина мастерской Южного: на прилавке машин с частями прототипа, цена — сумма частей. Покупка
    /// с переносом всего на новую машину пересаживает игрока, прежняя машина — на прилавке, деньги —
    /// разница цен.
    #[test]
    fn vehicle_trade_in_south_workshop() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).expect("мастерская Южного");
        let cars = workshop_vehicles(&world, ws);
        let &car = cars.first().expect("машина на прилавке Южного");
        let price = shop::object_sell_price(&game, &world, ws, car);
        let protos = |w: &World, o: i32| w.parts_of(o).into_iter().map(|(s, p)| format!("{s}={}", w.get(p).unwrap().prototype)).collect::<Vec<_>>();
        println!("машины прилавка: {:?}; {} за {price}: {:?}", cars.iter().map(|&o| world.get(o).unwrap().prototype.clone()).collect::<Vec<_>>(), world.get(car).unwrap().prototype, protos(&world, car));
        println!("машина игрока {}: {:?}", world.get(v).unwrap().prototype, protos(&world, v));
        assert!(world.part_in(car, "CHASSIS").is_some() && world.part_in(car, "CABIN").is_some());
        assert!(price > 0);
        assert!(world.get(car).unwrap().health.is_some_and(|h| h.0 > 0.0 && h.0 == h.1));
        let player = world.player.unwrap();
        world.get_mut(player).unwrap().money = 100_000;
        let cargo = world.create("hornet01");
        assert!(world.repo_add_object(v, cargo), "груз в кузов");
        let t = start_trade(&game, &mut world, ws, car, v).expect("сделка");
        assert_eq!((t.kind, t.hacked), (TradeKind::Vehicle, car));
        let before = trade_costs(&game, &world, &t);
        assert!(trade_left_items(&game, &world, &t));
        transfer_all(&game, &mut world, &t, true);
        let after = trade_costs(&game, &world, &t);
        println!("до переноса: игроку {} / мастерской {}; после: {} / {}; на новой: {:?}", before.0, before.1, after.0, after.1, protos(&world, car));
        assert!(after.0 < before.0, "перенесённое не продаётся");
        let cost = trade_cost(&game, &world, &t).unwrap();
        trade_buy(&game, &mut world, &mut Rand::new(1), player, &t).expect("купить");
        let counter = world.counter(ws, crate::world::Counter::Vehicles).unwrap();
        assert_eq!(world.player_vehicle(), Some(car), "игрок пересел");
        assert_eq!(world.get(car).unwrap().holder, None);
        assert_eq!(world.get(v).unwrap().holder, Some(counter), "прежняя машина — на прилавке");
        assert_eq!(world.get(cargo).unwrap().holder, Some(car), "груз переехал в новый кузов");
        assert!(world.parts_changed.contains(&car), "бой пересоберёт машину");
        assert_eq!(world.get(player).unwrap().money, 100_000 - cost as i64);
        assert_eq!(workshop_vehicles(&world, ws), vec![v]);
    }

    /// Гаджет в гнезде кабины машины игрока (issue #27).
    fn with_gadget(w: &mut World, v: i32) -> (i32, i32) {
        let (_, slot, _) = crate::gadgets::slots(w, v).into_iter().find(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON")).expect("гнездо гаджета орудий");
        let g = w.create("cooling_system_guns");
        assert!(crate::gadgets::add(w, v, g, slot));
        (g, slot)
    }

    /// Сделка за кабину (issue #27): «перенести всё» переносит и гаджеты (`TransferGadgets`), после покупки они на
    /// новой кабине игрока; не перенесённый гаджет уходит мастерской вместе со старой кабиной (`ReplaceParentPart`) и
    /// входит в цену; отмена возвращает его в своё гнездо.
    #[test]
    fn cabin_trade_gadgets() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).unwrap();
        let player = world.player.unwrap();
        world.get_mut(player).unwrap().money = 100_000;
        let cabins: Vec<i32> = compatible_parts(&game, &world, ws, v, "CABIN");
        let (g, slot) = with_gadget(&mut world, v);
        // Кабина с гнездом под этот гаджет.
        let cabin = cabins.into_iter().find(|&c| {
            let p = world.get(c).unwrap().prototype.clone();
            world.gadget_db.cabin_slots(&p).iter().any(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_WEAPON"))
        });
        let Some(cabin) = cabin else { panic!("нет кабины с гнездом гаджета орудий") };
        // Отмена после переноса — гаджет в прежнем гнезде.
        let t = start_trade(&game, &mut world, ws, cabin, v).unwrap();
        assert!(trade_left_items(&game, &world, &t), "гаджет на продаваемой кабине");
        let before = trade_costs(&game, &world, &t);
        transfer_all(&game, &mut world, &t, true);
        assert_eq!(crate::gadgets::of(&world, v).len(), 0, "гаджет ушёл с кабины игрока");
        assert_eq!(crate::gadgets::of(&world, t.hacked).values().copied().collect::<Vec<_>>(), vec![g]);
        assert!(trade_costs(&game, &world, &t).0 < before.0, "перенесённый гаджет не продаётся");
        trade_cancel(&mut world, &t);
        assert_eq!(crate::gadgets::in_slot(&world, v, slot), Some(g), "отмена вернула гаджет");
        // Покупка после переноса — гаджет на новой кабине.
        let t = start_trade(&game, &mut world, ws, cabin, v).unwrap();
        transfer_all(&game, &mut world, &t, true);
        trade_buy(&game, &mut world, &mut Rand::new(1), player, &t).expect("купить");
        assert_eq!(world.part_in(v, "CABIN"), Some(cabin));
        assert_eq!(crate::gadgets::of(&world, v).values().copied().collect::<Vec<_>>(), vec![g], "гаджет на новой кабине");
        assert!(world.get(g).unwrap().alive);
        assert_eq!(world.get(g).unwrap().parent, Some(v));
        // Без переноса — гаджет продаётся мастерской вместе с кабиной.
        let other = compatible_parts(&game, &world, ws, v, "CABIN").into_iter().next().expect("ещё кабина");
        let t = start_trade(&game, &mut world, ws, other, v).unwrap();
        trade_buy(&game, &mut world, &mut Rand::new(1), player, &t).expect("купить");
        assert!(crate::gadgets::of(&world, v).is_empty());
        // `AddItemToWorkshop`: на прилавок орудий, а у мастерской Южного его нет — продан и пропал.
        match world.counter(ws, crate::world::Counter::GunsAndGadgets) {
            Some(guns) => assert_eq!(world.get(g).unwrap().holder, Some(guns), "гаджет — на прилавке мастерской"),
            None => assert!(!world.get(g).unwrap().alive, "гаджет продан мастерской"),
        }
    }

    /// №329: бак-гаджет при полном баке — отмена сделки (и с переносом) возвращает бензин, здоровье и прочность начала
    /// сделки (`RestoreCurValues`), хотя гаджет снимался и наибольшее топливо падало.
    #[test]
    fn trade_cancel_keeps_fuel_of_tank_gadget() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).unwrap();
        let tank = world.create("additional_fuel_tank");
        // Кабина с гнездом под общий гаджет — у тестовой машины его нет.
        let own = compatible_parts(&game, &world, ws, v, "CABIN").into_iter().find(|&c| {
            let p = world.get(c).unwrap().prototype.clone();
            world.gadget_db.cabin_slots(&p).iter().any(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_COMMON"))
        }).expect("кабина с гнездом общего гаджета");
        world.set_part(v, "CABIN", Some(own));
        let slot = crate::gadgets::valid_slot(&world, v, tank, None).expect("гнездо под бак");
        assert!(crate::gadgets::add(&mut world, v, tank, slot));
        let max = world.fuel[&v].1;
        world.fuel.insert(v, (max, max));
        let hp = world.get(v).unwrap().health.unwrap();
        world.get_mut(v).unwrap().health = Some((hp.1 * 0.5, hp.1));
        let cabin = compatible_parts(&game, &world, ws, v, "CABIN").into_iter().next().expect("кабина");
        for transfer in [false, true] {
            let t = start_trade(&game, &mut world, ws, cabin, v).unwrap();
            if transfer {
                transfer_all(&game, &mut world, &t, true);
            }
            trade_cancel(&mut world, &t);
            assert_eq!(crate::gadgets::in_slot(&world, v, slot), Some(tank));
            assert_eq!(world.fuel[&v], (max, max), "бензин бака на месте (перенос: {transfer})");
            assert_eq!(world.get(v).unwrap().health, Some((hp.1 * 0.5, hp.1)));
        }
        // Из гнезда в гнездо той же машины — бензин на месте (отступление, решение пользователя).
        let free = crate::gadgets::slots(&world, v).into_iter().filter(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_COMMON"))
            .flat_map(|(_, a, b)| a..=b).find(|&s| s != slot);
        if let Some(other) = free {
            install(&game, &mut world, v, &crate::gadgets::slot_name(other), tank, false).unwrap();
            assert_eq!(crate::gadgets::in_slot(&world, v, other), Some(tank));
            assert_eq!(world.fuel[&v], (max, max), "перестановка бака не теряет бензин");
        }
        // Покупка кабины с переносом бака — бензин на месте, бак тот же.
        let new_cabin = compatible_parts(&game, &world, ws, v, "CABIN").into_iter().find(|&c| {
            let p = world.get(c).unwrap().prototype.clone();
            world.gadget_db.cabin_slots(&p).iter().any(|(r, _, _)| r.eq_ignore_ascii_case("GADGET_COMMON"))
        }).expect("ещё кабина с гнездом");
        world.get_mut(world.player.unwrap()).unwrap().money = 1_000_000;
        let t = start_trade(&game, &mut world, ws, new_cabin, v).unwrap();
        transfer_all(&game, &mut world, &t, true);
        let who = world.player.unwrap();
        trade_buy(&game, &mut world, &mut Rand::new(1), who, &t).expect("купить");
        assert!(crate::gadgets::of(&world, v).values().any(|&g| g == tank), "бак переехал на новую кабину");
        assert_eq!(world.fuel[&v], (max, max), "покупка кабины с баком не теряет бензин");
        // Окончательное снятие бака — бензин урезается до бака без него, как у оригинала.
        let s = crate::gadgets::of(&world, v).into_iter().find(|&(_, g)| g == tank).unwrap().0;
        crate::gadgets::remove(&mut world, v, s);
        assert!(world.fuel[&v].0 < max && world.fuel[&v].0 <= world.fuel[&v].1);
    }

    /// Сделка за машину (issue #27): «перенести всё» переносит гаджеты, после покупки они на новой машине.
    #[test]
    fn vehicle_trade_gadgets() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).unwrap();
        let player = world.player.unwrap();
        world.get_mut(player).unwrap().money = 100_000;
        let (g, _) = with_gadget(&mut world, v);
        let car = workshop_vehicles(&world, ws)[0];
        let t = start_trade(&game, &mut world, ws, car, v).unwrap();
        transfer_all(&game, &mut world, &t, true);
        let on_car = crate::gadgets::of(&world, car).values().copied().collect::<Vec<_>>();
        let in_repo = world.get(g).unwrap().holder == Some(car);
        println!("гаджет на машине мастерской: {on_car:?}, в кузове: {in_repo}");
        assert!(on_car == vec![g] || in_repo, "гаджет переехал");
        trade_buy(&game, &mut world, &mut Rand::new(1), player, &t).expect("купить");
        assert_eq!(world.player_vehicle(), Some(car));
        assert!(world.get(g).unwrap().alive);
        assert!(crate::gadgets::of(&world, car).values().any(|&o| o == g) || world.get(g).unwrap().holder == Some(car), "гаджет остался на новой машине");
    }

    /// Отмена сделки за машину: всё на местах, машина на прилавке, игрок на прежней.
    #[test]
    fn vehicle_trade_cancel() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).unwrap();
        let car = workshop_vehicles(&world, ws)[0];
        let (mine, theirs) = (world.parts_of(v), world.parts_of(car));
        let t = start_trade(&game, &mut world, ws, car, v).unwrap();
        transfer_all(&game, &mut world, &t, true);
        transfer_all(&game, &mut world, &t, false);
        trade_cancel(&mut world, &t);
        assert_eq!((world.parts_of(v), world.parts_of(car)), (mine, theirs));
        assert_eq!(world.player_vehicle(), Some(v));
        assert_eq!(workshop_vehicles(&world, ws), vec![car]);
    }

    /// Отмена сделки возвращает всё на места.
    #[test]
    fn cabin_trade_cancel() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).unwrap();
        let Some(&cabin) = compatible_parts(&game, &world, ws, v, "CABIN").first() else { panic!("нет кабины") };
        let counter = world.counter(ws, crate::world::Counter::CabinsAndBaskets).unwrap();
        let origin = world.repos[&counter].items.iter().find(|it| it.obj == cabin).unwrap().origin;
        let t = start_trade(&game, &mut world, ws, cabin, v).unwrap();
        let (slot, gun) = child_parts(&game, &world, v, "CABIN").into_iter().next().unwrap();
        install(&game, &mut world, t.hacked, &slot, gun, true).unwrap();
        trade_cancel(&mut world, &t);
        assert_eq!(world.part_in(v, &slot), Some(gun));
        assert_eq!(world.repos[&counter].items.iter().find(|it| it.obj == cabin).map(|it| it.origin), Some(origin));
    }

    /// Гость покупает машину целиком: деньги списываются у него, пересаживается и теряет прежнюю машину он, а не хост.
    #[test]
    fn second_player_buys_vehicle() {
        let (game, mut world, hv) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).expect("мастерская Южного");
        let host = world.player.unwrap();
        world.get_mut(host).unwrap().money = 100_000;
        let guest = world.add_test_player(100_000);
        let gv = world.player_vehicle_of(guest).unwrap();
        let proto = world.get(gv).unwrap().prototype.clone();
        let mut parts: Vec<(String, String)> = generator::default_parts(&game, &proto).into_iter().collect();
        parts.sort();
        for (slot, p) in parts {
            let obj = world.create(&p);
            world.set_part(gv, &slot, Some(obj));
        }
        world.parts_changed.clear();
        let &car = workshop_vehicles(&world, ws).first().expect("машина на прилавке Южного");
        let t = start_trade(&game, &mut world, ws, car, gv).expect("сделка");
        let cost = trade_cost(&game, &world, &t).unwrap();
        trade_buy(&game, &mut world, &mut Rand::new(1), guest, &t).expect("купить");
        assert_eq!(world.player_vehicle_of(guest), Some(car), "гость пересел");
        assert_eq!(world.player_vehicle(), Some(hv), "машина хоста на месте");
        assert_eq!(world.get(hv).unwrap().parent, Some(host));
        assert_eq!(world.get(gv).unwrap().parent, None, "прежняя машина гостя ушла");
        assert_eq!(world.get(guest).unwrap().money, 100_000 - cost as i64);
        assert_eq!(world.get(host).unwrap().money, 100_000);
    }

    /// Ремонт, заправка и перезарядка за деньги второго игрока (`who`) списывают у него, а не у хоста.
    #[test]
    fn second_player_pays_for_services() {
        let (game, mut world, v) = world_with_parts();
        let towns = crate::towns::load(&game, &game.root.join("data/maps/r1m1"), &mut world, &mut Rand::new(1));
        let ws = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.workshop).expect("мастерская Южного");
        let host = world.player.unwrap();
        world.get_mut(host).unwrap().money = 100_000;
        let guest = world.add_test_player(100_000);
        let full = world.get(v).unwrap().health.map_or(850.0, |h| h.1);
        world.get_mut(v).unwrap().health = Some((full - 100.0, full));
        let (units, price) = possible_repair(&game, &world, guest, ws, v);
        assert!(units > 0 && price > 0);
        // Денег хоста хватает, гостя — нет: возможное считается по кошельку того, кто платит.
        world.get_mut(guest).unwrap().money = 0;
        assert_eq!(possible_repair(&game, &world, guest, ws, v).0, 0);
        world.get_mut(guest).unwrap().money = 100_000;
        max_repair(&game, &mut world, guest, ws, v);
        assert_eq!(world.get(guest).unwrap().money, 100_000 - price as i64);
        assert_eq!(world.get(host).unwrap().money, 100_000);
        let after_repair = world.get(guest).unwrap().money;
        world.fuel.insert(v, (10.0, 100.0));
        buy_service(&game, &mut world, guest, ws, v, Service::Refuel, v, 50);
        assert_eq!(world.get(guest).unwrap().money, after_repair - 50);
        assert_eq!(world.get(host).unwrap().money, 100_000);
    }
}
