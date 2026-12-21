//! Аффиксы предметов и свойства объектов (`affix.cpp`, `affixgenerator.cpp`, `Obj::ApplyAffix`,
//! `_GetPropertyInternal`/`_GetPropertyDefaultInternal` классов оригинала).
//!
//! Аффикс — приставка или окончание к названию предмета («ржавый», «с лазерным прицелом»), которое
//! меняет его числа: каждая правка `Свойство(от, до)` прибавляет к свойству случайную долю (в
//! процентах) его значения по прототипу. Правка не цены поднимает и цену — на ту же долю цены по
//! прототипу × `Property2PriceCoeff`. Аффиксы лежат группами (`AffixGroup`) по типам ресурсов
//! (`affixes.xml`): на предмете — не больше одного аффикса из группы. Генератор аффиксов
//! (`AffixGenerator`) — список имён: на свежий предмет он накладывает до N аффиксов из своего
//! списка, подходящих типу ресурса предмета, один раз за жизнь предмета.
//!
//! Свойства — по классам оригинала: у класса свой набор имён (`m_propertiesMap`), значение по
//! умолчанию берётся из прототипа. Здесь у объекта хранятся только изменённые значения
//! (`World::props`); прочность — как и раньше, в `Entity::health`. Причуды оригинала повторены:
//! правка свойства, которого у класса нет («Точность» у ракетницы), обрывает аффикс на середине —
//! сделанные до неё правки остаются, а сам аффикс на предмет не записывается; у орудия с обоймой
//! в один снаряд не меняются скорострельность и перезарядка.

use crate::combat::Rand;
use crate::formats::xml;
use crate::game::Game;
use crate::world::World;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Номера свойств оригинала (`PROPERTY_*`).
pub const DURABILITY: u8 = 19;
pub const MAX_DURABILITY: u8 = 20;
pub const PRICE: u8 = 21;
pub const MAX_TORQUE: u8 = 22;
pub const MAX_SPEED: u8 = 23;
pub const FUEL_CONSUMPTION: u8 = 24;
pub const CONTROL: u8 = 25;
/// Управляемость нового объекта кабины (`Cabin::Cabin`), какой бы ни была у прототипа.
pub const CABIN_CONTROL: f32 = 50.0;
pub const HEALTH: u8 = 26;
pub const MAX_HEALTH: u8 = 27;
pub const DAMAGE: u8 = 28;
pub const FIRING_RATE: u8 = 29;
pub const FIRING_RANGE: u8 = 30;
pub const ACCURACY: u8 = 31;
pub const CHARGE_SIZE: u8 = 34;
pub const RECHARGING_TIME: u8 = 35;
pub const SHELLS_IN_POOL: u8 = 36;
pub const FUEL: u8 = 9;
/// Радиус противоракетного гаджета машины (`GadgetAntiMissileRadius`, свойство 13 `Vehicle`).
pub const ANTI_MISSILE_RADIUS: u8 = 13;
pub const MAX_FUEL: u8 = 10;

/// Классы орудий (`Gun` и потомки, в том числе минный трал, ускоритель и «толкатели» локаций —
/// дым и масло). `CompoundGun` — составная часть, а не `Gun`.
pub const GUN_CLASSES: &[&str] = &["BulletLauncher", "RocketLauncher", "RocketVolleyLauncher", "PlasmaBunchLauncher", "ThunderboltLauncher", "Mortar", "MortarVolleyLauncher", "MinePusher", "TurboAccelerationPusher", "LocationPusher"];
/// Классы частей машины (`VehiclePart` и потомки).
const PART_CLASSES: &[&str] = &["CompoundGun", "Cabin", "Basket", "Chassis", "Wheel", "VehiclePart"];

