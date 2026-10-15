//! Части машины в гнёздах и мастерская города: что куда встаёт (`VehiclePartWnd`, `ItemWnd`,
//! `Vehicle::SetPartByName`, `_ValidateVehicleParts`), ремонт (`GarageWnd::GetPossibleRepair`,
//! `Repair`, `Workshop::GetHealthPriceForOneUnit`, `GetObjectRepairPrice`).
//!
//! Части машины игрока — объекты реестра с гнездом (`Entity::slot`, ребёнок машины), поэтому всё
//! здесь работает с `World`; бой пересобирает машину по реестру (`Drive::rebuild_player`).

use crate::game::Game;
use crate::generator::{self, Slot};
use crate::shop::{self, Refusal};
use crate::world::World;
use std::collections::HashMap;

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
    take_from_slot(world, obj);
    if let Some(o) = world.set_part(vehicle, slot, Some(obj)) {
        world.add_thing(vehicle, o);
    }
    validate_parts(game, world, vehicle);
    Ok(())
}

/// Снять предмет с гнезда, если он там стоит (`GiveUpItem` гнезда при переносе).
fn take_from_slot(world: &mut World, obj: i32) {
    let Some((parent, slot)) = world.get(obj).and_then(|e| Some((e.parent?, e.slot.clone()?))) else { return };
    world.set_part(parent, &slot, None);
}

/// Снять часть с гнезда на клетку `origin` склада `to` (`ItemWnd::GiveUpItem` и `AddThingToPlace`
/// склада). Не встаёт — остаётся в гнезде.
pub fn uninstall_to(world: &mut World, vehicle: i32, slot: &str, to: i32, origin: (i32, i32)) -> bool {
    let Some(obj) = world.part_in(vehicle, slot) else { return false };
    let Some(item) = world.repo_item(obj) else { return false };
    if !world.repos.get(&to).is_some_and(|r| r.fits(item.size, origin, None)) {
        return false;
    }
    world.set_part(vehicle, slot, None);
    if !world.repos.get_mut(&to).is_some_and(|r| r.put_at(crate::repository::Item { origin, ..item })) {
        world.set_part(vehicle, slot, Some(obj));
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
pub fn sell_from_slot(game: &Game, world: &mut World, building: i32, counter: i32, vehicle: i32, slot: &str) -> bool {
    let Some(obj) = world.part_in(vehicle, slot) else { return false };
    if !shop::fits_gun_counter(world, obj) {
        return false;
    }
    let Some(item) = world.repo_item(obj) else { return false };
    if !world.repos.get(&counter).is_some_and(|r| r.can_place(item.size, 1)) {
        return false;
    }
    let price = shop::object_buy_price(game, world, building, obj);
    world.set_part(vehicle, slot, None);
    if price >= 0 {
        if let Some(p) = world.player.and_then(|p| world.get_mut(p)) {
            p.money += price as i64;
        }
    }
    world.repo_add_object(counter, obj);
    shop::repair(world, obj);
    validate_parts(game, world, vehicle);
    true
}

/// Купить предмет прилавка прямо в гнездо (`RepositoryWnd::GiveUpItem` прилавка: цена города, денег
/// мало — «NotEnoughGold»; затем `ItemWnd::AddItem` гнезда).
pub fn buy_into_slot(game: &Game, world: &mut World, building: i32, counter: i32, obj: i32, vehicle: i32, slot: &str) -> Result<(), Refusal> {
    if !fits_slot(game, world, vehicle, slot, obj) {
        return Err("");
    }
    // `CanAddDragItem` гнезда — до списания денег.
    if let Some(o) = world.part_in(vehicle, slot) {
        let size = world.get(o).map_or((0, 0), |e| world.items.size_of(&e.prototype));
        if !world.repos.get(&vehicle).is_some_and(|r| r.can_place(size, 1)) {
            return Err("NotEnoughSpace");
        }
    }
    let price = shop::object_sell_price(game, world, building, obj);
    if price < 0 {
        return Err("");
    }
    let Some(player) = world.player else { return Err("") };
    if price as i64 > world.get(player).map_or(0, |e| e.money) {
        return Err("NotEnoughGold");
    }
    if let Some(p) = world.get_mut(player) {
        p.money -= price as i64;
    }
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
        let Some((slot, _)) = loose else { return };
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
pub fn possible_repair(game: &Game, world: &World, building: i32, vehicle: i32) -> (i32, i32) {
    let money = world.player.and_then(|p| world.get(p)).map_or(0, |e| e.money) as i32;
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
    let health = world.get(vehicle).and_then(|e| e.health);
    let own = missing(health);
    if let (Some((cur, max)), Some(e)) = (health, world.get_mut(vehicle)) {
        e.health = Some((cur + own.min(units) as f32, max));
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
        let Some((cur, max)) = e.health else { continue };
        let n = missing(Some((cur, max)));
        if n > left {
            e.health = Some((cur + left as f32, max));
            return;
        }
        e.health = Some((cur + n as f32, max));
        left -= n;
    }
}

/// Починить всё, на что хватит денег (`GarageWnd::MaxRepair`).
pub fn max_repair(game: &Game, world: &mut World, building: i32, vehicle: i32) {
    let (units, price) = possible_repair(game, world, building, vehicle);
    if units == 0 {
        return;
    }
    repair(world, vehicle, units);
    if let Some(p) = world.player.and_then(|p| world.get_mut(p)) {
        p.money -= price as i64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::Rand;

    /// Машина игрока `r1m1` с частями прототипа по гнёздам — как их заводит бой.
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
        let (can, price) = possible_repair(&game, &world, ws, v);
        println!("чинить {units}, можно {can} за {price}; единица здоровья {:.2}, кабина {}", health_unit_price(&game, &world, ws, v), part_repair_price(&game, &world, ws, cabin));
        assert_eq!(units, can);
        assert!(price > 0);
        max_repair(&game, &mut world, ws, v);
        assert_eq!(units_to_repair(&world, v), 0);
        assert_eq!(world.get(player).unwrap().money, 100_000 - price as i64);
    }
}
