//! Генератор машин (`VehiclesGenerator` оригинала, `vehiclesgenerator.cpp`): собирает банды зон
//! заражения и караваны под заданную «силу» (`Schwarz` — цена машины). Каждое описание генератора
//! даёт свой набор машин; машины набора дооснащаются на долю силы (кабина и кузов — лучшие по
//! карману в своей группе, орудия — случайные по карману в случайные свободные гнёзда), и остаётся
//! набор, чья сила ближе всего к заданной.
//!
//! Второй генератор — странников (`WanderersGenerator`): машины караванов и бродяг по списку
//! описаний, без расчёта силы.
//!
//! Здесь — только выбор прототипов и частей; машины ставит в мир `drive.rs`.

use crate::combat::Rand;
use crate::formats::xml;
use crate::game::Game;
use crate::repository::Catalog as Catalog2;
use std::collections::HashMap;
use std::path::Path;

/// Типы ресурсов (`resourcetypes.xml`): дерево, по которому части подходят гнёздам.
#[derive(Default)]
pub struct Resources {
    /// Родитель каждого типа (имена в нижнем регистре).
    parent: HashMap<String, Option<String>>,
    /// Номер типа (`Resource::m_id`): порядок обхода файла, родитель раньше детей.
    ids: HashMap<String, i32>,
    /// Имя типа, как в файле (`GetResourceName`): по нему ищутся строки интерфейса.
    names: HashMap<String, String>,
}

impl Resources {
    pub fn load(root: &Path) -> Self {
        fn walk(el: &xml::Element, parent: Option<&str>, r: &mut Resources) {
            for t in el.children_named("Type") {
                let Some(original) = t.attr("Name") else { continue };
                let name = original.to_ascii_lowercase();
                // Повтор имени оригинал отбрасывает целиком, с детьми (`_ReadResourceFromXml`).
                if r.parent.contains_key(&name) {
                    continue;
                }
                r.parent.insert(name.clone(), parent.map(str::to_string));
                r.ids.insert(name.clone(), r.ids.len() as i32);
                r.names.insert(name.clone(), original.to_string());
                walk(t, Some(&name), r);
            }
        }
        let mut r = Resources::default();
        if let Ok(doc) = xml::load(&root.join("data/gamedata/resourcetypes.xml")) {
            walk(&doc, None, &mut r);
        }
        r
    }

    /// Номер типа (`GetResourceId`); неизвестный — −1.
    pub fn id(&self, name: &str) -> i32 {
        self.ids.get(&name.to_ascii_lowercase()).copied().unwrap_or(-1)
    }

    /// Имя типа, как в файле (`GetResourceName`); неизвестный — пустое.
    pub fn name(&self, name: &str) -> &str {
        self.names.get(&name.to_ascii_lowercase()).map_or("", String::as_str)
    }

    /// `a` — это `b` или его потомок (`bResourceIsKindOf`).
    pub fn kind_of(&self, a: &str, b: &str) -> bool {
        let (mut cur, b) = (Some(a.to_ascii_lowercase()), b.to_ascii_lowercase());
        for _ in 0..32 {
            match cur {
                Some(c) if c == b => return true,
                Some(c) => cur = self.parent.get(&c).cloned().flatten(),
                None => return false,
            }
        }
        false
    }
}

/// Часть в каталоге: прототип, цена (`Price`), годится ли для автоподбора.
#[derive(Clone, Debug)]
struct PartInfo {
    proto: String,
    price: f32,
    auto: bool,
}

/// Гнездо машины из `MainPartDescription`: имя, родитель, тип ресурса, точки крепления.
#[derive(Clone, Debug)]
pub struct Slot {
    pub id: String,
    pub parent: Option<usize>,
    pub resource: String,
    pub lps: Vec<String>,
}

/// Группа машин (корневой прототип, например `Scout`): какие кабины и кузова ей подходят и какие
/// у неё гнёзда орудий.
struct Group {
    cabins: Vec<PartInfo>,
    baskets: Vec<PartInfo>,
    gun_slots: Vec<String>,
}