/// Номер свойства по имени у класса (`GetPropertyId`: свой набор класса, потом предков).
pub fn property_id(class: &str, name: &str) -> Option<u8> {
    // `Obj::LessNoCaseCStr`: таблицы свойств оригинала не различают регистр.
    let name = DEFAULTED.iter().map(|&id| property_name(id)).find(|n| n.eq_ignore_ascii_case(name))?;
    let gun = GUN_CLASSES.contains(&class);
    let part = gun || PART_CLASSES.contains(&class);
    let id = match name {
        "Accuracy" if class == "BulletLauncher" => ACCURACY,
        "Damage" if gun => DAMAGE,
        "FiringRate" if gun => FIRING_RATE,
        "FiringRange" if gun => FIRING_RANGE,
        "ChargeSize" if gun => CHARGE_SIZE,
        "ReChargingTime" if gun => RECHARGING_TIME,
        "ShellsInPool" if gun => SHELLS_IN_POOL,
        "MaxTorque" if class == "Cabin" => MAX_TORQUE,
        "MaxSpeed" if class == "Cabin" => MAX_SPEED,
        "FuelConsumption" if class == "Cabin" => FUEL_CONSUMPTION,
        "Control" if class == "Cabin" => CONTROL,
        "Health" if class == "Chassis" => HEALTH,
        "MaxHealth" if class == "Chassis" => MAX_HEALTH,
        "Fuel" if class == "Chassis" => FUEL,
        "MaxFuel" if class == "Chassis" => MAX_FUEL,
        "Durability" if part || class == "Ware" => DURABILITY,
        "MaxDurability" if part => MAX_DURABILITY,
        "Price" if part => PRICE,
        "GadgetAntiMissileRadius" if matches!(class, "Vehicle" | "ArticulatedVehicle" | "DummyVehicle") => ANTI_MISSILE_RADIUS,
        _ => return None,
    };
    Some(id)
}

/// Значение свойства по прототипу (`_GetPropertyDefaultInternal`) и дробное ли оно: целые (размер
/// обоймы, запас) аффиксы менять не могут.
fn compute_default(game: &Game, proto: &str, id: u8) -> Option<(f32, bool)> {
    let num = |k: &str, d: f32| game.prototype_f32(proto, k).unwrap_or(d);
    let v = match id {
        DURABILITY | MAX_DURABILITY => (num("Durability", 0.0), true),
        PRICE => (num("Price", 0.0).max(0.0).trunc(), true),
        DAMAGE => (num("Damage", 1.0), true),
        FIRING_RATE => (num("FiringRate", 1.0), true),
        FIRING_RANGE => (num("FiringRange", 1.0), true),
        ACCURACY => {
            let max = game.death.max_grouping_angle;
            let ga = num("GroupingAngle", 0.0).to_radians() * 0.5;
            (100.0 - ga / max * 100.0, true)
        }
        CHARGE_SIZE => (num("ChargeSize", 20.0), false),
        RECHARGING_TIME => (num("ReChargingTime", 1.0), true),
        SHELLS_IN_POOL => (num("ShellsPoolSize", 12.0), false),
        MAX_TORQUE => (num("MaxTorque", 0.0), true),
        MAX_SPEED => (num("MaxSpeed", 0.0) * 0.277_777_8, true),
        FUEL_CONSUMPTION => (num("FuelConsumption", 0.0), true),
        // `CabinPrototypeInfo`: 50, если в прототипе нет (№326). Это база правок гаджетов и аффиксов; сам объект
        // кабины рождается с 50 при любом прототипе (`get`).
        CONTROL => (num("Control", 50.0).clamp(0.0, 100.0), true),
        HEALTH | MAX_HEALTH => (num("MaxHealth", 0.0), true),
        FUEL | MAX_FUEL => (num("MaxFuel", 0.0), true),
        ANTI_MISSILE_RADIUS => (0.0, true),
        _ => return None,
    };
    Some(v)
}

/// Что изменено у объекта: свойства (кроме прочности — она в `Entity::health`), наложенные
/// аффиксы и патроны орудия (`None` — полная обойма и полный запас, как у нового).
#[derive(Clone, Debug, Default)]
pub struct Props {
    pub values: BTreeMap<u8, f32>,
    pub prefixes: Vec<usize>,
    pub suffixes: Vec<usize>,
    /// Генератор аффиксов уже побывал на объекте (`m_bAffixesWasApplied`).
    pub applied: bool,
    /// Патроны орудия: запас и обойма (`m_ShellsInPool`, `m_ShellsInCharge`).
    pub shells: Option<(u32, u32)>,
    /// Идёт перезарядка и сколько уже (`m_ChargeState == csInCharging`, `m_CurrentReChargingTime`).
    pub charging: Option<f32>,
    /// Точное состояние Gun, включая значения вне 0/1, которые SetChargeState не проверяет.
    pub gun_state: Option<(i32, f32)>,
}

/// Значение свойства по прототипу (посчитанное при загрузке).
pub fn default(world: &World, proto: &str, id: u8) -> Option<(f32, bool)> {
    if matches!(id, DAMAGE | FIRING_RATE | FIRING_RANGE | ACCURACY | CHARGE_SIZE | RECHARGING_TIME | SHELLS_IN_POOL) {
        if let Some((_, first)) = world.items.compound_parts(proto).first() {
            return world.affixes.defaults.get(&first.to_ascii_lowercase()).and_then(|d| d.get(&id)).copied();
        }
    }
    world.affixes.defaults.get(&proto.to_ascii_lowercase()).and_then(|d| d.get(&id)).copied()
}

/// Текущее значение свойства объекта (`GetPropertyById`).
pub fn get(world: &World, obj: i32, id: u8) -> f32 {
    let Some(e) = world.get(obj) else { return 0.0 };
    // `Vehicle::GetHealth/GetFuel` делегируют шасси. В нашем реестре живые значения
    // хранятся у машины; свойства шасси должны читать тот же источник.
    if e.class == "Chassis" {
        if let Some(vehicle) = e.parent.filter(|&v| world.get(v).is_some_and(|e| matches!(e.kind, crate::world::Kind::Vehicle(_)))) {
            let value = match id {
                HEALTH | MAX_HEALTH => world.get(vehicle).and_then(|e| e.health),
                FUEL | MAX_FUEL => world.fuel.get(&vehicle).copied(),
                _ => None,
            };
            if let Some((cur, max)) = value { return if matches!(id, HEALTH | FUEL) { cur } else { max }; }
        }
    }
    if matches!(id, DURABILITY | MAX_DURABILITY) {
        if let Some((cur, max)) = e.health {
            return if id == DURABILITY { cur } else { max };
        }
    }
    if let Some(v) = world.props.get(&obj).and_then(|p| p.values.get(&id)) {
        return *v;
    }
    // `Cabin::Cabin`: управляемость объекта — 50, `Control` прототипа ему не передаётся (№326).
    if id == CONTROL {
        return CABIN_CONTROL;
    }
    default(world, &e.prototype, id).map_or(0.0, |d| d.0)
}

/// Записать свойство (`SetPropertyById`).
pub fn set(world: &mut World, obj: i32, id: u8, value: f32) {
    let vehicle = world.get(obj).filter(|e| e.class == "Chassis").and_then(|e| e.parent)
        .filter(|&v| world.get(v).is_some_and(|e| matches!(e.kind, crate::world::Kind::Vehicle(_))));
    if let Some(vehicle) = vehicle.filter(|_| matches!(id, HEALTH | MAX_HEALTH | FUEL | MAX_FUEL)) {
        let (cur_id, max_id) = if matches!(id, HEALTH | MAX_HEALTH) { (HEALTH, MAX_HEALTH) } else { (FUEL, MAX_FUEL) };
        let (cur, max) = (get(world, obj, cur_id), get(world, obj, max_id));
        // `Chassis::SetPropertyById`: текущее — setUnsafe; максимум — Numeric::set,
        // ограничивающий текущее значение. Порядок нужен ApplyToObj при изменении максимума.
        let pair = if id == cur_id { (value, max) } else { (cur.clamp(0.0, value.max(0.0)), value.max(0.0)) };
        if matches!(id, HEALTH | MAX_HEALTH) {
            world.get_mut(vehicle).unwrap().health = Some(pair);
        } else {
            world.fuel.insert(vehicle, pair);
        }
    }
    if matches!(id, DURABILITY | MAX_DURABILITY) {
        if let Some(e) = world.get_mut(obj) {
            let (mut cur, mut max) = e.health.unwrap_or((0.0, 0.0));
            if id == DURABILITY { cur = value } else { max = value }
            e.health = Some((cur, max));
        }
        return;
    }
    world.props.entry(obj).or_default().values.insert(id, value);
}