/// Описание генератора: из каких прототипов брать машины, сколько силы на них тратить и какие
/// товары класть в кузов (`WaresPrototypes`).
pub(crate) struct Description {
    pub vehicles: Vec<String>,
    pub part_of_schwarz: f32,
    pub wares: Vec<String>,
}

/// Машина генератора: прототип, части по гнёздам, товары в кузове по порядку укладки.
#[derive(Clone, Debug)]
pub struct Made {
    pub proto: String,
    pub parts: HashMap<String, String>,
    pub wares: Vec<String>,
}

impl Made {
    /// Разница с прототипом. Пустая строка явно снимает часть при сборке машины.
    pub fn refit(&self, game: &Game) -> Vec<(String, String)> {
        let defaults = default_parts(game, &self.proto);
        let mut refit: Vec<_> = self.parts.iter()
            .filter(|(slot, part)| defaults.get(*slot) != Some(*part))
            .map(|(slot, part)| (slot.clone(), part.clone()))
            .collect();
        refit.extend(defaults.into_iter()
            .filter(|(slot, part)| !part.is_empty() && !self.parts.contains_key(slot))
            .map(|(slot, _)| (slot, String::new())));
        refit
    }
}

pub(crate) struct GeneratorProto {
    pub size: u32,
    pub descriptions: Vec<Description>,
    pub cabin: f32,
    pub basket: f32,
    pub guns: f32,
    pub wares: f32,
}

/// Каталог частей (`VehiclesGeneratorInfoCache`): группы машин и орудия по типам ресурсов.
pub struct Catalog {
    groups: HashMap<String, Group>,
    guns: HashMap<String, Vec<PartInfo>>,
    /// Товары (`_InitializeWares`): единственный прототип каждого конечного типа под `GOODS`,
    /// дешёвые первыми.
    wares: Vec<PartInfo>,
}

/// Точка крепления гнезда без `lpName` (`ComplexPhysicObjPartDescription::LoadFromXML`): её должна
/// дать часть-родитель в `LoadPoints` — так кузов решает, есть ли у него гнездо спецоружия
/// (`bugCargo02` — `"NO_LP"`, у `bugCargo01` её нет).
pub const NO_LP: &str = "NO_LP";

/// Гнёзда прототипа машины по порядку обхода дерева.
pub fn slots(game: &Game, vehicle: &str) -> Vec<Slot> {
    fn walk(el: &xml::Element, parent: Option<usize>, out: &mut Vec<Slot>) {
        let Some(id) = el.attr("id") else { return };
        let mut lps: Vec<String> = el.attr("lpName").unwrap_or("").split(|c: char| "(), ;\t".contains(c)).filter(|s| !s.is_empty()).map(str::to_string).collect();
        if lps.is_empty() {
            lps.push(NO_LP.to_string());
        }
        out.push(Slot { id: id.to_string(), parent, resource: el.attr("partResourceType").unwrap_or("").to_string(), lps });
        let me = out.len() - 1;
        for c in el.children_named("PartDescription") {
            walk(c, Some(me), out);
        }
    }
    let mut out = Vec::new();
    if let Some(main) = game.prototype_chain(vehicle).iter().find_map(|p| p.child("MainPartDescription")) {
        walk(main, None, &mut out);
    }
    out
}

/// Части машины по гнёздам: из `Parts` прототипа, потомок перекрывает предка.
pub fn default_parts(game: &Game, vehicle: &str) -> HashMap<String, String> {
    let mut parts = HashMap::new();
    for proto in game.prototype_chain(vehicle).iter().rev() {
        for list in proto.children_named("Parts") {
            for part in list.children_named("Part") {
                if let (Some(id), Some(p)) = (part.attr("id"), part.attr("Prototype")) {
                    parts.insert(id.to_string(), p.to_string());
                }
            }
        }
    }
    parts
}

/// Цена прототипа (`GetBasePrice`, целая, не меньше 1, как `GetIntPrice`).
pub fn price(game: &Game, proto: &str) -> f32 {
    let p = game.prototype_f32(proto, "Price").unwrap_or(0.0);
    if p >= 1.0 { p.round() } else { 1.0 }
}