/// Пределы суммарной доли наложенных аффиксов объекта на свойстве `id`: каждый кладёт `база · доля`, доля — случайная
/// между `low` и `high` (`CVector2::randomValue` в `modify`), поэтому значение без гаджетов известно только
/// интервалом `база · (1 + [low, high])`. Нет аффиксов на свойстве — `(0, 0)`.
pub fn share_range(world: &World, obj: i32, id: u8) -> (f32, f32) {
    let (Some(e), Some(p)) = (world.get(obj), world.props.get(&obj)) else { return (0.0, 0.0) };
    let mut range = (0.0, 0.0);
    for a in p.prefixes.iter().chain(&p.suffixes).filter_map(|&a| world.affixes.affixes.get(a)) {
        for m in a.mods.iter().filter(|m| property_id(&e.class, &m.property) == Some(id)) {
            range.0 += m.low;
            range.1 += m.high;
        }
    }
    range
}

/// Правка одного свойства: имя и пределы доли (уже в долях, не в процентах).
#[derive(Clone, Debug)]
struct Modification {
    property: String,
    low: f32,
    high: f32,
}

impl Modification {
    /// `ModificationInfo(str)`: «Свойство от до»; пределы меняются местами, если перепутаны.
    fn parse(text: &str) -> Option<Self> {
        let mut t = crate::generator::tokens(text, "(), ;\t");
        let property = t.next()?.to_string();
        let num = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let (mut low, mut high) = (num(t.next()), num(t.next()));
        if low > high {
            std::mem::swap(&mut low, &mut high);
        }
        Some(Modification { property, low: low * 0.009_999_999_8, high: high * 0.009_999_999_8 })
    }
}

#[derive(Clone, Debug)]
pub struct Affix {
    pub name: String,
    pub group: usize,
    mods: Vec<Modification>,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    /// Тип ресурса, для которого группа (в нижнем регистре).
    pub resource: String,
    pub prefix: bool,
    pub affixes: Vec<usize>,
}

/// Все аффиксы игры (`AffixManager`) и генераторы аффиксов по имени прототипа.
#[derive(Default)]
pub struct Affixes {
    pub groups: Vec<Group>,
    pub affixes: Vec<Affix>,
    generators: HashMap<String, Vec<String>>,
    /// `Property2PriceCoeff` из `globalproperties.xml`.
    price_coeff: f32,
    /// Значения свойств по прототипу (`_GetPropertyDefaultInternal`) у прототипов, у которых
    /// свойства есть, и прототипы, не берущие аффиксов (`ApplyAffixes="false"`).
    defaults: HashMap<String, BTreeMap<u8, (f32, bool)>>,
    no_affixes: BTreeSet<String>,
}

/// Все номера свойств, у которых есть значение по прототипу.
const DEFAULTED: &[u8] = &[DURABILITY, MAX_DURABILITY, PRICE, MAX_TORQUE, MAX_SPEED, FUEL_CONSUMPTION, CONTROL, HEALTH, MAX_HEALTH, DAMAGE, FIRING_RATE, FIRING_RANGE, ACCURACY, CHARGE_SIZE, RECHARGING_TIME, SHELLS_IN_POOL, FUEL, MAX_FUEL, ANTI_MISSILE_RADIUS];