/// Корневой прототип (группа машины).
fn root(game: &Game, proto: &str) -> String {
    game.prototype_chain(proto).last().and_then(|p| p.attr("Name")).unwrap_or(proto).to_string()
}

/// Можно ли поставить часть в гнездо (`ComplexPhysicObj::CanPartBeAttached`): все предки гнезда
/// заняты, и у каждой части-родителя есть точки крепления, которые нужны ребёнку (`LoadPoints`).
pub fn can_attach(game: &Game, slots: &[Slot], parts: &HashMap<String, String>, slot: &str) -> bool {
    can_attach_by(slots, parts, slot, |proto| load_points(game, proto))
}

/// `Vehicle::_ValidateVehicleParts` машины ИИ (после `SetPartByName(CABIN|BASKET)`): части, которым на новой кабине или
/// кузове не на чем стоять, удаляются — гнёзда по порядку имён (`m_vehicleParts` — `std::map`). Без этого орудие
/// умолчания прототипа оставалось в гнезде кабины без точки крепления и вставало внутрь кабины (№342, #123, мод nekto).
pub fn validate_parts(game: &Game, slots: &[Slot], parts: &mut HashMap<String, String>) {
    let mut names: Vec<String> = parts.keys().filter(|n| slots.iter().any(|s| s.id == **n)).cloned().collect();
    names.sort();
    for name in names {
        if !can_attach(game, slots, parts, &name) {
            parts.remove(&name);
        }
    }
}