/// Имя свойства по номеру (для `property_id` по классу).
pub(crate) fn property_name(id: u8) -> &'static str {
    match id {
        ANTI_MISSILE_RADIUS => "GadgetAntiMissileRadius",
        DURABILITY => "Durability",
        MAX_DURABILITY => "MaxDurability",
        PRICE => "Price",
        MAX_TORQUE => "MaxTorque",
        MAX_SPEED => "MaxSpeed",
        FUEL_CONSUMPTION => "FuelConsumption",
        CONTROL => "Control",
        HEALTH => "Health",
        MAX_HEALTH => "MaxHealth",
        DAMAGE => "Damage",
        FIRING_RATE => "FiringRate",
        FIRING_RANGE => "FiringRange",
        ACCURACY => "Accuracy",
        CHARGE_SIZE => "ChargeSize",
        RECHARGING_TIME => "ReChargingTime",
        SHELLS_IN_POOL => "ShellsInPool",
        FUEL => "Fuel",
        MAX_FUEL => "MaxFuel",
        _ => "",
    }
}

impl Affixes {
    /// `AffixManager::LoadFromXmlFile` (файл — `Affixes` из `globalproperties.xml`) и прототипы
    /// класса `AffixGenerator`.
    pub fn load(game: &Game, resources: &crate::generator::Resources) -> Self {
        let mut a = Affixes { price_coeff: 1.0, ..Default::default() };
        let props = xml::load(&game.root.join("data/gamedata/globalproperties.xml")).ok();
        let find = |name: &str| props.as_ref().and_then(|p| find_attr(p, name));
        if let Some(v) = find("Property2PriceCoeff").and_then(|v| v.trim().parse().ok()) {
            a.price_coeff = v;
        }
        let file = find("Affixes").unwrap_or_else(|| "data/gamedata/Affixes.xml".into());
        if let Ok(doc) = xml::load(&game.root.join(file.replace('\\', "/"))) {
            let root = if doc.name.eq_ignore_ascii_case("Affixes") { Some(&doc) } else { doc.child("Affixes") };
            'res: for res in root.into_iter().flat_map(|r| r.children_named("ForResource")) {
                let name = res.attr("Name").unwrap_or("").to_ascii_lowercase();
                if resources.id(&name) < 0 {
                    // Оригинал на неизвестном типе бросает чтение всего файла.
                    eprintln!("аффиксы: неизвестный тип ресурса «{name}»");
                    break 'res;
                }
                for (section, prefix) in [("Prefixes", true), ("Suffixes", false)] {
                    for g in res.child(section).into_iter().flat_map(|s| s.children_named("AffixGroup")) {
                        let group = a.groups.len();
                        let mut ids = Vec::new();
                        for af in g.children_named("Affix") {
                            let affix = Affix {
                                name: af.attr("Name").unwrap_or("").to_string(),
                                group,
                                mods: af.attr("modifications").unwrap_or("").split(';').filter_map(Modification::parse).collect(),
                            };
                            ids.push(a.affixes.len());
                            a.affixes.push(affix);
                        }
                        a.groups.push(Group { name: g.attr("Name").unwrap_or("").to_string(), resource: name.clone(), prefix, affixes: ids });
                    }
                }
            }
        }
        for name in game.prototype_names() {
            let class = game.prototype_attr(name, "Class").unwrap_or("");
            let own: BTreeMap<u8, (f32, bool)> = DEFAULTED.iter().filter(|&&id| property_id(class, property_name(id)) == Some(id)).filter_map(|&id| Some((id, compute_default(game, name, id)?))).collect();
            if !own.is_empty() {
                a.defaults.insert(name.to_ascii_lowercase(), own);
            }
            if matches!(game.prototype_attr(name, "ApplyAffixes").map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("false" | "0")) {
                a.no_affixes.insert(name.to_ascii_lowercase());
            }
            if class == "AffixGenerator" {
                let list = game.prototype(name).map(|p| p.children_named("Affix").map(|x| x.attr("AffixName").unwrap_or("").to_string()).collect()).unwrap_or_default();
                a.generators.insert(name.to_ascii_lowercase(), list);
            }
        }
        a
    }

    /// Аффикс по имени для типа ресурса (`GetAffixIdByNameAndResource`): первый с таким именем,
    /// чья группа — для этого типа или его предка.
    pub fn find(&self, resources: &crate::generator::Resources, name: &str, resource: &str) -> Option<usize> {
        if resources.id(resource) < 0 {
            return None;
        }
        self.affixes.iter().position(|a| a.name == name && resources.kind_of(resource, &self.groups[a.group].resource))
    }

    pub fn has_generator(&self, name: &str) -> bool {
        self.generators.contains_key(&name.to_ascii_lowercase())
    }
}

fn find_attr(el: &xml::Element, name: &str) -> Option<String> {
    el.attr(name).map(str::to_string).or_else(|| el.children.iter().find_map(|c| find_attr(c, name)))
}

/// Наложить аффикс на объект (`Obj::ApplyAffix` → `Affix::ApplyToObj`): `false`, если прототип
/// аффиксов не берёт или какая-то правка не прошла (сделанные до неё остаются).
pub fn apply(world: &mut World, obj: i32, affix: usize, rand: &mut Rand) -> bool {
    let Some(e) = world.get(obj) else { return false };
    let (proto, class) = (e.prototype.clone(), e.class.clone());
    if world.affixes.no_affixes.contains(&proto.to_ascii_lowercase()) {
        return false;
    }
    let Some(a) = world.affixes.affixes.get(affix).cloned() else { return false };
    for m in &a.mods {
        if !modify(world, obj, &proto, &class, &a.name, m, rand) {
            return false;
        }
    }
    let prefix = world.affixes.groups[a.group].prefix;
    let p = world.props.entry(obj).or_default();
    if prefix { p.prefixes.push(affix) } else { p.suffixes.push(affix) }
    true
}

/// `ModificationInfo::ApplyToObj`.
fn modify(world: &mut World, obj: i32, proto: &str, class: &str, affix: &str, m: &Modification, rand: &mut Rand) -> bool {
    // У орудия с обоймой в один снаряд скорострельность и перезарядка не меняются.
    if GUN_CLASSES.contains(&class) && get(world, obj, CHARGE_SIZE) as u32 == 1 && matches!(m.property.as_str(), "FiringRate" | "ReChargingTime") {
        return false;
    }
    let Some(id) = property_id(class, &m.property) else {
        eprintln!("аффикс {affix}: у {proto} ({class}) нет свойства {}", m.property);
        return false;
    };
    let Some((base, true)) = default(world, proto, id) else {
        eprintln!("аффикс {affix}: свойство {} у {proto} не дробное", m.property);
        return false;
    };
    // Подняли наибольшее — текущее растёт в той же доле.
    let paired = match id {
        MAX_DURABILITY => Some(DURABILITY),
        MAX_HEALTH => Some(HEALTH),
        _ => None,
    };
    let old = get(world, obj, id);
    // `CVector2::randomValue`.
    let coeff = rand.next() as f32 * (m.high - m.low) * 0.000_030_518_509 + m.low;
    let new = old + base * coeff;
    if let Some(p) = paired.filter(|_| old.abs() > 0.000_009_999_999_7) {
        let pv = get(world, obj, p);
        set(world, obj, p, new * (pv / old));
    }
    set(world, obj, id, new);
    // Лучший предмет и дороже — если только правка не о самой цене.
    if id != PRICE && property_id(class, "Price").is_some() {
        let k = world.affixes.price_coeff * coeff;
        let price_base = default(world, proto, PRICE).map_or(0.0, |d| d.0);
        let cur = get(world, obj, PRICE);
        set(world, obj, PRICE, price_base * k + cur);
    }
    true
}