/// Точки крепления прототипа части (`LoadPoints`, разделители `Tokenize`).
pub fn load_points(game: &Game, proto: &str) -> Vec<String> {
    game.prototype_attr(proto, "LoadPoints").unwrap_or("").split(|c: char| "(), ;\t".contains(c)).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// `can_attach` с точками крепления из `points` (скрипты: `ComplexPhysicObj::CanPartBeAttached` без `Game`).
pub fn can_attach_by(slots: &[Slot], parts: &HashMap<String, String>, slot: &str, points: impl Fn(&str) -> Vec<String>) -> bool {
    let Some(mut cur) = slots.iter().position(|s| s.id == slot) else { return false };
    while let Some(parent) = slots[cur].parent {
        let Some(proto) = parts.get(&slots[parent].id) else { return false };
        let points = points(proto);
        if !slots[cur].lps.iter().all(|lp| points.iter().any(|p| p == lp)) {
            return false;
        }
        cur = parent;
    }
    true
}

/// Сила новой машины с такими частями (`Vehicle::GetSchwarz`): сумма цен частей, которые на ней
/// держатся. Цена части умножается на долю её прочности (`VehiclePart::GetPrice`), а у части без
/// `Durability` эта доля 0 — шасси силы не добавляет, как в оригинале.
pub fn schwarz(game: &Game, slots: &[Slot], parts: &HashMap<String, String>) -> f32 {
    slots
        .iter()
        .filter(|s| parts.contains_key(&s.id) && can_attach(game, slots, parts, &s.id))
        .map(|s| &parts[&s.id])
        .filter(|p| game.prototype_f32(p, "Durability").unwrap_or(0.0) >= 0.001)
        .map(|p| price(game, p))
        .sum()
}

impl Catalog {
    pub fn load(game: &Game) -> Self {
        let resources = Resources::load(&game.root);
        let mut names: Vec<&str> = game.prototype_names().collect();
        names.sort_unstable();
        // Прототипы по типу ресурса с потомками (`GetPrototypeIdsByResourceId`), дешёвые первыми.
        let infos = |resource: &str| -> Vec<PartInfo> {
            let mut v: Vec<PartInfo> = names
                .iter()
                .filter(|n| game.prototype_attr(n, "ResourceType").is_some_and(|r| resources.kind_of(r.trim(), resource)))
                .map(|n| PartInfo { proto: n.to_string(), price: price(game, n), auto: game.prototype_attr(n, "CanBeUsedInAutogenerating").is_none_or(|v| !v.trim().eq_ignore_ascii_case("false") && v.trim() != "0") })
                .collect();
            v.sort_by(|a, b| a.price.total_cmp(&b.price));
            v
        };
        let mut groups = HashMap::new();
        for n in &names {
            let Some(p) = game.prototype(n) else { continue };
            let abstract_ = p.attr("Abstract").is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
            if !abstract_ || !game.prototype_attr(n, "ResourceType").is_some_and(|r| resources.kind_of(r.trim(), "VEHICLE")) {
                continue;
            }
            let s = slots(game, n);
            let by = |id: &str| s.iter().find(|x| x.id == id).map_or(Vec::new(), |x| infos(&x.resource));
            let gun_slots = s.iter().filter(|x| resources.kind_of(&x.resource, "GUN")).map(|x| x.id.clone()).collect();
            groups.insert(n.to_ascii_lowercase(), Group { cabins: by("CABIN"), baskets: by("BASKET"), gun_slots });
        }
        let mut guns = HashMap::new();
        for r in resources.parent.keys().filter(|r| resources.kind_of(r, "GUN")) {
            guns.insert(r.clone(), infos(r));
        }
        let mut wares: Vec<PartInfo> = Vec::new();
        let mut leaves: Vec<&String> = resources.parent.keys().filter(|r| resources.kind_of(r, "GOODS") && !resources.parent.values().any(|p| p.as_ref() == Some(*r))).collect();
        leaves.sort();
        for leaf in leaves {
            let exact: Vec<&&str> = names.iter().filter(|n| game.prototype_attr(n, "ResourceType").is_some_and(|r| r.trim().eq_ignore_ascii_case(leaf))).collect();
            if let [only] = exact[..] {
                wares.push(PartInfo { proto: only.to_string(), price: price(game, only), auto: true });
            }
        }
        wares.sort_by(|a, b| a.price.total_cmp(&b.price));
        Catalog { groups, guns, wares }
    }

    pub(crate) fn desired_count(p: &xml::Element, rand: &mut Rand) -> Option<u32> {
        let mut it = p.attr("DesiredCount")?.split('-').map(|t| t.trim().parse::<u32>().ok());
        let low = it.next().flatten()?;
        let high = it.next().flatten().unwrap_or(low).max(low);
        Some(low + rand.next() % (high - low).checked_add(1)?)
    }

    fn generator(p: &xml::Element, rand: &mut Rand) -> Option<GeneratorProto> {
        let num = |a: &str, d: f32| p.attr_f32(a).unwrap_or(d);
        let descriptions: Vec<_> = p
            .children_named("Description")
            .map(|d| Description {
                vehicles: d.attr("VehiclesPrototypes").unwrap_or("").split(|c: char| "(), ;\t".contains(c)).filter(|s| !s.is_empty()).map(str::to_string).collect(),
                part_of_schwarz: d.attr_f32("PartOfSchwartz").unwrap_or(-1.0),
                wares: tokens(d.attr("WaresPrototypes").unwrap_or(""), "(), ;\t").map(str::to_string).collect(),
            })
            .filter(|d| !d.vehicles.is_empty())
            .collect();
        let default_size = descriptions.first()?.vehicles.len() as u32;
        let size = Self::desired_count(p, rand).unwrap_or(default_size);
        Some(GeneratorProto { size, descriptions, cabin: num("partOfSchwartzForCabin", 0.25), basket: num("partOfSchwartzForBasket", 0.25), guns: num("partOfSchwartzForGuns", 0.5), wares: num("partOfSchwartzForWares", 0.0) })
    }

    pub fn generate(&self, game: &Game, items: &Catalog2, name: &str, rest: f32, rand: &mut Rand) -> Vec<Made> {
        let Some(g) = game.prototype(name).and_then(|p| Self::generator(p, rand)) else { return Vec::new() };
        self.generate_set(game, items, &g, rest, rand)
    }

    /// Машины генератора на силу `rest` (`VehiclesGeneratorPrototypeInfo::Generate`):
    /// прототип, части по гнёздам и товары каждой.
    pub(crate) fn generate_set(&self, game: &Game, items: &Catalog2, g: &GeneratorProto, rest: f32, rand: &mut Rand) -> Vec<Made> {
        let picks: Vec<Vec<usize>> = g.descriptions.iter().map(|d| (0..g.size).map(|_| rand.next() as usize % d.vehicles.len()).collect()).collect();
        let mut best: Option<(f32, Vec<Made>)> = None;
        for (d, pick) in g.descriptions.iter().zip(picks) {
            let mut set = Vec::new();
            let mut sum = 0.0;
            for i in pick {
                let proto = d.vehicles[i].clone();
                let mut parts = default_parts(game, &proto);
                let mut wares = Vec::new();
                if d.part_of_schwarz > 0.0 && rest > 0.0 {
                    wares = self.tune(game, items, g, d, &proto, &mut parts, rest * d.part_of_schwarz, rand);
                }
                sum += schwarz(game, &slots(game, &proto), &parts);
                set.push(Made { proto, parts, wares });
            }
            // Ближе к заданной силе; при равенстве остаётся прежний.
            if best.as_ref().is_none_or(|b| (b.0 - rest).abs() > (sum - rest).abs()) {
                best = Some((sum, set));
            }
        }
        best.map_or(Vec::new(), |b| b.1)
    }

    /// Дооснастить машину на силу `desired` (`TuneVehicleBySchwarz`): кабина, кузов, орудия и товары
    /// в кузов на долю `partOfSchwartzForWares` — случайные из товаров описания по карману, пока
    /// влезают. Возвращает товары по порядку укладки.
    #[allow(clippy::too_many_arguments)]
    fn tune(&self, game: &Game, items: &Catalog2, g: &GeneratorProto, d: &Description, proto: &str, parts: &mut HashMap<String, String>, desired: f32, rand: &mut Rand) -> Vec<String> {
        let mut share = |k: f32| (rand.unit() * 0.4 + 0.8) * k;
        let (cabin, basket, guns, wares) = (share(g.cabin), share(g.basket), share(g.guns), share(g.wares));
        let Some(group) = self.groups.get(&root(game, proto).to_ascii_lowercase()) else {
            eprintln!("генератор: нет группы для {proto}");
            return Vec::new();
        };
        if let Some(b) = best_by_money(&group.baskets, basket * desired) {
            parts.insert("BASKET".into(), b);
        }
        if let Some(c) = best_by_money(&group.cabins, cabin * desired) {
            parts.insert("CABIN".into(), c);
        }
        let s = slots(game, proto);
        validate_parts(game, &s, parts);
        let mut free = group.gun_slots.clone();
        let mut money = guns * desired;
        while money > 0.0 && !free.is_empty() {
            let slot = free.remove(rand.next() as usize % free.len());
            if !can_attach(game, &s, parts, &slot) {
                continue;
            }
            let Some(resource) = s.iter().find(|x| x.id == slot).map(|x| x.resource.to_ascii_lowercase()) else { continue };
            let Some(list) = self.guns.get(&resource).filter(|l| !l.is_empty()) else { continue };
            if let Some(gun) = random_by_money(list, money, rand) {
                money -= price(game, &gun);
                parts.insert(slot, gun);
            }
        }
        // Товары: из общего списка — только названные в описании.
        let Some(mut repo) = items.basket_repository(parts.get("BASKET").map(String::as_str), None) else { return Vec::new() };
        let list: Vec<&PartInfo> = self.wares.iter().filter(|w| d.wares.iter().any(|n| n.eq_ignore_ascii_case(&w.proto))).collect();
        let mut money = wares * desired;
        let mut placed = Vec::new();
        while money > 0.1 && !list.is_empty() {
            // `_GetRandomPrototypeByMoney`: самый дешёвый товар в выборе всегда.
            let mut count = 1;
            while count < list.len() && money > list[count].price {
                count += 1;
            }
            let ware = list[rand.next() as usize % count];
            let size = items.size_of(&ware.proto);
            if !repo.can_place(size, 1) || money <= ware.price {
                break;
            }
            repo.add(i32::MAX, size, 0);
            money -= ware.price;
            placed.push(ware.proto.clone());
        }
        placed
    }
}

/// Самая дорогая годная часть дешевле `money`, иначе самая дешёвая годная (`_GetBestPrototypeByMoney`).
fn best_by_money(list: &[PartInfo], money: f32) -> Option<String> {
    let affordable = list.iter().take_while(|p| money > p.price).count();
    list[..affordable].iter().rev().find(|p| p.auto).or_else(|| list.iter().find(|p| p.auto)).map(|p| p.proto.clone())
}

/// Случайная годная часть из тех, что дешевле `money` (самая дешёвая — всегда в выборе): выпавшая
/// или ближайшая годная дешевле её, иначе самая дешёвая годная (`_GetRandomPrototypeByMoney`).
fn random_by_money(list: &[PartInfo], money: f32, rand: &mut Rand) -> Option<String> {
    let mut count = 1;
    while count < list.len() && money > list[count].price {
        count += 1;
    }
    let pick = rand.next() as usize % count;
    list[..=pick].iter().rev().find(|p| p.auto).or_else(|| list[..count].iter().find(|p| p.auto)).map(|p| p.proto.clone())
}

/// Разбить строку на слова по разделителям `m3d::Tokenize` (`"(), ;\t"` у списков прототипов).
pub fn tokens<'a>(text: &'a str, separators: &'a str) -> impl Iterator<Item = &'a str> {
    text.split(move |c| separators.contains(c)).filter(|t| !t.is_empty())
}

/// `SafeBoolAttrib`: `true`/`1` и `false`/`0`, иначе — как было.
fn bool_attr(el: &xml::Element, name: &str, default: bool) -> bool {
    match el.attr(name).map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if v == "true" || v == "1" => true,
        Some(v) if v == "false" || v == "0" => false,
        _ => default,
    }
}