/// Генератор аффиксов на свежем объекте (`AffixGeneratorPrototypeInfo::GenerateAffixesForObj`):
/// число аффиксов — случайное от 0 до `desired`; кандидаты — имена генератора, нашедшиеся для типа
/// ресурса объекта, по номерам; наложенный вычёркивает всю свою группу, не наложившийся — себя.
pub fn generate(world: &mut World, generator: &str, obj: i32, desired: u32, rand: &mut Rand) {
    let Some(e) = world.get(obj) else { return };
    let proto = e.prototype.clone();
    if world.affixes.no_affixes.contains(&proto.to_ascii_lowercase()) || world.props.get(&obj).is_some_and(|p| p.applied) {
        return;
    }
    let Some(names) = world.affixes.generators.get(&generator.to_ascii_lowercase()).cloned() else { return };
    let mut desired = desired;
    if desired > 0 {
        desired = ((desired + 1) * rand.next()) / 0x8000;
    }
    let resource = world.items.resource_of(&proto).unwrap_or("").to_string();
    let mut ids: BTreeSet<usize> = names.iter().filter_map(|n| world.affixes.find(&world.items.resources, n, &resource)).collect();
    if desired > 0 {
        let mut applied = 0;
        while !ids.is_empty() {
            let pick = (ids.len() as u32 * rand.next()) / 0x8000;
            let id = *ids.iter().nth(pick as usize).unwrap();
            if apply(world, obj, id, rand) {
                let group = world.affixes.affixes[id].group;
                for g in world.affixes.groups[group].affixes.clone() {
                    ids.remove(&g);
                }
                applied += 1;
            } else {
                ids.remove(&id);
            }
            if applied >= desired {
                break;
            }
        }
    }
    world.props.entry(obj).or_default().applied = true;
}

/// `Obj::ApplyAffixByName` (для скриптов): аффикс с таким именем для типа ресурса объекта.
pub fn apply_by_name(world: &mut World, obj: i32, name: &str, rand: &mut Rand) -> bool {
    if name.is_empty() {
        return false;
    }
    let Some(resource) = world.get(obj).and_then(|e| world.items.resource_of(&e.prototype)).map(str::to_string) else { return false };
    match world.affixes.find(&world.items.resources, name, &resource) {
        Some(id) => apply(world, obj, id, rand),
        None => false,
    }
}

/// Имена наложенных аффиксов объекта: приставки, потом окончания.
pub fn names(world: &World, obj: i32) -> Vec<String> {
    let Some(p) = world.props.get(&obj) else { return Vec::new() };
    p.prefixes.iter().chain(&p.suffixes).filter_map(|&i| world.affixes.affixes.get(i)).map(|a| a.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modification_text() {
        let m = Modification::parse(" MaxDurability -10 -15").unwrap();
        assert_eq!(m.property, "MaxDurability");
        assert!((m.low + 0.15).abs() < 1e-6 && (m.high + 0.10).abs() < 1e-6);
        let m = Modification::parse("Price +25 +30").unwrap();
        assert!((m.low - 0.25).abs() < 1e-6 && (m.high - 0.30).abs() < 1e-6);
    }

    /// Аффиксы из файла игры: у орудий 4 + 3 + 3 приставки и три группы окончаний; «точность»
    /// есть только у пулемётов.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn game_affixes() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let resources = crate::generator::Resources::load(&game.root);
        let a = Affixes::load(&game, &resources);
        let gun: Vec<&Group> = a.groups.iter().filter(|g| g.resource == "gun").collect();
        assert_eq!(gun.iter().filter(|g| g.prefix).map(|g| g.affixes.len()).collect::<Vec<_>>(), vec![4, 3, 3]);
        assert_eq!(gun.iter().filter(|g| !g.prefix).count(), 3);
        assert!(a.has_generator("townaffixGenerator"));
        assert_eq!(property_id("BulletLauncher", "Accuracy"), Some(ACCURACY));
        assert_eq!(property_id("RocketLauncher", "Accuracy"), None);
        assert_eq!(property_id("CompoundGun", "Damage"), None);
    }
}

/// Запас снарядов орудия (`Gun::LoadFromXML`): размер `ShellsPoolSize`; без него (или 0) запас не ограничен и его размер
/// 12, пока `WithShellsPoolLimit` не скажет иного. Ответ — размер и ограничен ли запас.
pub fn shells_pool(game: &crate::game::Game, proto: &str) -> (u32, bool) {
    let size = game.prototype_f32(proto, "ShellsPoolSize").unwrap_or(0.0).max(0.0) as u32;
    let flag = game.prototype_attr(proto, "WithShellsPoolLimit").map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0"));
    if size == 0 {
        (12, flag.unwrap_or(false))
    } else {
        (size, flag.unwrap_or(true))
    }
}