/// `atoi`: число в начале строки, иначе 0.
fn atoi(text: &str) -> i32 {
    let t = text.trim_start();
    let end = t.char_indices().take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+'))).map(|(i, c)| i + c.len_utf8()).last().unwrap_or(0);
    t[..end].parse().unwrap_or(0)
}

/// Гнёзда, которые настраивает генератор странников, в его порядке (`_TuneVehicleParts`), и
/// имена их описаний в XML.
const WANDERER_PARTS: [(&str, &str); 10] = [
    ("CABIN", "Cabin"),
    ("BASKET", "Basket"),
    ("CABIN_SMALL_GUN", "CabinSmallGun"),
    ("CABIN_BIG_GUN", "CabinBigGun"),
    ("CABIN_SPECIAL_WEAPON", "CabinSpecialWeapon"),
    ("BASKET_SMALL_GUN_0", "BasketSmallGun0"),
    ("BASKET_SMALL_GUN_1", "BasketSmallGun1"),
    ("BASKET_BIG_GUN_0", "BasketBigGun0"),
    ("BASKET_BIG_GUN_1", "BasketBigGun1"),
    ("BASKET_SIDE_GUN", "BasketSideGun"),
];

/// Описание части у генератора странников: есть ли она (`Present`) и из чего выбирать (`Prototypes`).
#[derive(Clone)]
struct PartChoice {
    present: bool,
    prototypes: Vec<String>,
}

/// Генератор машин караванов и бродяг (`WanderersGenerator`, `wanderersgenerator.cpp`): машины
/// прототипов из списка, у которых части меняются или снимаются по описанию. Силу не считает.
pub struct Wanderers {
    /// `DesiredCount`: «1» или «1-2»; без него — -1.
    count: (i32, i32),
    /// Описания машин: прототип и части в порядке `WANDERER_PARTS`.
    vehicles: Vec<(String, Vec<PartChoice>)>,
}

impl Wanderers {
    pub fn load(game: &Game, name: &str) -> Option<Self> {
        let proto = game.prototype(name)?;
        // `DesiredCount` режется по «-»: первое число — нижняя граница, последнее — верхняя.
        let desired = proto.attr("DesiredCount").unwrap_or("");
        let parts: Vec<&str> = tokens(desired, "-").collect();
        let low = parts.first().map_or(-1, |t| atoi(t));
        let high = if parts.len() > 1 { atoi(parts[parts.len() - 1]) } else { low };
        let vehicles = proto
            .child("Vehicles")
            .map(|v| {
                v.children_named("Vehicle")
                    .map(|el| {
                        let parts = WANDERER_PARTS
                            .iter()
                            .map(|(_, tag)| match el.child(tag) {
                                Some(p) => PartChoice { present: bool_attr(p, "Present", true), prototypes: tokens(p.attr("Prototypes").unwrap_or(""), "(), ;\t").map(str::to_string).collect() },
                                None => PartChoice { present: true, prototypes: Vec::new() },
                            })
                            .collect();
                        (el.attr("Prototype").unwrap_or("").to_string(), parts)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Wanderers { count: (low, high.max(low)), vehicles })
    }

    /// Машины (`Generate`): прототип и переоснащение — гнездо и новая часть, пустая — часть снята.
    /// `count` -1 — случайное число в пределах `DesiredCount`. Без `DesiredCount` берётся каждое
    /// описание по разу, но номера в оригинале начинаются с 1: первое описание не берётся никогда,
    /// а последний номер выходит за список — такой машины здесь нет.
    pub fn generate(&self, count: i32, rand: &mut Rand) -> Vec<(String, Vec<(String, String)>)> {
        let indexes: Vec<usize> = if self.count.0 == -1 {
            (1..=self.vehicles.len()).collect()
        } else {
            let count = if count == -1 { self.count.0 + (rand.next() as i32) % (self.count.1 - self.count.0 + 1) } else { count };
            let n = self.vehicles.len().max(1) as u32;
            (0..count.max(0)).map(|_| (rand.next() % n) as usize).collect()
        };
        let mut out = Vec::new();
        for index in indexes {
            let Some((proto, parts)) = self.vehicles.get(index) else {
                println!("генератор странников: описания машины {index} нет (так в оригинале при пустом DesiredCount)");
                continue;
            };
            let mut refit = Vec::new();
            for ((slot, _), part) in WANDERER_PARTS.iter().zip(parts) {
                if !part.present {
                    refit.push((slot.to_string(), String::new()));
                } else if !part.prototypes.is_empty() {
                    // `GetRandomPrototypeId`: `(count * rand()) >> 15`.
                    let pick = (part.prototypes.len() as u32 * rand.next()) >> 15;
                    refit.push((slot.to_string(), part.prototypes[pick as usize].clone()));
                }
            }
            out.push((proto.clone(), refit));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_generator_keeps_description_shares_and_default_size() {
        let p = xml::parse(r#"<Prototype Class="VehiclesGenerator">
            <Description VehiclesPrototypes="A B" PartOfSchwartz="0.4"/>
            <Description VehiclesPrototypes="C" PartOfSchwartz="0.8"/>
        </Prototype>"#).unwrap();
        let mut rand = Rand::new(7);
        let g = Catalog::generator(&p, &mut rand).unwrap();
        assert_eq!(g.size, 2);
        assert_eq!(g.descriptions[0].part_of_schwarz, 0.4);
        assert_eq!(g.descriptions[1].part_of_schwarz, 0.8);
        assert_eq!(rand.next(), Rand::new(7).next());
    }

    /// №342 (#123): кабина без точки `LP_SML01` (`molokovozCab01`, у неё `LoadPoints` нет) — орудие умолчания прототипа
    /// в гнезде кабины снимается (`_ValidateVehicleParts`), орудие кузова остаётся.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn changed_cabin_drops_unattachable_guns() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let s = slots(&game, "Molokovoz01");
        let mut parts: HashMap<String, String> = default_parts(&game, "Molokovoz01");
        parts.insert("CABIN".into(), "molokovozCab01".into());
        parts.insert("CABIN_SMALL_GUN".into(), "storm01".into());
        parts.insert("BASKET".into(), "molokovozCargo01".into());
        parts.insert("BASKET_SMALL_GUN_0".into(), "storm01".into());
        validate_parts(&game, &s, &mut parts);
        assert!(!parts.contains_key("CABIN_SMALL_GUN"), "{parts:?}");
        assert_eq!(parts.get("BASKET_SMALL_GUN_0").map(String::as_str), Some("storm01"));
        assert!(parts.contains_key("CABIN") && parts.contains_key("CHASSIS"));
        let made = Made { proto: "Molokovoz01".into(), parts: parts.clone(), wares: Vec::new() };
        let spec = crate::vehicle::build_with(&game, &made.proto, &made.refit(&game)).unwrap();
        assert!(spec.guns.iter().all(|g| g.slot != "CABIN_SMALL_GUN"));
        assert!(spec.guns.iter().any(|g| g.slot == "BASKET_SMALL_GUN_0"));
        parts.insert("CABIN".into(), "molokovozCab03".into());
        parts.insert("CABIN_SMALL_GUN".into(), "storm01".into());
        validate_parts(&game, &s, &mut parts);
        assert!(parts.contains_key("CABIN_SMALL_GUN"));
    }

    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn gang_generator_arms_vehicles() {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let catalog = Catalog::load(&game);
        let resources = Resources::load(&game.root);
        assert!(resources.kind_of("SMALL_GUN", "GUN"));
        let items = Catalog2::load(&game);
        let mut rand = Rand::new(7);
        let mut wares = 0;
        for rest in [3_000.0, 20_000.0, 80_000.0] {
            let set = catalog.generate(&game, &items, "FelixsGangSmallGenerator", rest, &mut rand);
            let total: f32 = set.iter().map(|m| schwarz(&game, &slots(&game, &m.proto), &m.parts)).sum();
            eprintln!("сила {rest}: {total} — {:?}", set.iter().map(|m| (&m.proto, m.parts.values().collect::<Vec<_>>(), &m.wares)).collect::<Vec<_>>());
            wares += set.iter().map(|m| m.wares.len()).sum::<usize>();
        }
        assert!(wares > 0, "на 80 000 банда везёт товары");
        let set = catalog.generate(&game, &items, "FelixsGangSmallGenerator", 20_000.0, &mut rand);
        assert!((1..=2).contains(&set.len()), "{}", set.len());
        for m in &set {
            let s = slots(&game, &m.proto);
            let armed = s.iter().any(|x| resources.kind_of(&x.resource, "GUN") && m.parts.contains_key(&x.id));
            assert!(armed, "{}: {:?}", m.proto, m.parts);
        }
        // Товары — только из описания и только конечные типы с единственным прототипом.
        assert!(catalog.wares.iter().any(|w| w.proto.eq_ignore_ascii_case("potato")));
        assert!(catalog.wares.windows(2).all(|w| w[0].price <= w[1].price));
    }

    /// У машин банд (`*EnemySpawn`, `BugForSale`) орудий по умолчанию нет — все орудия ставит генератор, и собранная
    /// машина без них в бой выйти не должна.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn gang_vehicles_are_built_armed() {
        let game = Game::open(crate::test_snapshot()).unwrap();
        let catalog = Catalog::load(&game);
        let items = Catalog2::load(&game);
        let mut rand = Rand::new(11);
        for gen in ["FelixsGangSmallGenerator", "FelixsGangGenerator", "r1m2BanditsGangGenerator", "ARGangGenerator", "r3_BanditesGenerator"] {
            for rest in [37.0, 150.0, 500.0, 2_000.0, 5_000.0, 20_000.0] {
                for _ in 0..10 {
                    for m in catalog.generate(&game, &items, gen, rest, &mut rand) {
                        let defaults = default_parts(&game, &m.proto);
                        let refit: Vec<(String, String)> = m.parts.clone().into_iter().filter(|(s, p)| defaults.get(s) != Some(p)).collect();
                        let spec = crate::vehicle::build_with(&game, &m.proto, &refit).unwrap();
                        assert!(spec.parts.iter().any(|p| matches!(p.role, crate::vehicle::Role::Gun)), "{gen} на {rest}: {} {:?}", m.proto, m.parts);
                    }
                }
            }
        }
    }
}
